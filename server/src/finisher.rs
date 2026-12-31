//! Work done on each clip once ffmpeg has finished writing it:
//!
//! - a small JPEG thumbnail beside it (`<clip>.jpg`),
//! - a line in the day's hash chain (`hashes.log`), so any later edit,
//!   swap or deletion of a clip shows up,
//! - an upload to off-site backup through rclone (all clips, or only
//!   clips that had motion).
//!
//! Hash chain: each line holds the clip's SHA-256 and the hash of the line
//! before it, so changing or removing any line breaks every line after it.

use crate::camera::{self, Camera};
use crate::config::Config;
use crate::library::{date_dir, segment_start};
use crate::motion::read_events;
use chrono::{Duration as ChronoDuration, Local, NaiveDate, NaiveDateTime};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::process::Command;
use tokio::sync::mpsc;

pub const HASH_LOG: &str = "hashes.log";
/// Clips someone deleted on purpose from the app, one JSON line each.
pub const DELETE_LOG: &str = "deleted.log";
pub const BACKUP_DONE: &str = "backup.done";

// ===================== hashing =====================

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// SHA-256 of a file, read in chunks.
pub fn sha256_file(path: &Path) -> std::io::Result<String> {
    let mut f = std::fs::File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(hex(&h.finalize()))
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ChainEntry {
    pub file: String,
    pub size: u64,
    pub sha256: String,
    pub at: NaiveDateTime,
    pub prev: String,
    pub hash: String,
}

/// The first `prev` of a day's chain.
fn genesis(camera: &str, date: &str) -> String {
    hex(&Sha256::digest(
        format!("LocalSecureCam:{camera}:{date}").as_bytes(),
    ))
}

fn link_hash(prev: &str, file: &str, size: u64, sha: &str, at: &NaiveDateTime) -> String {
    let s = format!(
        "{prev}\n{file}\n{size}\n{sha}\n{}",
        at.format("%Y-%m-%dT%H:%M:%S")
    );
    hex(&Sha256::digest(s.as_bytes()))
}

fn read_chain(folder: &Path) -> Vec<Result<ChainEntry, String>> {
    let Ok(text) = std::fs::read_to_string(folder.join(HASH_LOG)) else {
        return Vec::new();
    };
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).map_err(|_| l.chars().take(80).collect()))
        .collect()
}

