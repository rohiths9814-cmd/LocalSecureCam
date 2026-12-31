//! The morning summary: one quiet alert a day about the last 24 hours —
//! people seen, cameras, backup and the drive.

use chrono::{Local, NaiveDate, NaiveDateTime, NaiveTime};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::camera::Camera;
use crate::config::Config;
use crate::finisher::BackupStatus;

/// A summary isn't sent more than this long after its time (say the Pi was
/// off at 7:00 and comes back at noon).
const LATE_BY: i64 = 120;

pub fn parse_time(s: &str) -> Option<NaiveTime> {
    NaiveTime::parse_from_str(s.trim(), "%H:%M").ok()
}

#[derive(Serialize, Deserialize, Default)]
struct Saved {
    /// The time set from the app ("" = off); None means the config's.
    #[serde(default)]
    time: Option<String>,
    /// The day of the last summary sent on schedule.
    #[serde(default)]
    sent: Option<NaiveDate>,
}

/// When the summary goes out, and whether today's has.
pub struct Summary {
    default_time: String,
    path: PathBuf,
    saved: Mutex<Saved>,
    last_manual: Mutex<Option<Instant>>,
}

impl Summary {
    pub fn new(cfg: &Config) -> Summary {
        let path = cfg.state_dir().join("summary.json");
        let saved = std::fs::read_to_string(&path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        Summary {
            default_time: cfg.alerts.summary_time.trim().to_string(),
            path,
            saved: Mutex::new(saved),
            last_manual: Mutex::new(None),
        }
    }

    /// The time it goes out, like "07:00", or "" when it's off.
    pub fn time(&self) -> String {
        self.saved
            .lock()
            .unwrap()
            .time
            .clone()
            .unwrap_or_else(|| self.default_time.clone())
    }

    /// Sets the time ("" turns it off). Errors on a bad time; if only saving
    /// fails, the change lasts until the next restart and a warning is returned.
    pub fn set_time(&self, time: &str) -> Result<Option<String>, String> {
        let time = time.trim();
        let time = if time.is_empty() {
            String::new()
        } else {
            parse_time(time)
                .ok_or("the time should look like 07:00")?
                .format("%H:%M")
                .to_string()
        };
        tracing::info!(
            "morning summary {}",
            if time.is_empty() {
                "off".to_string()
            } else {
                format!("at {time}")
            }
        );
        let mut s = self.saved.lock().unwrap();
        s.time = Some(time);
        Ok(self.save(&s).err())
    }

    fn save(&self, s: &Saved) -> Result<(), String> {
        let write = || -> std::io::Result<()> {
            if let Some(dir) = self.path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            let tmp = self.path.with_extension("json.tmp");
            std::fs::write(&tmp, serde_json::to_string(s)?)?;
            std::fs::rename(&tmp, &self.path)
        };
        write().map_err(|e| {
            let msg = format!("couldn't save the summary setting: {e}");
            tracing::warn!("{msg}");
            msg
        })
    }

    /// True once at the set time each day (or up to two hours after, if the
    /// Pi was off). Marks the day as sent.
    pub fn take_due(&self, now: NaiveDateTime) -> bool {
        let Some(at) = parse_time(&self.time()) else {
            return false;
        };
        let Some(day) = due_day(at, now) else {
            return false;
        };
        let mut s = self.saved.lock().unwrap();
        if s.sent == Some(day) {
            return false;
        }
        s.sent = Some(day);
        let _ = self.save(&s);
        true
    }

    /// Allows one summary on request every 30 seconds.
    pub fn may_send_now(&self) -> bool {
        let mut last = self.last_manual.lock().unwrap();
        if last.is_some_and(|t| t.elapsed() < Duration::from_secs(30)) {
            return false;
        }
        *last = Some(Instant::now());
        true
    }
}

/// The day whose summary is due at `now`, if it's within its sending window.
fn due_day(at: NaiveTime, now: NaiveDateTime) -> Option<NaiveDate> {
    let mut late = (now.time() - at).num_minutes();
    let mut day = now.date();
    if late < 0 {
        late += 24 * 60;
        day = day.pred_opt()?;
    }
    (late < LATE_BY).then_some(day)
}

/// What happened in the window, ready to put into words.
#[derive(Debug, Default)]
pub struct Night {
    /// Each camera with sightings: its name and when people were seen.
    pub people: Vec<(String, Vec<NaiveDateTime>)>,
    /// Cameras that should be recording, and what's wrong with each (None = fine).
    pub cameras: Vec<(String, Option<String>)>,
    pub backup_on: bool,
    pub saved: usize,
    pub waiting: usize,
    pub backup_error: Option<String>,
    pub drive_ready: bool,
    pub free_percent: Option<u64>,
    pub drive_low: bool,
}

/// Reads the last 24 hours from the drive. Blocking.
pub fn gather(
    cfg: &Config,
    cameras: &[Arc<Camera>],
    backup: BackupStatus,
    to: NaiveDateTime,
) -> Night {
    let from = to - chrono::Duration::hours(24);
    let mut night = Night {
        backup_on: cfg.backup.enabled,
        backup_error: backup.last_error.clone(),
        ..Night::default()
    };
    for cam in cameras {
        let name = cam.cfg.display_name().to_string();
        let mut seen = Vec::new();
        let mut day = from.date();
        while day <= to.date() {
            for s in crate::sightings::read(&cfg.recordings_dir, cam.id(), day) {
                if s.at >= from && s.at < to {
                    seen.push(s.at);
                }
            }
            let folder = crate::library::date_dir(&cfg.recordings_dir, cam.id(), day);
            let (saved, waiting) =
                crate::finisher::backup_counts(cfg, cam.id(), &folder, Some((from, to)));
            night.saved += saved;
            night.waiting += waiting;
            day = match day.succ_opt() {
                Some(d) => d,
                None => break,
            };
        }
        if !seen.is_empty() {
            night.people.push((name.clone(), seen));
        }
        let h = crate::health::camera_health(cfg, cam);
        if h.wanted {
            night.cameras.push((
                name,
                (!h.ok).then(|| h.problem.unwrap_or_else(|| "not recording".into())),
            ));
        }
    }
    let st = crate::health::storage_health(cfg);
    night.drive_ready = st.ready;
    night.free_percent = st.free_percent;
    night.drive_low = st.low;
    night
}

/// The alert's title and text.
pub fn compose(n: &Night) -> (String, String) {
    let sightings: usize = n.people.iter().map(|(_, v)| v.len()).sum();
    let broken: Vec<_> = n.cameras.iter().filter(|(_, p)| p.is_some()).collect();
    let backup_trouble = n.backup_on && n.waiting > 0 && n.backup_error.is_some();
    let needs_look = !broken.is_empty() || !n.drive_ready || n.drive_low || backup_trouble;
    let title = if needs_look {
        "Morning summary: needs a look".to_string()
    } else if sightings > 0 {
        format!(
            "Morning summary: {}",
            if sightings == 1 {
                "a person was seen".to_string()
            } else {
                format!("people seen {sightings} times")
            }
        )
    } else {
        "Morning summary: all quiet".to_string()
    };

    let mut lines = Vec::new();
    if sightings == 0 {
        lines.push("No one seen in the last 24 hours.".to_string());
    } else {
        let per: Vec<String> = n
            .people
            .iter()
            .map(|(cam, times)| {
                let mut t: Vec<String> = times
                    .iter()
                    .take(3)
                    .map(|t| t.format("%H:%M").to_string())
                    .collect();
                if times.len() > 3 {
                    t.push(format!("{} more", times.len() - 3));
                }
                format!("{cam} {}", t.join(", "))
            })
            .collect();
        lines.push(format!("Seen: {}.", per.join("; ")));
    }

    if broken.is_empty() {
        lines.push(match n.cameras.len() {
            0 => "No cameras are set to record.".to_string(),
            1 => "The camera is recording.".to_string(),
            2 => "Both cameras are recording.".to_string(),
            k => format!("All {k} cameras are recording."),
        });
    } else {
        for (cam, p) in &broken {
            lines.push(format!(
                "{cam}: {}",
                p.as_deref().unwrap_or("not recording")
            ));
        }
    }

    if n.backup_on {
        let mut b = format!(
            "Backup: {} clip{} saved to the cloud",
            n.saved,
            if n.saved == 1 { "" } else { "s" }
        );
        if n.waiting > 0 {
            b.push_str(&format!(", {} waiting", n.waiting));
        }
        b.push('.');
        if let (true, Some(e)) = (backup_trouble, &n.backup_error) {
            b.push_str(&format!(
                " Last problem: {}",
                e.chars().take(80).collect::<String>()
            ));
        }
        lines.push(b);
    }

    lines.push(if !n.drive_ready {
        "The recording drive isn't ready.".to_string()
    } else {
        match (n.free_percent, n.drive_low) {
            (Some(f), true) => format!("Drive nearly full: {f}% free."),
            (Some(f), false) => format!("Drive {f}% free."),
            (None, _) => "Drive space unknown.".to_string(),
        }
    });
    (title, lines.join("\n"))
}

/// Builds the summary for the 24 hours up to now.
pub async fn build(
    cfg: Arc<Config>,
    cameras: Vec<Arc<Camera>>,
    backup: BackupStatus,
) -> (String, String) {
    let now = Local::now().naive_local();
    tokio::task::spawn_blocking(move || compose(&gather(&cfg, &cameras, backup, now)))
        .await
        .unwrap_or_else(|_| {
            (
                "Morning summary".into(),
                "Couldn't read the night's footage.".into(),
            )
        })
}

pub fn alert(title: String, body: String) -> crate::alerts::Alert {
    crate::alerts::Alert {
        title,
        body,
        urgent: false,
        tags: "sunrise",
        snapshot: None,
        picture: None,
        push: None,
    }
}

/// Sends the summary each day at its time.
pub async fn run(app: Arc<crate::web::App>) {
    let mut tick = tokio::time::interval(Duration::from_secs(30));
    loop {
        tick.tick().await;
        if !app.cfg.alerts.enabled || !app.alerts.summary.take_due(Local::now().naive_local()) {
            continue;
        }
        let (title, body) = build(
            app.cfg.clone(),
            app.cameras.clone(),
            app.finisher.backup_status(),
        )
        .await;
        app.alerts.send(alert(title, body));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(d: u32, h: u32, m: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2026, 12, d)
            .unwrap()
            .and_hms_opt(h, m, 0)
            .unwrap()
    }

    #[test]
    fn due_once_a_day_and_not_too_late() {
        let seven = parse_time("07:00").unwrap();
        assert_eq!(due_day(seven, at(23, 6, 59)), None);
        assert_eq!(
            due_day(seven, at(23, 7, 0)),
            NaiveDate::from_ymd_opt(2026, 12, 23)
        );
        assert_eq!(
            due_day(seven, at(23, 8, 59)),
            NaiveDate::from_ymd_opt(2026, 12, 23)
        );
        assert_eq!(due_day(seven, at(23, 12, 0)), None);
        // A time just before midnight is still due just after it.
        let late = parse_time("23:30").unwrap();
        assert_eq!(
            due_day(late, at(24, 0, 30)),
            NaiveDate::from_ymd_opt(2026, 12, 23)
        );
    }

    #[test]
    fn quiet_night() {
        let n = Night {
            cameras: vec![("Gate".into(), None), ("Yard".into(), None)],
            backup_on: true,
            saved: 38,
            drive_ready: true,
            free_percent: Some(64),
            ..Night::default()
        };
        let (title, body) = compose(&n);
        assert_eq!(title, "Morning summary: all quiet");
        assert_eq!(
            body,
            "No one seen in the last 24 hours.\nBoth cameras are recording.\n\
             Backup: 38 clips saved to the cloud.\nDrive 64% free."
        );
    }

    #[test]
    fn people_and_problems() {
        let n = Night {
            people: vec![(
                "Gate".into(),
                vec![at(22, 23, 14), at(23, 2, 40), at(23, 3, 1), at(23, 4, 5)],
            )],
            cameras: vec![
                ("Gate".into(), None),
                ("Yard".into(), Some("Can't reach the camera.".into())),
            ],
            backup_on: true,
            saved: 10,
            waiting: 4,
            backup_error: Some("rclone took too long".into()),
            drive_ready: true,
            free_percent: Some(9),
            drive_low: true,
        };
        let (title, body) = compose(&n);
        assert_eq!(title, "Morning summary: needs a look");
        assert!(
            body.starts_with("Seen: Gate 23:14, 02:40, 03:01, 1 more.\n"),
            "{body}"
        );
        assert!(body.contains("Yard: Can't reach the camera."));
        assert!(body.contains(
            "10 clips saved to the cloud, 4 waiting. Last problem: rclone took too long"
        ));
        assert!(body.ends_with("Drive nearly full: 9% free."));
        assert!(body.len() < 300);
    }
}
