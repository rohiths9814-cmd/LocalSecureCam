//! Finding recordings on disk.
//!
//! Layout (unchanged from the Java version):
//!   <recordings_dir>/<camera>/<YYYY-MM-DD>/<YYYY-MM-DD_HH-MM-SS>.mp4
//!
//! The date folder is the day ffmpeg started, so a clip recorded just after
//! midnight can sit in the previous day's folder. Listing a day therefore
//! looks in that day's folder and the one before it.

use chrono::{Duration, NaiveDate, NaiveDateTime};
use serde::Serialize;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

pub const DATE_FMT: &str = "%Y-%m-%d";
const FILE_FMT: &str = "%Y-%m-%d_%H-%M-%S";

/// Parse a strict YYYY-MM-DD string.
pub fn parse_date(s: &str) -> Option<NaiveDate> {
    let b = s.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    if !b
        .iter()
        .enumerate()
        .all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit())
    {
        return None;
    }
    NaiveDate::parse_from_str(s, DATE_FMT).ok()
}

/// Start time of a segment from its file name, e.g. "2026-12-13_22-15-00.mp4".
/// Returns None for anything that isn't exactly that shape, which also keeps
/// path tricks like "../" out of file lookups.
pub fn segment_start(file_name: &str) -> Option<NaiveDateTime> {
    let stem = file_name.strip_suffix(".mp4")?;
    let b = stem.as_bytes();
    if b.len() != 19 {
        return None;
    }
    let shape_ok = b.iter().enumerate().all(|(i, c)| match i {
        4 | 7 | 13 | 16 => *c == b'-',
        10 => *c == b'_',
        _ => c.is_ascii_digit(),
    });
    if !shape_ok {
        return None;
    }
    NaiveDateTime::parse_from_str(stem, FILE_FMT).ok()
}

pub fn date_dir(root: &Path, camera: &str, date: NaiveDate) -> PathBuf {
    root.join(camera).join(date.format(DATE_FMT).to_string())
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Segment {
    pub file: String,
    pub start: NaiveDateTime,
    pub size_bytes: u64,
}

fn segments_in(dir: &Path) -> Vec<Segment> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let start = segment_start(&name)?;
            let meta = e.metadata().ok()?;
            meta.is_file().then_some(Segment {
                file: name,
                start,
                size_bytes: meta.len(),
            })
        })
        .collect()
}

/// Days that have recordings for a camera, newest first.
pub fn list_dates(root: &Path, camera: &str) -> Vec<NaiveDate> {
    let mut dates = BTreeSet::new();
    let Ok(entries) = std::fs::read_dir(root.join(camera)) else {
        return Vec::new();
    };
    for e in entries.flatten() {
        let Some(name) = e.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if parse_date(&name).is_none() || !e.path().is_dir() {
            continue;
        }
        for s in segments_in(&e.path()) {
            dates.insert(s.start.date());
        }
    }
    dates.into_iter().rev().collect()
}

/// Segments that started on `date`, oldest first.
pub fn list_segments(root: &Path, camera: &str, date: NaiveDate) -> Vec<Segment> {
    let mut out: Vec<Segment> = [date, date - Duration::days(1)]
        .iter()
        .flat_map(|d| segments_in(&date_dir(root, camera, *d)))
        .filter(|s| s.start.date() == date)
        .collect();
    out.sort_by_key(|s| s.start);
    out.dedup_by(|a, b| a.file == b.file);
    out
}

/// Full path of a segment file, if it exists.
pub fn find_segment(root: &Path, camera: &str, file_name: &str) -> Option<PathBuf> {
    let start = segment_start(file_name)?;
    let day = start.date();
    [day, day - Duration::days(1)]
        .iter()
        .map(|d| date_dir(root, camera, *d).join(file_name))
        .find(|p| p.is_file())
}

/// Live-view files ffmpeg writes: the playlist and its numbered pieces.
pub fn is_live_file(name: &str) -> bool {
    if name == "index.m3u8" {
        return true;
    }
    name.strip_prefix("seg_")
        .and_then(|r| r.strip_suffix(".ts"))
        .is_some_and(|n| !n.is_empty() && n.len() <= 12 && n.bytes().all(|c| c.is_ascii_digit()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_segment_names() {
        let t = segment_start("2026-12-13_22-15-00.mp4").unwrap();
        assert_eq!(t.to_string(), "2026-12-13 22:15:00");
        for bad in [
            "../2026-12-13_22-15-00.mp4",
            "2026-12-13_22-15-00.mp4/..",
            "2026-12-13_22-15-0x.mp4",
            "+2026-12-13_22-15-00.mp4",
            "2026-12-13_22-15-00.mkv",
            "events.jsonl",
        ] {
            assert!(segment_start(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn parses_dates_strictly() {
        assert!(parse_date("2026-12-13").is_some());
        assert!(parse_date("2026-13-01").is_none());
        assert!(parse_date("+026-12-13").is_none());
        assert!(parse_date("2026-12-13/..").is_none());
    }

    #[test]
    fn live_file_names() {
        assert!(is_live_file("index.m3u8"));
        assert!(is_live_file("seg_00012.ts"));
        assert!(!is_live_file("seg_.ts"));
        assert!(!is_live_file("../index.m3u8"));
        assert!(!is_live_file("seg_1/../x.ts"));
    }

    #[test]
    fn finds_after_midnight_clips_in_previous_folder() {
        let root = std::env::temp_dir().join(format!("lsc-lib-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let d12 = root.join("cam").join("2026-12-12");
        std::fs::create_dir_all(&d12).unwrap();
        std::fs::write(d12.join("2026-12-12_23-55-00.mp4"), b"a").unwrap();
        std::fs::write(d12.join("2026-12-13_00-00-00.mp4"), b"b").unwrap();
        let d13 = root.join("cam").join("2026-12-13");
        std::fs::create_dir_all(&d13).unwrap();
        std::fs::write(d13.join("2026-12-13_02-00-00.mp4"), b"c").unwrap();

        let day = parse_date("2026-12-13").unwrap();
        let names: Vec<_> = list_segments(&root, "cam", day)
            .into_iter()
            .map(|s| s.file)
            .collect();
        assert_eq!(
            names,
            ["2026-12-13_00-00-00.mp4", "2026-12-13_02-00-00.mp4"]
        );
        assert_eq!(list_dates(&root, "cam").len(), 2);
        assert!(find_segment(&root, "cam", "2026-12-13_00-00-00.mp4").is_some());
        assert!(find_segment(&root, "cam", "2026-12-14_00-00-00.mp4").is_none());
        std::fs::remove_dir_all(&root).unwrap();
    }
}
