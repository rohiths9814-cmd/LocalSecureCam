//! Settings, read from a TOML file (see config.example.toml).

use serde::Deserialize;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Address the web server listens on.
    #[serde(default = "default_listen")]
    pub listen: String,
    /// Serve the dashboard and the app over HTTPS, with a certificate the Pi
    /// makes itself. False only makes sense behind a proxy that does HTTPS.
    #[serde(default = "yes")]
    pub https: bool,
    /// Where footage is stored, e.g. a folder on the mounted pendrive/SSD.
    pub recordings_dir: PathBuf,
    /// If set, nothing is recorded unless this path is a mounted drive.
    /// This stops the app filling the SD card when the pendrive is missing.
    #[serde(default)]
    pub require_mount: Option<PathBuf>,
    /// If true, nothing is recorded unless the recordings folder is on an
    /// encrypted (LUKS) drive.
    #[serde(default)]
    pub require_encryption: bool,
    /// Where small settings changed from the dashboard (like arm/disarm) are kept.
    /// Defaults to $STATE_DIRECTORY (set by systemd) or /var/lib/localsecurecam.
    #[serde(default)]
    pub state_dir: Option<PathBuf>,
    #[serde(default = "default_ffmpeg")]
    pub ffmpeg: PathBuf,
    #[serde(default)]
    pub recording: RecordingConfig,
    #[serde(default)]
    pub retention: RetentionConfig,
    #[serde(default)]
    pub live: LiveConfig,
    #[serde(default)]
    pub motion: MotionConfig,
    #[serde(default)]
    pub auth: AuthConfig,
    #[serde(default)]
    pub alerts: AlertsConfig,
    #[serde(default)]
    pub backup: BackupConfig,
    #[serde(default)]
    pub export: ExportConfig,
    #[serde(default)]
    pub detection: DetectionConfig,
    #[serde(default)]
    pub home: HomeConfig,
    #[serde(default)]
    pub tamper: TamperConfig,
    #[serde(default)]
    pub tv: TvConfig,
    pub cameras: Vec<CameraConfig>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CameraConfig {
    /// Short id used in folder names and URLs, e.g. "camera1".
    pub id: String,
    /// Display name for the dashboard.
    #[serde(default)]
    pub name: Option<String>,
    /// Main stream, recorded as-is.
    pub url: String,
    /// Optional low-resolution sub-stream for motion detection.
    #[serde(default)]
    pub motion_url: Option<String>,
    /// Optional low-quality stream recorded beside the main one and uploaded
    /// by backup instead of the full clip, to use less data.
    #[serde(default)]
    pub backup_url: Option<String>,
    /// Optional low-quality stream for the TV page, for a few pictures a second
    /// instead of one per keyframe of the main stream.
    #[serde(default)]
    pub tv_url: Option<String>,
    /// Start recording when the app starts.
    #[serde(default = "yes")]
    pub autostart: bool,
    /// Set false to leave a camera out without deleting its settings.
    #[serde(default = "yes")]
    pub enabled: bool,
    /// Days of footage to keep for this camera (default: retention.keep_days).
    #[serde(default)]
    pub keep_days: Option<i64>,
    /// Turn motion detection off for this camera (default: motion.enabled).
    #[serde(default)]
    pub motion: Option<bool>,
    /// Motion sensitivity for this camera (default: motion.threshold).
    #[serde(default)]
    pub motion_threshold: Option<f64>,
    /// Send motion alerts for this camera (offline alerts are always sent).
    #[serde(default = "yes")]
    pub motion_alerts: bool,
    /// Record the camera's sound too (converted to AAC).
    #[serde(default)]
    pub audio: bool,
    /// Record only in these hours, e.g. "18:00-08:00". Empty means always.
    #[serde(default)]
    pub record_hours: Option<String>,
    /// Copy this camera's clips to the backup remote (when backup is on).
    #[serde(default = "yes")]
    pub backup: bool,
    /// Turn the picture this many degrees clockwise before looking for people,
    /// for a camera mounted sideways or upside down (0, 90, 180 or 270).
    #[serde(default)]
    pub person_rotate: u16,
}

