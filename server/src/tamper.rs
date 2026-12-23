//! Tamper alerts: notices when a camera is covered, goes dark, or is turned
//! to look somewhere else.
//!
//! About once a minute each recording camera's picture is shrunk to a tiny
//! grey grid. For the first day (`learn_hours`) the Pi just learns the views
//! that are normal for the camera, such as day and night (infrared). After
//! that, a picture that matches none of them for a few checks in a row sends
//! an alert. Brightness changes don't count, because pictures are compared by
//! their pattern, not their light level.

use chrono::{Duration as ChronoDuration, Local, NaiveDateTime};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::alerts::{Alert, Alerts, SnapshotFrom};
use crate::camera::{Camera, Status};
use crate::config::Config;

const W: u32 = 16;
const H: u32 = 9;
/// Normal views kept per camera (day, night, lights on...).
const MAX_VIEWS: usize = 6;
/// Below this spread of brightness a picture counts as blank.
const BLANK_SPREAD: f32 = 5.0;
/// Pictures with at least this pattern match count as the same view.
const SAME_VIEW: f32 = 0.5;
/// A changed view that stays this long becomes a normal one.
const ADOPT_AFTER_MINUTES: i64 = 60;

/// A picture boiled down to a tiny grid of brightness.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Sig {
    grid: Vec<f32>,
    blank: bool,
}

/// Shrinks a JPEG to its signature.
pub fn signature(jpeg: &[u8]) -> Result<Sig, String> {
    let img = image::load_from_memory(jpeg).map_err(|e| format!("bad picture: {e}"))?;
    Ok(sig_of(&img.to_luma8()))
}

fn sig_of(luma: &image::GrayImage) -> Sig {
    // The spread is measured on a finer grid, so texture counts.
    let fine = image::imageops::thumbnail(luma, W * 4, H * 4);
    let blank = spread(fine.pixels().map(|p| p.0[0] as f32)) < BLANK_SPREAD;
    let grid = image::imageops::thumbnail(&fine, W, H)
        .pixels()
        .map(|p| p.0[0] as f32)
        .collect();
    Sig { grid, blank }
}

fn spread(v: impl Iterator<Item = f32> + Clone) -> f32 {
    let n = v.clone().count().max(1) as f32;
    let mean = v.clone().sum::<f32>() / n;
    (v.map(|x| (x - mean) * (x - mean)).sum::<f32>() / n).sqrt()
}

/// How alike two pictures' patterns are, from -1 to 1.
fn likeness(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len() || a.is_empty() {
        return 0.0;
    }
    let n = a.len() as f32;
    let ma = a.iter().sum::<f32>() / n;
    let mb = b.iter().sum::<f32>() / n;
    let (mut ab, mut aa, mut bb) = (0.0, 0.0, 0.0);
    for (x, y) in a.iter().zip(b) {
        let (x, y) = (x - ma, y - mb);
        ab += x * y;
        aa += x * x;
        bb += y * y;
    }
    if aa < 1e-3 || bb < 1e-3 {
        return 0.0;
    }
    ab / (aa * bb).sqrt()
}

