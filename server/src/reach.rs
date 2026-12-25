//! Tells a camera that is off from one that is on but has stopped offering
//! video. Some cameras (V380 types, for one) come back from a restart with
//! RTSP switched off until the setting is turned off and on in their own app.
//!
//! While a camera can't record, the Pi tries its video port. A refused
//! connection means something answered at that address, so the camera is on.
//! If nothing answers at all, the kernel's table at /proc/net/arp says
//! whether the camera is still on the network.

use std::io::ErrorKind;
use std::net::Ipv4Addr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::net::TcpStream;

use crate::camera::{Camera, Status};
use crate::finder::{host_port, url_ip};
use crate::presence::on_network;

const CHECK_EVERY: Duration = Duration::from_secs(15);
/// Leave the camera alone for ordinary short dropouts.
const DOWN_BEFORE_CHECK: Duration = Duration::from_secs(30);
const CONNECT_WAIT: Duration = Duration::from_secs(4);
/// A camera that is starting up joins the network before its video is ready,
/// so it has to stay without video this long.
const VIDEO_OFF_FOR: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Port {
    Open,
    /// Something is at that address, but nothing listens on the video port.
    Refused,
    NoAnswer,
}

async fn try_port(host: &str, port: u16) -> Port {
    match tokio::time::timeout(CONNECT_WAIT, TcpStream::connect((host, port))).await {
        Ok(Ok(_)) => Port::Open,
        Ok(Err(e)) if e.kind() == ErrorKind::ConnectionRefused => Port::Refused,
        _ => Port::NoAnswer,
    }
}

/// True when the camera is on the network but its video port isn't open.
async fn video_off(url: &str) -> bool {
    let Some((host, port)) = host_port(url) else {
        return false; // not an RTSP camera
    };
    match try_port(&host, port).await {
        Port::Open => false,
        Port::Refused => true,
        Port::NoAnswer => match url_ip(url) {
            Some(ip) => on_network(ip).await,
            None => false,
        },
    }
}

/// How long the video has been off, over several checks.
#[derive(Default)]
struct OffFor(Option<Instant>);

impl OffFor {
    /// Notes one check, and says whether the video has been off long enough.
    fn update(&mut self, off: bool, now: Instant) -> bool {
        if !off {
            self.0 = None;
            return false;
        }
        now.duration_since(*self.0.get_or_insert(now)) >= VIDEO_OFF_FOR
    }
}

/// Keeps [`Camera::video_off`] up to date for one camera, forever.
pub async fn run(cam: Arc<Camera>) {
    let mut off_for = OffFor::default();
    let mut last_ip: Option<Ipv4Addr> = None;
    let mut tick = tokio::time::interval(CHECK_EVERY);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tick.tick().await;
        let url = cam.current_cfg().url;
        let ip = url_ip(&url);
        if ip != last_ip {
            // Followed to a new address: start counting again.
            last_ip = ip;
            off_for = OffFor::default();
        }
        let down = cam.is_wanted()
            && cam.status() != Status::NoStorage
            && cam.down_for().is_some_and(|(d, _)| d >= DOWN_BEFORE_CHECK);
        let off = down && video_off(&url).await;
        let is_off = off_for.update(off, Instant::now());
        if is_off && !cam.video_off() {
            tracing::warn!(
                "[{}] the camera is on the network, but its video (RTSP) is off",
                cam.id()
            );
        }
        cam.set_video_off(is_off);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn tells_open_from_refused() {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let port = listener.local_addr().unwrap().port();
        let url = format!("rtsp://admin:pw@127.0.0.1:{port}/");
        assert_eq!(try_port("127.0.0.1", port).await, Port::Open);
        assert!(!video_off(&url).await);
        drop(listener);
        assert_eq!(try_port("127.0.0.1", port).await, Port::Refused);
        assert!(video_off(&url).await);
    }

    #[tokio::test]
    async fn ignores_cameras_that_are_not_rtsp() {
        assert!(!video_off("/tmp/test.mp4").await);
        assert!(!video_off("http://127.0.0.1:1/video").await);
    }

    #[test]
    fn waits_for_a_camera_that_is_starting_up() {
        let mut o = OffFor::default();
        let t = Instant::now();
        assert!(!o.update(true, t));
        assert!(!o.update(true, t + Duration::from_secs(45)));
        assert!(o.update(true, t + Duration::from_secs(60)));
        // Video back, or the camera gone: start again.
        assert!(!o.update(false, t + Duration::from_secs(75)));
        assert!(!o.update(true, t + Duration::from_secs(90)));
    }
}
