//! Login: one admin account, Argon2 password hash, a per-session CSRF token,
//! and lockout after repeated failed logins. Sessions are also saved to the
//! state folder (as hashes of their tokens), so a restart doesn't sign anyone
//! out. Changing the username or password signs everyone out.

use crate::config::AuthConfig;
use argon2::Argon2;
use argon2::password_hash::{PasswordHasher, PasswordVerifier, phc::PasswordHash};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use subtle::ConstantTimeEq;

pub const COOKIE: &str = "lsc_session";
/// How many days a TV stays signed in.
const TV_DAYS: u64 = 180;

#[derive(Clone, Serialize, Deserialize)]
pub struct Session {
    pub username: String,
    pub csrf: String,
    /// A TV's sign-in: it may only watch (see web.rs).
    #[serde(default)]
    pub view_only: bool,
    /// Unix time in seconds.
    expires: u64,
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn sha_hex(s: &str) -> String {
    Sha256::digest(s.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// What goes in sessions.json. `key` changes when the password does.
#[derive(Serialize, Deserialize, Default)]
struct SavedSessions {
    key: String,
    /// Keyed by the SHA-256 of the session token, never the token itself.
    sessions: HashMap<String, Session>,
}

struct Failures {
    count: u32,
    first: Instant,
    locked_until: Option<Instant>,
}

pub struct Auth {
    cfg: AuthConfig,
    password_hash: String,
    /// Ties saved sessions to this username and password.
    store_key: String,
    /// Keyed by the SHA-256 of the session token.
    sessions: Mutex<HashMap<String, Session>>,
    store: Option<PathBuf>,
    failures: Mutex<HashMap<IpAddr, Failures>>,
    /// Password checks use ~19 MB of RAM each, so only two run at once.
    pub verify_slots: tokio::sync::Semaphore,
}

pub fn random_token() -> String {
    let mut b = [0u8; 32];
    rand::fill(&mut b);
    URL_SAFE_NO_PAD.encode(b)
}

pub fn hash_password(password: &str) -> Result<String, String> {
    Argon2::default()
        .hash_password(password.as_bytes())
        .map(|h| h.to_string())
        .map_err(|e| e.to_string())
}

fn valid_hash(h: &str) -> bool {
    PasswordHash::new(h).is_ok()
}

impl Auth {
    /// Picks the password from, in order: LSC_PASSWORD_HASH, the config's
    /// password_hash, LSC_PASSWORD. With none of those, a random password is
    /// made for this run and printed to the log.
    pub fn new(cfg: AuthConfig) -> Auth {
        let env_hash = std::env::var("LSC_PASSWORD_HASH")
            .ok()
            .filter(|s| !s.is_empty());
        let env_plain = std::env::var("LSC_PASSWORD").ok().filter(|s| !s.is_empty());

        // `secret` stays the same across restarts while the password does
        // (a plain LSC_PASSWORD gets a new salt each run), so saved sessions
        // last until the password changes.
        let (password_hash, secret) = match (env_hash.or(cfg.password_hash.clone()), env_plain) {
            (Some(h), _) if valid_hash(&h) => (h.clone(), h),
            (Some(_), _) => {
                tracing::error!(
                    "the password hash is not valid; using a temporary password instead"
                );
                let h = temporary_password(&cfg.username);
                (h.clone(), h)
            }
            (None, Some(p)) => (hash_password(&p).expect("hashing password"), p),
            (None, None) => {
                let h = temporary_password(&cfg.username);
                (h.clone(), h)
            }
        };
        let store_key = sha_hex(&format!("{}\n{}", cfg.username, secret));

        Auth {
            cfg,
            password_hash,
            store_key,
            sessions: Mutex::new(HashMap::new()),
            store: None,
            failures: Mutex::new(HashMap::new()),
            verify_slots: tokio::sync::Semaphore::new(2),
        }
    }

    /// Like `new`, but keeps sessions in `path` so they survive restarts.
    pub fn with_store(cfg: AuthConfig, path: PathBuf) -> Auth {
        let mut a = Auth::new(cfg);
        let saved: SavedSessions = std::fs::read_to_string(&path)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        if saved.key == a.store_key {
            let now = unix_now();
            let kept: HashMap<_, _> = saved
                .sessions
                .into_iter()
                .filter(|(_, s)| s.expires > now && s.username == a.cfg.username)
                .collect();
            if !kept.is_empty() {
                tracing::info!(
                    "kept {} signed-in session(s) from before the restart",
                    kept.len()
                );
            }
            *a.sessions.get_mut().unwrap() = kept;
        }
        a.store = Some(path);
        a
    }

    fn save(&self, sessions: &HashMap<String, Session>) {
        let Some(path) = &self.store else { return };
        let saved = SavedSessions {
            key: self.store_key.clone(),
            sessions: sessions.clone(),
        };
        if let Err(e) = write_private(path, &serde_json::to_vec(&saved).unwrap_or_default()) {
            tracing::warn!("couldn't save sessions to {}: {e}", path.display());
        }
    }

    pub fn secure_cookies(&self) -> bool {
        self.cfg.secure_cookies
    }

    /// Changes when the username or password does. Whatever belongs to a
    /// sign-in, like the phones that get alerts, is kept with this key.
    pub fn password_key(&self) -> &str {
        &self.store_key
    }

    /// How long a sign-in lasts. A TV's lasts longer, since it can only watch
    /// and typing a password with a remote is slow.
    pub fn session_max_age(&self, view_only: bool) -> Duration {
        let days = self.cfg.session_days.max(1) as u64;
        Duration::from_secs(86_400 * if view_only { days.max(TV_DAYS) } else { days })
    }

    /// Checks a username and password. Slow on purpose (Argon2), so call it
    /// from a blocking thread. The hash is checked even for a wrong username
    /// so both take the same time.
    pub fn verify(&self, username: &str, password: &str) -> bool {
        let user_ok: bool = username
            .as_bytes()
            .ct_eq(self.cfg.username.as_bytes())
            .into();
        let pass_ok = PasswordHash::new(&self.password_hash)
            .map(|h| {
                Argon2::default()
                    .verify_password(password.as_bytes(), &h)
                    .is_ok()
            })
            .unwrap_or(false);
        user_ok & pass_ok
    }

    pub fn create_session(&self, view_only: bool) -> (String, Session) {
        let token = random_token();
        let session = Session {
            username: self.cfg.username.clone(),
            csrf: random_token(),
            view_only,
            expires: unix_now() + self.session_max_age(view_only).as_secs(),
        };
        let mut sessions = self.sessions.lock().unwrap();
        let now = unix_now();
        sessions.retain(|_, s| s.expires > now);
        sessions.insert(sha_hex(&token), session.clone());
        self.save(&sessions);
        (token, session)
    }

    pub fn session(&self, token: &str) -> Option<Session> {
        let key = sha_hex(token);
        let mut sessions = self.sessions.lock().unwrap();
        match sessions.get(&key) {
            Some(s) if s.expires > unix_now() => Some(s.clone()),
            Some(_) => {
                sessions.remove(&key);
                self.save(&sessions);
                None
            }
            None => None,
        }
    }

    pub fn end_session(&self, token: &str) {
        let mut sessions = self.sessions.lock().unwrap();
        if sessions.remove(&sha_hex(token)).is_some() {
            self.save(&sessions);
        }
    }

    fn lockout(&self) -> Duration {
        Duration::from_secs(self.cfg.lockout_minutes.max(1) as u64 * 60)
    }

    #[cfg(test)]
    fn is_locked(&self, ip: IpAddr) -> bool {
        let f = self.failures.lock().unwrap();
        f.get(&ip)
            .and_then(|x| x.locked_until)
            .is_some_and(|t| t > Instant::now())
    }

    /// Starts a login attempt. False means this address is locked out, or
    /// already has as many guesses being checked as it's allowed.
    ///
    /// The attempt counts as a failure from here on, until
    /// [`Auth::login_succeeded`] clears it. Counting only after the password
    /// check would let an address send hundreds of guesses at once and have
    /// every one checked before the first failure is noted.
    pub fn begin_login(&self, ip: IpAddr) -> bool {
        let lockout = self.lockout();
        let now = Instant::now();
        let mut map = self.failures.lock().unwrap();
        if map.len() > 10_000 {
            map.retain(|_, f| {
                now.duration_since(f.first) < lockout || f.locked_until.is_some_and(|t| t > now)
            });
        }
        let f = map.entry(ip).or_insert(Failures {
            count: 0,
            first: now,
            locked_until: None,
        });
        if f.locked_until.is_some_and(|t| t > now) {
            return false;
        }
        if now.duration_since(f.first) > lockout {
            *f = Failures {
                count: 0,
                first: now,
                locked_until: None,
            };
        }
        if f.count >= self.cfg.max_failed_logins.max(1) {
            return false;
        }
        f.count += 1;
        true
    }

    /// Notes that an attempt [`Auth::begin_login`] let through had the wrong
    /// password. Returns true if the address is now locked out.
    pub fn login_failed(&self, ip: IpAddr) -> bool {
        let lockout = self.lockout();
        let now = Instant::now();
        let mut map = self.failures.lock().unwrap();
        // Gone if another attempt from this address got in meanwhile.
        let Some(f) = map.get_mut(&ip) else {
            return false;
        };
        if f.count < self.cfg.max_failed_logins.max(1) {
            return false;
        }
        if f.locked_until.is_none_or(|t| t <= now) {
            f.locked_until = Some(now + lockout);
            tracing::warn!(
                "login: {ip} locked out for {} minutes after {} failed attempts",
                lockout.as_secs() / 60,
                f.count
            );
        }
        true
    }

    pub fn login_succeeded(&self, ip: IpAddr) {
        self.failures.lock().unwrap().remove(&ip);
    }
}

fn temporary_password(username: &str) -> String {
    let pw = random_token()[..16].to_string();
    tracing::warn!(
        "No password is set. Temporary login for this run: user \"{username}\", password \"{pw}\". \
         Set a permanent one with `localsecurecam hash-password` (see README)."
    );
    hash_password(&pw).expect("hashing password")
}

/// Writes a file only its owner can read, replacing it in one step.
pub(crate) fn write_private(path: &Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("tmp");
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)?;
    f.write_all(data)?;
    f.sync_all()?;
    std::fs::rename(&tmp, path)
}

/// Constant-time comparison for tokens.
pub fn tokens_match(a: &str, b: &str) -> bool {
    a.as_bytes().ct_eq(b.as_bytes()).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn auth() -> Auth {
        let cfg = AuthConfig {
            password_hash: Some(hash_password("correct horse").unwrap()),
            max_failed_logins: 3,
            ..AuthConfig::default()
        };
        Auth::new(cfg)
    }

    #[test]
    fn checks_password_and_user() {
        let a = auth();
        assert!(a.verify("admin", "correct horse"));
        assert!(!a.verify("admin", "wrong"));
        assert!(!a.verify("root", "correct horse"));
    }

    #[test]
    fn locks_out_after_failures() {
        let a = auth();
        let ip: IpAddr = "192.168.1.50".parse().unwrap();
        for last in [false, false, true] {
            assert!(a.begin_login(ip));
            assert_eq!(a.login_failed(ip), last);
        }
        assert!(a.is_locked(ip));
        assert!(!a.begin_login(ip));
        let other = "192.168.1.51".parse().unwrap();
        assert!(!a.is_locked(other) && a.begin_login(other));
    }

    #[test]
    fn many_guesses_at_once_count_too() {
        let a = auth();
        let ip: IpAddr = "192.168.1.50".parse().unwrap();
        // Sent together, before any of them has been checked.
        let let_through = (0..60).filter(|_| a.begin_login(ip)).count();
        assert_eq!(let_through, 3);
        for _ in 0..let_through {
            a.login_failed(ip);
        }
        assert!(a.is_locked(ip) && !a.begin_login(ip));
    }

    #[test]
    fn a_right_password_clears_the_count() {
        let a = auth();
        let ip: IpAddr = "192.168.1.50".parse().unwrap();
        for _ in 0..10 {
            assert!(a.begin_login(ip));
            assert!(!a.login_failed(ip));
            assert!(a.begin_login(ip));
            a.login_succeeded(ip);
        }
    }

    #[test]
    fn sessions_work() {
        let a = auth();
        let (token, s) = a.create_session(false);
        assert_eq!(a.session(&token).unwrap().csrf, s.csrf);
        a.end_session(&token);
        assert!(a.session(&token).is_none());
        assert!(a.session("made-up").is_none());
    }

    fn cfg_with(password: &str) -> AuthConfig {
        AuthConfig {
            password_hash: Some(hash_password(password).unwrap()),
            ..AuthConfig::default()
        }
    }

    #[test]
    fn sessions_survive_a_restart() {
        let dir = std::env::temp_dir().join(format!("lsc-auth-{}", random_token()));
        let path = dir.join("sessions.json");
        let cfg = cfg_with("correct horse");

        let a = Auth::with_store(cfg.clone(), path.clone());
        let (token, s) = a.create_session(false);
        let (gone, _) = a.create_session(false);
        a.end_session(&gone);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains(&token), "the token itself must not be saved");

        // Same password: still signed in, with the same CSRF token.
        let b = Auth::with_store(cfg, path.clone());
        assert_eq!(b.session(&token).unwrap().csrf, s.csrf);
        assert!(b.session(&gone).is_none());

        // New password: everyone is signed out.
        let c = Auth::with_store(cfg_with("new password"), path.clone());
        assert!(c.session(&token).is_none());

        std::fs::remove_dir_all(&dir).ok();
    }
}
