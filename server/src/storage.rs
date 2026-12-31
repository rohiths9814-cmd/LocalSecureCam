//! Disk checks and the automatic cleanup of old footage.

use crate::config::Config;
use crate::library::parse_date;
use chrono::{Duration, Local, NaiveDate};
use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// True when `path` is the top of a mounted drive (its device differs from its parent's).
pub fn is_mount_point(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    match path.parent() {
        None => true, // "/"
        Some(parent) => {
            let parent = if parent.as_os_str().is_empty() {
                Path::new("/")
            } else {
                parent
            };
            std::fs::metadata(parent).is_ok_and(|p| p.dev() != meta.dev())
        }
    }
}

/// Is it safe to write recordings right now?
pub fn storage_ready(cfg: &Config) -> bool {
    let mounted = match &cfg.require_mount {
        Some(m) => is_mount_point(m),
        None => true,
    };
    mounted && (!cfg.require_encryption || encrypted_path(cfg) == Some(true))
}

/// The folder whose drive is checked for encryption.
pub fn encrypted_path(cfg: &Config) -> Option<bool> {
    // The nearest folder that exists (the recordings folder may not yet).
    let p = cfg.recordings_dir.ancestors().find(|a| a.exists())?;
    is_encrypted(p)
}

/// Is `path` on a LUKS / dm-crypt drive? None when it can't be told.
/// Follows the device-mapper chain (an LVM volume inside LUKS counts too).
pub fn is_encrypted(path: &Path) -> Option<bool> {
    let dev = std::fs::metadata(path).ok()?.dev();
    let (major, minor) = (libc::major(dev), libc::minor(dev));
    Some(dm_is_crypt(&format!("{major}:{minor}"), 0))
}

fn dm_is_crypt(majmin: &str, depth: u8) -> bool {
    if depth > 4 {
        return false;
    }
    let base = Path::new("/sys/dev/block").join(majmin);
    if let Ok(uuid) = std::fs::read_to_string(base.join("dm/uuid"))
        && uuid.starts_with("CRYPT-")
    {
        return true;
    }
    // Check the devices underneath (e.g. LVM on top of LUKS).
    let Ok(slaves) = std::fs::read_dir(base.join("slaves")) else {
        return false;
    };
    slaves.flatten().any(|s| {
        std::fs::read_to_string(s.path().join("dev"))
            .is_ok_and(|d| dm_is_crypt(d.trim(), depth + 1))
    })
}

/// Free and total bytes on the drive holding `path`.
pub fn disk_space(path: &Path) -> Option<(u64, u64)> {
    let c = CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: `c` is a valid NUL-terminated path and `st` is a valid out-pointer.
    if unsafe { libc::statvfs(c.as_ptr(), &mut st) } != 0 || st.f_blocks == 0 {
        return None;
    }
    let frsize = st.f_frsize as u64;
    Some((st.f_bavail as u64 * frsize, st.f_blocks as u64 * frsize))
}

/// Free space, as a percentage, on the drive holding `path`.
pub fn free_percent(path: &Path) -> Option<u64> {
    let (free, total) = disk_space(path)?;
    Some((free as u128 * 100 / total as u128) as u64)
}

/// Every <camera>/<date> folder under the recordings folder, for all cameras
/// on disk (including ones since removed from the config).
fn date_folders(root: &Path) -> Vec<(NaiveDate, PathBuf)> {
    let mut out = Vec::new();
    let Ok(cams) = std::fs::read_dir(root) else {
        return out;
    };
    for cam in cams.flatten().filter(|e| e.path().is_dir()) {
        let Ok(days) = std::fs::read_dir(cam.path()) else {
            continue;
        };
        for day in days.flatten() {
            let path = day.path();
            if let Some(d) = day.file_name().to_str().and_then(parse_date)
                && path.is_dir()
            {
                out.push((d, path));
            }
        }
    }
    out
}

fn remove(path: &Path) -> bool {
    tracing::info!("cleanup: deleting {}", path.display());
    match std::fs::remove_dir_all(path) {
        Ok(()) => true,
        Err(e) => {
            tracing::error!("cleanup: could not delete {}: {e}", path.display());
            false
        }
    }
}

