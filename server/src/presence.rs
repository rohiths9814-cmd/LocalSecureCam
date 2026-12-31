//! Tells whether someone is home, from whether their phone is on the home Wi-Fi.
//!
//! Every so often the Pi sends each phone one tiny packet, which makes it ask
//! the network "who has this address?" (ARP). A phone on the Wi-Fi answers
//! that even while asleep, because its Wi-Fi chip replies for it. The answer,
//! or its absence, shows up in the kernel's table at /proc/net/arp.
//!
//! Phones drop off the Wi-Fi now and then, so someone only counts as gone once
//! no phone has been seen for `away_after_minutes`.

use std::net::{Ipv4Addr, UdpSocket};
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::config::HomeConfig;

/// Long enough for the kernel to finish asking a phone it last saw a while
/// ago: a 5 s wait, then three tries a second apart.
const ANSWER_WAIT: Duration = Duration::from_secs(9);

pub struct Presence {
    phones: Vec<Ipv4Addr>,
    every: Duration,
    away_after: Duration,
    last_seen: Mutex<Option<Instant>>,
    home: AtomicBool,
}

impl Presence {
    /// None when no phones are listed, which turns the feature off.
    pub fn new(cfg: &HomeConfig) -> Option<Arc<Presence>> {
        let phones: Vec<Ipv4Addr> = cfg
            .phones
            .iter()
            .filter_map(|p| p.trim().parse().ok())
            .collect();
        if phones.is_empty() {
            return None;
        }
        Some(Arc::new(Presence {
            phones,
            every: Duration::from_secs(cfg.check_every_seconds),
            away_after: Duration::from_secs(cfg.away_after_minutes * 60),
            last_seen: Mutex::new(None),
            home: AtomicBool::new(false),
        }))
    }

    /// True while a phone has been seen within `away_after_minutes`.
    pub fn home(&self) -> bool {
        self.home.load(Ordering::SeqCst)
    }

    /// Checks the phones forever.
    pub async fn run(self: Arc<Self>) {
        tracing::info!(
            "alerts pause while any of these phones is on the Wi-Fi: {}",
            self.phones
                .iter()
                .map(|p| p.to_string())
                .collect::<Vec<_>>()
                .join(", ")
        );
        let mut tick = tokio::time::interval(self.every);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tick.tick().await;
            for ip in &self.phones {
                knock(*ip);
            }
            tokio::time::sleep(ANSWER_WAIT).await;
            let table = std::fs::read_to_string("/proc/net/arp").unwrap_or_default();
            let seen = self.phones.iter().find(|ip| answered(&table, **ip));
            self.update(seen.copied(), Instant::now());
        }
    }

    fn update(&self, seen: Option<Ipv4Addr>, now: Instant) {
        let mut last = self.last_seen.lock().unwrap();
        if seen.is_some() {
            *last = Some(now);
        }
        let home = last.is_some_and(|t| now.duration_since(t) < self.away_after);
        let was = self.home.swap(home, Ordering::SeqCst);
        if home && !was {
            tracing::info!(
                "you're home ({} is on the Wi-Fi): motion and person alerts paused",
                seen.map(|ip| ip.to_string()).unwrap_or_default()
            );
        } else if !home && was {
            tracing::info!(
                "no phone seen for {} min: motion and person alerts back on",
                self.away_after.as_secs() / 60
            );
        }
    }
}

/// Sends one empty packet to the phone, so the kernel checks it's still there.
/// Nothing needs to listen on the phone; failures just mean "not seen".
fn knock(ip: Ipv4Addr) {
    if let Ok(sock) = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)) {
        let _ = sock.send_to(&[], (ip, 9));
    }
}

/// Whether a device answers on the home network right now.
pub async fn on_network(ip: Ipv4Addr) -> bool {
    knock(ip);
    tokio::time::sleep(ANSWER_WAIT).await;
    let table = std::fs::read_to_string("/proc/net/arp").unwrap_or_default();
    answered(&table, ip)
}

/// True when /proc/net/arp says the phone answered: the entry is complete
/// (flag 0x2) and has a real hardware address.
fn answered(table: &str, ip: Ipv4Addr) -> bool {
    let ip = ip.to_string();
    table.lines().skip(1).any(|line| {
        let cols: Vec<&str> = line.split_whitespace().collect();
        cols.len() >= 4
            && cols[0] == ip
            && u32::from_str_radix(cols[2].trim_start_matches("0x"), 16).is_ok_and(|f| f & 0x2 != 0)
            && cols[3] != "00:00:00:00:00:00"
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const TABLE: &str =
        "IP address       HW type     Flags       HW address            Mask     Device
192.168.31.1     0x1         0x2         aa:bb:cc:dd:ee:01     *        wlan0
192.168.31.50    0x1         0x2         aa:bb:cc:dd:ee:50     *        wlan0
192.168.31.51    0x1         0x0         00:00:00:00:00:00     *        wlan0
";

    #[test]
    fn reads_who_answered() {
        assert!(answered(TABLE, "192.168.31.50".parse().unwrap()));
        assert!(!answered(TABLE, "192.168.31.51".parse().unwrap()));
        assert!(!answered(TABLE, "192.168.31.5".parse().unwrap()));
    }

    #[test]
    fn stays_home_until_away_long_enough() {
        let p = Presence::new(&HomeConfig {
            phones: vec!["192.168.31.50".into()],
            away_after_minutes: 10,
            check_every_seconds: 30,
        })
        .unwrap();
        let t = Instant::now();
        assert!(!p.home());
        p.update(Some("192.168.31.50".parse().unwrap()), t);
        assert!(p.home());
        p.update(None, t + Duration::from_secs(9 * 60));
        assert!(p.home());
        p.update(None, t + Duration::from_secs(10 * 60));
        assert!(!p.home());
    }

    #[test]
    fn off_without_phones() {
        assert!(Presence::new(&HomeConfig::default()).is_none());
    }
}
