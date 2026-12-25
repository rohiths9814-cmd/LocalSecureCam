//! Finds a camera again when the home router gives it a new address.
//!
//! While a camera records, the Pi notes its hardware (MAC) address from the
//! kernel's neighbour table (/proc/net/arp). If the camera then can't be
//! reached for a minute, the Pi looks for that hardware address on the home
//! network: first in the table, then by sending one tiny packet to every
//! address in the camera's subnet so the kernel asks who is where. When the
//! camera turns up at a new address, recording, motion, live view and
//! pictures all switch to it, the choice is saved for restarts, and an alert
//! says so. config.toml itself is never changed.

use std::collections::HashMap;
use std::net::{Ipv4Addr, UdpSocket};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::alerts::{Alert, Alerts};
use crate::camera::{Camera, Status};
use crate::config::Config;

/// A camera has to be unreachable this long before the Pi goes looking.
const DOWN_BEFORE_SEARCH: Duration = Duration::from_secs(60);
/// At most one network search per camera in this time.
const SEARCH_EVERY: Duration = Duration::from_secs(300);
/// Time for the kernel to hear back after the search packets.
const ANSWER_WAIT: Duration = Duration::from_secs(4);

/// What the Pi remembers about one camera.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
struct Seen {
    /// The camera's hardware address, e.g. "a4:5e:60:12:34:56".
    mac: String,
    /// Where it was last reached.
    ip: String,
    /// The address in config.toml when this was saved. If the config is
    /// edited to another address, that one wins.
    config_ip: String,
}

pub struct Finder {
    path: PathBuf,
    seen: Mutex<HashMap<String, Seen>>,
    last_search: Mutex<HashMap<String, Instant>>,
}

