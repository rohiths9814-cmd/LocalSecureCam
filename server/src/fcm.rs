//! Push notifications to the LocalSecureCam phone app through Firebase Cloud
//! Messaging (HTTP v1). The Pi signs in to Google with a service account key,
//! then sends a small data message to each phone that registered. The app
//! builds the notification itself, so the picture can come from the Pi.

use base64::Engine;
use ring::rand::SystemRandom;
use ring::signature::{RSA_PKCS1_SHA256, RsaKeyPair};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const SCOPE: &str = "https://www.googleapis.com/auth/firebase.messaging";
const MAX_PHONES: usize = 20;

#[derive(Deserialize)]
struct ServiceAccount {
    project_id: String,
    client_email: String,
    private_key: String,
    #[serde(default = "default_token_uri")]
    token_uri: String,
}

fn default_token_uri() -> String {
    "https://oauth2.googleapis.com/token".into()
}

pub struct Fcm {
    project_id: String,
    client_email: String,
    token_uri: String,
    send_url: String,
    key: RsaKeyPair,
    access: tokio::sync::Mutex<Option<(String, Instant)>>,
}

/// What a push carries. All values are strings, as FCM requires.
pub type Data = BTreeMap<&'static str, String>;

pub enum PushError {
    /// This phone's token is no longer valid; forget it.
    Gone,
    Other(String),
}