/// Appends a clip to its folder's chain.
fn append_chain(folder: &Path, camera: &str, file: &str) -> std::io::Result<ChainEntry> {
    let date = folder
        .file_name()
        .and_then(|d| d.to_str())
        .unwrap_or_default()
        .to_string();
    let prev = read_chain(folder)
        .into_iter()
        .rev()
        .find_map(Result::ok)
        .map(|e| e.hash)
        .unwrap_or_else(|| genesis(camera, &date));
    let path = folder.join(file);
    let size = std::fs::metadata(&path)?.len();
    let sha256 = sha256_file(&path)?;
    let at = camera::now();
    let entry = ChainEntry {
        hash: link_hash(&prev, file, size, &sha256, &at),
        file: file.to_string(),
        size,
        sha256,
        at,
        prev,
    };
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(folder.join(HASH_LOG))?;
    writeln!(f, "{}", serde_json::to_string(&entry).unwrap_or_default())?;
    f.sync_data()?;
    Ok(entry)
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum ClipState {
    /// The clip matches the hash recorded when it was finished.
    Ok,
    /// The clip on disk is different from when it was finished.
    Changed,
    /// The chain lists it, but the file is gone.
    Missing,
    /// No hash yet (still recording, finished in the last minute, or added by hand).
    NotHashed,
    /// Gone, and the deletion log says someone deleted it from the app.
    Deleted,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClipCheck {
    pub file: String,
    pub state: ClipState,
    pub sha256: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderCheck {
    pub folder: String,
    /// False if any line of the chain was edited, removed or reordered.
    pub chain_intact: bool,
    pub problem: Option<String>,
    pub entries: usize,
    pub last_hash: Option<String>,
    pub clips: Vec<ClipCheck>,
}

/// Re-hashes every clip in a day folder and checks the chain.
pub fn verify_folder(root: &Path, camera: &str, date: NaiveDate) -> FolderCheck {
    let folder = date_dir(root, camera, date);
    let date_s = date.format("%Y-%m-%d").to_string();
    let mut prev = genesis(camera, &date_s);
    let mut problem = None;
    let mut listed: HashMap<String, String> = HashMap::new();
    let chain = read_chain(&folder);
    let entries = chain.len();
    for (i, line) in chain.into_iter().enumerate() {
        match line {
            Err(_) => {
                problem.get_or_insert(format!("line {} of {HASH_LOG} is damaged", i + 1));
            }
            Ok(e) => {
                let expect = link_hash(&prev, &e.file, e.size, &e.sha256, &e.at);
                if e.prev != prev || e.hash != expect {
                    problem.get_or_insert(format!(
                        "the chain breaks at line {} ({}): a line before it was changed or removed",
                        i + 1,
                        e.file
                    ));
                }
                prev = e.hash.clone();
                listed.insert(e.file, e.sha256);
            }
        }
    }
    let mut clips = Vec::new();
    let mut on_disk: Vec<String> = std::fs::read_dir(&folder)
        .map(|d| {
            d.flatten()
                .filter_map(|e| e.file_name().into_string().ok())
                .filter(|n| segment_start(n).is_some())
                .collect()
        })
        .unwrap_or_default();
    on_disk.sort();
    for name in &on_disk {
        let state = match listed.get(name) {
            None => ClipState::NotHashed,
            Some(expected) => match sha256_file(&folder.join(name)) {
                Ok(actual) if &actual == expected => ClipState::Ok,
                _ => ClipState::Changed,
            },
        };
        clips.push(ClipCheck {
            file: name.clone(),
            state,
            sha256: listed.get(name).cloned(),
        });
    }
    let mut missing: Vec<_> = listed
        .iter()
        .filter(|(f, _)| !on_disk.contains(f))
        .collect();
    missing.sort();
    let deleted = read_deletions(&folder);
    for (f, sha) in missing {
        let state = if deleted.contains(f) {
            ClipState::Deleted
        } else {
            ClipState::Missing
        };
        clips.push(ClipCheck {
            file: f.clone(),
            state,
            sha256: Some(sha.clone()),
        });
    }
    clips.sort_by(|a, b| a.file.cmp(&b.file));
    FolderCheck {
        folder: date_s,
        chain_intact: problem.is_none(),
        problem,
        entries,
        last_hash: (entries > 0).then_some(prev),
        clips,
    }
}

#[derive(Serialize, Deserialize)]
struct Deletion {
    file: String,
    at: NaiveDateTime,
    by: String,
}

fn read_deletions(folder: &Path) -> Vec<String> {
    std::fs::read_to_string(folder.join(DELETE_LOG))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str::<Deletion>(l).ok())
        .map(|d| d.file)
        .collect()
}

/// Deletes a finished clip and its thumbnail. The deletion is noted first,
/// with who did it, so the footage check shows the clip as deleted on
/// purpose rather than missing. The hash chain itself is left alone.
pub fn delete_clip(path: &Path, by: &str) -> std::io::Result<()> {
    let (Some(folder), Some(name)) = (path.parent(), path.file_name().and_then(|n| n.to_str()))
    else {
        return Err(std::io::Error::other("not a clip"));
    };
    let entry = Deletion {
        file: name.to_string(),
        at: camera::now(),
        by: by.to_string(),
    };
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(folder.join(DELETE_LOG))?;
    writeln!(f, "{}", serde_json::to_string(&entry).unwrap_or_default())?;
    f.sync_data()?;
    std::fs::remove_file(path)?;
    let _ = std::fs::remove_file(thumb_path(path));
    Ok(())
}

/// Checks a single clip against its folder's chain (for exports).
pub fn check_clip(path: &Path) -> (ClipState, Option<String>) {
    let (Some(folder), Some(name)) = (path.parent(), path.file_name().and_then(|n| n.to_str()))
    else {
        return (ClipState::Missing, None);
    };
    let expected = read_chain(folder)
        .into_iter()
        .filter_map(Result::ok)
        .find(|e| e.file == name)
        .map(|e| e.sha256);
    match expected {
        None => (ClipState::NotHashed, None),
        Some(exp) => match sha256_file(path) {
            Ok(a) if a == exp => (ClipState::Ok, Some(exp)),
            Ok(_) => (ClipState::Changed, Some(exp)),
            Err(_) => (ClipState::Missing, Some(exp)),
        },
    }
}

// ===================== seekable clips =====================

/// Is this MP4 written in fragments (a top-level `moof` box)? Reads only
/// box headers, so it is cheap.
pub fn is_fragmented(path: &Path) -> bool {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut f) = std::fs::File::open(path) else {
        return false;
    };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    let mut pos = 0u64;
    for _ in 0..16 {
        let mut h = [0u8; 16];
        if pos + 8 > len
            || f.seek(SeekFrom::Start(pos)).is_err()
            || f.read_exact(&mut h[..8]).is_err()
        {
            return false;
        }
        let mut size = u32::from_be_bytes([h[0], h[1], h[2], h[3]]) as u64;
        let kind = &h[4..8];
        if kind == b"moof" || kind == b"mfra" {
            return true;
        }
        if size == 1 {
            if f.read_exact(&mut h[8..16]).is_err() {
                return false;
            }
            size = u64::from_be_bytes(h[8..16].try_into().unwrap());
        }
        if size < 8 {
            return false; // size 0 means "to the end"; nothing after it
        }
        pos += size;
    }
    false
}

/// Rewrites a fragmented clip as a normal MP4 with its index at the front,
/// copying the video and sound as they are. Keeps the original on failure.
async fn make_seekable(ffmpeg: &Path, clip: &Path) -> Result<(), String> {
    let mut tmp = clip.as_os_str().to_owned();
    tmp.push(".remux.tmp");
    let tmp = PathBuf::from(tmp);
    let modified = std::fs::metadata(clip).and_then(|m| m.modified()).ok();
    let child = Command::new(ffmpeg)
        .args(["-hide_banner", "-loglevel", "error", "-i"])
        .arg(clip)
        .args([
            "-map",
            "0",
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
        .map_err(|e| e.to_string())?;
    let res = tokio::time::timeout(Duration::from_secs(120), child.wait_with_output())
        .await
        .map_err(|_| "timed out".to_string());
    let ok = matches!(&res, Ok(Ok(o)) if o.status.success())
        && std::fs::metadata(&tmp).is_ok_and(|m| m.len() > 0);
    if !ok {
        let _ = std::fs::remove_file(&tmp);
        return Err(match res {
            Ok(Ok(o)) => String::from_utf8_lossy(&o.stderr)
                .lines()
                .last()
                .unwrap_or("ffmpeg failed")
                .to_string(),
            Ok(Err(e)) => e.to_string(),
            Err(e) => e,
        });
    }
    // Keep the clip's time, so it still looks finished to the scan.
    if let (Some(t), Ok(f)) = (modified, std::fs::File::options().write(true).open(&tmp)) {
        let _ = f.set_modified(t);
    }
    std::fs::rename(&tmp, clip).map_err(|e| e.to_string())
}

// ===================== thumbnails =====================

pub fn thumb_path(clip: &Path) -> PathBuf {
    let mut s = clip.as_os_str().to_owned();
    s.push(".jpg");
    PathBuf::from(s)
}

async fn make_thumbnail(ffmpeg: &Path, clip: &Path) -> Result<(), String> {
    let out = thumb_path(clip);
    let tmp = out.with_extension("jpg.tmp");
    let child = Command::new(ffmpeg)
        .args(["-hide_banner", "-loglevel", "error", "-i"])
        .arg(clip)
        .args([
            "-frames:v",
            "1",
            "-vf",
            "scale=320:-2",
            "-q:v",
            "6",
            "-f",
            "image2",
            "-c:v",
            "mjpeg",
            "-y",
        ])
        .arg(&tmp)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| e.to_string())?;
    let res = tokio::time::timeout(Duration::from_secs(30), child.wait_with_output())
        .await
        .map_err(|_| "timed out".to_string())?
        .map_err(|e| e.to_string())?;
    if res.status.success() && tmp.is_file() {
        std::fs::rename(&tmp, &out).map_err(|e| e.to_string())
    } else {
        let _ = std::fs::remove_file(&tmp);
        Err(String::from_utf8_lossy(&res.stderr)
            .lines()
            .last()
            .unwrap_or("ffmpeg failed")
            .to_string())
    }
}

// ===================== backup =====================

/// Is any part of this clip inside `backup.hours`? A clip that starts at
/// 17:58 and runs to 18:03 counts, so the start of the window isn't lost.
fn in_backup_hours(cfg: &Config, name: &str) -> bool {
    let Some(hours) = crate::config::Hours::parse(&cfg.backup.hours) else {
        return true; // empty means any time
    };
    let Some(start) = segment_start(name) else {
        return true;
    };
    let len = cfg.recording.segment_seconds.max(1) as i64;
    let end = start + ChronoDuration::seconds(len - 1);
    if hours.contains(start.time()) || hours.contains(end.time()) {
        return true;
    }
    // A window shorter than one clip can fall entirely inside it.
    let mut t = start;
    while t <= end {
        if hours.contains(t.time()) {
            return true;
        }
        t += ChronoDuration::minutes(1);
    }
    false
}

/// Where one clip stands with the off-site backup.
#[derive(Debug, Clone, Copy, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum BackupState {
    /// Copied to the remote.
    Done,
    /// In the queue to be copied.
    Waiting,
    /// The last try failed; it's tried again later.
    Failed,
}

/// Names of the clips in a day folder that were copied to the remote.
pub fn backed_up_in(folder: &Path) -> HashSet<String> {
    std::fs::read_to_string(folder.join(BACKUP_DONE))
        .unwrap_or_default()
        .lines()
        .map(String::from)
        .collect()
}

#[derive(Debug, Default, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupStatus {
    pub enabled: bool,
    pub remote: String,
    pub queued: usize,
    pub uploaded: u64,
    pub last_upload: Option<NaiveDateTime>,
    pub last_error: Option<String>,
    pub last_error_at: Option<NaiveDateTime>,
}

