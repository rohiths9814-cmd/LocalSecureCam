//! Phone alerts through Telegram and/or ntfy: motion, a camera going offline,
//! and the recordings drive going missing or filling up. Alerts are queued
//! and sent in the background so a slow network never holds up recording.

use crate::camera::{self, Camera, Status};
use crate::config::{Config, Hours, NtfyConfig, TelegramConfig};
use crate::detect::Detector;
use crate::fcm::{Fcm, Phones, PushError};
use crate::storage::{free_percent, storage_ready};
use base64::Engine;
use chrono::NaiveDateTime;
use serde::Serialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::process::Command;
use tokio::sync::mpsc;

/// One message to send.
pub struct Alert {
    pub title: String,
    pub body: String,
    /// High priority (makes noise); false sends it quietly.
    pub urgent: bool,
    pub tags: &'static str,
    pub snapshot: Option<SnapshotFrom>,
    /// A picture already taken (person alerts); used instead of a snapshot.
    pub picture: Option<Vec<u8>>,
    /// Extra details for the phone app's notification.
    pub push: Option<PushInfo>,
}

/// Lets the app fetch the full picture of a person sighting from the Pi.
#[derive(Clone)]
pub struct PushInfo {
    pub kind: &'static str,
    pub camera: String,
    pub date: String,
    pub picture: String,
}

/// Where to take a picture for an alert.
#[derive(Clone)]
pub struct SnapshotFrom {
    pub url: String,
    /// The camera's live-view folder, if live view is running. Reading the
    /// newest live segment is much cheaper than opening a new camera connection.
    pub live_dir: Option<PathBuf>,
    /// Wait this long first (lets a motion event show up in the picture).
    pub delay: Duration,
}

impl SnapshotFrom {
    pub fn camera(cfg: &Config, cam: &Camera, delay: Duration) -> SnapshotFrom {
        SnapshotFrom {
            url: cam.current_cfg().url,
            live_dir: (cfg.live.enabled && cam.live_ready()).then(|| cfg.live.dir.join(cam.id())),
            delay,
        }
    }
}

#[derive(Debug, Default, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AlertLog {
    pub sent: u64,
    pub last_sent: Option<NaiveDateTime>,
    pub last_error: Option<String>,
    pub last_error_at: Option<NaiveDateTime>,
}

pub struct Alerts {
    cfg: Arc<Config>,
    tx: Option<mpsc::Sender<Alert>>,
    client: reqwest::Client,
    last_motion: Mutex<HashMap<String, Instant>>,
    last_test: Mutex<Option<Instant>>,
    log: Mutex<AlertLog>,
    /// Disarmed means no motion alerts (recording carries on). Saved across restarts.
    armed: AtomicBool,
    /// Person detection, when it's on and its model loaded.
    detector: Option<Arc<Detector>>,
    /// One person check at a time, so a busy night can't swamp the Pi.
    check_slot: Arc<tokio::sync::Semaphore>,
    last_check: Mutex<HashMap<String, Instant>>,
    fcm: Option<Fcm>,
    /// Whether someone is home, when [home] lists phones.
    presence: Option<Arc<crate::presence::Presence>>,
    /// Phones that turned on app alerts.
    pub phones: Phones,
    /// When the morning summary goes out.
    pub summary: crate::summary::Summary,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct SavedState {
    armed: bool,
}

fn state_file(cfg: &Config) -> PathBuf {
    cfg.state_dir().join("state.json")
}

fn load_armed(cfg: &Config) -> bool {
    std::fs::read_to_string(state_file(cfg))
        .ok()
        .and_then(|s| serde_json::from_str::<SavedState>(&s).ok())
        .is_none_or(|s| s.armed)
}

fn save_armed(cfg: &Config, armed: bool) -> std::io::Result<()> {
    let path = state_file(cfg);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_string(&SavedState { armed })?)?;
    std::fs::rename(&tmp, &path)
}