impl Finder {
    pub fn new(cfg: &Config) -> Arc<Finder> {
        let path = cfg.state_dir().join("camera_addresses.json");
        let seen = std::fs::read_to_string(&path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        Arc::new(Finder {
            path,
            seen: Mutex::new(seen),
            last_search: Mutex::new(HashMap::new()),
        })
    }

    /// At start-up, points each camera at the address it was last found at,
    /// unless config.toml has been changed since.
    pub fn apply_saved(&self, cameras: &[Arc<Camera>]) {
        let seen = self.seen.lock().unwrap();
        for cam in cameras {
            let Some(s) = seen.get(cam.id()) else {
                continue;
            };
            let Some(config_ip) = url_ip(&cam.cfg.url) else {
                continue;
            };
            if s.config_ip == config_ip.to_string() && s.ip != s.config_ip {
                tracing::info!(
                    "[{}] using the address it was last found at, {}",
                    cam.id(),
                    s.ip
                );
                cam.set_host(Some(s.ip.clone()));
            }
        }
    }

    fn save(&self) {
        let seen = self.seen.lock().unwrap().clone();
        let res = (|| -> std::io::Result<()> {
            if let Some(dir) = self.path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            let tmp = self.path.with_extension("json.tmp");
            std::fs::write(&tmp, serde_json::to_string_pretty(&seen)?)?;
            std::fs::rename(&tmp, &self.path)
        })();
        if let Err(e) = res {
            tracing::warn!("couldn't save camera addresses: {e}");
        }
    }

    /// Checks every 30 seconds: learns addresses of cameras that work, and
    /// looks for cameras that have been unreachable for a minute.
    pub async fn run(self: Arc<Self>, cameras: Vec<Arc<Camera>>, alerts: Arc<Alerts>) {
        let mut tick = tokio::time::interval(Duration::from_secs(30));
        loop {
            tick.tick().await;
            for cam in &cameras {
                let Some(config_ip) = url_ip(&cam.cfg.url) else {
                    continue; // a host name, not an address: nothing to follow
                };
                let current: Ipv4Addr =
                    cam.host().and_then(|h| h.parse().ok()).unwrap_or(config_ip);
                if cam.status() == Status::Recording {
                    self.learn(cam, current, config_ip);
                } else if cam.is_wanted()
                    && cam.down_for().is_some_and(|(d, _)| d >= DOWN_BEFORE_SEARCH)
                {
                    let me = self.clone();
                    let (cam, alerts) = (cam.clone(), alerts.clone());
                    // The search waits a few seconds, so each runs on its own.
                    tokio::spawn(async move { me.search(&cam, current, config_ip, &alerts).await });
                }
            }
        }
    }

    fn learn(&self, cam: &Camera, ip: Ipv4Addr, config_ip: Ipv4Addr) {
        let table = read_table();
        let Some(mac) = mac_of(&table, ip) else {
            return; // not in the table yet (or on another network)
        };
        let s = Seen {
            mac,
            ip: ip.to_string(),
            config_ip: config_ip.to_string(),
        };
        let changed = {
            let mut seen = self.seen.lock().unwrap();
            if seen.get(cam.id()) == Some(&s) {
                false
            } else {
                seen.insert(cam.id().to_string(), s);
                true
            }
        };
        if changed {
            self.save();
        }
    }

    async fn search(&self, cam: &Camera, current: Ipv4Addr, config_ip: Ipv4Addr, alerts: &Alerts) {
        let Some(mac) = self
            .seen
            .lock()
            .unwrap()
            .get(cam.id())
            .map(|s| s.mac.clone())
        else {
            return; // never seen working, so its hardware address isn't known
        };
        {
            let mut last = self.last_search.lock().unwrap();
            if last
                .get(cam.id())
                .is_some_and(|t| t.elapsed() < SEARCH_EVERY)
            {
                return;
            }
            last.insert(cam.id().to_string(), Instant::now());
        }
        let mut found = ip_of(&read_table(), &mac).filter(|ip| *ip != current);
        if found.is_none() {
            knock_subnet(current);
            tokio::time::sleep(ANSWER_WAIT).await;
            found = ip_of(&read_table(), &mac).filter(|ip| *ip != current);
        }
        let Some(ip) = found else {
            tracing::info!(
                "[{}] looked for the camera on the network: not found (it may be off)",
                cam.id()
            );
            return;
        };
        let name = cam.cfg.display_name();
        tracing::warn!(
            "[{}] camera found at a new address: {current} -> {ip}",
            cam.id()
        );
        cam.set_host((ip != config_ip).then(|| ip.to_string()));
        if let Some(s) = self.seen.lock().unwrap().get_mut(cam.id()) {
            s.ip = ip.to_string();
            s.config_ip = config_ip.to_string();
        }
        self.save();
        alerts.send(Alert {
            title: format!("Camera found: {name}"),
            body: format!(
                "{name} moved from {current} to {ip} on your network. Recording picks it up again now. \
                 To keep it there for good, give it a fixed address in your router."
            ),
            urgent: false,
            tags: "mag",
            snapshot: None,
            picture: None,
            push: None,
        });
    }
}

/// The IPv4 address in a camera URL such as rtsp://user:pass@192.168.1.20:554/x.
pub fn url_ip(url: &str) -> Option<Ipv4Addr> {
    let (start, end) = host_span(url)?;
    url[start..end].parse().ok()
}

/// The host and video port of an RTSP URL (None for anything else).
pub fn host_port(url: &str) -> Option<(String, u16)> {
    let default = match url.split_once("://")?.0 {
        "rtsp" => 554,
        "rtsps" => 322,
        _ => return None,
    };
    let (start, end) = host_span(url)?;
    let port = url[end..]
        .strip_prefix(':')
        .and_then(|p| p.split(['/', '?', '#']).next())
        .and_then(|p| p.parse().ok())
        .unwrap_or(default);
    Some((url[start..end].to_string(), port))
}

/// The same URL with its host swapped for `host`.
pub fn with_host(url: &str, host: &str) -> String {
    match host_span(url) {
        Some((start, end)) => format!("{}{host}{}", &url[..start], &url[end..]),
        None => url.to_string(),
    }
}

/// Byte range of the host part: after "scheme://" and any "user:pass@", up
/// to the port or path.
fn host_span(url: &str) -> Option<(usize, usize)> {
    let after_scheme = url.find("://")? + 3;
    let authority_end = url[after_scheme..]
        .find(['/', '?', '#'])
        .map_or(url.len(), |i| after_scheme + i);
    let authority = &url[after_scheme..authority_end];
    let host_start = authority
        .rfind('@')
        .map_or(after_scheme, |i| after_scheme + i + 1);
    let host_end = url[host_start..authority_end]
        .find(':')
        .map_or(authority_end, |i| host_start + i);
    (host_end > host_start).then_some((host_start, host_end))
}

fn read_table() -> String {
    std::fs::read_to_string("/proc/net/arp").unwrap_or_default()
}

/// Complete entries of /proc/net/arp: (address, hardware address).
fn entries(table: &str) -> impl Iterator<Item = (Ipv4Addr, String)> + '_ {
    table.lines().skip(1).filter_map(|line| {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 4 {
            return None;
        }
        let flags = u32::from_str_radix(cols[2].trim_start_matches("0x"), 16).ok()?;
        let mac = cols[3].to_ascii_lowercase();
        (flags & 0x2 != 0 && mac != "00:00:00:00:00:00")
            .then(|| Some((cols[0].parse().ok()?, mac)))
            .flatten()
    })
}