struct BackupJob {
    local: PathBuf,
    camera: String,
    folder: String,
    file: String,
}

pub struct Finisher {
    cfg: Arc<Config>,
    backup_tx: Option<mpsc::Sender<BackupJob>>,
    /// Clips waiting for upload, so a slow upload isn't queued twice.
    queued: Mutex<HashSet<PathBuf>>,
    /// Clips whose upload failed: when, and how many times in a row. Each
    /// is tried again after a pause that doubles with every failure, so one
    /// clip that keeps failing can't hold up the others.
    failed: Mutex<HashMap<PathBuf, (Instant, u32)>>,
    status: Mutex<BackupStatus>,
}

impl Finisher {
    pub fn new(cfg: Arc<Config>) -> Arc<Finisher> {
        let (tx, rx) = if cfg.backup.enabled {
            let (tx, rx) = mpsc::channel(1000);
            (Some(tx), Some(rx))
        } else {
            (None, None)
        };
        let f = Arc::new(Finisher {
            status: Mutex::new(BackupStatus {
                enabled: cfg.backup.enabled,
                remote: cfg.backup.remote.clone(),
                ..Default::default()
            }),
            cfg,
            backup_tx: tx,
            queued: Mutex::new(HashSet::new()),
            failed: Mutex::new(HashMap::new()),
        });
        if let Some(rx) = rx {
            tokio::spawn(f.clone().upload_loop(rx));
            tokio::spawn(f.clone().prune_loop());
        }
        f
    }

    /// `done` is [`backed_up_in`] for the clip's folder. None means the clip
    /// isn't meant to be backed up (or backup is off).
    pub fn backup_state(&self, path: &Path, done: &HashSet<String>) -> Option<BackupState> {
        let name = path.file_name()?.to_str()?;
        if done.contains(name) {
            Some(BackupState::Done)
        } else if self.queued.lock().unwrap().contains(path) {
            Some(BackupState::Waiting)
        } else if self.failed.lock().unwrap().contains_key(path) {
            Some(BackupState::Failed)
        } else {
            None
        }
    }