fn b64url(bytes: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

/// The DER bytes inside a "-----BEGIN PRIVATE KEY-----" block.
fn pem_to_der(pem: &str) -> Option<Vec<u8>> {
    let body: String = pem
        .lines()
        .map(str::trim)
        .filter(|l| !l.starts_with("-----"))
        .collect();
    base64::engine::general_purpose::STANDARD.decode(body).ok()
}

impl Fcm {
    pub fn load(path: &Path) -> Result<Fcm, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("can't read the Firebase key {}: {e}", path.display()))?;
        Self::from_json(&text, None).map_err(|e| format!("the Firebase key {} {e}", path.display()))
    }

    /// `api_base` replaces https://fcm.googleapis.com (for tests).
    fn from_json(text: &str, api_base: Option<&str>) -> Result<Fcm, String> {
        let sa: ServiceAccount =
            serde_json::from_str(text).map_err(|e| format!("isn't a service account key ({e})"))?;
        let der = pem_to_der(&sa.private_key).ok_or("has an unreadable private_key")?;
        let key =
            RsaKeyPair::from_pkcs8(&der).map_err(|e| format!("has a bad private_key ({e})"))?;
        if sa.project_id.is_empty()
            || !sa
                .project_id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-')
        {
            return Err("has an odd project_id".into());
        }
        let base = api_base.unwrap_or("https://fcm.googleapis.com");
        Ok(Fcm {
            send_url: format!("{base}/v1/projects/{}/messages:send", sa.project_id),
            project_id: sa.project_id,
            client_email: sa.client_email,
            token_uri: sa.token_uri,
            key,
            access: tokio::sync::Mutex::new(None),
        })
    }

    pub fn project(&self) -> &str {
        &self.project_id
    }

    /// A signed request for an access token (a JWT, RS256).
    fn assertion(&self) -> Result<String, String> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let header = b64url(br#"{"alg":"RS256","typ":"JWT"}"#);
        let claims = serde_json::json!({
            "iss": self.client_email,
            "scope": SCOPE,
            "aud": self.token_uri,
            "iat": now,
            "exp": now + 3600,
        });
        let unsigned = format!("{header}.{}", b64url(claims.to_string().as_bytes()));
        let mut sig = vec![0u8; self.key.public().modulus_len()];
        self.key
            .sign(
                &RSA_PKCS1_SHA256,
                &SystemRandom::new(),
                unsigned.as_bytes(),
                &mut sig,
            )
            .map_err(|_| "couldn't sign the Google sign-in".to_string())?;
        Ok(format!("{unsigned}.{}", b64url(&sig)))
    }

    /// A Google access token, reused until a few minutes before it expires.
    async fn access_token(&self, client: &reqwest::Client, fresh: bool) -> Result<String, String> {
        let mut cached = self.access.lock().await;
        if !fresh
            && let Some((tok, until)) = cached.as_ref()
            && Instant::now() < *until
        {
            return Ok(tok.clone());
        }
        // The JWT is base64url and dots only, so it needs no escaping.
        let body = format!(
            "grant_type=urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Ajwt-bearer&assertion={}",
            self.assertion()?
        );
        let resp = client
            .post(&self.token_uri)
            .header("Content-Type", "application/x-www-form-urlencoded")
            .body(body)
            .send()
            .await
            .map_err(|e| format!("Google sign-in failed ({})", e.without_url()))?;
        let status = resp.status();
        let v: serde_json::Value = resp.json().await.unwrap_or_default();
        let Some(tok) = v.get("access_token").and_then(|t| t.as_str()) else {
            let why = v
                .get("error_description")
                .or_else(|| v.get("error"))
                .and_then(|d| d.as_str())
                .unwrap_or("no access token");
            return Err(format!("Google sign-in said {status}: {why}"));
        };
        let life = v.get("expires_in").and_then(|e| e.as_u64()).unwrap_or(3600);
        let until = Instant::now() + Duration::from_secs(life.saturating_sub(300).max(60));
        *cached = Some((tok.to_string(), until));
        Ok(tok.to_string())
    }

    /// Sends one data message to one phone.
    pub async fn send(
        &self,
        client: &reqwest::Client,
        phone: &str,
        data: &Data,
        urgent: bool,
    ) -> Result<(), PushError> {
        let body = serde_json::json!({
            "message": {
                "token": phone,
                "data": data,
                "android": {
                    "priority": if urgent { "HIGH" } else { "NORMAL" },
                    "ttl": "3600s",
                },
            }
        });
        for attempt in 0..2 {
            let tok = self
                .access_token(client, attempt > 0)
                .await
                .map_err(PushError::Other)?;
            let resp = client
                .post(&self.send_url)
                .bearer_auth(&tok)
                .json(&body)
                .send()
                .await
                .map_err(|e| PushError::Other(format!("Firebase failed ({})", e.without_url())))?;
            let status = resp.status();
            if status.is_success() {
                return Ok(());
            }
            let text = resp.text().await.unwrap_or_default();
            if status.as_u16() == 401 && attempt == 0 {
                continue; // the access token went stale; sign in again
            }
            if status.as_u16() == 404 || text.contains("UNREGISTERED") {
                return Err(PushError::Gone);
            }
            let why = serde_json::from_str::<serde_json::Value>(&text)
                .ok()
                .and_then(|v| v.pointer("/error/message")?.as_str().map(String::from))
                .unwrap_or_default();
            if status.as_u16() == 400 && why.to_lowercase().contains("registration token") {
                return Err(PushError::Gone);
            }
            return Err(PushError::Other(format!(
                "Firebase said {status}{}",
                if why.is_empty() {
                    String::new()
                } else {
                    format!(": {}", why.chars().take(200).collect::<String>())
                }
            )));
        }
        Err(PushError::Other("Firebase refused the sign-in".into()))
    }
}

// ---------------- phones that asked for app alerts ----------------

#[derive(Clone, Serialize, Deserialize)]
struct Phone {
    token: String,
    user: String,
    added: chrono::NaiveDateTime,
}

/// What push_tokens.json holds. `key` changes when the password does.
#[derive(Serialize, Deserialize)]
struct SavedPhones {
    key: String,
    phones: Vec<Phone>,
}

/// The app's push tokens, saved in the state folder. They belong to the
/// password they were registered with: after a password change, a phone only
/// gets alerts again once someone signs in on it.
pub struct Phones {
    path: PathBuf,
    /// None when run from the command line, which changes nothing.
    key: Option<String>,
    list: Mutex<Vec<Phone>>,
}

/// FCM tokens are long base64url-ish strings with a colon.
pub fn valid_token(t: &str) -> bool {
    (20..=4096).contains(&t.len())
        && t.bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b':' | b'_' | b'-' | b'.'))
}

