//! HTTPS for the dashboard and the phone app, on the same port as before.
//!
//! The Pi makes its own certificate the first time it starts and keeps it in
//! the state folder. No certificate authority vouches for an address on a home
//! network, so browsers show a warning. The phone app does better: at the
//! first sign-in it shows a short security code, which should match the one
//! the Pi prints, and from then on it only talks to that certificate.
//!
//! A plain-HTTP request on the same port is never served. A browser is sent
//! to the https address, and an old copy of the app is told to update.

use rustls::ServerConfig;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use sha2::{Digest, Sha256};
use std::io;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Semaphore, mpsc};
use tokio_rustls::TlsAcceptor;
use tokio_rustls::server::TlsStream;

/// Time a new connection has to finish its handshake.
const HANDSHAKE: Duration = Duration::from_secs(10);
/// Connections that may be mid-handshake at once.
const MAX_HANDSHAKES: usize = 64;
/// Longest plain-HTTP request head that gets an answer.
const MAX_HEAD: usize = 8 * 1024;

// ===================== the Pi's certificate =====================

pub fn identity_path(state_dir: &Path) -> PathBuf {
    state_dir.join("https.pem")
}

/// The short code people compare by eye: the start of the certificate's
/// SHA-256, like "3F2A 91C3 0B7E D4A1 55C0". The app pins the whole hash.
pub fn security_code(cert_der: &[u8]) -> String {
    let hash = Sha256::digest(cert_der);
    hash[..10]
        .chunks(2)
        .map(|c| format!("{:02X}{:02X}", c[0], c[1]))
        .collect::<Vec<_>>()
        .join(" ")
}

/// The code of the certificate already saved in the state folder. It never
/// makes one, so it's safe to run as root from a script.
pub fn saved_code(state_dir: &Path) -> Result<String, String> {
    let path = identity_path(state_dir);
    let pem = std::fs::read(&path).map_err(|e| format!("can't read {}: {e}", path.display()))?;
    let cert = CertificateDer::from_pem_slice(&pem)
        .map_err(|e| format!("{} is damaged: {e}", path.display()))?;
    Ok(security_code(&cert))
}

/// A new key and certificate, as PEM text in one piece.
fn make_identity() -> Result<String, rcgen::Error> {
    let host = std::fs::read_to_string("/proc/sys/kernel/hostname")
        .map(|h| h.trim().to_string())
        .unwrap_or_default();
    let mut names = vec!["localsecurecam".to_string(), "localhost".to_string()];
    let host_ok = !host.is_empty()
        && host.len() <= 63
        && host.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    if host_ok && !names.contains(&host) {
        names.push(format!("{host}.local"));
        names.push(host);
    }
    let mut p = rcgen::CertificateParams::new(names)?;
    p.distinguished_name = rcgen::DistinguishedName::new();
    p.distinguished_name
        .push(rcgen::DnType::CommonName, "LocalSecureCam");
    // Fixed dates: a Pi has no clock until it reaches the internet.
    p.not_before = rcgen::date_time_ymd(2025, 1, 1);
    p.not_after = rcgen::date_time_ymd(2050, 1, 1);
    let key = rcgen::KeyPair::generate()?;
    let cert = p.self_signed(&key)?;
    Ok(format!("{}{}", cert.pem(), key.serialize_pem()))
}

fn server_config(pem: &[u8]) -> Result<(Arc<ServerConfig>, String), String> {
    let cert = CertificateDer::from_pem_slice(pem).map_err(|e| format!("bad certificate: {e}"))?;
    let key = PrivateKeyDer::from_pem_slice(pem).map_err(|e| format!("bad key: {e}"))?;
    let code = security_code(&cert);
    #[allow(deprecated)] // see main(): ring builds quickly on a Pi
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut cfg = ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .with_no_client_auth()
        .with_single_cert(vec![cert], key)
        .map_err(|e| e.to_string())?;
    cfg.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok((Arc::new(cfg), code))
}

/// Loads the Pi's certificate, or makes one the first time. Returns the TLS
/// settings and the security code.
pub fn load_or_make(state_dir: &Path) -> Result<(Arc<ServerConfig>, String), String> {
    let path = identity_path(state_dir);
    match std::fs::read(&path) {
        Ok(pem) => match server_config(&pem) {
            Ok(ok) => return Ok(ok),
            Err(e) => tracing::error!(
                "{} can't be used ({e}); making a new certificate. \
                 The phone app will ask you to check the new security code",
                path.display()
            ),
        },
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        // Don't replace a certificate that's there but can't be read.
        Err(e) => return Err(format!("can't read {}: {e}", path.display())),
    }
    let pem = make_identity().map_err(|e| format!("can't make a certificate: {e}"))?;
    if let Err(e) = crate::auth::write_private(&path, pem.as_bytes()) {
        tracing::warn!(
            "couldn't save the certificate in {}: {e}. It will change at the next restart",
            path.display()
        );
    }
    server_config(pem.as_bytes())
}