    pub fn backup_status(&self) -> BackupStatus {
        let mut s = self.status.lock().unwrap().clone();
        s.queued = self.queued.lock().unwrap().len();
        s
    }

    /// Every 20 seconds, finishes the clips ffmpeg has closed.
    pub async fn run(self: Arc<Self>, cameras: Vec<Arc<Camera>>) {
        let c = &self.cfg.recording;
        if !c.thumbnails && !c.hash_chain && !c.seekable_clips && !self.cfg.backup.enabled {
            return;
        }
        let mut tick = tokio::time::interval(Duration::from_secs(20));
        let mut last_catch_up: Option<Instant> = None;
        loop {
            tick.tick().await;
            if !crate::storage::storage_ready(&self.cfg) {
                continue;
            }
            // Every 10 minutes, a look at older days too.
            let catch_up = self.backup_tx.is_some()
                && last_catch_up.is_none_or(|t| t.elapsed() >= Duration::from_secs(600));
            if catch_up {
                last_catch_up = Some(Instant::now());
            }
            for cam in &cameras {
                self.finish_camera(cam).await;
                if catch_up {
                    self.catch_up_backups(cam);
                }
            }
        }
    }

    async fn finish_camera(&self, cam: &Camera) {
        let today = Local::now().date_naive();
        for day in [today - ChronoDuration::days(1), today] {
            let folder = date_dir(&self.cfg.recordings_dir, cam.id(), day);
            let Some(clips) = closed_clips(&folder) else {
                continue;
            };
            if clips.is_empty() {
                continue;
            }
            let hashed: HashSet<String> = read_chain(&folder)
                .into_iter()
                .filter_map(Result::ok)
                .map(|e| e.file)
                .collect();
            let backed_up = backed_up_in(&folder);
            for name in clips {
                let path = folder.join(&name);
                // Before hashing, since it changes the file. A clip that is
                // already in the hash chain is left as it is.
                if self.cfg.recording.seekable_clips
                    && !(self.cfg.recording.hash_chain && hashed.contains(&name))
                    && is_fragmented(&path)
                    && let Err(e) = make_seekable(&self.cfg.ffmpeg, &path).await
                {
                    tracing::warn!("[{}] couldn't make {name} seekable: {e}", cam.id());
                }
                if self.cfg.recording.hash_chain && !hashed.contains(&name) {
                    let (f, n, id) = (folder.clone(), name.clone(), cam.id().to_string());
                    match tokio::task::spawn_blocking(move || append_chain(&f, &id, &n)).await {
                        Ok(Ok(_)) => {}
                        Ok(Err(e)) => tracing::warn!("[{}] can't hash {name}: {e}", cam.id()),
                        Err(_) => {}
                    }
                }
                if self.cfg.recording.thumbnails
                    && !thumb_path(&path).exists()
                    && let Err(e) = make_thumbnail(&self.cfg.ffmpeg, &path).await
                {
                    tracing::warn!("[{}] no thumbnail for {name}: {e}", cam.id());
                    // An empty file marks it as tried, so a broken clip isn't retried forever.
                    let _ = std::fs::write(thumb_path(&path), b"");
                }
                if self.backup_tx.is_some() && !backed_up.contains(&name) {
                    self.maybe_backup(cam, &folder, &name, day);
                }
            }
        }
    }

    /// Clips from earlier days that never made it up (the Pi was off, or
    /// uploads kept failing) are queued again, oldest first, since cleanup
    /// reaches those first. Today and yesterday are handled as clips finish.
    fn catch_up_backups(&self, cam: &Camera) {
        let yesterday = Local::now().date_naive() - ChronoDuration::days(1);
        let cam_dir = self.cfg.recordings_dir.join(cam.id());
        let Ok(days) = std::fs::read_dir(&cam_dir) else {
            return;
        };
        let mut days: Vec<NaiveDate> = days
            .flatten()
            .filter_map(|e| e.file_name().to_str().and_then(crate::library::parse_date))
            .filter(|d| *d < yesterday)
            .collect();
        days.sort();
        for day in days {
            let folder = date_dir(&self.cfg.recordings_dir, cam.id(), day);
            let Ok(entries) = std::fs::read_dir(&folder) else {
                continue;
            };
            let backed_up = backed_up_in(&folder);
            let mut names: Vec<String> = entries
                .flatten()
                .filter_map(|e| e.file_name().into_string().ok())
                .filter(|n| segment_start(n).is_some() && !backed_up.contains(n))
                .collect();
            names.sort();
            for name in names {
                self.maybe_backup(cam, &folder, &name, day);
            }
        }
    }

    fn maybe_backup(&self, cam: &Camera, folder: &Path, name: &str, day: NaiveDate) {
        let path = folder.join(name);
        if self.queued.lock().unwrap().contains(&path) {
            return;
        }
        if self
            .failed
            .lock()
            .unwrap()
            .get(&path)
            .is_some_and(|(t, n)| t.elapsed() < retry_pause(*n))
        {
            return;
        }
        if !cam.cfg.backup || !in_backup_hours(&self.cfg, name) {
            return;
        }
        if self.cfg.backup.motion_only && !self.had_motion(cam, folder, name, day) {
            return;
        }
        let job = BackupJob {
            local: path.clone(),
            camera: cam.id().to_string(),
            folder: folder
                .file_name()
                .and_then(|f| f.to_str())
                .unwrap_or_default()
                .to_string(),
            file: name.to_string(),
        };
        if let Some(tx) = &self.backup_tx
            && tx.try_send(job).is_ok()
        {
            self.queued.lock().unwrap().insert(path);
        }
    }