impl Phones {
    /// `key` is [`crate::auth::Auth::password_key`]; None takes the list as it is.
    pub fn load(path: PathBuf, key: Option<&str>) -> Phones {
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        let saved = serde_json::from_str::<SavedPhones>(&text).ok();
        // Older files are just the list, with no key: keep those phones.
        let old = || serde_json::from_str::<Vec<Phone>>(&text).ok();
        let (list, changed) = match (saved, key) {
            (Some(s), Some(k)) if s.key != k => {
                if !s.phones.is_empty() {
                    tracing::info!(
                        "the password changed, so {} phone(s) get no app alerts until they sign in again",
                        s.phones.len()
                    );
                }
                (Vec::new(), true)
            }
            (Some(s), _) => (s.phones, false),
            (None, _) => match old() {
                Some(l) => (l, true),
                None => (Vec::new(), false),
            },
        };
        let p = Phones {
            path,
            key: key.map(String::from),
            list: Mutex::new(list),
        };
        if changed && let Err(e) = p.save(&p.list.lock().unwrap()) {
            tracing::warn!("couldn't save the list of phones: {e}");
        }
        p
    }

    pub fn tokens(&self) -> Vec<String> {
        self.list
            .lock()
            .unwrap()
            .iter()
            .map(|p| p.token.clone())
            .collect()
    }

    pub fn count(&self) -> usize {
        self.list.lock().unwrap().len()
    }

    pub fn add(&self, token: &str, user: &str) -> std::io::Result<()> {
        let mut list = self.list.lock().unwrap();
        list.retain(|p| p.token != token);
        list.push(Phone {
            token: token.to_string(),
            user: user.to_string(),
            added: crate::camera::now(),
        });
        let extra = list.len().saturating_sub(MAX_PHONES);
        list.drain(..extra);
        self.save(&list)
    }

    pub fn remove(&self, token: &str) -> std::io::Result<bool> {
        let mut list = self.list.lock().unwrap();
        let before = list.len();
        list.retain(|p| p.token != token);
        if list.len() == before {
            return Ok(false);
        }
        self.save(&list).map(|_| true)
    }