// ===================== listening =====================

/// A connection ready for HTTP.
pub enum Io {
    Plain(TcpStream),
    Tls(Box<TlsStream<TcpStream>>),
}

impl AsyncRead for Io {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Io::Plain(s) => Pin::new(s).poll_read(cx, buf),
            Io::Tls(s) => Pin::new(s.as_mut()).poll_read(cx, buf),
        }
    }
}

impl AsyncWrite for Io {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        match self.get_mut() {
            Io::Plain(s) => Pin::new(s).poll_write(cx, buf),
            Io::Tls(s) => Pin::new(s.as_mut()).poll_write(cx, buf),
        }
    }
    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Io::Plain(s) => Pin::new(s).poll_flush(cx),
            Io::Tls(s) => Pin::new(s.as_mut()).poll_flush(cx),
        }
    }
    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Io::Plain(s) => Pin::new(s).poll_shutdown(cx),
            Io::Tls(s) => Pin::new(s.as_mut()).poll_shutdown(cx),
        }
    }
}

/// Hands finished connections to the web server. Each handshake runs in its
/// own task, so a slow or silent caller can't hold up the others.
pub struct Listener {
    ready: mpsc::Receiver<(Io, SocketAddr)>,
    local: SocketAddr,
}

impl Listener {
    /// Listens on `addr`; `tls` None serves plain HTTP (`https = false`).
    pub async fn bind(addr: &str, tls: Option<Arc<ServerConfig>>) -> io::Result<Listener> {
        let tcp = TcpListener::bind(addr).await?;
        let local = tcp.local_addr()?;
        let (tx, ready) = mpsc::channel(32);
        tokio::spawn(accept_loop(tcp, tls.map(TlsAcceptor::from), tx));
        Ok(Listener { ready, local })
    }
}

impl axum::serve::Listener for Listener {
    type Io = Io;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Io, SocketAddr) {
        match self.ready.recv().await {
            Some(c) => c,
            None => std::future::pending().await, // the accept loop never ends
        }
    }

    fn local_addr(&self) -> io::Result<SocketAddr> {
        Ok(self.local)
    }
}

async fn accept_loop(
    tcp: TcpListener,
    tls: Option<TlsAcceptor>,
    tx: mpsc::Sender<(Io, SocketAddr)>,
) {
    let slots = Arc::new(Semaphore::new(MAX_HANDSHAKES));
    loop {
        // Wait for a free slot first, so extra callers queue in the kernel.
        let Ok(slot) = slots.clone().acquire_owned().await else {
            return;
        };
        let (stream, peer) = match tcp.accept().await {
            Ok(c) => c,
            Err(e) => {
                // Out of file handles, for one: wait instead of spinning.
                tracing::debug!("accept: {e}");
                tokio::time::sleep(Duration::from_millis(500)).await;
                continue;
            }
        };
        let Some(tls) = tls.clone() else {
            if tx.send((Io::Plain(stream), peer)).await.is_err() {
                return;
            }
            continue;
        };
        let tx = tx.clone();
        tokio::spawn(async move {
            let ready = tokio::time::timeout(HANDSHAKE, handshake(tls, stream)).await;
            drop(slot);
            if let Ok(Some(s)) = ready {
                let _ = tx.send((Io::Tls(Box::new(s)), peer)).await;
            }
        });
    }
}

/// Finishes the TLS handshake. A plain-HTTP caller gets an answer that says
/// where to go, and None comes back.
async fn handshake(tls: TlsAcceptor, mut stream: TcpStream) -> Option<TlsStream<TcpStream>> {
    let mut first = [0u8; 1];
    if stream.peek(&mut first).await.ok()? == 0 {
        return None;
    }
    // Every TLS connection starts with a handshake record, type 0x16.
    if first[0] == 0x16 {
        return tls.accept(stream).await.ok();
    }
    let _ = answer_plain_http(&mut stream).await;
    None
}

async fn answer_plain_http(stream: &mut TcpStream) -> io::Result<()> {
    let mut head = Vec::new();
    let mut buf = [0u8; 1024];
    while !head.windows(4).any(|w| w == b"\r\n\r\n") {
        let n = stream.read(&mut buf).await?;
        if n == 0 || head.len() + n > MAX_HEAD {
            return Ok(());
        }
        head.extend_from_slice(&buf[..n]);
    }
    let reply = plain_http_reply(&String::from_utf8_lossy(&head));
    stream.write_all(reply.as_bytes()).await?;
    stream.shutdown().await?;
    // Take in what the caller is still sending, or closing now could wipe
    // out the answer before it has been read.
    let mut left = 64;
    while left > 0 && stream.read(&mut buf).await? > 0 {
        left -= 1;
    }
    Ok(())
}