    /// Did motion happen during this clip?
    fn had_motion(&self, cam: &Camera, _folder: &Path, name: &str, day: NaiveDate) -> bool {
        let Some(start) = segment_start(name) else {
            return false;
        };
        let end = start + ChronoDuration::seconds(self.cfg.recording.segment_seconds as i64);
        let overlaps = |s: NaiveDateTime, e: NaiveDateTime| s < end && e >= start;
        let root = &self.cfg.recordings_dir;
        let saved = [day, start.date()]
            .iter()
            .flat_map(|d| read_events(root, cam.id(), *d))
            .any(|ev| overlaps(ev.start, ev.end));
        saved
            || cam
                .ongoing_event()
                .is_some_and(|ev| overlaps(ev.start, ev.end))
    }

    async fn upload_loop(self: Arc<Self>, mut rx: mpsc::Receiver<BackupJob>) {
        let b = &self.cfg.backup;
        while let Some(job) = rx.recv().await {
            if !job.local.is_file() {
                // Deleted from the app while it waited in the queue.
                self.queued.lock().unwrap().remove(&job.local);
                continue;
            }
            let dest = format!(
                "{}/{}/{}/{}",
                b.remote.trim_end_matches('/'),
                job.camera,
                job.folder,
                job.file
            );
            // The camera's small copy goes up in place of the full clip.
            let small = if self
                .cfg
                .cameras
                .iter()
                .any(|c| c.id == job.camera && c.backup_url.is_some())
            {
                let s = small_copy_for(&job.local, self.cfg.recording.segment_seconds);
                if let Some(s) = &s {
                    // Let the small copy finish its last second, then make it
                    // play well from the cloud too.
                    if recently_written(s, Duration::from_secs(20)) {
                        tokio::time::sleep(Duration::from_secs(25)).await;
                    }
                    if let Err(e) = make_seekable(&self.cfg.ffmpeg, s).await {
                        tracing::debug!("[{}] small copy {}: {e}", job.camera, s.display());
                    }
                } else {
                    tracing::info!(
                        "[{}] no small copy of {}, uploading the full clip",
                        job.camera,
                        job.file
                    );
                }
                s
            } else {
                None
            };
            let source = small.clone().unwrap_or_else(|| job.local.clone());
            let mut cmd = Command::new(&b.rclone);
            cmd.arg("copyto").arg(&source).arg(&dest).args([
                "--retries",
                "3",
                "--low-level-retries",
                "5",
                // A connection that goes quiet fails in minutes, not an hour.
                "--timeout",
                "2m",
                "--contimeout",
                "30s",
                "--stats",
                "0",
                "-q",
            ]);
            if !b.bandwidth_limit.trim().is_empty() {
                cmd.arg("--bwlimit").arg(b.bandwidth_limit.trim());
            }
            let size = std::fs::metadata(&source).map_or(0, |m| m.len());
            let result = run_rclone(cmd, upload_limit(size)).await;
            self.queued.lock().unwrap().remove(&job.local);
            let mut st = self.status.lock().unwrap();
            match result {
                Ok(()) => {
                    self.failed.lock().unwrap().remove(&job.local);
                    if let Some(folder) = job.local.parent()
                        && let Ok(mut f) = std::fs::OpenOptions::new()
                            .create(true)
                            .append(true)
                            .open(folder.join(BACKUP_DONE))
                    {
                        let _ = writeln!(f, "{}", job.file);
                    }
                    st.uploaded += 1;
                    st.last_upload = Some(camera::now());
                    tracing::info!(
                        "[{}] backed up {}{}",
                        job.camera,
                        job.file,
                        if small.is_some() {
                            format!(" (small copy, {} MB)", size / 1_000_000)
                        } else {
                            String::new()
                        }
                    );
                    if let Some(s) = &small {
                        // The cloud has only the small copy, so the full clip
                        // stays on the Pi until keep_days.
                        let _ = std::fs::remove_file(s);
                    } else if b.delete_after_backup {
                        // rclone checks the upload's size and checksum before
                        // it reports success, so the Pi's copy is no longer needed.
                        match delete_clip(&job.local, "backup") {
                            Ok(()) => tracing::info!(
                                "[{}] removed {} from the Pi after backup",
                                job.camera,
                                job.file
                            ),
                            Err(e) => tracing::warn!(
                                "[{}] couldn't remove {} after backup: {e}",
                                job.camera,
                                job.file
                            ),
                        }
                    }
                }
                Err(e) => {
                    let mut failed = self.failed.lock().unwrap();
                    let n = failed.get(&job.local).map_or(0, |(_, n)| *n) + 1;
                    failed.insert(job.local.clone(), (Instant::now(), n));
                    drop(failed);
                    tracing::warn!("[{}] backup of {} failed: {e}", job.camera, job.file);
                    st.last_error = Some(e);
                    st.last_error_at = Some(camera::now());
                }
            }
        }
    }