fn same_view(a: &Sig, b: &Sig) -> bool {
    match (a.blank, b.blank) {
        (true, true) => true,
        (false, false) => likeness(&a.grid, &b.grid) >= SAME_VIEW,
        _ => false,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct View {
    sig: Sig,
    last_seen: NaiveDateTime,
}

/// What a check found worth telling.
#[derive(Debug, PartialEq)]
pub enum Event {
    Covered,
    Moved,
    /// Back to a normal view after an alert.
    Normal,
    /// A changed view has stayed for an hour and is now treated as normal.
    Adopted,
}

/// One camera's normal views and where its checks stand.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Watch {
    learning_since: NaiveDateTime,
    views: Vec<View>,
    #[serde(skip)]
    misses: u32,
    #[serde(skip)]
    alerted: Option<(NaiveDateTime, Sig)>,
}

impl Watch {
    pub fn new(now: NaiveDateTime) -> Watch {
        Watch {
            learning_since: now,
            views: Vec::new(),
            misses: 0,
            alerted: None,
        }
    }

    fn learning(&self, now: NaiveDateTime, learn: ChronoDuration) -> bool {
        self.views.is_empty() || now < self.learning_since + learn
    }

    fn add(&mut self, sig: Sig, now: NaiveDateTime) {
        let oldest = (0..self.views.len()).min_by_key(|&i| self.views[i].last_seen);
        if let (true, Some(i)) = (self.views.len() >= MAX_VIEWS, oldest) {
            self.views.remove(i);
        }
        self.views.push(View {
            sig,
            last_seen: now,
        });
    }

    /// Takes one picture's signature. `after` is how many checks in a row
    /// must look wrong before an alert.
    pub fn check(
        &mut self,
        sig: Sig,
        now: NaiveDateTime,
        learn: ChronoDuration,
        after: u32,
    ) -> Option<Event> {
        if let Some(v) = self.views.iter_mut().find(|v| same_view(&v.sig, &sig)) {
            v.last_seen = now;
            if !sig.blank {
                // Follow slow changes, like a plant growing or the seasons.
                for (g, n) in v.sig.grid.iter_mut().zip(&sig.grid) {
                    *g = *g * 0.95 + n * 0.05;
                }
            }
            self.misses = 0;
            return self.alerted.take().map(|_| Event::Normal);
        }
        if self.learning(now, learn) {
            self.add(sig, now);
            self.misses = 0;
            return None;
        }
        if let Some((since, first)) = &self.alerted {
            // A new view that stays put becomes normal; a blank one never does.
            if !sig.blank && same_view(first, &sig) {
                if now - *since >= ChronoDuration::minutes(ADOPT_AFTER_MINUTES) {
                    self.alerted = None;
                    self.misses = 0;
                    self.add(sig, now);
                    return Some(Event::Adopted);
                }
            } else {
                self.alerted = Some((now, sig));
            }
            return None;
        }
        self.misses += 1;
        if self.misses < after {
            return None;
        }
        let event = if sig.blank {
            Event::Covered
        } else {
            Event::Moved
        };
        self.alerted = Some((now, sig));
        Some(event)
    }
}

/// Every camera's watch, kept in `tamper.json` in the state folder so the
/// Pi doesn't learn again after a restart.
pub struct Tamper {
    path: PathBuf,
    watches: Mutex<BTreeMap<String, Watch>>,
}

impl Tamper {
    pub fn new(cfg: &Config) -> Arc<Tamper> {
        let path = cfg.state_dir().join("tamper.json");
        let watches = std::fs::read_to_string(&path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        Arc::new(Tamper {
            path,
            watches: Mutex::new(watches),
        })
    }

    fn save(&self) {
        let text = match serde_json::to_string(&*self.watches.lock().unwrap()) {
            Ok(t) => t,
            Err(_) => return,
        };
        let write = || -> std::io::Result<()> {
            if let Some(dir) = self.path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            let tmp = self.path.with_extension("json.tmp");
            std::fs::write(&tmp, text)?;
            std::fs::rename(&tmp, &self.path)
        };
        if let Err(e) = write() {
            tracing::warn!("couldn't save the camera views: {e}");
        }
    }

    /// Checks one camera about once a minute while it records.
    pub async fn run(self: Arc<Self>, cfg: Arc<Config>, cam: Arc<Camera>, alerts: Arc<Alerts>) {
        let t = &cfg.tamper;
        let every = Duration::from_secs(t.check_every_seconds.max(15));
        let learn = ChronoDuration::hours(t.learn_hours as i64);
        let after = t.after_checks.max(1);
        let minutes = (after as u64 * every.as_secs()).div_ceil(60);
        let mut tick = tokio::time::interval(every);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        // Saved now and then, so learned views survive a power cut.
        let mut last_save = std::time::Instant::now();
        loop {
            tick.tick().await;
            // Give a camera that just connected a moment to settle.
            if cam.status() != Status::Recording || cam.status_age().0 < Duration::from_secs(60) {
                continue;
            }
            let src = SnapshotFrom::camera(&cfg, &cam, Duration::ZERO);
            let jpeg = match crate::alerts::snapshot(&cfg.ffmpeg, &src).await {
                Ok(j) => j,
                Err(e) => {
                    tracing::debug!("[{}] view check: {e}", cam.id());
                    continue;
                }
            };
            let pic = jpeg.clone();
            let Ok(Ok(sig)) = tokio::task::spawn_blocking(move || signature(&pic)).await else {
                continue;
            };
            let now = Local::now().naive_local();
            let (event, learning, views) = {
                let mut w = self.watches.lock().unwrap();
                let watch = w.entry(cam.id().to_string()).or_insert_with(|| {
                    tracing::info!(
                        "[{}] learning what the camera normally sees ({} h)",
                        cam.id(),
                        t.learn_hours
                    );
                    Watch::new(now)
                });
                let before = watch.views.len();
                let e = watch.check(sig, now, learn, after);
                (e, watch.learning(now, learn), (before, watch.views.len()))
            };
            if views.0 != views.1
                || event.is_some()
                || last_save.elapsed() > Duration::from_secs(30 * 60)
            {
                self.save();
                last_save = std::time::Instant::now();
            }
            if learning && views.1 > views.0 {
                tracing::info!("[{}] learned a view ({} so far)", cam.id(), views.1);
            }
            let name = cam.cfg.display_name().to_string();
            let Some(event) = event else { continue };
            let alert = match event {
                Event::Covered => {
                    cam.set_tamper(Some(
                        "The picture has gone almost blank. The camera may be covered.".into(),
                    ));
                    Alert {
                        title: format!("Camera covered or dark: {name}"),
                        body: format!(
                            "{name} has shown an almost blank picture for {minutes} minutes. \
                             Someone may have covered it, or its night vision stopped."
                        ),
                        urgent: true,
                        tags: "warning",
                        snapshot: None,
                        picture: Some(jpeg),
                        push: None,
                    }
                }
                Event::Moved => {
                    cam.set_tamper(Some(
                        "It sees something different from usual. It may have been turned.".into(),
                    ));
                    Alert {
                        title: format!("Camera view changed: {name}"),
                        body: format!(
                            "{name} has seen something different from usual for {minutes} minutes. \
                             It may have been turned or knocked. This is what it sees now."
                        ),
                        urgent: true,
                        tags: "warning",
                        snapshot: None,
                        picture: Some(jpeg),
                        push: None,
                    }
                }
                Event::Normal => {
                    cam.set_tamper(None);
                    Alert {
                        title: format!("Camera view back to normal: {name}"),
                        body: format!("{name} sees its usual view again."),
                        urgent: false,
                        tags: "white_check_mark",
                        snapshot: None,
                        picture: Some(jpeg),
                        push: None,
                    }
                }
                Event::Adopted => {
                    cam.set_tamper(None);
                    Alert {
                        title: format!("New view kept: {name}"),
                        body: format!(
                            "{name} has kept its new view for an hour, so it now counts as normal. \
                             If nobody moved the camera on purpose, check it."
                        ),
                        urgent: false,
                        tags: "information_source",
                        snapshot: None,
                        picture: Some(jpeg),
                        push: None,
                    }
                }
            };
            alerts.send(alert);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{GrayImage, Luma};

    fn scene(shift: u32, light: f32) -> Sig {
        // A made-up yard: a bright house on the left, a fence on the right.
        let img = GrayImage::from_fn(320, 180, |x, y| {
            let x = (x + shift) % 320;
            let v = if (40..140).contains(&x) && y > 60 {
                200.0
            } else if x > 200 && (x / 8) & 1 == 0 && y > 90 {
                150.0
            } else {
                60.0 + y as f32 * 0.3
            };
            Luma([(v * light).min(255.0) as u8])
        });
        sig_of(&img)
    }

    fn blank() -> Sig {
        sig_of(&GrayImage::from_pixel(320, 180, Luma([12])))
    }

    fn at(min: i64) -> NaiveDateTime {
        chrono::NaiveDate::from_ymd_opt(2026, 12, 23)
            .unwrap()
            .and_hms_opt(0, 0, 0)
            .unwrap()
            + ChronoDuration::minutes(min)
    }

    #[test]
    fn pictures_compare_by_pattern_not_light() {
        assert!(same_view(&scene(0, 1.0), &scene(0, 0.5)));
        assert!(!same_view(&scene(0, 1.0), &scene(150, 1.0)));
        assert!(blank().blank);
        assert!(!scene(0, 0.3).blank);
        assert!(!same_view(&scene(0, 1.0), &blank()));
    }

    #[test]
    fn learns_then_alerts_then_recovers() {
        let learn = ChronoDuration::hours(24);
        let mut w = Watch::new(at(0));
        // While learning, new views are just kept.
        assert_eq!(w.check(scene(0, 1.0), at(0), learn, 3), None);
        assert_eq!(w.check(scene(150, 1.0), at(60), learn, 3), None);
        assert_eq!(w.views.len(), 2);
        let day2 = 25 * 60;
        assert_eq!(w.check(scene(0, 0.7), at(day2), learn, 3), None);
        // Covered: three checks in a row, then one alert.
        assert_eq!(w.check(blank(), at(day2 + 1), learn, 3), None);
        assert_eq!(w.check(blank(), at(day2 + 2), learn, 3), None);
        assert_eq!(
            w.check(blank(), at(day2 + 3), learn, 3),
            Some(Event::Covered)
        );
        assert_eq!(w.check(blank(), at(day2 + 4), learn, 3), None);
        assert_eq!(
            w.check(scene(0, 1.0), at(day2 + 5), learn, 3),
            Some(Event::Normal)
        );
        // One odd picture (someone close to the lens) is not enough.
        assert_eq!(w.check(scene(80, 1.0), at(day2 + 6), learn, 3), None);
        assert_eq!(w.check(scene(0, 1.0), at(day2 + 7), learn, 3), None);
    }

    #[test]
    fn a_moved_camera_is_kept_after_an_hour() {
        let learn = ChronoDuration::hours(1);
        let mut w = Watch::new(at(0));
        w.check(scene(0, 1.0), at(0), learn, 2);
        let t = 120;
        assert_eq!(w.check(scene(80, 1.0), at(t), learn, 2), None);
        assert_eq!(
            w.check(scene(80, 1.0), at(t + 1), learn, 2),
            Some(Event::Moved)
        );
        assert_eq!(w.check(scene(80, 1.0), at(t + 30), learn, 2), None);
        assert_eq!(
            w.check(scene(80, 1.0), at(t + 61), learn, 2),
            Some(Event::Adopted)
        );
        assert_eq!(w.check(scene(80, 1.0), at(t + 62), learn, 2), None);
        // A covered camera is never kept as normal.
        let mut w = Watch::new(at(0));
        w.check(scene(0, 1.0), at(0), learn, 1);
        assert_eq!(w.check(blank(), at(t), learn, 1), Some(Event::Covered));
        assert_eq!(w.check(blank(), at(t + 200), learn, 1), None);
        assert_eq!(w.views.len(), 1);
    }
}
