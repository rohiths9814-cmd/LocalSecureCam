//! Pictures for the TV page (`/tv`): a slow run of stills instead of video,
//! so any TV browser can show them and the Pi does little work.
//!
//! ffmpeg makes them only while a page is asking. Each request waits for the
//! camera's next picture, so pages keep pace with the camera, any number of
//! them share one ffmpeg, and it stops soon after the last one goes away.

use crate::camera::{Camera, Status, input_args, read_lines, redact, redact_line, terminate};
use crate::config::{CameraConfig, Config};
use axum::body::Bytes;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::watch;

/// How long a request waits for a new picture before the page asks again.
const WAIT: Duration = Duration::from_secs(8);
/// Pictures stop this long after the last request.
const IDLE: Duration = Duration::from_secs(15);
/// No picture for this long means the stream is stuck.
const STUCK: Duration = Duration::from_secs(20);
/// Far more than any picture this makes; guards against a garbled length.
const MAX_PICTURE: usize = 8 * 1024 * 1024;

pub struct Tv {
    cfg: Arc<Config>,
    feeds: HashMap<String, Arc<Feed>>,
}

struct Feed {
    cam: Arc<Camera>,
    latest: watch::Sender<Option<Bytes>>,
    state: Mutex<State>,
}

struct State {
    running: bool,
    /// Set when the app is closing, so nothing starts again.
    closed: bool,
    asked: Instant,
}

impl Tv {
    pub fn new(cfg: Arc<Config>, cameras: &[Arc<Camera>]) -> Tv {
        let feed = |cam: &Arc<Camera>| Feed {
            cam: cam.clone(),
            latest: watch::channel(None).0,
            state: Mutex::new(State {
                running: false,
                closed: false,
                asked: Instant::now(),
            }),
        };
        Tv {
            cfg,
            feeds: cameras
                .iter()
                .map(|c| (c.id().to_string(), Arc::new(feed(c))))
                .collect(),
        }
    }

    /// The camera's next picture (JPEG), or None if none came in time.
    pub async fn next_picture(&self, id: &str) -> Option<Bytes> {
        let feed = self.feeds.get(id)?;
        // Subscribed first, so a picture made in between isn't missed.
        let mut rx = feed.latest.subscribe();
        if !feed.ask(&self.cfg) {
            return None;
        }
        tokio::time::timeout(WAIT, rx.changed()).await.ok()?.ok()?;
        rx.borrow_and_update().clone()
    }

    /// Answers every waiting page, so they don't hold up closing the app.
    pub fn close(&self) {
        for f in self.feeds.values() {
            f.state.lock().unwrap().closed = true;
            f.latest.send_replace(None);
        }
    }
}

impl Feed {
    /// Notes that someone is watching, and starts the pictures if needed.
    /// False if the camera is switched off.
    fn ask(self: &Arc<Self>, cfg: &Arc<Config>) -> bool {
        let mut s = self.state.lock().unwrap();
        if s.closed || !self.cam.is_wanted() {
            return false;
        }
        s.asked = Instant::now();
        if !s.running {
            s.running = true;
            tokio::spawn(run(self.clone(), cfg.clone()));
        }
        true
    }

    /// Whether to carry on. Once this says no, the next request starts afresh.
    fn wanted(&self) -> bool {
        let mut s = self.state.lock().unwrap();
        s.running = !s.closed && self.cam.is_wanted() && s.asked.elapsed() < IDLE;
        s.running
    }
}

/// Where the pictures come from.
#[derive(Debug, PartialEq)]
enum Source {
    /// The camera's `tv_url`: every frame is decoded, a few a second are kept.
    Small(String),
    /// The live view's files in RAM, keyframes only. Needs no extra
    /// connection to the camera.
    Live(PathBuf),
    /// The main stream, keyframes only.
    Main(String),
}

/// None means wait: the live view is about to start. Connecting to the camera
/// meanwhile could take the connection the recorder needs, since many cameras
/// allow only a few.
fn pick_source(
    cfg: &Config,
    cam: &CameraConfig,
    live: LiveView,
    skip_small: bool,
) -> Option<Source> {
    match (&cam.tv_url, live) {
        (Some(u), _) if !skip_small => Some(Source::Small(u.clone())),
        (_, LiveView::Ready) => Some(Source::Live(live_playlist(cfg, &cam.id))),
        (_, LiveView::Soon) => None,
        (_, LiveView::Off) => Some(Source::Main(cam.url.clone())),
    }
}

fn live_playlist(cfg: &Config, id: &str) -> PathBuf {
    cfg.live.dir.join(id).join("index.m3u8")
}

#[derive(Clone, Copy)]
enum LiveView {
    Ready,
    Soon,
    /// Switched off, or not running because the recorder has no drive.
    Off,
}