impl Alerts {
    /// Starts the background sender when alerts are enabled. Must be called
    /// inside the tokio runtime. `password_key` ties the phones that get app
    /// alerts to the current password (see [`Phones::load`]).
    pub fn new(cfg: Arc<Config>, password_key: Option<&str>) -> Arc<Alerts> {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
            .connect_timeout(Duration::from_secs(10))
            .user_agent(concat!("LocalSecureCam/", env!("CARGO_PKG_VERSION")))
            .build()
            .expect("HTTP client");
        let (tx, rx) = if cfg.alerts.enabled {
            let (tx, rx) = mpsc::channel(32);
            (Some(tx), Some(rx))
        } else {
            (None, None)
        };
        let detector = if cfg.detection.enabled {
            match Detector::load(&cfg.detection.model) {
                Ok(d) => {
                    tracing::info!("person detection on");
                    Some(Arc::new(d))
                }
                Err(e) => {
                    tracing::error!("person detection is off: {e}");
                    None
                }
            }
        } else {
            None
        };
        let fcm = cfg
            .alerts
            .fcm
            .as_ref()
            .and_then(|f| match Fcm::load(&f.service_account) {
                Ok(f) => Some(f),
                Err(e) => {
                    tracing::error!("app alerts are off: {e}");
                    None
                }
            });
        let alerts = Arc::new(Alerts {
            detector,
            check_slot: Arc::new(tokio::sync::Semaphore::new(1)),
            last_check: Mutex::new(HashMap::new()),
            fcm,
            presence: crate::presence::Presence::new(&cfg.home),
            phones: Phones::load(cfg.state_dir().join("push_tokens.json"), password_key),
            summary: crate::summary::Summary::new(&cfg),
            tx,
            client,
            last_motion: Mutex::new(HashMap::new()),
            last_test: Mutex::new(None),
            log: Mutex::new(AlertLog::default()),
            armed: AtomicBool::new(load_armed(&cfg)),
            cfg,
        });
        if let Some(mut rx) = rx {
            let a = alerts.clone();
            tokio::spawn(async move {
                // At most two alerts are prepared at once (each may run ffmpeg).
                let slots = Arc::new(tokio::sync::Semaphore::new(2));
                while let Some(alert) = rx.recv().await {
                    let Ok(permit) = slots.clone().acquire_owned().await else {
                        break;
                    };
                    let a = a.clone();
                    tokio::spawn(async move {
                        let _ = a.deliver(&alert).await;
                        drop(permit);
                    });
                }
            });
        }
        alerts
    }