    fn save(&self, list: &[Phone]) -> std::io::Result<()> {
        let Some(key) = &self.key else {
            return Ok(());
        };
        let saved = SavedPhones {
            key: key.clone(),
            phones: list.to_vec(),
        };
        crate::auth::write_private(&self.path, serde_json::to_string(&saved)?.as_bytes())
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::sync::Arc;

    /// A service account with a throwaway key made by openssl, or None
    /// when openssl isn't installed (then the test is skipped).
    pub fn test_key_json(token_uri: &str) -> Option<String> {
        let out = std::process::Command::new("openssl")
            .args([
                "genpkey",
                "-algorithm",
                "RSA",
                "-pkeyopt",
                "rsa_keygen_bits:2048",
            ])
            .output()
            .ok()
            .filter(|o| o.status.success())?;
        let pem = String::from_utf8(out.stdout).ok()?;
        let json = serde_json::json!({
            "type": "service_account",
            "project_id": "lsc-test",
            "client_email": "lsc@lsc-test.iam.gserviceaccount.com",
            "private_key": pem,
            "token_uri": token_uri,
        });
        Some(json.to_string())
    }

    #[test]
    fn reads_key_and_signs() {
        let Some(key) = test_key_json("https://oauth2.googleapis.com/token") else {
            return;
        };
        let f = Fcm::from_json(&key, None).unwrap();
        assert_eq!(f.project(), "lsc-test");
        assert!(f.send_url.ends_with("/v1/projects/lsc-test/messages:send"));
        let jwt = f.assertion().unwrap();
        assert_eq!(jwt.split('.').count(), 3);
        assert!(Fcm::from_json("{}", None).is_err());
    }

    /// Signs in and sends through a stand-in for Google, including a
    /// phone that is gone and a stale access token.
    #[tokio::test]
    async fn sends_through_firebase() {
        use axum::routing::post;
        use std::sync::atomic::{AtomicUsize, Ordering};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let Some(key) = test_key_json(&format!("{base}/token")) else {
            return;
        };
        let sign_ins = Arc::new(AtomicUsize::new(0));
        let got = Arc::new(Mutex::new(Vec::<serde_json::Value>::new()));
        let (s2, g2) = (sign_ins.clone(), got.clone());
        let app = axum::Router::new()
            .route(
                "/token",
                post(move |body: String| {
                    let n = s2.fetch_add(1, Ordering::SeqCst);
                    async move {
                        assert!(body.starts_with("grant_type=urn%3Aietf"));
                        axum::Json(serde_json::json!({
                            "access_token": format!("tok{n}"),
                            "expires_in": 3600,
                        }))
                    }
                }),
            )
            .route(
                "/v1/projects/lsc-test/messages:send",
                post(
                    move |headers: axum::http::HeaderMap, axum::Json(v): axum::Json<serde_json::Value>| {
                        let g = g2.clone();
                        async move {
                            let auth = headers["authorization"].to_str().unwrap().to_string();
                            let phone = v["message"]["token"].as_str().unwrap().to_string();
                            if auth == "Bearer tok0" {
                                return (axum::http::StatusCode::UNAUTHORIZED, String::new());
                            }
                            if phone == "gone-phone" {
                                return (
                                    axum::http::StatusCode::NOT_FOUND,
                                    r#"{"error":{"status":"NOT_FOUND","details":[{"errorCode":"UNREGISTERED"}]}}"#.into(),
                                );
                            }
                            g.lock().unwrap().push(v);
                            (axum::http::StatusCode::OK, "{}".into())
                        }
                    },
                ),
            );
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let f = Fcm::from_json(&key, Some(&base)).unwrap();
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let mut data = Data::new();
        data.insert("title", "Person: Gate".into());
        assert!(f.send(&client, "phone-1", &data, true).await.is_ok());
        assert!(matches!(
            f.send(&client, "gone-phone", &data, true).await,
            Err(PushError::Gone)
        ));
        assert!(f.send(&client, "phone-1", &data, false).await.is_ok());
        // One stale token, one fresh sign-in, then the token is reused.
        assert_eq!(sign_ins.load(Ordering::SeqCst), 2);
        let got = got.lock().unwrap();
        assert_eq!(got.len(), 2);
        assert_eq!(got[0]["message"]["data"]["title"], "Person: Gate");
        assert_eq!(got[0]["message"]["android"]["priority"], "HIGH");
        assert_eq!(got[1]["message"]["android"]["priority"], "NORMAL");
    }

    #[test]
    fn tokens() {
        assert!(valid_token("dQw4w9WgXcQ:APA91bH-abc_DEF.123456789"));
        assert!(!valid_token("short"));
        assert!(!valid_token("has space in it, which is not allowed here"));
        let dir = std::env::temp_dir().join(format!("lsc-phones-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("push.json");
        let count = |key| Phones::load(file.clone(), key).count();
        // A file from an older version: its phones are kept.
        std::fs::write(
            &file,
            r#"[{"token":"token-old-xxxxxxxxxxxxxxxx","user":"admin","added":"2026-12-14T19:06:39"}]"#,
        )
        .unwrap();
        let p = Phones::load(file.clone(), Some("password one"));
        assert_eq!(p.count(), 1);
        p.add("token-one-xxxxxxxxxxxxxxxx", "admin").unwrap();
        p.add("token-one-xxxxxxxxxxxxxxxx", "admin").unwrap();
        assert_eq!(count(Some("password one")), 2);
        assert!(p.remove("token-old-xxxxxxxxxxxxxxxx").unwrap());
        // The command line looks, but changes nothing.
        assert_eq!(count(None), 1);
        assert_eq!(count(Some("password one")), 1);
        // A new password cuts off every phone, for good.
        assert_eq!(count(Some("password two")), 0);
        assert_eq!(count(Some("password one")), 0);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