fn live_view(cfg: &Config, cam: &Camera) -> LiveView {
    if cam.live_ready() && live_playlist(cfg, cam.id()).is_file() {
        return LiveView::Ready;
    }
    let long = cam.status_age().0 > Duration::from_secs(30);
    match cam.status() {
        _ if !cfg.live.enabled => LiveView::Off,
        Status::NoStorage => LiveView::Off,
        // Its folder can't be used, so it isn't coming.
        Status::Recording if long => LiveView::Off,
        _ => LiveView::Soon,
    }
}

/// Shrinks the picture and turns it upright, for a camera mounted sideways.
fn picture_filter(height: u32, turn: u16) -> String {
    match turn {
        90 => format!("scale='min({height},iw)':-2,transpose=1"),
        270 => format!("scale='min({height},iw)':-2,transpose=2"),
        180 => format!("scale=-2:'min({height},ih)',hflip,vflip"),
        _ => format!("scale=-2:'min({height},ih)'"),
    }
}

fn picture_args(cfg: &Config, cam: &CameraConfig, src: &Source, pass: [&str; 2]) -> Vec<String> {
    let mut args: Vec<String> = ["-hide_banner", "-nostats", "-loglevel", "error"]
        .map(String::from)
        .to_vec();
    let per_second = cfg.tv.pictures_per_second;
    let mut filter = picture_filter(cfg.tv.height, cam.person_rotate);
    let keyframes_only = !matches!(src, Source::Small(_)) || per_second == 0.0;
    let input = match src {
        Source::Small(u) | Source::Main(u) => {
            args.extend(input_args(u));
            args.extend(["-use_wallclock_as_timestamps", "1"].map(String::from));
            u.clone()
        }
        Source::Live(p) => {
            args.extend(["-live_start_index", "-1"].map(String::from));
            p.to_string_lossy().into_owned()
        }
    };
    if keyframes_only {
        args.extend(["-skip_frame", "nokey"].map(String::from));
    } else {
        // Starts at the first keyframe, since a stream joined halfway begins
        // with a smear, then keeps one frame per interval.
        filter = format!(
            "select='st(0,ld(0)+eq(pict_type,PICT_TYPE_I));\
             gt(ld(0),0)*(isnan(prev_selected_t)+gte(t-prev_selected_t,{:.3}))',{filter}",
            0.96 / per_second
        );
    }
    args.extend(["-threads", "1", "-i"].map(String::from));
    args.push(input);
    args.extend(["-an", "-sn", "-dn", "-vf"].map(String::from));
    args.push(filter);
    args.extend(pass.map(String::from));
    args.extend(
        [
            "-c:v",
            "mjpeg",
            "-q:v",
            "6",
            "-flush_packets",
            "1",
            "-f",
            "mpjpeg",
            "pipe:1",
        ]
        .map(String::from),
    );
    args
}

/// The option that passes frames through without repeating any. ffmpeg 5.1
/// renamed it, and newer versions drop the old name.
fn pass_through(ffmpeg: &Path) -> [&'static str; 2] {
    static NEW: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let new = *NEW.get_or_init(|| {
        std::process::Command::new(ffmpeg)
            .args(["-hide_banner", "-h", "long"])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains("-fps_mode"))
    });
    if new {
        ["-fps_mode", "passthrough"]
    } else {
        ["-vsync", "0"]
    }
}

/// Reads one picture from ffmpeg's `mpjpeg` output: a few header lines with
/// the length, a blank line, then the JPEG. None at the end of the stream.
async fn read_picture<R: AsyncBufRead + Unpin>(r: &mut R) -> Option<Bytes> {
    let mut len = None;
    loop {
        let mut line = String::new();
        if r.read_line(&mut line).await.ok()? == 0 {
            return None;
        }
        let line = line.trim();
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            len = value.trim().parse::<usize>().ok();
        }
        // A blank line ends the headers; the one after a picture has no
        // length before it.
        if let (true, Some(n)) = (line.is_empty(), len) {
            if n > MAX_PICTURE {
                return None;
            }
            let mut buf = vec![0; n];
            r.read_exact(&mut buf).await.ok()?;
            return Some(buf.into());
        }
    }
}