    /// Once a day, removes backed-up clips older than remote_keep_days.
    async fn prune_loop(self: Arc<Self>) {
        let b = &self.cfg.backup;
        if b.remote_keep_days == 0 {
            return;
        }
        tokio::time::sleep(Duration::from_secs(300)).await;
        let mut tick = tokio::time::interval(Duration::from_secs(24 * 3600));
        loop {
            tick.tick().await;
            let mut cmd = Command::new(&b.rclone);
            cmd.arg("delete")
                .arg(b.remote.trim_end_matches('/'))
                .arg("--min-age")
                .arg(format!("{}d", b.remote_keep_days))
                .args(["--rmdirs", "--stats", "0", "-q"]);
            match run_rclone(cmd, Duration::from_secs(3600)).await {
                Ok(()) => tracing::info!(
                    "backup: removed remote clips older than {} days",
                    b.remote_keep_days
                ),
                Err(e) => tracing::warn!("backup: couldn't tidy the remote: {e}"),
            }
        }
    }
}

/// How many clips in a camera's day folder backup should copy but hasn't
/// yet. Zero when backup is off or the camera is no longer in the config, so
/// cleanup is free to delete the folder.
pub fn unsaved_clips(cfg: &Config, camera: &str, folder: &Path) -> usize {
    backup_counts(cfg, camera, folder, None).1
}

/// Clips in a camera's day folder that started inside `window` (or any
/// time): how many are backed up, and how many backup should copy but
/// hasn't yet. Both zero when backup is off for the camera.
pub fn backup_counts(
    cfg: &Config,
    camera: &str,
    folder: &Path,
    window: Option<(NaiveDateTime, NaiveDateTime)>,
) -> (usize, usize) {
    if !cfg.backup.enabled {
        return (0, 0);
    }
    if !cfg.cameras.iter().any(|c| c.id == camera && c.backup) {
        return (0, 0);
    }
    let Ok(entries) = std::fs::read_dir(folder) else {
        return (0, 0);
    };
    let done = backed_up_in(folder);
    let inside =
        |n: &str| segment_start(n).is_some_and(|t| window.is_none_or(|(a, b)| t >= a && t < b));
    let names: Vec<String> = entries
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| inside(n))
        .collect();
    let saved = names.iter().filter(|n| done.contains(*n)).count();
    let len = ChronoDuration::seconds(cfg.recording.segment_seconds as i64);
    let mut events: HashMap<NaiveDate, Vec<crate::motion::MotionEvent>> = HashMap::new();
    let waiting = names
        .iter()
        .filter(|n| !done.contains(*n) && in_backup_hours(cfg, n))
        .filter(|n| {
            let Some(start) = segment_start(n) else {
                return false;
            };
            if !cfg.backup.motion_only {
                return true;
            }
            let end = start + len;
            events
                .entry(start.date())
                .or_insert_with(|| read_events(&cfg.recordings_dir, camera, start.date()))
                .iter()
                .any(|ev| ev.start < end && ev.end >= start)
        })
        .count();
    (saved, waiting)
}

/// The small copy of a full clip: the file with the same name in the day's
/// `small` folder, or else the one that started closest to it (within a
/// minute), since the two recordings may start a second or two apart.
pub fn small_copy_for(clip: &Path, segment_seconds: u32) -> Option<PathBuf> {
    let dir = camera::small_dir(clip.parent()?);
    let name = clip.file_name()?;
    let same = dir.join(name);
    if same.is_file() {
        return Some(same);
    }
    let start = segment_start(name.to_str()?)?;
    let near = ChronoDuration::seconds(60.min(segment_seconds as i64 / 2));
    std::fs::read_dir(&dir)
        .ok()?
        .flatten()
        .filter_map(|e| {
            let n = e.file_name().into_string().ok()?;
            let t = segment_start(&n)?;
            let gap = (t - start).abs();
            (gap <= near).then_some((gap, e.path()))
        })
        .min_by_key(|(gap, _)| *gap)
        .map(|(_, p)| p)
}

fn recently_written(path: &Path, within: Duration) -> bool {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|m| m.elapsed().ok())
        .is_some_and(|age| age < within)
}

/// Pause before trying a clip again after `failures` failed uploads in a
/// row: 10 minutes, then 20, 40, and at most 2 hours.
fn retry_pause(failures: u32) -> Duration {
    let mins = 10u64 << failures.saturating_sub(1).min(4);
    Duration::from_secs(mins.min(120) * 60)
}

/// Longest one clip's upload may take: 15 minutes, plus a minute for every
/// 12 MB (a slow 200 KB/s line), and never more than an hour.
fn upload_limit(bytes: u64) -> Duration {
    Duration::from_secs((15 * 60 + bytes / 200_000).min(3600))
}

async fn run_rclone(mut cmd: Command, limit: Duration) -> Result<(), String> {
    use tokio::io::{AsyncBufReadExt, BufReader};
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("can't run rclone: {e}"))?;
    // Keep rclone's last message as it comes, so a run that has to be
    // stopped can still say why it was stuck (a full Drive, a rate limit).
    let last = Arc::new(Mutex::new(String::new()));
    let reader = child.stderr.take().map(|err| {
        let last = last.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(err).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if !line.trim().is_empty() {
                    *last.lock().unwrap() = line.chars().take(300).collect();
                }
            }
        })
    });
    let status = match tokio::time::timeout(limit, child.wait()).await {
        Ok(s) => s.map_err(|e| e.to_string())?,
        Err(_) => {
            let _ = child.kill().await;
            let why = last.lock().unwrap().clone();
            return Err(format!(
                "rclone took over {} min and was stopped{}",
                limit.as_secs() / 60,
                if why.is_empty() {
                    String::new()
                } else {
                    format!("; its last message: {why}")
                }
            ));
        }
    };
    if let Some(r) = reader {
        let _ = r.await;
    }
    if status.success() {
        Ok(())
    } else {
        let why = last.lock().unwrap().clone();
        Err(if why.is_empty() {
            "rclone failed".to_string()
        } else {
            why
        })
    }
}

