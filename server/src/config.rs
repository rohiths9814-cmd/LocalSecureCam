//! Settings, read from a TOML file (see config.example.toml).

use serde::Deserialize;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Address the web server listens on.
    #[serde(default = "default_listen")]
    pub listen: String,
    /// Where footage is stored, e.g. a folder on the mounted pendrive/SSD.
    pub recordings_dir: PathBuf,
    /// If set, nothing is recorded unless this path is a mounted drive.
    /// This stops the app filling the SD card when the pendrive is missing.
    #[serde(default)]
    pub require_mount: Option<PathBuf>,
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
    /// Start recording when the app starts.
    #[serde(default = "yes")]
    pub autostart: bool,
}

impl CameraConfig {
    pub fn display_name(&self) -> &str {
        self.name.as_deref().unwrap_or(&self.id)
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
}

impl Default for RecordingConfig {
    fn default() -> Self {
        Self {
            segment_seconds: 300,
            forced_restart_minutes: 120,
            stall_timeout_seconds: 30,
            reconnect_delay_seconds: 7,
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

fn default_listen() -> String {
    "0.0.0.0:8080".into()
}
fn default_ffmpeg() -> PathBuf {
    PathBuf::from("/usr/bin/ffmpeg")
}
fn yes() -> bool {
    true
}

impl Config {
    pub fn load(path: &Path) -> Result<Config, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("can't read config {}: {e}", path.display()))?;
        let cfg: Config =
            toml::from_str(&text).map_err(|e| format!("bad config {}: {e}", path.display()))?;
        cfg.validate()?;
        Ok(cfg)
    }

    fn validate(&self) -> Result<(), String> {
        if self.cameras.is_empty() {
            return Err("config has no [[cameras]]".into());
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
        }
        if self.recording.segment_seconds < 10 {
            return Err("recording.segment_seconds must be at least 10".into());
        }
        if !(0.0..=1.0).contains(&self.motion.threshold) {
            return Err("motion.threshold must be between 0 and 1".into());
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