    pub fn services(&self) -> Vec<&'static str> {
        let mut v = Vec::new();
        if self.cfg.alerts.telegram.is_some() {
            v.push("telegram");
        }
        if self.cfg.alerts.ntfy.is_some() {
            v.push("ntfy");
        }
        if self.fcm.is_some() {
            v.push("app");
        }
        v
    }

    /// True when the app can get alerts (Firebase is set up on the Pi).
    pub fn app_alerts(&self) -> bool {
        self.fcm.is_some()
    }

    pub fn detecting(&self) -> bool {
        self.detector.is_some()
    }

    /// True when person detection covers this moment, so person alerts
    /// replace plain motion alerts.
    fn detecting_at(&self, at: NaiveDateTime) -> bool {
        self.detector.is_some()
            && Hours::parse(&self.cfg.detection.hours).is_none_or(|h| h.contains(at.time()))
    }

    pub fn armed(&self) -> bool {
        self.armed.load(Ordering::SeqCst)
    }

    pub fn presence(&self) -> Option<Arc<crate::presence::Presence>> {
        self.presence.clone()
    }

    /// True while a phone from [home] is on the Wi-Fi, which pauses motion
    /// and person alerts. None when [home] lists no phones.
    pub fn home(&self) -> Option<bool> {
        self.presence.as_ref().map(|p| p.home())
    }

    fn at_home(&self) -> bool {
        self.home() == Some(true)
    }

    /// Arms or disarms motion alerts and saves the choice. If the state folder
    /// can't be written, the change still applies until the next restart.
    pub fn set_armed(&self, armed: bool) -> Result<(), String> {
        self.armed.store(armed, Ordering::SeqCst);
        tracing::info!("motion alerts {}", if armed { "armed" } else { "disarmed" });
        save_armed(&self.cfg, armed).map_err(|e| {
            let msg = format!(
                "couldn't save the armed state in {}: {e}",
                self.cfg.state_dir().display()
            );
            tracing::warn!("{msg}");
            msg
        })
    }

    pub fn log(&self) -> AlertLog {
        self.log.lock().unwrap().clone()
    }

    /// Queues an alert. Dropped (with a log line) if the queue is full.
    pub fn send(&self, alert: Alert) {
        let Some(tx) = &self.tx else { return };
        tracing::info!("alert: {}", alert.title);
        if tx.try_send(alert).is_err() {
            tracing::warn!("alert queue is full; an alert was dropped");
        }
    }

    /// Called when a new motion event starts.
    pub fn motion(&self, cam: &Camera, at: NaiveDateTime, score: f64) {
        let a = &self.cfg.alerts;
        if !a.enabled || !a.on_motion || !cam.cfg.motion_alerts || !self.armed() || self.at_home() {
            return;
        }
        if self.detecting_at(at) {
            return; // a person alert comes instead, if it's a person
        }
        if let Some(h) = Hours::parse(&a.motion_hours)
            && !h.contains(at.time())
        {
            return;
        }
        {
            let cooldown = Duration::from_secs(a.motion_cooldown_minutes * 60);
            let mut last = self.last_motion.lock().unwrap();
            if last.get(cam.id()).is_some_and(|t| t.elapsed() < cooldown) {
                return;
            }
            last.insert(cam.id().to_string(), Instant::now());
        }
        let name = cam.cfg.display_name();
        let delay = Duration::from_secs(self.cfg.live.segment_seconds as u64 + 1);
        self.send(Alert {
            picture: None,
            push: None,
            title: format!("Motion: {name}"),
            body: format!(
                "Motion on {name} at {} (score {score:.2}).",
                at.format("%H:%M:%S")
            ),
            urgent: true,
            tags: "rotating_light",
            snapshot: a
                .snapshot
                .then(|| SnapshotFrom::camera(&self.cfg, cam, delay)),
        });
    }

    /// Called on every motion hit. While motion goes on, a picture is checked
    /// for people every few seconds; each person seen is saved, and alerted.
    pub fn motion_hit(self: &Arc<Self>, cam: &Arc<Camera>, at: NaiveDateTime) {
        if !self.detecting_at(at) {
            return;
        }
        if self.at_home() {
            return; // no alerts while you're home, so the Pi skips the work too
        }
        let every = Duration::from_secs(self.cfg.detection.every_seconds.max(3));
        {
            let last = self.last_check.lock().unwrap();
            if last.get(cam.id()).is_some_and(|t| t.elapsed() < every) {
                return;
            }
        }
        let Ok(slot) = self.check_slot.clone().try_acquire_owned() else {
            return; // another camera's picture is being checked; try on the next hit
        };
        self.last_check
            .lock()
            .unwrap()
            .insert(cam.id().to_string(), Instant::now());
        let (me, cam) = (self.clone(), cam.clone());
        tokio::spawn(async move {
            if let Err(e) = me.check_for_people(&cam, at).await {
                tracing::warn!("[{}] person check: {e}", cam.id());
            }
            drop(slot);
        });
    }

    async fn check_for_people(&self, cam: &Camera, at: NaiveDateTime) -> Result<(), String> {
        let Some(det) = self.detector.clone() else {
            return Ok(());
        };
        // The live view runs a few seconds behind, so wait for this moment to reach it.
        let mut src = SnapshotFrom::camera(&self.cfg, cam, Duration::ZERO);
        if src.live_dir.is_some() {
            src.delay = Duration::from_secs(self.cfg.live.segment_seconds as u64 + 1);
        }
        let jpeg = snapshot(&self.cfg.ffmpeg, &src).await?;
        let min = self.cfg.detection.min_score;
        let root = self.cfg.recordings_dir.clone();
        let id = cam.id().to_string();
        let turn = cam.cfg.person_rotate;
        let zones = cam.zones();
        let found = tokio::task::spawn_blocking(move || {
            let started = Instant::now();
            // The saved picture and the alert show it turned too, so people stand upright.
            let jpeg = crate::detect::rotate(jpeg, turn)?;
            // Look a little below the bar too, so the log can say how close it came.
            let mut people = det.people(&jpeg, (min * 0.4).max(0.1))?;
            let closest = people.iter().map(|p| p.score).fold(0.0, f32::max);
            people.retain(|p| p.score >= min);
            let mut outside = 0;
            if !zones.is_empty() && !people.is_empty() {
                let (w, h) = image::ImageReader::new(std::io::Cursor::new(&jpeg))
                    .with_guessed_format()
                    .ok()
                    .and_then(|r| r.into_dimensions().ok())
                    .unwrap_or((0, 0));
                let before = people.len();
                people.retain(|p| crate::zones::counts(&zones, p, w, h, turn));
                outside = before - people.len();
            }
            if people.is_empty() {
                return Ok::<_, String>(Err((closest, outside, started.elapsed())));
            }
            let marked = crate::detect::mark_people(&jpeg, &people).unwrap_or(jpeg);
            let best = people.iter().map(|p| p.score).fold(0.0, f32::max);
            let s = crate::sightings::save(&root, &id, at, best, people.len(), &marked)
                .map_err(|e| format!("couldn't save the picture: {e}"))?;
            Ok(Ok((s, marked)))
        })
        .await
        .map_err(|e| e.to_string())??;
        let (s, marked) = match found {
            Ok(found) => found,
            Err((closest, outside, took)) => {
                let guess = if outside > 0 {
                    format!("{outside} outside the watch zones")
                } else if closest > 0.0 {
                    format!(
                        "closest guess {:.0}%, needs {:.0}%",
                        closest * 100.0,
                        min * 100.0
                    )
                } else {
                    "nothing like a person".to_string()
                };
                tracing::info!(
                    "[{}] person check at {}: nobody seen ({guess}; took {:.1} s)",
                    cam.id(),
                    at.format("%H:%M:%S"),
                    took.as_secs_f32()
                );
                return Ok(());
            }
        };
        tracing::info!(
            "[{}] {} seen at {} ({:.0}%)",
            cam.id(),
            if s.count == 1 {
                "a person".to_string()
            } else {
                format!("{} people", s.count)
            },
            at.format("%H:%M:%S"),
            s.score * 100.0
        );
        self.person_alert(cam, at, &s, marked);
        Ok(())
    }

    fn person_alert(
        &self,
        cam: &Camera,
        at: NaiveDateTime,
        s: &crate::sightings::Sighting,
        picture: Vec<u8>,
    ) {
        let a = &self.cfg.alerts;
        if !a.enabled || !a.on_motion || !cam.cfg.motion_alerts || !self.armed() || self.at_home() {
            return;
        }
        if let Some(h) = Hours::parse(&a.motion_hours)
            && !h.contains(at.time())
        {
            return;
        }
        {
            let cooldown = Duration::from_secs(a.motion_cooldown_minutes * 60);
            let key = format!("person:{}", cam.id());
            let mut last = self.last_motion.lock().unwrap();
            if last.get(&key).is_some_and(|t| t.elapsed() < cooldown) {
                return;
            }
            last.insert(key, Instant::now());
        }
        let name = cam.cfg.display_name();
        let who = if s.count == 1 {
            "A person".to_string()
        } else {
            format!("{} people", s.count)
        };
        self.send(Alert {
            title: format!("Person: {name}"),
            body: format!(
                "{who} seen on {name} at {} ({:.0}% sure).",
                at.format("%H:%M:%S"),
                s.score * 100.0
            ),
            urgent: true,
            tags: "bust_in_silhouette",
            snapshot: None,
            picture: Some(picture),
            push: Some(PushInfo {
                kind: "person",
                camera: cam.id().to_string(),
                date: at.date().format(crate::library::DATE_FMT).to_string(),
                picture: s.picture.clone(),
            }),
        });
    }

    /// Sends a test alert right away, to every service, and reports the result.
    /// Works even while `enabled = false`, so the setup can be checked first.
    /// Errors come with an HTTP status: 400 not set up, 429 too soon, 502 failed.
    pub async fn test(&self, cam: Option<&Camera>) -> Result<String, (u16, String)> {
        if self.services().is_empty() {
            return Err((
                400,
                "No alert service is set up. Add [alerts.telegram], [alerts.ntfy] or [alerts.fcm] to the config."
                    .into(),
            ));
        }
        {
            let mut last = self.last_test.lock().unwrap();
            if last.is_some_and(|t| t.elapsed() < Duration::from_secs(10)) {
                return Err((
                    429,
                    "Wait a few seconds before sending another test.".into(),
                ));
            }
            *last = Some(Instant::now());
        }
        let body = match cam {
            Some(c) => format!("Test alert from LocalSecureCam ({}).", c.cfg.display_name()),
            None => "Test alert from LocalSecureCam.".into(),
        };
        let alert = Alert {
            picture: None,
            push: None,
            title: "LocalSecureCam test".into(),
            body,
            urgent: false,
            tags: "white_check_mark",
            snapshot: cam.map(|c| SnapshotFrom::camera(&self.cfg, c, Duration::ZERO)),
        };
        self.deliver(&alert).await.map_err(|e| (502, e))
    }

    /// Takes the picture (if any) and sends to each service, retrying a few times.
    async fn deliver(&self, alert: &Alert) -> Result<String, String> {
        let mut picture = alert.picture.clone();
        let mut notes = Vec::new();
        if picture.is_none()
            && let Some(src) = &alert.snapshot
        {
            match snapshot(&self.cfg.ffmpeg, src).await {
                Ok(jpg) => picture = Some(jpg),
                Err(e) => {
                    tracing::warn!("alert picture failed: {e}");
                    notes.push(format!("no picture ({e})"));
                }
            }
        }
        let mut errors = Vec::new();
        let mut sent = Vec::new();
        if let Some(t) = &self.cfg.alerts.telegram {
            match retry(|| telegram(&self.client, t, alert, picture.as_deref())).await {
                Ok(()) => sent.push("Telegram"),
                Err(e) => errors.push(format!("Telegram failed ({e})")),
            }
        }
        if let Some(n) = &self.cfg.alerts.ntfy {
            match retry(|| ntfy(&self.client, n, alert, picture.as_deref())).await {
                Ok(()) => sent.push("ntfy"),
                Err(e) => errors.push(format!("ntfy failed ({e})")),
            }
        }
        if let Some(f) = &self.fcm {
            let phones = self.phones.tokens();
            if phones.is_empty() {
                notes.push("no phone has app alerts on yet".to_string());
            } else {
                let data = self.push_data(alert, picture.as_deref()).await;
                let mut ok = 0;
                let mut failed = None;
                for phone in &phones {
                    let mut result = f.send(&self.client, phone, &data, alert.urgent).await;
                    if matches!(result, Err(PushError::Other(_))) {
                        tokio::time::sleep(Duration::from_secs(5)).await;
                        result = f.send(&self.client, phone, &data, alert.urgent).await;
                    }
                    match result {
                        Ok(()) => ok += 1,
                        Err(PushError::Gone) => {
                            tracing::info!("a phone stopped taking app alerts; forgetting it");
                            let _ = self.phones.remove(phone);
                        }
                        Err(PushError::Other(e)) => failed = Some(e),
                    }
                }
                if ok > 0 {
                    sent.push("the app");
                } else if let Some(e) = failed {
                    errors.push(format!("App alert failed ({e})"));
                } else {
                    notes.push("no phone has app alerts on now".to_string());
                }
            }
        }
        let mut log = self.log.lock().unwrap();
        if !sent.is_empty() {
            log.sent += 1;
            log.last_sent = Some(camera::now());
        }
        if errors.is_empty() {
            let mut msg = if sent.is_empty() {
                "Nothing was sent".to_string()
            } else {
                format!("Sent to {}", sent.join(" and "))
            };
            if !notes.is_empty() {
                msg.push_str(&format!(", {}", notes.join(", ")));
            }
            Ok(msg)
        } else {
            let mut e = errors.join("; ");
            if !sent.is_empty() {
                e = format!("Sent to {}, but {e}", sent.join(" and "));
            }
            tracing::error!("alert {:?}: {e}", alert.title);
            log.last_error = Some(e.clone());
            log.last_error_at = Some(camera::now());
            Err(e)
        }
    }

    /// The data a push carries. The app shows the title and text, and the
    /// small preview, or fetches the full picture from the Pi when it can.
    async fn push_data(&self, alert: &Alert, picture: Option<&[u8]>) -> crate::fcm::Data {
        let mut d = crate::fcm::Data::new();
        d.insert("title", alert.title.chars().take(120).collect());
        d.insert("body", alert.body.chars().take(300).collect());
        d.insert("tag", alert.tags.to_string());
        d.insert("urgent", alert.urgent.to_string());
        if let Some(p) = &alert.push {
            d.insert("kind", p.kind.to_string());
            d.insert("camera", p.camera.clone());
            d.insert("date", p.date.clone());
            d.insert("picture", p.picture.clone());
        }
        if let Some(jpg) = picture {
            let jpg = jpg.to_vec();
            if let Ok(Some(b64)) =
                tokio::task::spawn_blocking(move || crate::detect::tiny_preview(&jpg, 2800)).await
            {
                d.insert("preview", b64);
            }
        }
        d
    }

    /// Watches cameras, the drive and free space, and sends an alert when
    /// something goes wrong (and a quiet one when it's fixed).
    pub async fn watch(self: Arc<Self>, cameras: Vec<Arc<Camera>>) {
        let a = &self.cfg.alerts;
        if !a.enabled {
            return;
        }
        let offline_after = Duration::from_secs(a.offline_after_minutes.max(1) * 60);
        // Since when each camera has been offline, and whether the alert that
        // its video is off has gone out.
        let mut offline: HashMap<String, (NaiveDateTime, bool)> = HashMap::new();
        let mut drive_missing = false;
        let mut disk_low = false;
        let mut tick = tokio::time::interval(Duration::from_secs(15));
        loop {
            tick.tick().await;
            let ready = storage_ready(&self.cfg);

            if a.on_storage {
                if let Some(m) = &self.cfg.require_mount {
                    if !ready && !drive_missing {
                        drive_missing = true;
                        self.send(Alert {
                            picture: None,
                            push: None,
                            title: "Recording drive missing".into(),
                            body: format!(
                                "The drive at {} isn't mounted, so nothing is being recorded.",
                                m.display()
                            ),
                            urgent: true,
                            tags: "warning",
                            snapshot: None,
                        });
                    } else if ready && drive_missing {
                        drive_missing = false;
                        self.send(Alert {
                            picture: None,
                            push: None,
                            title: "Recording drive is back".into(),
                            body: "The drive is mounted again and recording has resumed.".into(),
                            urgent: false,
                            tags: "white_check_mark",
                            snapshot: None,
                        });
                    }
                }
                let free = if ready {
                    free_percent(&self.cfg.recordings_dir)
                } else {
                    None
                };
                if let Some(f) = free {
                    if f < a.low_disk_percent && !disk_low {
                        disk_low = true;
                        self.send(Alert {
                            picture: None,
                            push: None,
                            title: "Recording drive nearly full".into(),
                            body: format!(
                                "Only {f}% free. Old footage is deleted automatically, but it isn't keeping up."
                            ),
                            urgent: true,
                            tags: "warning",
                            snapshot: None,
                        });
                    } else if f >= a.low_disk_percent + 3 {
                        disk_low = false;
                    }
                }
            }

            if a.on_camera_offline {
                for cam in &cameras {
                    let name = cam.cfg.display_name();
                    let status = cam.status();
                    let down = cam.down_for();
                    let is_offline = cam.is_wanted()
                        && status != Status::NoStorage
                        && down.is_some_and(|(d, _)| d >= offline_after);
                    match (is_offline, offline.get(cam.id()).copied()) {
                        // Also sent after a plain offline alert, once the camera
                        // is back on the network without its video.
                        (true, told) if cam.video_off() && !told.is_some_and(|(_, v)| v) => {
                            let since = told
                                .map(|(t, _)| t)
                                .or(down.map(|(_, t)| t))
                                .unwrap_or_else(camera::now);
                            offline.insert(cam.id().to_string(), (since, true));
                            self.send(video_off_alert(name, since));
                        }
                        (true, None) => {
                            let since = down.map(|(_, t)| t).unwrap_or_else(camera::now);
                            offline.insert(cam.id().to_string(), (since, false));
                            let why = cam
                                .last_error()
                                .map(|(_, e)| format!(" Last error: {e}"))
                                .unwrap_or_default();
                            self.send(Alert {
                                picture: None,
                                push: None,
                                title: format!("Camera offline: {name}"),
                                body: format!(
                                    "{name} hasn't recorded since {}. Check its power and network.{why}",
                                    since.format("%H:%M")
                                ),
                                urgent: true,
                                tags: "warning",
                                snapshot: None,
                            });
                        }
                        (false, Some((since, _))) => {
                            offline.remove(cam.id());
                            if status == Status::Recording {
                                let mins = (camera::now() - since).num_minutes();
                                self.send(Alert {
                                    picture: None,
                                    push: None,
                                    title: format!("Camera back: {name}"),
                                    body: format!(
                                        "{name} is recording again after {mins} min offline."
                                    ),
                                    urgent: false,
                                    tags: "white_check_mark",
                                    snapshot: None,
                                });
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
    }
}

async fn retry<F, Fut>(mut f: F) -> Result<(), String>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<(), SendError>>,
{
    let mut wait = Duration::from_secs(5);
    for attempt in 1..=3 {
        match f().await {
            Ok(()) => return Ok(()),
            Err(SendError::Final(e)) => return Err(e),
            Err(SendError::Retry(e)) if attempt == 3 => return Err(e),
            Err(SendError::Retry(_)) => {
                tokio::time::sleep(wait).await;
                wait *= 3;
            }
        }
    }
    unreachable!()
}

enum SendError {
    /// Network trouble or a server error: worth trying again.
    Retry(String),
    /// The service refused it (bad token, bad chat id): retrying won't help.
    Final(String),
}

fn from_reqwest(e: reqwest::Error) -> SendError {
    // without_url keeps the bot token and ntfy topic out of logs and replies.
    SendError::Retry(e.without_url().to_string())
}

async fn check(resp: reqwest::Response, service: &str) -> Result<(), SendError> {
    let status = resp.status();
    if status.is_success() {
        return Ok(());
    }
    let text = resp.text().await.unwrap_or_default();
    let detail = serde_json::from_str::<serde_json::Value>(&text)
        .ok()
        .and_then(|v| {
            v.get("description")
                .or_else(|| v.get("error"))
                .and_then(|d| d.as_str())
                .map(String::from)
        })
        .unwrap_or_default();
    let msg = format!(
        "{service} said {status}{}",
        if detail.is_empty() {
            String::new()
        } else {
            format!(": {}", detail.chars().take(200).collect::<String>())
        }
    );
    if status.is_server_error() || status.as_u16() == 429 {
        Err(SendError::Retry(msg))
    } else {
        Err(SendError::Final(msg))
    }
}

async fn telegram(
    client: &reqwest::Client,
    t: &TelegramConfig,
    alert: &Alert,
    picture: Option<&[u8]>,
) -> Result<(), SendError> {
    let base = format!("{}/bot{}", t.api_url.trim_end_matches('/'), t.bot_token);
    let text = format!("{}\n{}", alert.title, alert.body);
    let quiet = (!alert.urgent).to_string();
    let resp = match picture {
        Some(jpg) => {
            let photo = reqwest::multipart::Part::bytes(jpg.to_vec())
                .file_name("snapshot.jpg")
                .mime_str("image/jpeg")
                .map_err(from_reqwest)?;
            let form = reqwest::multipart::Form::new()
                .text("chat_id", t.chat_id.clone())
                .text("caption", text.chars().take(1000).collect::<String>())
                .text("disable_notification", quiet)
                .part("photo", photo);
            client
                .post(format!("{base}/sendPhoto"))
                .multipart(form)
                .send()
                .await
        }
        None => {
            let body = serde_json::json!({
                "chat_id": t.chat_id,
                "text": text,
                "disable_notification": !alert.urgent,
            });
            client
                .post(format!("{base}/sendMessage"))
                .json(&body)
                .send()
                .await
        }
    }
    .map_err(from_reqwest)?;
    check(resp, "Telegram").await
}

async fn ntfy(
    client: &reqwest::Client,
    n: &NtfyConfig,
    alert: &Alert,
    picture: Option<&[u8]>,
) -> Result<(), SendError> {
    let mut req = match picture {
        // With an attachment, the message goes in a header and the picture is the body.
        Some(jpg) => client
            .put(&n.url)
            .header("Filename", "snapshot.jpg")
            .header("Message", header_value(&alert.body))
            .body(jpg.to_vec()),
        None => client.post(&n.url).body(alert.body.clone()),
    };
    req = req
        .header("Title", header_value(&alert.title))
        .header("Priority", if alert.urgent { "4" } else { "2" })
        .header("Tags", alert.tags);
    if let Some(tok) = n.token.as_deref().filter(|t| !t.is_empty()) {
        req = req.bearer_auth(tok);
    }
    let resp = req.send().await.map_err(from_reqwest)?;
    check(resp, "ntfy").await
}

/// HTTP headers must be plain ASCII; ntfy accepts anything else in RFC 2047 form.
fn header_value(s: &str) -> String {
    if s.chars().all(|c| c.is_ascii() && !c.is_ascii_control()) {
        s.to_string()
    } else {
        format!(
            "=?UTF-8?B?{}?=",
            base64::engine::general_purpose::STANDARD.encode(s)
        )
    }
}

/// The newest finished segment listed in a live playlist.
fn newest_live_segment(dir: &Path) -> Option<PathBuf> {
    let playlist = std::fs::read_to_string(dir.join("index.m3u8")).ok()?;
    let name = playlist
        .lines()
        .map(str::trim)
        .rfind(|l| !l.is_empty() && !l.starts_with('#'))?;
    let path = dir.join(name);
    (crate::library::is_live_file(name) && path.is_file()).then_some(path)
}

/// Grabs one JPEG frame, from the live view if it's running, otherwise from
/// the camera itself.
pub async fn snapshot(ffmpeg: &Path, src: &SnapshotFrom) -> Result<Vec<u8>, String> {
    if !src.delay.is_zero() {
        tokio::time::sleep(src.delay).await;
    }
    let mut args: Vec<String> = ["-hide_banner", "-loglevel", "error"]
        .map(String::from)
        .to_vec();
    match src.live_dir.as_deref().and_then(newest_live_segment) {
        Some(seg) => args.extend(["-i".into(), seg.to_string_lossy().into_owned()]),
        None => {
            args.extend(camera::input_args(&src.url));
            // A camera stream starts mid-picture, so the first frame decoded is
            // usually a grey smear (H.265 reports "Could not find ref"). Waiting
            // for the next keyframe gives a whole picture.
            args.extend(["-skip_frame".into(), "nokey".into()]);
            args.extend(["-i".into(), src.url.clone()]);
        }
    }
    args.extend(
        [
            "-frames:v",
            "1",
            "-vf",
            "scale='min(1280,iw)':-2",
            "-q:v",
            "5",
            "-f",
            "image2",
            "-c:v",
            "mjpeg",
            "pipe:1",
        ]
        .map(String::from),
    );
    let child = Command::new(ffmpeg)
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("can't run ffmpeg: {e}"))?;
    let out = tokio::time::timeout(Duration::from_secs(20), child.wait_with_output())
        .await
        .map_err(|_| "camera didn't answer in time".to_string())?
        .map_err(|e| e.to_string())?;
    if out.status.success() && out.stdout.len() > 100 {
        Ok(out.stdout)
    } else {
        let err = String::from_utf8_lossy(&out.stderr);
        let last = err.lines().last().unwrap_or("no picture");
        Err(camera::redact_line(last))
    }
}

/// The camera answers on the network but offers no video.
fn video_off_alert(name: &str, since: NaiveDateTime) -> Alert {
    Alert {
        picture: None,
        push: None,
        title: format!("Camera video off: {name}"),
        body: format!(
            "{name} is on, but its video is off, so it hasn't recorded since {}. \
             Turn the RTSP (or ONVIF) setting off and on in the camera's own app (such as V380).",
            since.format("%H:%M")
        ),
        urgent: true,
        tags: "warning",
        snapshot: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn video_off_alert_says_what_to_do() {
        let since = NaiveDateTime::parse_from_str("2026-12-25 12:07", "%Y-%m-%d %H:%M").unwrap();
        let a = video_off_alert("Camera 1", since);
        assert_eq!(a.title, "Camera video off: Camera 1");
        assert!(a.urgent);
        assert!(a.body.contains("since 12:07. Turn the RTSP"));
    }

    #[test]
    fn header_values() {
        assert_eq!(header_value("Motion: Camera 1"), "Motion: Camera 1");
        assert_eq!(header_value("Gate\ncam"), "=?UTF-8?B?R2F0ZQpjYW0=?=");
        assert!(header_value("வாசல்").starts_with("=?UTF-8?B?"));
    }

    #[test]
    fn picks_newest_live_segment() {
        let dir = std::env::temp_dir().join(format!("lsc-live-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("seg_00001.ts"), b"x").unwrap();
        std::fs::write(dir.join("seg_00002.ts"), b"x").unwrap();
        std::fs::write(
            dir.join("index.m3u8"),
            "#EXTM3U\n#EXTINF:2.0,\nseg_00001.ts\n#EXTINF:2.0,\nseg_00002.ts\n",
        )
        .unwrap();
        assert_eq!(newest_live_segment(&dir), Some(dir.join("seg_00002.ts")));
        std::fs::write(dir.join("index.m3u8"), "#EXTM3U\n../../etc/passwd\n").unwrap();
        assert_eq!(newest_live_segment(&dir), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