impl CameraConfig {
    pub fn display_name(&self) -> &str {
        self.name.as_deref().unwrap_or(&self.id)
    }
}

impl Config {
    pub fn motion_on(&self, cam: &CameraConfig) -> bool {
        cam.motion.unwrap_or(self.motion.enabled)
    }
    pub fn motion_threshold(&self, cam: &CameraConfig) -> f64 {
        cam.motion_threshold.unwrap_or(self.motion.threshold)
    }
    pub fn record_hours(&self, cam: &CameraConfig) -> Option<Hours> {
        cam.record_hours.as_deref().and_then(Hours::parse)
    }
    pub fn state_dir(&self) -> PathBuf {
        state_dir_or_default(self.state_dir.clone())
    }
    pub fn keep_days(&self, camera_id: &str) -> i64 {
        self.cameras
            .iter()
            .find(|c| c.id == camera_id)
            .and_then(|c| c.keep_days)
            .unwrap_or(self.retention.keep_days)
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct RecordingConfig {
    pub segment_seconds: u32,
    /// Restart ffmpeg this often to keep the Pi from lagging (0 = never).
    pub forced_restart_minutes: u64,
    /// Restart ffmpeg if it reports nothing for this long.
    pub stall_timeout_seconds: u64,
    /// Wait this long before reconnecting after ffmpeg exits.
    pub reconnect_delay_seconds: u64,
    /// Save a small picture beside each finished clip.
    pub thumbnails: bool,
    /// Keep a SHA-256 hash chain of finished clips, to show they weren't edited.
    pub hash_chain: bool,
    /// Rewrite each finished clip as a normal MP4 (no re-encoding) so phones
    /// can jump to any point in it. Clips are recorded in fragments so a
    /// power cut can't spoil them, and some players can't seek in those.
    pub seekable_clips: bool,
}

impl Default for RecordingConfig {
    fn default() -> Self {
        Self {
            segment_seconds: 300,
            forced_restart_minutes: 120,
            stall_timeout_seconds: 30,
            reconnect_delay_seconds: 7,
            thumbnails: true,
            hash_chain: true,
            seekable_clips: true,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct RetentionConfig {
    pub keep_days: i64,
    pub min_free_percent: u64,
    pub cleanup_interval_minutes: u64,
}

impl Default for RetentionConfig {
    fn default() -> Self {
        Self {
            keep_days: 7,
            min_free_percent: 15,
            cleanup_interval_minutes: 30,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct LiveConfig {
    pub enabled: bool,
    /// Kept in RAM (/dev/shm) so live view doesn't wear out the SD card.
    pub dir: PathBuf,
    pub segment_seconds: u32,
}

impl Default for LiveConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            dir: PathBuf::from("/dev/shm/localsecurecam-live"),
            segment_seconds: 2,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct MotionConfig {
    pub enabled: bool,
    /// Scene-change score (0 to 1) that counts as motion. Lower is more sensitive.
    pub threshold: f64,
    /// Only decode keyframes. Much cheaper on a Pi; checks roughly once per keyframe interval.
    pub keyframes_only: bool,
    /// Motion within this many seconds of the last motion joins the same event.
    pub event_gap_seconds: i64,
}

impl Default for MotionConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            threshold: 0.02,
            keyframes_only: true,
            event_gap_seconds: 20,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct AuthConfig {
    pub username: String,
    /// Argon2 hash from `localsecurecam hash-password`. The LSC_PASSWORD_HASH
    /// environment variable overrides it.
    pub password_hash: Option<String>,
    /// Days a login stays valid.
    pub session_days: i64,
    /// Failed logins from one address before it is locked out.
    pub max_failed_logins: u32,
    pub lockout_minutes: i64,
    /// Set true when the dashboard is served over HTTPS (e.g. behind a reverse proxy).
    pub secure_cookies: bool,
}

impl Default for AuthConfig {
    fn default() -> Self {
        Self {
            username: "admin".into(),
            password_hash: None,
            session_days: 7,
            max_failed_logins: 5,
            lockout_minutes: 15,
            secure_cookies: false,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct AlertsConfig {
    pub enabled: bool,
    /// Alert when motion starts.
    pub on_motion: bool,
    /// Alert when a camera that should be recording can't be reached.
    pub on_camera_offline: bool,
    /// Alert when the drive is missing or nearly full.
    pub on_storage: bool,
    /// Only send motion alerts in these hours, e.g. "22:00-06:00". Empty means any time.
    pub motion_hours: String,
    /// At most one motion alert per camera in this many minutes.
    pub motion_cooldown_minutes: u64,
    /// A camera counts as offline after this many minutes without recording.
    pub offline_after_minutes: u64,
    /// Alert when free space falls below this percentage.
    pub low_disk_percent: u64,
    /// Attach a picture from the camera.
    pub snapshot: bool,
    /// Send a summary of the last 24 hours at this time each day, e.g.
    /// "07:00". Empty turns it off. The app can change it.
    pub summary_time: String,
    pub telegram: Option<TelegramConfig>,
    pub ntfy: Option<NtfyConfig>,
    /// Push notifications to the LocalSecureCam phone app, through Firebase.
    pub fcm: Option<FcmConfig>,
}

impl Default for AlertsConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            on_motion: true,
            on_camera_offline: true,
            on_storage: true,
            motion_hours: String::new(),
            motion_cooldown_minutes: 10,
            offline_after_minutes: 2,
            low_disk_percent: 10,
            snapshot: true,
            summary_time: "07:00".to_string(),
            telegram: None,
            ntfy: None,
            fcm: None,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TelegramConfig {
    /// From @BotFather. Best kept in the env file: bot_token = "${TELEGRAM_BOT_TOKEN}".
    pub bot_token: String,
    pub chat_id: String,
    /// Only needed for a self-hosted Bot API server.
    #[serde(default = "telegram_api")]
    pub api_url: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NtfyConfig {
    /// Full topic URL, e.g. "https://ntfy.sh/a-long-random-topic-name".
    pub url: String,
    /// Access token, for a protected topic or your own ntfy server.
    #[serde(default)]
    pub token: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FcmConfig {
    /// The Firebase service account key (JSON) downloaded from the Firebase
    /// console. Keep it readable only by the service user.
    pub service_account: PathBuf,
}

/// Person detection: when motion is seen, a picture is checked for people.
/// With it on, motion alerts become person alerts.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct DetectionConfig {
    pub enabled: bool,
    /// The YOLOX-Nano ONNX model; install.sh downloads it here.
    pub model: PathBuf,
    /// How sure (0 to 1) the model must be that it's a person.
    pub min_score: f32,
    /// While motion goes on, check a new picture at most this often.
    pub every_seconds: u64,
    /// Only check in these hours, e.g. "18:00-06:00". Empty means any time.
    pub hours: String,
}

impl Default for DetectionConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            model: PathBuf::from(DEFAULT_PERSON_MODEL),
            min_score: 0.5,
            every_seconds: 10,
            hours: String::new(),
        }
    }
}

/// Pauses motion and person alerts while you're home, going by whether your
/// phone is on the home Wi-Fi. Recording carries on.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct HomeConfig {
    /// Your phones' addresses on the home Wi-Fi, e.g. ["192.168.31.50"].
    /// While any of them is on it, motion and person alerts pause. Empty = off.
    pub phones: Vec<String>,
    /// Alerts come back once no phone has been seen for this many minutes.
    pub away_after_minutes: u64,
    /// How often the Pi looks for the phones.
    pub check_every_seconds: u64,
}

impl Default for HomeConfig {
    fn default() -> Self {
        Self {
            phones: Vec::new(),
            away_after_minutes: 10,
            check_every_seconds: 30,
        }
    }
}

/// Alerts when a camera is covered, goes dark, or is turned away.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct TamperConfig {
    pub enabled: bool,
    /// How often each recording camera's picture is checked.
    pub check_every_seconds: u64,
    /// Hours spent learning each camera's normal views (day, night) before alerting.
    pub learn_hours: u64,
    /// Checks in a row that must look wrong before an alert.
    pub after_checks: u32,
}

impl Default for TamperConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            check_every_seconds: 60,
            learn_hours: 24,
            after_checks: 3,
        }
    }
}

/// Pictures for the TV page (`/tv`), made only while a TV is showing it.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct TvConfig {
    /// For cameras with a `tv_url`. 0 = only keyframes, the least work.
    pub pictures_per_second: f64,
    /// Pictures are shrunk to this height.
    pub height: u32,
}

impl Default for TvConfig {
    fn default() -> Self {
        Self {
            pictures_per_second: 2.0,
            height: 720,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct BackupConfig {
    pub enabled: bool,
    /// Path to rclone (https://rclone.org), set up with `rclone config`.
    pub rclone: PathBuf,
    /// rclone destination, e.g. "gdrive:LocalSecureCam".
    pub remote: String,
    /// Copy only clips that had motion (true), or every clip (false).
    pub motion_only: bool,
    /// Upload speed limit, in rclone's format (e.g. "1M" for 1 MB/s). Empty = none.
    pub bandwidth_limit: String,
    /// Delete backed-up clips older than this from the remote (0 = keep forever).
    pub remote_keep_days: u32,
    /// Copy only clips from these hours, e.g. "18:00-06:00". Empty = any time.
    pub hours: String,
    /// Delete a clip from the Pi once it has been uploaded, to free space.
    pub delete_after_backup: bool,
}

impl Default for BackupConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            rclone: PathBuf::from("/usr/bin/rclone"),
            remote: String::new(),
            motion_only: true,
            bandwidth_limit: String::new(),
            remote_keep_days: 30,
            hours: String::new(),
            delete_after_backup: false,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ExportConfig {
    /// Longest clip that can be exported in one go.
    pub max_minutes: u32,
    /// Exported files are deleted after this many hours.
    pub keep_hours: u32,
}

impl Default for ExportConfig {
    fn default() -> Self {
        Self {
            max_minutes: 120,
            keep_hours: 24,
        }
    }
}

fn telegram_api() -> String {
    "https://api.telegram.org".into()
}

/// A daily window like "22:00-06:00" (may cross midnight).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hours {
    pub from: chrono::NaiveTime,
    pub to: chrono::NaiveTime,
}

impl Hours {
    pub fn parse(s: &str) -> Option<Hours> {
        let (a, b) = s.trim().split_once('-')?;
        let t = |x: &str| chrono::NaiveTime::parse_from_str(x.trim(), "%H:%M").ok();
        Some(Hours {
            from: t(a)?,
            to: t(b)?,
        })
    }
    pub fn contains(&self, t: chrono::NaiveTime) -> bool {
        if self.from <= self.to {
            t >= self.from && t < self.to
        } else {
            t >= self.from || t < self.to
        }
    }
}

/// Where install.sh puts the person detection model.
pub const DEFAULT_PERSON_MODEL: &str = "/usr/local/share/localsecurecam/yolox_nano.onnx";

fn default_listen() -> String {
    "0.0.0.0:8080".into()
}
fn default_ffmpeg() -> PathBuf {
    PathBuf::from("/usr/bin/ffmpeg")
}
fn yes() -> bool {
    true
}

fn state_dir_or_default(set: Option<PathBuf>) -> PathBuf {
    set.or_else(|| std::env::var_os("STATE_DIRECTORY").map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("/var/lib/localsecurecam"))
}

/// The state folder a config file names, without checking the rest of it.
pub fn state_dir_in(path: &Path) -> PathBuf {
    let set = std::fs::read_to_string(path)
        .ok()
        .and_then(|t| toml::from_str::<toml::Table>(&t).ok())
        .and_then(|t| t.get("state_dir")?.as_str().map(PathBuf::from));
    state_dir_or_default(set)
}

impl Config {
    pub fn load(path: &Path) -> Result<Config, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("can't read config {}: {e}", path.display()))?;
        let mut cfg: Config =
            toml::from_str(&text).map_err(|e| format!("bad config {}: {e}", path.display()))?;
        cfg.warn_about_plain_secrets(path);
        cfg.expand_env(&|name| std::env::var(name).ok())?;
        cfg.cameras.retain(|c| c.enabled);
        cfg.validate()?;
        Ok(cfg)
    }

    /// Replaces `${NAME}` in camera URLs and alert settings with environment
    /// variables, so passwords and tokens can live in the env file instead of
    /// the config.
    fn expand_env(&mut self, lookup: &dyn Fn(&str) -> Option<String>) -> Result<(), String> {
        for c in &mut self.cameras {
            c.url = expand(&c.url, lookup)?;
            if let Some(u) = &c.motion_url {
                c.motion_url = Some(expand(u, lookup)?);
            }
            if let Some(u) = &c.backup_url {
                c.backup_url = Some(expand(u, lookup)?);
            }
            if let Some(u) = &c.tv_url {
                c.tv_url = Some(expand(u, lookup)?);
            }
        }
        if let Some(t) = &mut self.alerts.telegram {
            t.bot_token = expand(&t.bot_token, lookup)?;
            t.chat_id = expand(&t.chat_id, lookup)?;
        }
        if let Some(n) = &mut self.alerts.ntfy {
            n.url = expand(&n.url, lookup)?;
            if let Some(tok) = &n.token {
                n.token = Some(expand(tok, lookup)?);
            }
        }
        Ok(())
    }

    /// Warns when a camera password is written straight into a config file
    /// that other users on the Pi can read.
    fn warn_about_plain_secrets(&self, path: &Path) {
        use std::os::unix::fs::PermissionsExt;
        let readable = std::fs::metadata(path).is_ok_and(|m| m.permissions().mode() & 0o004 != 0);
        let plain = |u: &str| has_password(u) && !u.contains("${");
        let any = self.cameras.iter().any(|c| {
            plain(&c.url)
                || c.motion_url.as_deref().is_some_and(plain)
                || c.backup_url.as_deref().is_some_and(plain)
                || c.tv_url.as_deref().is_some_and(plain)
        });
        if readable && any {
            tracing::warn!(
                "{} has a camera password in it and any user on this machine can read it. \
                 Move it to the env file (see README), or run ./scripts/restart.sh, \
                 which lets only root and the service read it",
                path.display()
            );
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.cameras.is_empty() {
            return Err("config has no [[cameras]]".into());
        }
        for p in &self.home.phones {
            if p.trim().parse::<std::net::Ipv4Addr>().is_err() {
                return Err(format!(
                    "[home] phones: {p:?} isn't an address like \"192.168.31.50\""
                ));
            }
        }
        if !self.home.phones.is_empty() {
            if self.home.away_after_minutes == 0 {
                return Err("[home] away_after_minutes must be at least 1".into());
            }
            if self.home.check_every_seconds < 10 {
                return Err("[home] check_every_seconds must be at least 10".into());
            }
        }
        let mut seen = std::collections::HashSet::new();
        for c in &self.cameras {
            if !is_safe_id(&c.id) {
                return Err(format!(
                    "camera id {:?} must be 1-32 letters, digits, '-' or '_'",
                    c.id
                ));
            }
            if !seen.insert(c.id.clone()) {
                return Err(format!("camera id {:?} is used twice", c.id));
            }
            if ![0, 90, 180, 270].contains(&c.person_rotate) {
                return Err(format!(
                    "camera {:?}: person_rotate must be 0, 90, 180 or 270",
                    c.id
                ));
            }
        }
        if self.recording.segment_seconds < 10 {
            return Err("recording.segment_seconds must be at least 10".into());
        }
        if !(0.0..=1.0).contains(&self.motion.threshold) {
            return Err("motion.threshold must be between 0 and 1".into());
        }
        for c in &self.cameras {
            if c.motion_threshold
                .is_some_and(|t| !(0.0..=1.0).contains(&t))
            {
                return Err(format!(
                    "camera {}: motion_threshold must be between 0 and 1",
                    c.id
                ));
            }
            if c.keep_days.is_some_and(|d| d < 1) {
                return Err(format!("camera {}: keep_days must be at least 1", c.id));
            }
            if let Some(h) = &c.record_hours
                && !h.trim().is_empty()
                && Hours::parse(h).is_none()
            {
                return Err(format!(
                    "camera {}: record_hours {h:?} should look like \"18:00-08:00\"",
                    c.id
                ));
            }
        }
        let per_second = self.tv.pictures_per_second;
        if per_second != 0.0 && !(0.1..=10.0).contains(&per_second) {
            return Err("[tv] pictures_per_second must be 0, or between 0.1 and 10".into());
        }
        if !(240..=2160).contains(&self.tv.height) {
            return Err("[tv] height must be between 240 and 2160".into());
        }
        if self.retention.keep_days < 1 {
            return Err("retention.keep_days must be at least 1".into());
        }
        let a = &self.alerts;
        if !a.summary_time.trim().is_empty()
            && crate::summary::parse_time(&a.summary_time).is_none()
        {
            return Err(format!(
                "alerts.summary_time {:?} should look like \"07:00\", or \"\" for none",
                a.summary_time
            ));
        }
        if !a.motion_hours.trim().is_empty() && Hours::parse(&a.motion_hours).is_none() {
            return Err(format!(
                "alerts.motion_hours {:?} should look like \"22:00-06:00\"",
                a.motion_hours
            ));
        }
        if let Some(n) = &a.ntfy
            && !(n.url.starts_with("https://") || n.url.starts_with("http://"))
        {
            return Err("alerts.ntfy.url must start with https://".into());
        }
        if let Some(t) = &a.telegram
            && (t.bot_token.trim().is_empty() || t.chat_id.trim().is_empty())
        {
            return Err("alerts.telegram needs both bot_token and chat_id".into());
        }
        if self.backup.enabled && self.backup.remote.trim().is_empty() {
            return Err(
                "backup is enabled but backup.remote is empty (e.g. \"gdrive:LocalSecureCam\")"
                    .into(),
            );
        }
        if !self.detection.hours.trim().is_empty() && Hours::parse(&self.detection.hours).is_none()
        {
            return Err(format!(
                "detection.hours {:?} should look like \"18:00-06:00\"",
                self.detection.hours
            ));
        }
        if !(0.05..=0.99).contains(&self.detection.min_score) {
            return Err("detection.min_score should be between 0.05 and 0.99".into());
        }
        if !self.backup.hours.trim().is_empty() && Hours::parse(&self.backup.hours).is_none() {
            return Err(format!(
                "backup.hours {:?} should look like \"18:00-06:00\"",
                self.backup.hours
            ));
        }
        if self.backup.remote.starts_with('-') || self.backup.bandwidth_limit.starts_with('-') {
            return Err("backup.remote and backup.bandwidth_limit can't start with '-'".into());
        }
        if self.export.max_minutes == 0 {
            return Err("export.max_minutes must be at least 1".into());
        }
        if a.enabled && a.telegram.is_none() && a.ntfy.is_none() && a.fcm.is_none() {
            return Err(
                "alerts are enabled but none of [alerts.telegram], [alerts.ntfy] or [alerts.fcm] is set"
                    .into(),
            );
        }
        Ok(())
    }
}

/// Camera ids end up in file paths, so keep them to a safe set of characters.
pub fn is_safe_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 32
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// Replaces each `${NAME}` with the variable's value. A missing variable is
/// an error, so a typo doesn't silently leave a camera without its password.
fn expand(s: &str, lookup: &dyn Fn(&str) -> Option<String>) -> Result<String, String> {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find("${") {
        out.push_str(&rest[..i]);
        let after = &rest[i + 2..];
        let end = after
            .find('}')
            .ok_or_else(|| format!("unclosed ${{ in config value starting {:?}", &rest[i..]))?;
        let name = &after[..end];
        if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return Err(format!("bad variable name ${{{name}}} in config"));
        }
        let val = lookup(name).ok_or_else(|| {
            format!("config uses ${{{name}}} but that environment variable isn't set (check the env file)")
        })?;
        out.push_str(&val);
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

/// True for a URL like rtsp://user:pass@host.
pub fn has_password(url: &str) -> bool {
    url.split_once("://")
        .and_then(|(_, rest)| rest.split('/').next())
        .and_then(|auth| auth.rsplit_once('@'))
        .is_some_and(|(userinfo, _)| userinfo.contains(':'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(name: &str) -> Option<String> {
        match name {
            "CAM_PASS" => Some("s3cr3t".into()),
            _ => None,
        }
    }

    #[test]
    fn expands_variables() {
        assert_eq!(
            expand("rtsp://admin:${CAM_PASS}@10.0.0.2/", &env).unwrap(),
            "rtsp://admin:s3cr3t@10.0.0.2/"
        );
        assert_eq!(expand("no vars $HOME", &env).unwrap(), "no vars $HOME");
        assert!(expand("${MISSING}", &env).unwrap_err().contains("MISSING"));
        assert!(expand("${CAM_PASS", &env).is_err());
        assert!(expand("${A-B}", &env).is_err());
    }

    #[test]
    fn hours_cross_midnight() {
        let h = Hours::parse("22:00-06:00").unwrap();
        let t = |s| chrono::NaiveTime::parse_from_str(s, "%H:%M").unwrap();
        assert!(h.contains(t("23:30")));
        assert!(h.contains(t("05:59")));
        assert!(!h.contains(t("06:00")));
        assert!(!h.contains(t("12:00")));
        let day = Hours::parse("09:00-17:30").unwrap();
        assert!(day.contains(t("12:00")));
        assert!(!day.contains(t("18:00")));
        assert!(Hours::parse("9pm-6am").is_none());
    }

    #[test]
    fn detects_passwords() {
        assert!(has_password("rtsp://admin:x@10.0.0.2:554/"));
        assert!(!has_password("rtsp://10.0.0.2:554/"));
        assert!(!has_password("rtsp://10.0.0.2/path@x"));
    }

    #[test]
    fn example_config_is_valid() {
        let text = include_str!("../config.example.toml");
        let mut cfg: Config = toml::from_str(text).unwrap();
        cfg.expand_env(&|_| Some("x".into())).unwrap();
        cfg.validate().unwrap();
        assert_eq!(cfg.cameras.len(), 2);
    }

    #[test]
    fn phone_app_alone_is_enough_for_alerts() {
        let top = "recordings_dir = \"/tmp/rec\"\n";
        let base = "[[cameras]]\nid = \"c1\"\nurl = \"rtsp://10.0.0.2/\"\n";
        let off: Config =
            toml::from_str(&format!("{top}[alerts]\nenabled = true\n{base}")).unwrap();
        assert!(off.validate().unwrap_err().contains("[alerts.fcm]"));
        let fcm: Config = toml::from_str(&format!(
            "{top}[alerts]\nenabled = true\n[alerts.fcm]\nservice_account = \"/x.json\"\n{base}"
        ))
        .unwrap();
        fcm.validate().unwrap();
    }

    #[test]
    fn home_phones_must_be_addresses() {
        let top = "recordings_dir = \"/tmp/rec\"\n";
        let base = "[[cameras]]\nid = \"c1\"\nurl = \"rtsp://10.0.0.2/\"\n";
        let ok: Config = toml::from_str(&format!(
            "{top}[home]\nphones = [\"192.168.31.50\"]\n{base}"
        ))
        .unwrap();
        ok.validate().unwrap();
        assert_eq!(ok.home.away_after_minutes, 10);
        let bad: Config =
            toml::from_str(&format!("{top}[home]\nphones = [\"my phone\"]\n{base}")).unwrap();
        assert!(bad.validate().unwrap_err().contains("[home]"));
    }
}
