//! Motion events: grouping ffmpeg's scene-change hits into events and
//! storing them beside the recordings as one JSON line per event.
//!
//!   <recordings_dir>/<camera>/<YYYY-MM-DD>/events.jsonl
//!
//! Keeping events in the date folders means the existing cleanup deletes
//! them together with the footage.

use crate::library::date_dir;
use chrono::{Duration, NaiveDate, NaiveDateTime};
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MotionEvent {
    pub start: NaiveDateTime,
    pub end: NaiveDateTime,
    /// Highest scene-change score seen during the event (0 to 1).
    pub peak: f64,
}

/// Groups motion hits that are close together into one event.
#[derive(Debug, Default)]
pub struct Tracker {
    ongoing: Option<MotionEvent>,
}

impl Tracker {
    /// Record a motion hit. Returns the previous event if this hit starts a new one.
    pub fn hit(&mut self, at: NaiveDateTime, score: f64, gap: Duration) -> Option<MotionEvent> {
        match &mut self.ongoing {
            Some(ev) if at - ev.end <= gap => {
                ev.end = ev.end.max(at);
                ev.peak = ev.peak.max(score);
                None
            }
            _ => self.ongoing.replace(MotionEvent {
                start: at,
                end: at,
                peak: score,
            }),
        }
    }

    /// Returns the ongoing event once no motion has been seen for `gap`.
    pub fn expire(&mut self, now: NaiveDateTime, gap: Duration) -> Option<MotionEvent> {
        if self.ongoing.as_ref().is_some_and(|ev| now - ev.end > gap) {
            self.ongoing.take()
        } else {
            None
        }
    }

    pub fn finish(&mut self) -> Option<MotionEvent> {
        self.ongoing.take()
    }

    pub fn ongoing(&self) -> Option<&MotionEvent> {
        self.ongoing.as_ref()
    }
}

/// Reads a score from one line of ffmpeg's `metadata=print` output.
pub fn parse_score(line: &str) -> Option<f64> {
    let v: f64 = line
        .trim()
        .strip_prefix("lavfi.scene_score=")?
        .parse()
        .ok()?;
    v.is_finite().then_some(v)
}

fn events_file(root: &Path, camera: &str, date: NaiveDate) -> PathBuf {
    date_dir(root, camera, date).join("events.jsonl")
}

pub fn append_event(root: &Path, camera: &str, ev: &MotionEvent) -> std::io::Result<()> {
    let path = events_file(root, camera, ev.start.date());
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    let line = serde_json::to_string(ev).map_err(std::io::Error::other)?;
    writeln!(f, "{line}")
}

/// Events that started on `date`, oldest first. Unreadable lines are skipped.
pub fn read_events(root: &Path, camera: &str, date: NaiveDate) -> Vec<MotionEvent> {
    let Ok(text) = std::fs::read_to_string(events_file(root, camera, date)) else {
        return Vec::new();
    };
    let mut evs: Vec<MotionEvent> = text
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    evs.sort_by_key(|e| e.start);
    evs
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(s: &str) -> NaiveDateTime {
        NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S").unwrap()
    }

    #[test]
    fn groups_close_hits() {
        let gap = Duration::seconds(20);
        let mut tr = Tracker::default();
        assert!(tr.hit(t("2026-12-13 22:00:00"), 0.03, gap).is_none());
        assert!(tr.hit(t("2026-12-13 22:00:15"), 0.09, gap).is_none());
        assert!(tr.expire(t("2026-12-13 22:00:30"), gap).is_none());
        let done = tr.hit(t("2026-12-13 22:01:00"), 0.04, gap).unwrap();
        assert_eq!(done.start, t("2026-12-13 22:00:00"));
        assert_eq!(done.end, t("2026-12-13 22:00:15"));
        assert_eq!(done.peak, 0.09);
        let last = tr.expire(t("2026-12-13 22:01:21"), gap).unwrap();
        assert_eq!(last.start, t("2026-12-13 22:01:00"));
        assert!(tr.ongoing().is_none());
    }

    #[test]
    fn parses_ffmpeg_lines() {
        assert_eq!(parse_score("lavfi.scene_score=0.049886"), Some(0.049886));
        assert_eq!(parse_score("frame:1    pts:163840  pts_time:16"), None);
        assert_eq!(parse_score("lavfi.scene_score=nan"), None);
    }

    #[test]
    fn stores_and_reads_events() {
        let root = std::env::temp_dir().join(format!("lsc-ev-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let ev = MotionEvent {
            start: t("2026-12-13 22:00:00"),
            end: t("2026-12-13 22:00:10"),
            peak: 0.5,
        };
        append_event(&root, "cam", &ev).unwrap();
        append_event(&root, "cam", &ev).unwrap();
        let got = read_events(&root, "cam", ev.start.date());
        assert_eq!(got, vec![ev.clone(), ev]);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