/// What a plain-HTTP request gets: a message for the app, or the https
/// address for a browser.
fn plain_http_reply(head: &str) -> String {
    let mut lines = head.split("\r\n");
    let target = lines
        .next()
        .and_then(|l| l.split(' ').nth(1))
        .filter(|t| t.starts_with('/') && t.bytes().all(|b| b.is_ascii_graphic()))
        .unwrap_or("/");
    let host = lines
        .filter_map(|l| l.split_once(':'))
        .find(|(k, _)| k.eq_ignore_ascii_case("host"))
        .map(|(_, v)| v.trim())
        .filter(|h| {
            !h.is_empty()
                && h.bytes().all(|b| {
                    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b':' | b'[' | b']')
                })
        });
    match host {
        Some(host) if !target.starts_with("/api/") => format!(
            "HTTP/1.1 308 Permanent Redirect\r\nLocation: https://{host}{target}\r\n\
             Cache-Control: no-store\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        ),
        _ => {
            let body = "{\"error\":\"This recorder now uses an encrypted connection. \
                        Update the LocalSecureCam app, then sign in again.\"}";
            format!(
                "HTTP/1.1 426 Upgrade Required\r\nContent-Type: application/json\r\n\
                 Cache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("lsc-tls-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn keeps_its_certificate() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp("keep");
        assert!(saved_code(&dir).is_err(), "reading never makes one");
        let (_, code) = load_or_make(&dir).unwrap();
        assert_eq!(code.len(), 24);
        assert_eq!(load_or_make(&dir).unwrap().1, code, "same after a restart");
        assert_eq!(saved_code(&dir).unwrap(), code);
        let mode = std::fs::metadata(identity_path(&dir))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600, "only the service may read the key");
        // A damaged file is replaced, and the code changes with it.
        std::fs::write(identity_path(&dir), "junk").unwrap();
        assert_ne!(load_or_make(&dir).unwrap().1, code);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn plain_http_is_sent_on() {
        let r =
            plain_http_reply("GET /static/app.js?x=1 HTTP/1.1\r\nHost: 192.168.31.83:8080\r\n\r\n");
        assert!(r.starts_with("HTTP/1.1 308 "));
        assert!(r.contains("Location: https://192.168.31.83:8080/static/app.js?x=1\r\n"));
        // The old app gets a message it can show.
        let r = plain_http_reply("POST /api/login HTTP/1.1\r\nhost: 192.168.31.83:8080\r\n\r\n");
        assert!(r.starts_with("HTTP/1.1 426 ") && r.contains("Update the LocalSecureCam app"));
        // Nothing odd is copied into the address.
        let r = plain_http_reply("GET / HTTP/1.1\r\nHost: evil/@x\r\n\r\n");
        assert!(!r.contains("evil"));
        assert!(
            plain_http_reply("GET http://x/ HTTP/1.1\r\nHost: a\r\n\r\n")
                .contains("https://a/\r\n")
        );
    }

    #[tokio::test]
    async fn serves_https_only() {
        use axum::extract::ConnectInfo;
        use axum::serve::ListenerExt;
        let dir = temp("serve");
        let (cfg, _) = load_or_make(&dir).unwrap();
        let l = Listener::bind("127.0.0.1:0", Some(cfg)).await.unwrap();
        let addr = l.local;
        let app = axum::Router::new().route(
            "/who",
            axum::routing::get(|ConnectInfo(a): ConnectInfo<SocketAddr>| async move {
                format!("hello {}", a.ip())
            }),
        );
        tokio::spawn(async move {
            axum::serve(
                l.tap_io(|_| {}),
                app.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await
        });

        // A caller that connects and says nothing doesn't block the next one.
        let _silent = TcpStream::connect(addr).await.unwrap();

        let pem = std::fs::read(identity_path(&dir)).unwrap();
        let mut roots = rustls::RootCertStore::empty();
        roots
            .add(CertificateDer::from_pem_slice(&pem).unwrap())
            .unwrap();
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let client = rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
        let tcp = TcpStream::connect(addr).await.unwrap();
        let mut tls = tokio_rustls::TlsConnector::from(Arc::new(client))
            .connect("localsecurecam".try_into().unwrap(), tcp)
            .await
            .unwrap();
        tls.write_all(b"GET /who HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n")
            .await
            .unwrap();
        let mut text = Vec::new();
        let _ = tls.read_to_end(&mut text).await;
        let text = String::from_utf8_lossy(&text);
        assert!(text.ends_with("hello 127.0.0.1"), "{text}");

        let mut plain = TcpStream::connect(addr).await.unwrap();
        plain
            .write_all(b"GET /who HTTP/1.1\r\nHost: pi:8080\r\n\r\n")
            .await
            .unwrap();
        let mut text = String::new();
        plain.read_to_string(&mut text).await.unwrap();
        assert!(text.contains("Location: https://pi:8080/who"), "{text}");
        assert!(!text.contains("hello"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
