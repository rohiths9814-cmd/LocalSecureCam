//! Health of each camera, the drive and alerts, for the dashboard's health
//! panel and the /health check (which uptime monitors can poll).

use crate::alerts::{AlertLog, Alerts};
use crate::camera::{Camera, Status};
use crate::config::Config;
use crate::finisher::BackupStatus;
use crate::library::{date_dir, segment_start};
use crate::storage::{disk_space, encrypted_path, storage_ready};
use chrono::{DateTime, Local, NaiveDateTime};
use serde::Serialize;
use std::time::{Duration, Instant};

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CameraHealth {
    pub id: String,
    pub name: String,
    pub status: Status,
    /// Should it be recording (start/stop button state)?
    pub wanted: bool,
    pub ok: bool,
    /// Plain-language problem, if any.
    pub problem: Option<String>,
    /// When the current status began.
    pub since: NaiveDateTime,
    /// When it last wrote video to the drive.
    pub last_write: Option<NaiveDateTime>,
    pub clips_today: usize,
    pub bytes_today: u64,
    /// Times ffmpeg had to be restarted after a failure, since the app started.
    pub restarts: u64,
    pub last_error: Option<String>,
    pub last_error_at: Option<NaiveDateTime>,
    /// Recording hours, if the camera has a schedule.
    pub schedule: Option<String>,
    /// Plain-language note that isn't a problem (like being outside its hours).
    pub note: Option<String>,
    pub audio: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageHealth {
    pub path: String,
    pub must_be_mounted: bool,
    pub ready: bool,
    pub free_percent: Option<u64>,
    pub free_bytes: Option<u64>,
    pub total_bytes: Option<u64>,
    pub low: bool,
    /// Whether the drive is LUKS-encrypted (None if it can't be told).
    pub encrypted: Option<bool>,
    pub must_be_encrypted: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AlertsHealth {
    pub enabled: bool,
    pub services: Vec<&'static str>,
    pub motion_hours: String,
    pub on_motion: bool,
    /// Disarmed means no motion alerts; recording carries on.
    pub armed: bool,
    /// True while you're home (alerts paused); None when [home] isn't set up.
    pub home: Option<bool>,
    /// When the morning summary goes out, like "07:00"; "" when it's off.
    pub summary_time: String,
    #[serde(flatten)]
    pub log: AlertLog,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemHealth {
    pub ok: bool,
    pub version: &'static str,
    pub uptime_seconds: u64,
    pub storage: StorageHealth,
    pub cameras: Vec<CameraHealth>,
    pub alerts: AlertsHealth,
    pub backup: BackupStatus,
}

fn local(t: std::time::SystemTime) -> NaiveDateTime {
    use chrono::Timelike;
    let t = DateTime::<Local>::from(t).naive_local();
    t.with_nanosecond(0).unwrap_or(t)
}

/// Today's clips for a camera: count, total size and newest write time.
/// Falls back to yesterday's folder for the last write just after midnight.
fn clips_today(cfg: &Config, cam: &str) -> (usize, u64, Option<NaiveDateTime>) {
    let today = Local::now().date_naive();
    let mut count = 0;
    let mut bytes = 0;
    let mut newest: Option<NaiveDateTime> = None;
    for (i, day) in [today, today.pred_opt().unwrap_or(today)]
        .iter()
        .enumerate()
    {
        if i == 1 && newest.is_some() {
            break;
        }
        let Ok(dir) = std::fs::read_dir(date_dir(&cfg.recordings_dir, cam, *day)) else {
            continue;
        };
        for e in dir.flatten() {
            let name = e.file_name();
            let Some(name) = name.to_str() else { continue };
            if segment_start(name).is_none() {
                continue;
            }
            let Ok(meta) = e.metadata() else { continue };
            if i == 0 {
                count += 1;
                bytes += meta.len();
            }
            if let Ok(m) = meta.modified() {
                let m = local(m);
                newest = Some(newest.map_or(m, |n| n.max(m)));
            }
        }
    }
    (count, bytes, newest)
}

pub fn camera_health(cfg: &Config, cam: &Camera) -> CameraHealth {
    let status = cam.status();
    let wanted = cam.is_wanted();
    let (since_age, since) = cam.status_age();
    let (clips, bytes, last_write) = clips_today(cfg, cam.id());
    let offline_after = Duration::from_secs(cfg.alerts.offline_after_minutes.max(1) * 60);
    // Fragmented MP4 files grow at every keyframe, so a quiet file means no video.
    let stale_after =
        chrono::Duration::seconds((cfg.recording.stall_timeout_seconds as i64 * 3).max(120));
    let now = Local::now().naive_local();

    let problem = if !wanted {
        None
    } else {
        match status {
            Status::NoStorage => Some(if cfg.require_encryption {
                "The recordings drive isn't mounted or isn't encrypted.".to_string()
            } else {
                "The recordings drive isn't mounted.".to_string()
            }),
            Status::Starting | Status::Reconnecting => match cam.down_for() {
                Some((_, t)) if cam.video_off() => Some(format!(
                    "The camera is on, but its video has been off since {}. Turn the RTSP (or ONVIF) setting off and on in the camera's own app.",
                    t.format("%H:%M")
                )),
                Some((d, t)) if d >= offline_after => Some(format!(
                    "Can't reach the camera since {}.",
                    t.format("%H:%M")
                )),
                _ => None,
            },
            Status::Recording => match last_write {
                Some(w) if now - w > stale_after && since_age > Duration::from_secs(120) => {
                    Some(format!("No new video written since {}.", w.format("%H:%M")))
                }
                None if since_age > Duration::from_secs(120) => {
                    Some("Recording, but no clips have been written yet.".to_string())
                }
                _ => None,
            },
            Status::Stopped => None,
        }
        .or_else(|| {
            (status == Status::Recording)
                .then(|| cam.tamper())
                .flatten()
        })
    };
    let schedule = cam.cfg.record_hours.clone();
    let note = match (cfg.record_hours(&cam.cfg), status) {
        (Some(h), Status::Stopped) if !h.contains(now.time()) => Some(format!(
            "Outside its recording hours ({}).",
            schedule.as_deref().unwrap_or_default()
        )),
        _ => None,
    }
    .or_else(|| {
        cam.host().map(|h| {
            format!("Found at a new address, {h}. A fixed address in your router keeps it there.")
        })
    });
    let (err_at, err) = cam
        .last_error()
        .map_or((None, None), |(t, e)| (Some(t), Some(e)));
    CameraHealth {
        id: cam.id().to_string(),
        name: cam.cfg.display_name().to_string(),
        status,
        wanted,
        ok: problem.is_none(),
        problem,
        since,
        last_write,
        clips_today: clips,
        bytes_today: bytes,
        restarts: cam.restarts(),
        last_error: err,
        last_error_at: err_at,
        schedule,
        note,
        audio: cam.audio(),
    }
}

pub fn storage_health(cfg: &Config) -> StorageHealth {
    let ready = storage_ready(cfg);
    let space = if ready {
        disk_space(&cfg.recordings_dir)
            .or_else(|| cfg.require_mount.as_deref().and_then(disk_space))
    } else {
        None
    };
    let free_percent = space.map(|(f, t)| (f as u128 * 100 / t as u128) as u64);
    StorageHealth {
        path: cfg.recordings_dir.display().to_string(),
        must_be_mounted: cfg.require_mount.is_some(),
        ready,
        free_percent,
        free_bytes: space.map(|s| s.0),
        total_bytes: space.map(|s| s.1),
        low: free_percent.is_some_and(|f| f < cfg.alerts.low_disk_percent),
        encrypted: encrypted_path(cfg),
        must_be_encrypted: cfg.require_encryption,
    }
}

pub fn system_health(
    cfg: &Config,
    cameras: &[std::sync::Arc<Camera>],
    alerts: &Alerts,
    backup: BackupStatus,
    started: Instant,
) -> SystemHealth {
    let storage = storage_health(cfg);
    let cameras: Vec<_> = cameras.iter().map(|c| camera_health(cfg, c)).collect();
    SystemHealth {
        ok: storage.ready && !storage.low && cameras.iter().all(|c| c.ok),
        version: env!("CARGO_PKG_VERSION"),
        uptime_seconds: started.elapsed().as_secs(),
        storage,
        cameras,
        alerts: AlertsHealth {
            enabled: cfg.alerts.enabled,
            services: alerts.services(),
            motion_hours: cfg.alerts.motion_hours.clone(),
            on_motion: cfg.alerts.on_motion,
            armed: alerts.armed(),
            home: alerts.home(),
            summary_time: alerts.summary.time(),
            log: alerts.log(),
        },
        backup,
    }
}