fn mac_of(table: &str, ip: Ipv4Addr) -> Option<String> {
    entries(table).find(|(a, _)| *a == ip).map(|(_, m)| m)
}

fn ip_of(table: &str, mac: &str) -> Option<Ipv4Addr> {
    entries(table)
        .find(|(_, m)| m.eq_ignore_ascii_case(mac))
        .map(|(a, _)| a)
}

/// One empty packet to every address in `near`'s /24 network, so the kernel
/// asks each one for its hardware address.
fn knock_subnet(near: Ipv4Addr) {
    let Ok(sock) = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)) else {
        return;
    };
    let [a, b, c, _] = near.octets();
    for d in 1..=254u8 {
        let _ = sock.send_to(&[], (Ipv4Addr::new(a, b, c, d), 9));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swaps_the_host_and_keeps_the_rest() {
        let u = "rtsp://admin:p@ss:w0rd@192.168.31.107:554/stream1?x=1";
        assert_eq!(url_ip(u), Some(Ipv4Addr::new(192, 168, 31, 107)));
        assert_eq!(
            with_host(u, "192.168.31.120"),
            "rtsp://admin:p@ss:w0rd@192.168.31.120:554/stream1?x=1"
        );
        assert_eq!(
            with_host("rtsp://10.0.0.2/live", "10.0.0.9"),
            "rtsp://10.0.0.9/live"
        );
        assert_eq!(url_ip("rtsp://cam.local/live"), None);
        assert_eq!(url_ip("not a url"), None);
    }

    #[test]
    fn reads_host_and_port() {
        let hp = |u| host_port(u).map(|(h, p)| format!("{h} {p}"));
        assert_eq!(
            hp("rtsp://admin:p@ss:w0rd@10.0.0.2:8554/s1?x=1").as_deref(),
            Some("10.0.0.2 8554")
        );
        assert_eq!(hp("rtsp://10.0.0.2/live").as_deref(), Some("10.0.0.2 554"));
        assert_eq!(hp("rtsp://cam.local").as_deref(), Some("cam.local 554"));
        assert_eq!(hp("rtsps://10.0.0.2/").as_deref(), Some("10.0.0.2 322"));
        assert_eq!(hp("http://10.0.0.2/"), None);
        assert_eq!(hp("/tmp/test.mp4"), None);
    }

    #[test]
    fn reads_the_neighbour_table() {
        let t = "IP address       HW type     Flags       HW address            Mask     Device
192.168.31.1     0x1         0x2         aa:bb:cc:dd:ee:01     *        wlan0
192.168.31.120   0x1         0x2         A4:5E:60:12:34:56     *        wlan0
192.168.31.107   0x1         0x0         00:00:00:00:00:00     *        wlan0
";
        assert_eq!(
            mac_of(t, Ipv4Addr::new(192, 168, 31, 120)).as_deref(),
            Some("a4:5e:60:12:34:56")
        );
        assert_eq!(mac_of(t, Ipv4Addr::new(192, 168, 31, 107)), None);
        assert_eq!(
            ip_of(t, "a4:5e:60:12:34:56"),
            Some(Ipv4Addr::new(192, 168, 31, 120))
        );
    }
}