/// Clips in a folder that ffmpeg has finished: every clip but the newest,
/// plus the newest once it hasn't changed for two minutes (camera stopped).
fn closed_clips(folder: &Path) -> Option<Vec<String>> {
    let mut clips: Vec<(String, std::time::SystemTime)> = std::fs::read_dir(folder)
        .ok()?
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            segment_start(&name)?;
            Some((name, e.metadata().ok()?.modified().ok()?))
        })
        .collect();
    clips.sort();
    if let Some((_, mtime)) = clips.last()
        && mtime
            .elapsed()
            .map_or(true, |d| d < Duration::from_secs(120))
    {
        clips.pop();
    }
    Some(clips.into_iter().map(|(n, _)| n).collect())
}

#[cfg(test)]
mod tests {

    #[test]
    fn small_copy_is_found_by_name_or_nearest_start() {
        let root = std::env::temp_dir().join(format!("lsc-small-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let day = root.join("c1").join("2026-12-31");
        let small = day.join("small");
        std::fs::create_dir_all(&small).unwrap();
        for n in ["2026-12-31_18-00-00.mp4", "2026-12-31_18-05-02.mp4"] {
            std::fs::write(small.join(n), b"x").unwrap();
        }
        let found =
            |n: &str| small_copy_for(&day.join(n), 300).map(|p| p.file_name().unwrap().to_owned());
        assert_eq!(
            found("2026-12-31_18-00-00.mp4").unwrap(),
            "2026-12-31_18-00-00.mp4"
        );
        assert_eq!(
            found("2026-12-31_18-04-58.mp4").unwrap(),
            "2026-12-31_18-05-02.mp4"
        );
        assert_eq!(found("2026-12-31_18-20-00.mp4"), None);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn unsaved_counts_only_clips_backup_wants() {
        let root = std::env::temp_dir().join(format!("lsc-unsaved-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir = root.join("c1").join("2026-12-01");
        std::fs::create_dir_all(&dir).unwrap();
        for n in [
            "2026-12-01_21-00-00.mp4",
            "2026-12-01_21-05-00.mp4",
            "2026-12-01_12-00-00.mp4",
        ] {
            std::fs::write(dir.join(n), b"x").unwrap();
        }
        std::fs::write(dir.join(BACKUP_DONE), "2026-12-01_21-00-00.mp4\n").unwrap();
        let cfg = |extra: &str| -> Config {
            toml::from_str(&format!(
                "recordings_dir = {:?}\n[backup]\nenabled = true\nremote = \"r:x\"\n\
                 hours = \"18:00-06:00\"\n{extra}\n[[cameras]]\nid = \"c1\"\nurl = \"rtsp://a/\"\n",
                root.display().to_string()
            ))
            .unwrap()
        };
        // The noon clip is outside the hours and 21:00 is done, so one waits.
        assert_eq!(unsaved_clips(&cfg("motion_only = false"), "c1", &dir), 1);
        // With motion only, a clip without motion isn't waiting.
        assert_eq!(unsaved_clips(&cfg("motion_only = true"), "c1", &dir), 0);
        // A camera no longer in the config holds nothing back.
        assert_eq!(unsaved_clips(&cfg("motion_only = false"), "old", &dir), 0);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn failing_clips_wait_longer_each_time() {
        assert_eq!(retry_pause(1), Duration::from_secs(600));
        assert_eq!(retry_pause(2), Duration::from_secs(1200));
        assert_eq!(retry_pause(3), Duration::from_secs(2400));
        assert_eq!(retry_pause(9), Duration::from_secs(7200));
        assert_eq!(upload_limit(0), Duration::from_secs(900));
        assert_eq!(upload_limit(150_000_000), Duration::from_secs(1650));
        assert_eq!(upload_limit(5_000_000_000), Duration::from_secs(3600));
    }

    #[tokio::test]
    async fn stuck_rclone_says_why() {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "echo 'ERROR : quota exceeded' >&2; sleep 30"]);
        let e = run_rclone(cmd, Duration::from_secs(2)).await.unwrap_err();
        assert!(e.contains("was stopped"), "{e}");
        assert!(e.contains("quota exceeded"), "{e}");

        let mut cmd = Command::new("sh");
        cmd.args(["-c", "echo 'ERROR : bad token' >&2; exit 1"]);
        let e = run_rclone(cmd, Duration::from_secs(5)).await.unwrap_err();
        assert_eq!(e, "ERROR : bad token");

        let mut cmd = Command::new("sh");
        cmd.args(["-c", "true"]);
        run_rclone(cmd, Duration::from_secs(5)).await.unwrap();
    }

    use super::*;

    #[test]
    fn backup_hours_pick_night_clips() {
        let text = include_str!("../config.example.toml");
        let mut cfg: Config = toml::from_str(text).unwrap();
        cfg.recording.segment_seconds = 300;
        // Empty: every clip.
        assert!(in_backup_hours(&cfg, "2026-12-14_12-00-00.mp4"));
        cfg.backup.hours = "18:00-06:00".into();
        assert!(!in_backup_hours(&cfg, "2026-12-14_12-00-00.mp4"));
        assert!(!in_backup_hours(&cfg, "2026-12-14_17-50-00.mp4"));
        assert!(in_backup_hours(&cfg, "2026-12-14_17-58-00.mp4")); // runs into 18:00
        assert!(in_backup_hours(&cfg, "2026-12-14_23-30-00.mp4"));
        assert!(in_backup_hours(&cfg, "2026-12-15_05-55-00.mp4"));
        assert!(!in_backup_hours(&cfg, "2026-12-15_06-00-00.mp4"));
        // A window shorter than a clip.
        cfg.backup.hours = "12:01-12:02".into();
        assert!(in_backup_hours(&cfg, "2026-12-14_12-00-00.mp4"));
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("lsc-fin-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn chain_detects_changes() {
        let root = tmp("chain");
        let date = NaiveDate::from_ymd_opt(2026, 12, 14).unwrap();
        let folder = date_dir(&root, "cam", date);
        std::fs::create_dir_all(&folder).unwrap();
        for (n, body) in [
            ("2026-12-14_10-00-00.mp4", "a"),
            ("2026-12-14_10-05-00.mp4", "b"),
            ("2026-12-14_10-10-00.mp4", "c"),
        ] {
            std::fs::write(folder.join(n), body).unwrap();
            append_chain(&folder, "cam", n).unwrap();
        }
        let r = verify_folder(&root, "cam", date);
        assert!(r.chain_intact);
        assert!(r.clips.iter().all(|c| c.state == ClipState::Ok));

        // An edited clip and a deleted clip both show.
        std::fs::write(folder.join("2026-12-14_10-05-00.mp4"), "edited").unwrap();
        std::fs::remove_file(folder.join("2026-12-14_10-10-00.mp4")).unwrap();
        std::fs::write(folder.join("2026-12-14_10-15-00.mp4"), "new").unwrap();
        let r = verify_folder(&root, "cam", date);
        let state = |f: &str| r.clips.iter().find(|c| c.file == f).unwrap().state;
        assert_eq!(state("2026-12-14_10-00-00.mp4"), ClipState::Ok);
        assert_eq!(state("2026-12-14_10-05-00.mp4"), ClipState::Changed);
        assert_eq!(state("2026-12-14_10-10-00.mp4"), ClipState::Missing);
        assert_eq!(state("2026-12-14_10-15-00.mp4"), ClipState::NotHashed);
        assert!(r.chain_intact);

        // Removing a line from the log (to hide a deleted clip) breaks the chain.
        let log = std::fs::read_to_string(folder.join(HASH_LOG)).unwrap();
        let lines: Vec<&str> = log.lines().collect();
        std::fs::write(
            folder.join(HASH_LOG),
            format!("{}\n{}\n", lines[0], lines[2]),
        )
        .unwrap();
        let r = verify_folder(&root, "cam", date);
        assert!(!r.chain_intact);
        assert!(r.problem.unwrap().contains("line 2"));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn deleted_clips_show_as_deleted() {
        let root = tmp("delete");
        let date = NaiveDate::from_ymd_opt(2026, 12, 14).unwrap();
        let folder = date_dir(&root, "cam", date);
        std::fs::create_dir_all(&folder).unwrap();
        for n in ["2026-12-14_10-00-00.mp4", "2026-12-14_10-05-00.mp4"] {
            std::fs::write(folder.join(n), n).unwrap();
            append_chain(&folder, "cam", n).unwrap();
        }
        let clip = folder.join("2026-12-14_10-00-00.mp4");
        std::fs::write(thumb_path(&clip), "jpg").unwrap();
        delete_clip(&clip, "admin").unwrap();
        assert!(!clip.exists());
        assert!(!thumb_path(&clip).exists());
        std::fs::remove_file(folder.join("2026-12-14_10-05-00.mp4")).unwrap();
        let r = verify_folder(&root, "cam", date);
        let state = |f: &str| r.clips.iter().find(|c| c.file == f).unwrap().state;
        assert_eq!(state("2026-12-14_10-00-00.mp4"), ClipState::Deleted);
        assert_eq!(state("2026-12-14_10-05-00.mp4"), ClipState::Missing);
        assert!(r.chain_intact);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn spots_fragmented_mp4() {
        let bx = |kind: &[u8], body: usize| {
            let mut v = ((8 + body) as u32).to_be_bytes().to_vec();
            v.extend_from_slice(kind);
            v.extend(std::iter::repeat_n(0u8, body));
            v
        };
        let frag = tmp("frag.mp4");
        let plain = tmp("plain.mp4");
        std::fs::write(
            &frag,
            [
                bx(b"ftyp", 16),
                bx(b"moov", 40),
                bx(b"moof", 20),
                bx(b"mdat", 100),
            ]
            .concat(),
        )
        .unwrap();
        std::fs::write(
            &plain,
            [bx(b"ftyp", 16), bx(b"moov", 40), bx(b"mdat", 100)].concat(),
        )
        .unwrap();
        assert!(is_fragmented(&frag));
        assert!(!is_fragmented(&plain));
        assert!(!is_fragmented(&tmp("missing.mp4")));
    }

    #[test]
    fn newest_clip_stays_open() {
        let folder = tmp("open");
        std::fs::create_dir_all(&folder).unwrap();
        for n in [
            "2026-12-14_10-00-00.mp4",
            "2026-12-14_10-05-00.mp4",
            "notes.txt",
        ] {
            std::fs::write(folder.join(n), "x").unwrap();
        }
        assert_eq!(
            closed_clips(&folder).unwrap(),
            vec!["2026-12-14_10-00-00.mp4"]
        );
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