async fn run(feed: Arc<Feed>, cfg: Arc<Config>) {
    let id = feed.cam.id().to_string();
    let ffmpeg = cfg.ffmpeg.clone();
    let pass = tokio::task::spawn_blocking(move || pass_through(&ffmpeg))
        .await
        .unwrap_or(["-fps_mode", "passthrough"]);
    let mut skip_small = false;
    while feed.wanted() {
        let cam = feed.cam.current_cfg();
        let Some(src) = pick_source(&cfg, &cam, live_view(&cfg, &feed.cam), skip_small) else {
            tokio::time::sleep(Duration::from_secs(1)).await;
            continue;
        };
        let mut child = match Command::new(&cfg.ffmpeg)
            .args(picture_args(&cfg, &cam, &src, pass))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
        {
            Ok(c) => c,
            Err(e) => {
                tracing::error!("[{id}] can't start pictures for the TV: {e}");
                tokio::time::sleep(Duration::from_secs(5)).await;
                continue;
            }
        };
        let from = match &src {
            Source::Small(u) | Source::Main(u) => redact(u),
            Source::Live(_) => "the live view".into(),
        };
        tracing::info!("[{id}] pictures for the TV on, from {from}");

        // When the last picture came, and how many have.
        let seen = Arc::new(Mutex::new((Instant::now(), 0u64)));
        {
            let (feed, seen) = (feed.clone(), seen.clone());
            let mut out = BufReader::new(child.stdout.take().unwrap());
            tokio::spawn(async move {
                while let Some(jpeg) = read_picture(&mut out).await {
                    let mut s = seen.lock().unwrap();
                    *s = (Instant::now(), s.1 + 1);
                    feed.latest.send_replace(Some(jpeg));
                }
            });
        }
        {
            let (id, seen) = (id.clone(), seen.clone());
            read_lines(child.stderr.take().unwrap(), move |line| {
                // Before the first keyframe, a stream joined halfway gives a
                // burst of "Could not find ref" that means nothing.
                if seen.lock().unwrap().1 > 0 {
                    tracing::debug!("[{id}] TV pictures ffmpeg: {}", redact_line(line));
                }
            });
        }
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        let watched = loop {
            tokio::select! {
                _ = child.wait() => break true,
                _ = tick.tick() => {
                    if !feed.wanted() {
                        break false;
                    }
                    if seen.lock().unwrap().0.elapsed() > STUCK {
                        break true;
                    }
                }
            }
        };
        terminate(&mut child).await;
        if !watched {
            break;
        }
        if seen.lock().unwrap().1 == 0 && matches!(src, Source::Small(_)) {
            tracing::warn!("[{id}] no pictures from tv_url, using the main video instead");
            skip_small = true;
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
    tracing::info!("[{id}] pictures for the TV off");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(extra: &str) -> Config {
        let cfg: Config = toml::from_str(&format!(
            "recordings_dir = \"/tmp/none\"\n[live]\ndir = \"/ram\"\n[[cameras]]\nid = \"c1\"\nurl = \"rtsp://cam/main\"\n{extra}"
        ))
        .unwrap();
        cfg.validate().unwrap();
        cfg
    }

    #[tokio::test]
    async fn reads_pictures_one_by_one() {
        let two = b"--ffmpeg\r\nContent-type: image/jpeg\r\nContent-length: 4\r\n\r\n\xff\xd8\r\n\r\n--ffmpeg\r\nContent-type: image/jpeg\r\nContent-length: 2\r\n\r\nab\r\n--ffmpeg\r\n";
        let mut r = &two[..];
        assert_eq!(
            read_picture(&mut r).await.as_deref(),
            Some(&b"\xff\xd8\r\n"[..])
        );
        assert_eq!(read_picture(&mut r).await.as_deref(), Some(&b"ab"[..]));
        assert_eq!(read_picture(&mut r).await, None);
        let mut cut = &b"Content-length: 9\r\n\r\nabc"[..];
        assert_eq!(read_picture(&mut cut).await, None);
        let mut huge = &b"Content-length: 99999999999\r\n\r\nabc"[..];
        assert_eq!(read_picture(&mut huge).await, None);
    }

    #[test]
    fn picks_the_lightest_source() {
        let cfg = config("");
        let c = &cfg.cameras[0];
        let live = Some(Source::Live("/ram/c1/index.m3u8".into()));
        assert_eq!(pick_source(&cfg, c, LiveView::Ready, false), live);
        assert_eq!(pick_source(&cfg, c, LiveView::Soon, false), None);
        assert_eq!(
            pick_source(&cfg, c, LiveView::Off, false),
            Some(Source::Main("rtsp://cam/main".into()))
        );
        let cfg = config("tv_url = \"rtsp://cam/small\"\nperson_rotate = 270\n");
        let c = &cfg.cameras[0];
        let small = Source::Small("rtsp://cam/small".into());
        assert_eq!(
            pick_source(&cfg, c, LiveView::Ready, false).as_ref(),
            Some(&small)
        );
        // It gave no pictures, so fall back to the main video.
        assert_eq!(pick_source(&cfg, c, LiveView::Ready, true), live);
        let args = picture_args(&cfg, c, &small, ["-fps_mode", "passthrough"]).join(" ");
        assert!(args.contains("0.480") && args.contains("transpose=2"));
        assert!(!args.contains("-skip_frame"));
        let live = picture_args(&cfg, c, &Source::Live("/x".into()), ["-vsync", "0"]).join(" ");
        assert!(live.contains("-skip_frame nokey") && !live.contains("select="));
    }
}