/// Deletes footage older than `keep_days` (per camera if set), then the oldest days (across all
/// cameras) until free space is back above `min_free_percent`. Today's
/// folders are never deleted.
///
/// With backup on, a day that still has clips waiting to be uploaded is kept
/// past `keep_days`, and is deleted for space only once every day that is
/// safely backed up is gone, since recording must go on.
pub fn cleanup(cfg: &Config) {
    let root = &cfg.recordings_dir;
    if !storage_ready(cfg) || !root.is_dir() {
        return;
    }
    let today = Local::now().date_naive();
    let camera_of = |p: &Path| -> String {
        p.parent()
            .and_then(|c| c.file_name())
            .and_then(|c| c.to_str())
            .unwrap_or("")
            .to_string()
    };
    let unsaved = |p: &Path| crate::finisher::unsaved_clips(cfg, &camera_of(p), p);

    let mut folders = date_folders(root);
    folders.retain(|(d, p)| {
        if *d >= today - Duration::days(cfg.keep_days(&camera_of(p))) {
            return true;
        }
        let n = unsaved(p);
        if n > 0 {
            tracing::info!(
                "cleanup: keeping {} past keep_days: {n} clip(s) not backed up yet",
                p.display()
            );
            return true;
        }
        !remove(p)
    });

    folders.retain(|(d, _)| *d != today);
    folders.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    let low = || free_percent(root).is_some_and(|f| f < cfg.retention.min_free_percent);
    if !low() {
        return;
    }
    // Days that are safely backed up (or don't need to be) go first.
    let (saved, waiting): (Vec<_>, Vec<_>) =
        folders.into_iter().partition(|(_, p)| unsaved(p) == 0);
    for (_, p) in saved {
        if !low() {
            return;
        }
        // A failed delete moves on to the next folder instead of retrying forever.
        remove(&p);
    }
    for (_, p) in waiting {
        if !low() {
            return;
        }
        tracing::warn!(
            "cleanup: the drive is nearly full, so {} goes before it was backed up",
            p.display()
        );
        remove(&p);
    }
    if low() {
        tracing::warn!("cleanup: disk still low on space, only today's footage is left");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn root_is_a_mount_point() {
        assert!(is_mount_point(Path::new("/")));
        assert!(!is_mount_point(Path::new("/definitely/not/here")));
        assert!(free_percent(Path::new("/")).is_some());
    }

    #[test]
    fn oldest_first_across_cameras() {
        let root = std::env::temp_dir().join(format!("lsc-st-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for p in ["camera1/2026-12-10", "camera2/2026-12-01", "camera1/notes"] {
            std::fs::create_dir_all(root.join(p)).unwrap();
        }
        let mut f = date_folders(&root);
        f.sort();
        assert_eq!(f.len(), 2);
        assert!(f[0].1.ends_with("camera2/2026-12-01"));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn old_days_wait_for_their_backup() {
        let root = std::env::temp_dir().join(format!("lsc-keep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let old = Local::now().date_naive() - Duration::days(30);
        let day = old.format("%Y-%m-%d").to_string();
        let clip = format!("{}_21-00-00.mp4", day);
        // camera1's old day has a clip that never went up; camera2's went up.
        for cam in ["camera1", "camera2"] {
            let dir = root.join(cam).join(&day);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join(&clip), b"x").unwrap();
        }
        std::fs::write(
            root.join("camera2")
                .join(&day)
                .join(crate::finisher::BACKUP_DONE),
            format!("{clip}\n"),
        )
        .unwrap();
        let cfg: Config = toml::from_str(&format!(
            "recordings_dir = {:?}\n[retention]\nkeep_days = 7\nmin_free_percent = 0\n\
             [backup]\nenabled = true\nremote = \"r:x\"\nmotion_only = false\n\
             [[cameras]]\nid = \"camera1\"\nurl = \"rtsp://a/\"\n\
             [[cameras]]\nid = \"camera2\"\nurl = \"rtsp://b/\"\n",
            root.display().to_string()
        ))
        .unwrap();
        cleanup(&cfg);
        assert!(
            root.join("camera1").join(&day).is_dir(),
            "kept until backed up"
        );
        assert!(
            !root.join("camera2").join(&day).exists(),
            "backed up, so deleted"
        );

        // With backup off, old footage goes as before.
        let mut off = cfg.clone();
        off.backup.enabled = false;
        cleanup(&off);
        assert!(!root.join("camera1").join(&day).exists());
        std::fs::remove_dir_all(&root).unwrap();
    }
}
