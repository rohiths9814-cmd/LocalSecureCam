//! Exports a time range as one MP4, with a report that lists the source
//! clips and their hashes, so the export can be shown to be untouched.

use crate::camera::{self, Camera};
use crate::config::Config;
use crate::finisher::{self, ClipState};
use crate::library::{self, date_dir};
use chrono::{Duration as ChronoDuration, NaiveDateTime};
use serde::Serialize;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};
use tokio::process::Command;

pub const DIR: &str = ".exports";

pub fn dir(cfg: &Config) -> PathBuf {
    cfg.recordings_dir.join(DIR)
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportInfo {
    pub file: String,
    pub report: String,
    pub size_bytes: u64,
    pub sha256: String,
    pub camera: String,
    pub from: NaiveDateTime,
    pub to: NaiveDateTime,
    /// False if any source clip was changed or had no hash.
    pub sources_verified: bool,
}

pub struct Exporter {
    busy: AtomicBool,
}

struct Busy<'a>(&'a AtomicBool);
impl Drop for Busy<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// Export file names are made here, so only these characters are allowed back in.
pub fn valid_name(name: &str) -> bool {
    let ok_chars = name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'));
    ok_chars
        && !name.starts_with('.')
        && !name.contains("..")
        && (name.ends_with(".mp4") || name.ends_with(".txt"))
}

impl Exporter {
    pub fn new() -> Exporter {
        Exporter {
            busy: AtomicBool::new(false),
        }
    }

    pub async fn export(
        &self,
        cfg: &Config,
        cam: &Camera,
        from: NaiveDateTime,
        to: NaiveDateTime,
    ) -> Result<ExportInfo, (u16, String)> {
        if to <= from {
            return Err((400, "The end time must be after the start time.".into()));
        }
        let max = cfg.export.max_minutes;
        if to - from > ChronoDuration::minutes(max as i64) {
            return Err((400, format!("Exports can be at most {max} minutes long.")));
        }
        if self.busy.swap(true, Ordering::SeqCst) {
            return Err((
                429,
                "Another export is running. Try again when it's done.".into(),
            ));
        }
        let _busy = Busy(&self.busy);

        let seg_len = ChronoDuration::seconds(cfg.recording.segment_seconds as i64);
        let root = cfg.recordings_dir.clone();
        let id = cam.id().to_string();
        let clips = tokio::task::spawn_blocking(move || {
            let mut segs = Vec::new();
            let mut day = from.date();
            while day <= to.date() {
                segs.extend(library::list_segments(&root, &id, day));
                day += ChronoDuration::days(1);
            }
            // A clip ends when the next one starts, or after one segment length.
            let mut out = Vec::new();
            for (i, s) in segs.iter().enumerate() {
                let mut end = s.start + seg_len;
                if let Some(next) = segs.get(i + 1) {
                    end = end.min(next.start);
                }
                if s.start < to
                    && end > from
                    && let Some(p) = library::find_segment(&root, &id, &s.file)
                {
                    out.push((s.start, p));
                }
            }
            out
        })
        .await
        .unwrap_or_default();
        let Some((first_start, _)) = clips.first().cloned() else {
            return Err((404, "There's no footage in that time range.".into()));
        };

        let out_dir = dir(cfg);
        std::fs::create_dir_all(&out_dir).map_err(|e| (500, format!("Can't make {DIR}: {e}")))?;
        let base = format!(
            "{}_{}_to_{}",
            cam.id(),
            from.format("%Y-%m-%d_%H-%M-%S"),
            to.format("%H-%M-%S")
        );
        let list_path = out_dir.join(format!("{base}.list"));
        let tmp = out_dir.join(format!("{base}.part.mp4"));
        let mp4 = out_dir.join(format!("{base}.mp4"));
        let txt = out_dir.join(format!("{base}.txt"));

        let mut list = String::from("ffconcat version 1.0\n");
        for (_, p) in &clips {
            let s = p.to_string_lossy().replace('\'', "'\\''");
            let _ = writeln!(list, "file '{s}'");
        }
        std::fs::write(&list_path, list).map_err(|e| (500, e.to_string()))?;

        let offset = (from - first_start).max(ChronoDuration::zero());
        let real_from = first_start.max(from);
        let dur = to - real_from;
        let secs = |d: ChronoDuration| format!("{:.3}", d.num_milliseconds() as f64 / 1000.0);
        let child = Command::new(&cfg.ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-f",
                "concat",
                "-safe",
                "0",
                "-ss",
                &secs(offset),
                "-i",
            ])
            .arg(&list_path)
            .args([
                "-t",
                &secs(dur),
                "-map",
                "0:v",
                "-map",
                "0:a?",
                "-c",
                "copy",
                "-movflags",
                "+faststart",
                "-f",
                "mp4",
                "-y",
            ])
            .arg(&tmp)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| (500, format!("Can't run ffmpeg: {e}")))?;
        let res = tokio::time::timeout(Duration::from_secs(600), child.wait_with_output()).await;
        let _ = std::fs::remove_file(&list_path);
        let res = match res {
            Ok(Ok(r)) => r,
            Ok(Err(e)) => return Err((500, e.to_string())),
            Err(_) => {
                let _ = std::fs::remove_file(&tmp);
                return Err((500, "The export took too long.".into()));
            }
        };
        if !res.status.success() || !tmp.is_file() {
            let _ = std::fs::remove_file(&tmp);
            let err = String::from_utf8_lossy(&res.stderr);
            let line = camera::redact_line(err.lines().last().unwrap_or("ffmpeg failed"));
            tracing::warn!("[{}] export failed: {line}", cam.id());
            return Err((500, format!("ffmpeg couldn't make the export: {line}")));
        }
        std::fs::rename(&tmp, &mp4).map_err(|e| (500, e.to_string()))?;

        // Hash the export and check every source clip against the chain.
        let cam_id = cam.id().to_string();
        let name = cam.cfg.display_name().to_string();
        let root = cfg.recordings_dir.clone();
        let (mp4_c, txt_c) = (mp4.clone(), txt.clone());
        let info = tokio::task::spawn_blocking(move || {
            write_report(&root, &cam_id, &name, from, to, &clips, &mp4_c, &txt_c)
        })
        .await
        .map_err(|e| (500, e.to_string()))?
        .map_err(|e| (500, format!("Can't write the report: {e}")))?;
        tracing::info!("[{}] exported {}", cam.id(), info.file);
        Ok(info)
    }
}

