//! Login: one admin account, Argon2 password hash, sessions in memory,
//! a per-session CSRF token, and lockout after repeated failed logins.

use crate::config::AuthConfig;
use argon2::Argon2;
use argon2::password_hash::{PasswordHasher, PasswordVerifier, phc::PasswordHash};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use subtle::ConstantTimeEq;

pub const COOKIE: &str = "lsc_session";

#[derive(Clone)]
pub struct Session {
    pub username: String,
    pub csrf: String,
    expires: Instant,
}

struct Failures {
    count: u32,
    first: Instant,
    locked_until: Option<Instant>,
}

pub struct Auth {
    cfg: AuthConfig,
    password_hash: String,
    sessions: Mutex<HashMap<String, Session>>,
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

        let password_hash = match (env_hash.or(cfg.password_hash.clone()), env_plain) {
            (Some(h), _) if valid_hash(&h) => h,
            (Some(_), _) => {
                tracing::error!(
                    "the password hash is not valid; using a temporary password instead"
                );
                temporary_password(&cfg.username)
            }
            (None, Some(p)) => hash_password(&p).expect("hashing password"),
            (None, None) => temporary_password(&cfg.username),
        };

        Auth {
            cfg,
            password_hash,
            sessions: Mutex::new(HashMap::new()),
            failures: Mutex::new(HashMap::new()),
            verify_slots: tokio::sync::Semaphore::new(2),
        }
    }

    pub fn secure_cookies(&self) -> bool {
        self.cfg.secure_cookies
    }

    pub fn session_max_age(&self) -> Duration {
        Duration::from_secs(self.cfg.session_days.max(1) as u64 * 86_400)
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

    pub fn create_session(&self) -> (String, Session) {
        let token = random_token();
        let session = Session {
            username: self.cfg.username.clone(),
            csrf: random_token(),
            expires: Instant::now() + self.session_max_age(),
        };
        let mut sessions = self.sessions.lock().unwrap();
        let now = Instant::now();
        sessions.retain(|_, s| s.expires > now);
        sessions.insert(token.clone(), session.clone());
        (token, session)
    }

    pub fn session(&self, token: &str) -> Option<Session> {
        let mut sessions = self.sessions.lock().unwrap();
        match sessions.get(token) {
            Some(s) if s.expires > Instant::now() => Some(s.clone()),
            Some(_) => {
                sessions.remove(token);
                None
            }
            None => None,
        }
    }

    pub fn end_session(&self, token: &str) {
        self.sessions.lock().unwrap().remove(token);
    }

    fn lockout(&self) -> Duration {
        Duration::from_secs(self.cfg.lockout_minutes.max(1) as u64 * 60)
    }

    pub fn is_locked(&self, ip: IpAddr) -> bool {
        let f = self.failures.lock().unwrap();
        f.get(&ip)
            .and_then(|x| x.locked_until)
            .is_some_and(|t| t > Instant::now())
    }

    /// Records a failed login. Returns true if the address is now locked out.
    pub fn login_failed(&self, ip: IpAddr) -> bool {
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
        if now.duration_since(f.first) > lockout && f.locked_until.is_none_or(|t| t <= now) {
            *f = Failures {
                count: 0,
                first: now,
                locked_until: None,
            };
        }
        f.count += 1;
        if f.count >= self.cfg.max_failed_logins.max(1) {
            f.locked_until = Some(now + lockout);
            tracing::warn!(
                "login: {ip} locked out for {} minutes after {} failed attempts",
                lockout.as_secs() / 60,
                f.count
            );
            true
        } else {
            false
        }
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
        assert!(!a.login_failed(ip));
        assert!(!a.login_failed(ip));
        assert!(a.login_failed(ip));
        assert!(a.is_locked(ip));
        assert!(!a.is_locked("192.168.1.51".parse().unwrap()));
    }

    #[test]
    fn sessions_work() {
        let a = auth();
        let (token, s) = a.create_session();
        assert_eq!(a.session(&token).unwrap().csrf, s.csrf);
        a.end_session(&token);
        assert!(a.session(&token).is_none());
        assert!(a.session("made-up").is_none());
    }
}