#[allow(clippy::too_many_arguments)]
fn write_report(
    root: &Path,
    cam_id: &str,
    name: &str,
    from: NaiveDateTime,
    to: NaiveDateTime,
    clips: &[(NaiveDateTime, PathBuf)],
    mp4: &Path,
    txt: &Path,
) -> std::io::Result<ExportInfo> {
    let sha = finisher::sha256_file(mp4)?;
    let size = std::fs::metadata(mp4)?.len();
    let file = mp4.file_name().unwrap().to_string_lossy().to_string();
    let mut r = String::new();
    let _ = writeln!(r, "LocalSecureCam export");
    let _ = writeln!(r, "Camera:   {name} ({cam_id})");
    let _ = writeln!(r, "From:     {}", from.format("%Y-%m-%d %H:%M:%S"));
    let _ = writeln!(r, "To:       {}", to.format("%Y-%m-%d %H:%M:%S"));
    let _ = writeln!(r, "Made:     {}", camera::now().format("%Y-%m-%d %H:%M:%S"));
    let _ = writeln!(r, "File:     {file}");
    let _ = writeln!(r, "Size:     {size} bytes");
    let _ = writeln!(r, "SHA-256:  {sha}");
    let _ = writeln!(r);
    let _ = writeln!(
        r,
        "Source clips, checked against the hash recorded when each clip was finished:"
    );
    let mut all_ok = true;
    let mut folders = Vec::new();
    for (_, p) in clips {
        let (state, expected) = finisher::check_clip(p);
        all_ok &= state == ClipState::Ok;
        let fname = p.file_name().unwrap_or_default().to_string_lossy();
        let label = match state {
            ClipState::Ok => "matches",
            ClipState::Changed => "CHANGED since it was recorded",
            ClipState::Missing => "missing",
            ClipState::NotHashed => "no hash yet",
            ClipState::Deleted => "deleted on purpose (from the app, or after backup)",
        };
        let _ = writeln!(
            r,
            "  {fname}  {label}  {}",
            expected.unwrap_or_else(|| "-".into())
        );
        if let Some(folder) = p.parent().and_then(|f| f.file_name()) {
            let f = folder.to_string_lossy().to_string();
            if !folders.contains(&f) {
                folders.push(f);
            }
        }
    }
    let _ = writeln!(r);
    for f in folders {
        let Some(date) = library::parse_date(&f) else {
            continue;
        };
        if !date_dir(root, cam_id, date)
            .join(finisher::HASH_LOG)
            .exists()
        {
            continue;
        }
        let check = finisher::verify_folder(root, cam_id, date);
        all_ok &= check.chain_intact;
        let state = if check.chain_intact {
            "intact"
        } else {
            "BROKEN"
        };
        let _ = writeln!(
            r,
            "Hash chain for {f}: {state}, {} entries, last hash {}",
            check.entries,
            check.last_hash.as_deref().unwrap_or("-")
        );
        if let Some(p) = check.problem {
            let _ = writeln!(r, "  {p}");
        }
    }
    let _ = writeln!(r);
    let _ = writeln!(
        r,
        "To check this export later, compare its SHA-256 with the line above\n\
         (on Linux: sha256sum {file})."
    );
    let tmp = txt.with_extension("txt.part");
    std::fs::write(&tmp, r)?;
    std::fs::rename(&tmp, txt)?;
    Ok(ExportInfo {
        file,
        report: txt.file_name().unwrap().to_string_lossy().to_string(),
        size_bytes: size,
        sha256: sha,
        camera: cam_id.to_string(),
        from,
        to,
        sources_verified: all_ok,
    })
}

/// Recent exports, newest first.
pub fn list(cfg: &Config) -> Vec<serde_json::Value> {
    let Ok(rd) = std::fs::read_dir(dir(cfg)) else {
        return Vec::new();
    };
    let mut out: Vec<(SystemTime, serde_json::Value)> = rd
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            if !name.ends_with(".mp4") || name.ends_with(".part.mp4") || !valid_name(&name) {
                return None;
            }
            let meta = e.metadata().ok()?;
            let report = name.trim_end_matches(".mp4").to_string() + ".txt";
            let has_report = dir(cfg).join(&report).is_file();
            Some((
                meta.modified().ok()?,
                serde_json::json!({
                    "file": name,
                    "report": has_report.then_some(report),
                    "sizeBytes": meta.len(),
                }),
            ))
        })
        .collect();
    out.sort_by_key(|e| std::cmp::Reverse(e.0));
    out.into_iter().map(|(_, v)| v).collect()
}

/// Deletes exports older than `export.keep_hours` (0 = keep until deleted by hand).
pub fn cleanup(cfg: &Config) {
    if cfg.export.keep_hours == 0 {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir(cfg)) else {
        return;
    };
    let limit = Duration::from_secs(cfg.export.keep_hours as u64 * 3600);
    for e in rd.flatten() {
        let old = e
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age > limit);
        if old {
            tracing::info!("cleanup: deleting old export {}", e.path().display());
            let _ = std::fs::remove_file(e.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn export_names() {
        assert!(valid_name("camera1_2026-12-14_10-00-00_to_10-05-00.mp4"));
        assert!(valid_name("camera1_2026-12-14_10-00-00_to_10-05-00.txt"));
        assert!(!valid_name("../etc/passwd.txt"));
        assert!(!valid_name(".hidden.mp4"));
        assert!(!valid_name("a/b.mp4"));
        assert!(!valid_name("a.list"));
    }
}
