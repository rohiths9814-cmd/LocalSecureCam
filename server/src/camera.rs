//! One supervisor task per camera runs ffmpeg for recording (and live view),
//! and a second runs the motion detector. Each task owns its ffmpeg process,
//! so start, stop, stall and restart handling can't race each other.

use crate::alerts::Alerts;
use crate::config::{CameraConfig, Config};
use crate::motion::{self, MotionEvent, Tracker};
use crate::storage::storage_ready;
use chrono::{Duration as ChronoDuration, Local, NaiveDateTime};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::watch;
use tokio::time::sleep;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Status {
    Stopped,
    Starting,
    Recording,
    Reconnecting,
    /// The recordings drive isn't mounted, so nothing is written.
    NoStorage,
}

pub struct Camera {
    pub cfg: CameraConfig,
    status: Mutex<Status>,
    live_ready: Mutex<bool>,
    wanted: watch::Sender<bool>,
    tracker: Mutex<Tracker>,
    last_motion: Mutex<Option<NaiveDateTime>>,
    /// When the status last changed (monotonic, and wall clock for display).
    status_since: Mutex<(Instant, NaiveDateTime)>,
    /// Since when the camera has been wanted but not recording (None while
    /// recording or stopped). Used for offline alerts and the health page.
    down_since: Mutex<Option<(Instant, NaiveDateTime)>>,
    /// Times ffmpeg exited or stalled and had to be restarted.
    restarts: AtomicU64,
    /// Last error ffmpeg reported, with passwords hidden.
    last_error: Mutex<Option<(NaiveDateTime, String)>>,
    /// Record sound. Starts from the config, and the dashboard can change it.
    audio: AtomicBool,
    /// Asks the recorder to restart ffmpeg so a changed setting takes effect.
    restart: tokio::sync::Notify,
    /// The address the camera was last found at, when it differs from the
    /// one in config.toml (see finder.rs).
    host: Mutex<Option<String>>,
    /// Watch zones for person detection (empty: the whole picture).
    zones: Mutex<Vec<crate::zones::Zone>>,
    /// Set while the picture looks covered or turned away.
    tamper: Mutex<Option<String>>,
    /// The camera is on the network but its video service is off (see reach.rs).
    video_off: AtomicBool,
}

impl Camera {
    pub fn new(cfg: CameraConfig, audio: bool) -> Arc<Camera> {
        let (wanted, _) = watch::channel(false);
        Arc::new(Camera {
            cfg,
            audio: AtomicBool::new(audio),
            restart: tokio::sync::Notify::new(),
            host: Mutex::new(None),
            zones: Mutex::new(Vec::new()),
            tamper: Mutex::new(None),
            video_off: AtomicBool::new(false),
            status: Mutex::new(Status::Stopped),
            live_ready: Mutex::new(false),
            wanted,
            tracker: Mutex::new(Tracker::default()),
            last_motion: Mutex::new(None),
            status_since: Mutex::new((Instant::now(), now())),
            down_since: Mutex::new(None),
            restarts: AtomicU64::new(0),
            last_error: Mutex::new(None),
        })
    }

    pub fn id(&self) -> &str {
        &self.cfg.id
    }
    pub fn status(&self) -> Status {
        *self.status.lock().unwrap()
    }
    fn set_status(&self, s: Status) {
        let mut cur = self.status.lock().unwrap();
        if *cur != s {
            *cur = s;
            *self.status_since.lock().unwrap() = (Instant::now(), now());
            let mut down = self.down_since.lock().unwrap();
            match s {
                Status::Recording | Status::Stopped => *down = None,
                _ => {
                    down.get_or_insert((Instant::now(), now()));
                }
            }
        }
    }
    /// How long the camera has been unable to record, if it is.
    pub fn down_for(&self) -> Option<(Duration, NaiveDateTime)> {
        self.down_since
            .lock()
            .unwrap()
            .map(|(i, t)| (i.elapsed(), t))
    }
    /// How long the camera has had its current status, and since when.
    pub fn status_age(&self) -> (Duration, NaiveDateTime) {
        let (i, t) = *self.status_since.lock().unwrap();
        (i.elapsed(), t)
    }
    pub fn restarts(&self) -> u64 {
        self.restarts.load(Ordering::Relaxed)
    }
    pub fn last_error(&self) -> Option<(NaiveDateTime, String)> {
        self.last_error.lock().unwrap().clone()
    }
    fn note_error(&self, line: &str) {
        *self.last_error.lock().unwrap() = Some((now(), line.chars().take(300).collect()));
    }
    pub fn live_ready(&self) -> bool {
        *self.live_ready.lock().unwrap()
    }
    pub fn last_motion(&self) -> Option<NaiveDateTime> {
        *self.last_motion.lock().unwrap()
    }
    pub fn ongoing_event(&self) -> Option<MotionEvent> {
        self.tracker.lock().unwrap().ongoing().cloned()
    }
    pub fn is_wanted(&self) -> bool {
        *self.wanted.borrow()
    }
    pub fn start(&self) {
        self.wanted.send_replace(true);
    }
    pub fn stop(&self) {
        self.wanted.send_replace(false);
    }
    pub fn audio(&self) -> bool {
        self.audio.load(Ordering::SeqCst)
    }
    pub fn video_off(&self) -> bool {
        self.video_off.load(Ordering::SeqCst)
    }
    pub fn set_video_off(&self, off: bool) {
        self.video_off.store(off, Ordering::SeqCst);
    }
    pub fn tamper(&self) -> Option<String> {
        self.tamper.lock().unwrap().clone()
    }
    pub fn set_tamper(&self, problem: Option<String>) {
        *self.tamper.lock().unwrap() = problem;
    }
    pub fn zones(&self) -> Vec<crate::zones::Zone> {
        self.zones.lock().unwrap().clone()
    }
    pub fn set_zones(&self, zones: Vec<crate::zones::Zone>) {
        *self.zones.lock().unwrap() = zones;
    }
    /// The address the camera moved to, if it isn't the one in config.toml.
    pub fn host(&self) -> Option<String> {
        self.host.lock().unwrap().clone()
    }
    /// Points recording, motion and pictures at another address. ffmpeg
    /// picks it up on its next reconnect.
    pub fn set_host(&self, host: Option<String>) {
        *self.host.lock().unwrap() = host;
    }
    /// The camera's settings with its stream addresses following [`Camera::host`].
    pub fn current_cfg(&self) -> CameraConfig {
        let mut c = self.cfg.clone();
        if let Some(h) = self.host() {
            c.url = crate::finder::with_host(&c.url, &h);
            c.motion_url = c.motion_url.map(|u| crate::finder::with_host(&u, &h));
            c.backup_url = c.backup_url.map(|u| crate::finder::with_host(&u, &h));
            c.tv_url = c.tv_url.map(|u| crate::finder::with_host(&u, &h));
        }
        c
    }
    /// Turns sound recording on or off. A running recording restarts with
    /// the new setting (the current clip is closed cleanly first).
    pub fn set_audio(&self, on: bool) {
        if self.audio.swap(on, Ordering::SeqCst) != on {
            tracing::info!("[{}] sound {}", self.id(), if on { "on" } else { "off" });
            self.restart.notify_waiters();
        }
    }

    /// Saves the current motion event if it has gone quiet (or unconditionally with `force`).
    pub fn flush_motion(&self, root: &Path, gap: ChronoDuration, force: bool) {
        let done = {
            let mut t = self.tracker.lock().unwrap();
            if force {
                t.finish()
            } else {
                t.expire(Local::now().naive_local(), gap)
            }
        };
        if let Some(ev) = done {
            save_event(root, self.id(), &ev);
        }
    }
}

fn save_event(root: &Path, camera: &str, ev: &MotionEvent) {
    tracing::info!(
        "[{camera}] motion {} to {} (peak {:.3})",
        ev.start,
        ev.end,
        ev.peak
    );
    // The recorder creates the camera folder only when the drive is ready, so
    // this keeps events off the SD card while the drive is unplugged.
    if !root.join(camera).is_dir() {
        tracing::warn!("[{camera}] recordings folder missing; motion event not saved");
        return;
    }
    if let Err(e) = motion::append_event(root, camera, ev) {
        tracing::error!("[{camera}] could not save motion event: {e}");
    }
}

// ===================== helpers =====================

/// Sleeps for `d`, returning early if the camera is stopped.
async fn sleep_unless_stopped(d: Duration, rx: &mut watch::Receiver<bool>) {
    let deadline = sleep(d);
    tokio::pin!(deadline);
    loop {
        tokio::select! {
            _ = &mut deadline => return,
            r = rx.changed() => if r.is_err() || !*rx.borrow() { return },
        }
    }
}

/// Waits until the camera is wanted. Returns false if the app is shutting down.
async fn wait_until_wanted(rx: &mut watch::Receiver<bool>) -> bool {
    while !*rx.borrow_and_update() {
        if rx.changed().await.is_err() {
            return false;
        }
    }
    true
}

/// Asks ffmpeg to finish cleanly (SIGTERM closes the current file properly),
/// and kills it if it hasn't exited after 5 seconds.
pub async fn terminate(child: &mut Child) {
    if let Some(pid) = child.id() {
        // SAFETY: sending a signal to our own child process.
        unsafe { libc::kill(pid as libc::pid_t, libc::SIGTERM) };
        if tokio::time::timeout(Duration::from_secs(5), child.wait())
            .await
            .is_ok()
        {
            return;
        }
    }
    let _ = child.kill().await;
}

/// Reads ffmpeg output line by line. `on_line` returns true for lines worth logging.
pub fn read_lines<R, F>(reader: R, mut on_line: F)
where
    R: AsyncRead + Unpin + Send + 'static,
    F: FnMut(&str) + Send + 'static,
{
    tokio::spawn(async move {
        let mut lines = BufReader::new(reader).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            on_line(&line);
        }
    });
}

/// `-progress` lines look like "key=value"; anything else is a real message.
fn is_progress_line(line: &str) -> bool {
    line.split_once('=').is_some_and(|(k, _)| {
        !k.is_empty() && k.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
    })
}

pub fn input_args(url: &str) -> Vec<String> {
    let mut a: Vec<String> = Vec::new();
    if url.starts_with("rtsp://") || url.starts_with("rtsps://") {
        a.extend(["-rtsp_transport", "tcp"].map(String::from));
    } else if !url.contains("://") {
        // A local file (handy for testing without a camera): play it in real time.
        a.push("-re".into());
    }
    a
}

/// Hides the user and password in every URL inside a line of text (ffmpeg
/// prints the input URL in some error messages).
pub fn redact_line(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(i) = rest.find("://") {
        let (head, tail) = rest.split_at(i + 3);
        out.push_str(head);
        let host_end = tail
            .find(|c: char| c == '/' || c.is_whitespace() || c == '\'' || c == '"')
            .unwrap_or(tail.len());
        match tail[..host_end].rfind('@') {
            Some(at) => {
                out.push_str("***");
                rest = &tail[at..];
            }
            None => rest = tail,
        }
    }
    out.push_str(rest);
    out
}

/// Hides any password in an RTSP URL before it goes to the log.
pub fn redact(url: &str) -> String {
    match (url.find("://"), url.rfind('@')) {
        (Some(s), Some(at)) if at > s => format!("{}://***@{}", &url[..s], &url[at + 1..]),
        _ => url.to_string(),
    }
}

/// Local time to the whole second (matches the clip file names).
pub fn now() -> NaiveDateTime {
    use chrono::Timelike;
    let t = Local::now().naive_local();
    t.with_nanosecond(0).unwrap_or(t)
}

/// Follows how far ffmpeg has got, from its `-progress` output. Newer ffmpeg
/// versions keep printing progress while a dead connection sends nothing (a
/// camera that lost power never closes it), so only growing numbers show that
/// video is still arriving.
///
/// Many versions (6.1 for one) leave out "frame=" when the video is copied
/// and not re-encoded, so the time reached counts as well.
#[derive(Default)]
struct VideoProgress {
    frame: u64,
    micros: u64,
}
impl VideoProgress {
    /// True when this line shows more video than before.
    fn grew(&mut self, line: &str) -> bool {
        let Some((key, value)) = line.split_once('=') else {
            return false;
        };
        let last = match key {
            "frame" => &mut self.frame,
            "out_time_us" => &mut self.micros,
            _ => return false,
        };
        // "N/A" until the first packet.
        let Ok(n) = value.trim().parse::<u64>() else {
            return false;
        };
        let grew = n > *last;
        *last = n;
        grew
    }
}

/// Shared "last sign of life from ffmpeg" clock, for stall detection.
#[derive(Clone)]
struct Heartbeat(Arc<Mutex<Instant>>);
impl Heartbeat {
    fn new() -> Self {
        Heartbeat(Arc::new(Mutex::new(Instant::now())))
    }
    fn beat(&self) {
        *self.0.lock().unwrap() = Instant::now();
    }
    fn silent_for(&self) -> Duration {
        self.0.lock().unwrap().elapsed()
    }
}

// ===================== recording =====================

/// Prepares this camera's live-view folder. Live view is skipped (and
/// recording carries on) if the folder can't be written.
fn prepare_live_dir(cfg: &Config, cam: &str) -> Option<PathBuf> {
    if !cfg.live.enabled {
        return None;
    }
    let dir = cfg.live.dir.join(cam);
    let attempt = (|| -> std::io::Result<()> {
        std::fs::create_dir_all(&dir)?;
        for e in std::fs::read_dir(&dir)?.flatten() {
            let _ = std::fs::remove_file(e.path());
        }
        let probe = dir.join(".probe");
        std::fs::write(&probe, b"ok")?;
        std::fs::remove_file(probe)
    })();
    match attempt {
        Ok(()) => Some(dir),
        Err(e) => {
            tracing::warn!("[{cam}] live view off, can't use {}: {e}", dir.display());
            None
        }
    }
}

fn record_command(
    cfg: &Config,
    cam: &CameraConfig,
    audio: bool,
    out_dir: &Path,
    live: Option<&Path>,
) -> Command {
    let mut args: Vec<String> = [
        "-hide_banner",
        "-nostats",
        "-loglevel",
        "error",
        "-progress",
        "pipe:1",
    ]
    .map(String::from)
    .to_vec();
    args.extend(input_args(&cam.url));
    args.extend(
        [
            "-probesize",
            "10M",
            "-analyzeduration",
            "10M",
            "-fflags",
            "+genpts",
            "-use_wallclock_as_timestamps",
            "1",
            "-avoid_negative_ts",
            "make_zero",
        ]
        .map(String::from),
    );
    args.extend(["-i".into(), cam.url.clone()]);
    let streams = stream_args(audio);
    args.extend(streams.clone());
    args.extend(
        [
            "-f",
            "segment",
            // Fragmented MP4, so a clip cut short (stop, crash, power loss)
            // still plays up to the last second or two. The flags must go to
            // the MP4 muxer inside the segment muxer; a plain -movflags is
            // ignored there and leaves the index at the end of the file.
            "-segment_format_options",
            "movflags=+frag_keyframe+empty_moov+default_base_moof",
            "-segment_atclocktime",
            "1",
            "-reset_timestamps",
            "1",
            "-strftime",
            "1",
        ]
        .map(String::from),
    );
    args.extend([
        "-segment_time".into(),
        cfg.recording.segment_seconds.to_string(),
    ]);
    args.push(
        out_dir
            .join("%Y-%m-%d_%H-%M-%S.mp4")
            .to_string_lossy()
            .into_owned(),
    );

    if let Some(live) = live {
        args.extend(streams);
        if can_drop_untimed(&cfg.ffmpeg) {
            // Some cameras send a first video packet with no timestamp. The MP4
            // recording copes, but the live view's MPEG-TS muxer stops with
            // "first pts and dts value must be set", which ends the recording
            // too. Drop such packets from the live view only.
            args.extend(["-bsf:v".into(), DROP_UNTIMED.into()]);
        }
        args.extend(["-f".into(), "hls".into()]);
        args.extend(["-hls_time".into(), cfg.live.segment_seconds.to_string()]);
        args.extend(
            [
                "-hls_list_size",
                "6",
                "-hls_flags",
                "delete_segments+omit_endlist",
            ]
            .map(String::from),
        );
        args.extend([
            "-hls_segment_filename".into(),
            live.join("seg_%05d.ts").to_string_lossy().into_owned(),
        ]);
        args.push(live.join("index.m3u8").to_string_lossy().into_owned());
    }

    let mut cmd = Command::new(&cfg.ffmpeg);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    cmd
}

/// A bitstream filter that drops packets missing a timestamp.
const DROP_UNTIMED: &str = r"noise=drop=eq(pts\,nopts)+eq(dts\,nopts)";

/// Whether this ffmpeg's `noise` filter takes a drop expression (ffmpeg 5.1
/// and newer). Older ones would refuse the whole command, so leave it out.
fn can_drop_untimed(ffmpeg: &Path) -> bool {
    static CAN: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *CAN.get_or_init(|| {
        std::process::Command::new(ffmpeg)
            .args(["-hide_banner", "-h", "bsf=noise"])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .map(|o| {
                String::from_utf8_lossy(&o.stdout)
                    .lines()
                    .any(|l| l.trim_start().starts_with("-drop ") && l.contains("<string>"))
            })
            .unwrap_or(false)
    })
}

/// Which streams to keep: the video as-is, plus the sound converted to AAC
/// when sound is on (camera audio is often G.711, which MP4 can't hold).
/// The `?` keeps a camera without a microphone working.
fn stream_args(audio: bool) -> Vec<String> {
    let mut a: Vec<String> = ["-map", "0:v:0", "-c:v", "copy"].map(String::from).to_vec();
    if audio {
        a.extend(
            [
                "-map", "0:a:0?", "-c:a", "aac", "-b:a", "64k", "-ar", "16000",
            ]
            .map(String::from),
        );
    }
    a
}

enum Ended {
    Exited,
    Stalled,
    Restart(&'static str),
    Stopped,
}

pub async fn run_recorder(cfg: Arc<Config>, cam: Arc<Camera>) {
    let id = cam.id().to_string();
    let mut rx = cam.wanted.subscribe();
    let stall = Duration::from_secs(cfg.recording.stall_timeout_seconds);
    let forced = Duration::from_secs(cfg.recording.forced_restart_minutes * 60);
    let reconnect = Duration::from_secs(cfg.recording.reconnect_delay_seconds);
    let mut warned_storage = false;

    loop {
        if !*rx.borrow() {
            cam.set_status(Status::Stopped);
            *cam.live_ready.lock().unwrap() = false;
        }
        if !wait_until_wanted(&mut rx).await {
            return;
        }

        if !storage_ready(&cfg) {
            if !warned_storage {
                tracing::error!(
                    "[{id}] recordings drive isn't ready (not mounted, or not encrypted while require_encryption is on); not recording until it is"
                );
                warned_storage = true;
            }
            cam.set_status(Status::NoStorage);
            sleep_unless_stopped(Duration::from_secs(30), &mut rx).await;
            continue;
        }
        warned_storage = false;

        let day = Local::now().date_naive();
        let out_dir = crate::library::date_dir(&cfg.recordings_dir, &id, day);
        if let Err(e) = std::fs::create_dir_all(&out_dir) {
            tracing::error!("[{id}] can't create {}: {e}", out_dir.display());
            cam.set_status(Status::NoStorage);
            sleep_unless_stopped(Duration::from_secs(30), &mut rx).await;
            continue;
        }
        let live = prepare_live_dir(&cfg, &id);

        cam.set_status(Status::Starting);
        let mut child = match record_command(
            &cfg,
            &cam.current_cfg(),
            cam.audio(),
            &out_dir,
            live.as_deref(),
        )
        .spawn()
        {
            Ok(c) => c,
            Err(e) => {
                tracing::error!("[{id}] can't start ffmpeg ({}): {e}", cfg.ffmpeg.display());
                cam.set_status(Status::Reconnecting);
                sleep_unless_stopped(reconnect, &mut rx).await;
                continue;
            }
        };
        tracing::info!(
            "[{id}] recording {} to {}",
            redact(&cam.current_cfg().url),
            out_dir.display()
        );

        let hb = Heartbeat::new();
        {
            let (hb1, cam2) = (hb.clone(), cam.clone());
            let mut video = VideoProgress::default();
            read_lines(child.stdout.take().unwrap(), move |line| {
                if !video.grew(line) {
                    return;
                }
                hb1.beat();
                if cam2.status() == Status::Starting {
                    cam2.set_status(Status::Recording);
                    *cam2.live_ready.lock().unwrap() = cam2.is_wanted();
                }
            });
            let cam3 = cam.clone();
            read_lines(child.stderr.take().unwrap(), move |line| {
                let line = redact_line(line);
                tracing::warn!("[{}] ffmpeg: {line}", cam3.id());
                cam3.note_error(&line);
            });
        }
        *cam.live_ready.lock().unwrap() = false;

        let started = Instant::now();
        let mut tick = tokio::time::interval(Duration::from_secs(5));
        let ended = loop {
            tokio::select! {
                _ = child.wait() => break Ended::Exited,
                r = rx.changed() => if r.is_err() || !*rx.borrow() { break Ended::Stopped },
                _ = cam.restart.notified() => break Ended::Restart("sound setting changed"),
                _ = tick.tick() => {
                    if hb.silent_for() > stall {
                        break Ended::Stalled;
                    }
                    if !forced.is_zero() && started.elapsed() > forced {
                        break Ended::Restart("periodic restart");
                    }
                    if Local::now().date_naive() != day {
                        break Ended::Restart("new day folder");
                    }
                }
            }
        };
        *cam.live_ready.lock().unwrap() = false;

        match ended {
            Ended::Exited => {
                cam.restarts.fetch_add(1, Ordering::Relaxed);
                tracing::warn!(
                    "[{id}] ffmpeg exited, reconnecting in {}s",
                    reconnect.as_secs()
                );
                cam.set_status(Status::Reconnecting);
                sleep_unless_stopped(reconnect, &mut rx).await;
            }
            Ended::Stalled => {
                cam.restarts.fetch_add(1, Ordering::Relaxed);
                cam.note_error("stopped receiving video; restarted");
                tracing::warn!("[{id}] ffmpeg stalled, restarting");
                cam.set_status(Status::Reconnecting);
                terminate(&mut child).await;
                sleep_unless_stopped(Duration::from_secs(3), &mut rx).await;
            }
            Ended::Restart(why) => {
                tracing::info!("[{id}] {why}");
                terminate(&mut child).await;
            }
            Ended::Stopped => {
                tracing::info!("[{id}] recording stopped");
                terminate(&mut child).await;
            }
        }
    }
}

// ===================== small copies for backup =====================

/// Where a day's small copies go: a `small` folder inside the day folder.
pub fn small_dir(day_dir: &Path) -> PathBuf {
    day_dir.join("small")
}

fn small_command(cfg: &Config, url: &str, audio: bool, out_dir: &Path) -> Command {
    let mut args: Vec<String> = [
        "-hide_banner",
        "-nostats",
        "-loglevel",
        "error",
        "-progress",
        "pipe:1",
    ]
    .map(String::from)
    .to_vec();
    args.extend(input_args(url));
    args.extend(
        [
            "-fflags",
            "+genpts",
            "-use_wallclock_as_timestamps",
            "1",
            "-avoid_negative_ts",
            "make_zero",
        ]
        .map(String::from),
    );
    args.extend(["-i".into(), url.to_string()]);
    args.extend(stream_args(audio));
    args.extend(
        [
            "-f",
            "segment",
            "-segment_format_options",
            "movflags=+frag_keyframe+empty_moov+default_base_moof",
            // Cut at the same clock times as the full clips, so each small
            // copy has the same name as its full clip.
            "-segment_atclocktime",
            "1",
            "-reset_timestamps",
            "1",
            "-strftime",
            "1",
        ]
        .map(String::from),
    );
    args.extend([
        "-segment_time".into(),
        cfg.recording.segment_seconds.to_string(),
    ]);
    args.push(
        out_dir
            .join("%Y-%m-%d_%H-%M-%S.mp4")
            .to_string_lossy()
            .into_owned(),
    );
    let mut cmd = Command::new(&cfg.ffmpeg);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    cmd
}

/// Records the camera's `backup_url` stream into the day's `small` folder
/// while the camera records, for backup to upload instead of the full clip.
pub async fn run_small_recorder(cfg: Arc<Config>, cam: Arc<Camera>) {
    if cam.cfg.backup_url.is_none() || !cfg.backup.enabled || !cam.cfg.backup {
        return;
    }
    let id = cam.id().to_string();
    let mut rx = cam.wanted.subscribe();
    let stall = Duration::from_secs(cfg.recording.stall_timeout_seconds);
    let reconnect = Duration::from_secs(cfg.recording.reconnect_delay_seconds.max(5));
    // Only record while backup copies clips (a minute early, so the first
    // clip of the night has its small copy too).
    let hours = crate::config::Hours::parse(&cfg.backup.hours);
    let in_hours = move || {
        hours.is_none_or(|h| {
            let t = Local::now().naive_local();
            h.contains(t.time()) || h.contains((t + ChronoDuration::minutes(1)).time())
        })
    };
    loop {
        if !wait_until_wanted(&mut rx).await {
            return;
        }
        if !storage_ready(&cfg) || !in_hours() {
            sleep_unless_stopped(Duration::from_secs(30), &mut rx).await;
            continue;
        }
        let day = Local::now().date_naive();
        let out_dir = small_dir(&crate::library::date_dir(&cfg.recordings_dir, &id, day));
        if let Err(e) = std::fs::create_dir_all(&out_dir) {
            tracing::error!("[{id}] can't create {}: {e}", out_dir.display());
            sleep_unless_stopped(Duration::from_secs(30), &mut rx).await;
            continue;
        }
        let url = cam.current_cfg().backup_url.unwrap_or_default();
        let mut child = match small_command(&cfg, &url, cam.audio(), &out_dir).spawn() {
            Ok(c) => c,
            Err(e) => {
                tracing::error!("[{id}] can't start the small copy: {e}");
                sleep_unless_stopped(reconnect, &mut rx).await;
                continue;
            }
        };
        tracing::info!("[{id}] small copy for backup from {}", redact(&url));
        let hb = Heartbeat::new();
        {
            let hb1 = hb.clone();
            let mut video = VideoProgress::default();
            read_lines(child.stdout.take().unwrap(), move |line| {
                if video.grew(line) {
                    hb1.beat();
                }
            });
            let id2 = id.clone();
            read_lines(child.stderr.take().unwrap(), move |line| {
                tracing::warn!("[{id2}] small copy ffmpeg: {}", redact_line(line));
            });
        }
        let mut tick = tokio::time::interval(Duration::from_secs(5));
        let stopped = loop {
            tokio::select! {
                _ = child.wait() => break false,
                r = rx.changed() => if r.is_err() || !*rx.borrow() { break true },
                _ = cam.restart.notified() => break false,
                _ = tick.tick() => {
                    if hb.silent_for() > stall || Local::now().date_naive() != day || !in_hours() {
                        break false;
                    }
                }
            }
        };
        terminate(&mut child).await;
        if !stopped && Local::now().date_naive() == day && in_hours() {
            tracing::warn!(
                "[{id}] small copy stopped, restarting in {}s",
                reconnect.as_secs()
            );
            sleep_unless_stopped(reconnect, &mut rx).await;
        }
    }
}

// ===================== saved camera settings =====================

/// Sound on/off per camera, as changed from the dashboard. Kept in
/// `<state_dir>/cameras.json` so it survives restarts; a camera not in the
/// file uses `audio` from the config.
#[derive(Serialize, Deserialize, Default)]
struct SavedCameras {
    #[serde(default)]
    audio: std::collections::BTreeMap<String, bool>,
    #[serde(default)]
    zones: std::collections::BTreeMap<String, Vec<crate::zones::Zone>>,
}

static SAVE_LOCK: Mutex<()> = Mutex::new(());

fn saved_path(cfg: &Config) -> PathBuf {
    cfg.state_dir().join("cameras.json")
}

fn load_saved(cfg: &Config) -> SavedCameras {
    std::fs::read_to_string(saved_path(cfg))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

/// Sound setting each camera starts with: the saved choice, else the config.
pub fn initial_audio(cfg: &Config, cam: &CameraConfig) -> bool {
    load_saved(cfg)
        .audio
        .get(&cam.id)
        .copied()
        .unwrap_or(cam.audio)
}

/// Watch zones each camera starts with, as last saved from the app.
pub fn initial_zones(cfg: &Config, cam: &str) -> Vec<crate::zones::Zone> {
    load_saved(cfg).zones.remove(cam).unwrap_or_default()
}

/// Saves a camera's sound setting. The change applies even if this fails;
/// it just won't survive a restart.
pub fn save_audio(cfg: &Config, cam: &str, on: bool) -> std::io::Result<()> {
    update_saved(cfg, |s| {
        s.audio.insert(cam.to_string(), on);
    })
}

/// Saves a camera's watch zones, like [`save_audio`].
pub fn save_zones(cfg: &Config, cam: &str, zones: &[crate::zones::Zone]) -> std::io::Result<()> {
    update_saved(cfg, |s| {
        if zones.is_empty() {
            s.zones.remove(cam);
        } else {
            s.zones.insert(cam.to_string(), zones.to_vec());
        }
    })
}

fn update_saved(cfg: &Config, change: impl FnOnce(&mut SavedCameras)) -> std::io::Result<()> {
    let _guard = SAVE_LOCK.lock().unwrap();
    let mut saved = load_saved(cfg);
    change(&mut saved);
    let dir = cfg.state_dir();
    std::fs::create_dir_all(&dir)?;
    let tmp = dir.join("cameras.json.tmp");
    std::fs::write(&tmp, serde_json::to_string_pretty(&saved)?)?;
    std::fs::rename(tmp, saved_path(cfg))
}

// ===================== motion =====================

fn motion_command(cfg: &Config, cam: &CameraConfig) -> Command {
    let url = cam.motion_url.as_deref().unwrap_or(&cam.url);
    let mut args: Vec<String> = [
        "-hide_banner",
        "-nostats",
        "-loglevel",
        "error",
        "-progress",
        "pipe:2",
    ]
    .map(String::from)
    .to_vec();
    args.extend(input_args(url));
    if cfg.motion.keyframes_only {
        args.extend(["-skip_frame", "nokey"].map(String::from));
    }
    // One decoder thread is plenty for keyframes or a sub-stream, and saves
    // about 30 MB per camera compared with ffmpeg's default thread count.
    args.extend(["-threads", "1"].map(String::from));
    args.extend([
        "-i".into(),
        url.to_string(),
        "-an".into(),
        "-sn".into(),
        "-dn".into(),
    ]);
    let filter = format!(
        "scale=320:-2,select='gt(scene,{:.4})',metadata=print:file=-:direct=1",
        cfg.motion_threshold(cam)
    );
    args.extend(["-vf".into(), filter, "-f".into(), "null".into(), "-".into()]);

    let mut cmd = Command::new(&cfg.ffmpeg);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    cmd
}

pub async fn run_motion(cfg: Arc<Config>, cam: Arc<Camera>, alerts: Arc<Alerts>) {
    if !cfg.motion_on(&cam.cfg) {
        return;
    }
    let id = cam.id().to_string();
    let mut rx = cam.wanted.subscribe();
    let stall = Duration::from_secs(cfg.recording.stall_timeout_seconds);
    let gap = ChronoDuration::seconds(cfg.motion.event_gap_seconds);
    let reconnect = Duration::from_secs(cfg.recording.reconnect_delay_seconds.max(5));

    loop {
        if !wait_until_wanted(&mut rx).await {
            return;
        }
        let mut child = match motion_command(&cfg, &cam.current_cfg()).spawn() {
            Ok(c) => c,
            Err(e) => {
                tracing::error!("[{id}] can't start motion detector: {e}");
                sleep_unless_stopped(reconnect, &mut rx).await;
                continue;
            }
        };
        tracing::info!(
            "[{id}] motion detection on (threshold {})",
            cfg.motion_threshold(&cam.cfg)
        );

        let restarts = cam.restarts();
        let hb = Heartbeat::new();
        {
            let (hb1, cam2, root) = (hb.clone(), cam.clone(), cfg.recordings_dir.clone());
            let alerts = alerts.clone();
            read_lines(child.stdout.take().unwrap(), move |line| {
                hb1.beat();
                if let Some(score) = motion::parse_score(line) {
                    let at = now();
                    *cam2.last_motion.lock().unwrap() = Some(at);
                    let (finished, started) = {
                        let mut t = cam2.tracker.lock().unwrap();
                        let continuing = t.ongoing().is_some_and(|ev| at - ev.end <= gap);
                        (t.hit(at, score, gap), !continuing)
                    };
                    if let Some(ev) = finished {
                        save_event(&root, cam2.id(), &ev);
                    }
                    if started {
                        alerts.motion(&cam2, at, score);
                    }
                    alerts.motion_hit(&cam2, at);
                }
            });
            let (hb2, id2) = (hb.clone(), id.clone());
            read_lines(child.stderr.take().unwrap(), move |line| {
                hb2.beat();
                if !is_progress_line(line) {
                    tracing::warn!("[{id2}] motion ffmpeg: {}", redact_line(line));
                }
            });
        }

        let mut tick = tokio::time::interval(Duration::from_secs(5));
        let stopped = loop {
            tokio::select! {
                _ = child.wait() => break false,
                r = rx.changed() => if r.is_err() || !*rx.borrow() { break true },
                // This ffmpeg only counts frames that moved, so a dead
                // connection looks like a still picture. The recorder can
                // tell, so when it had to reconnect, do the same here.
                _ = tick.tick() => if hb.silent_for() > stall || cam.restarts() != restarts {
                    break false;
                },
            }
        };
        terminate(&mut child).await;
        if stopped {
            cam.flush_motion(&cfg.recordings_dir, gap, true);
        } else {
            tracing::warn!(
                "[{id}] motion detector stopped, restarting in {}s",
                reconnect.as_secs()
            );
            sleep_unless_stopped(reconnect, &mut rx).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_new_video_counts() {
        let mut v = VideoProgress::default();
        assert!(!v.grew("frame=0"));
        assert!(v.grew("frame=12"));
        // The same count again: the connection is open but sends nothing.
        assert!(!v.grew("frame=12"));
        assert!(v.grew("frame=13"));
        // A copy in ffmpeg 6.1 reports the time reached and no frames.
        assert!(!v.grew("out_time_us=N/A"));
        assert!(v.grew("out_time_us=512000"));
        assert!(!v.grew("out_time_us=512000"));
        assert!(v.grew("out_time_us=1024000"));
        for other in ["speed=1x", "total_size=9", "progress=continue", "hello"] {
            assert!(!v.grew(other));
        }
    }

    /// With the real ffmpeg, since what it prints for a copy has changed
    /// between versions. Skipped where ffmpeg isn't installed.
    #[test]
    fn a_copied_video_counts() {
        let dir = std::env::temp_dir().join(format!("lsc-copy-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (src, out) = (dir.join("src.ts"), dir.join("%03d.mp4"));
        let ffmpeg = |args: &[&str]| {
            std::process::Command::new("ffmpeg")
                .args(["-hide_banner", "-nostats", "-loglevel", "error", "-y"])
                .args(args)
                .stdin(Stdio::null())
                .output()
        };
        let made = ffmpeg(&[
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=160x120:rate=10",
            "-t",
            "3",
            "-c:v",
            "mpeg4",
            src.to_str().unwrap(),
        ]);
        if !made.is_ok_and(|o| o.status.success()) {
            eprintln!("skipped: no ffmpeg here");
            return;
        }
        // Copied into segments, as the recorder does.
        let copied = ffmpeg(&[
            "-progress",
            "pipe:1",
            "-i",
            src.to_str().unwrap(),
            "-c:v",
            "copy",
            "-f",
            "segment",
            out.to_str().unwrap(),
        ])
        .unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        let mut v = VideoProgress::default();
        let said = String::from_utf8_lossy(&copied.stdout);
        assert!(said.lines().any(|l| v.grew(l)), "ffmpeg said:\n{said}");
    }

    #[test]
    fn redacts_passwords() {
        assert_eq!(
            redact("rtsp://admin:secret@10.0.0.2:554/s1"),
            "rtsp://***@10.0.0.2:554/s1"
        );
        assert_eq!(redact("rtsp://10.0.0.2:554/"), "rtsp://10.0.0.2:554/");
        assert_eq!(
            redact_line("Error opening input file rtsp://admin:p@ss@10.0.0.2:554/s1."),
            "Error opening input file rtsp://***@10.0.0.2:554/s1."
        );
        assert_eq!(
            redact_line("a rtsp://u:p@h/x and rtsp://h2/y"),
            "a rtsp://***@h/x and rtsp://h2/y"
        );
        assert_eq!(redact_line("no url here"), "no url here");
    }

    #[test]
    fn progress_lines() {
        assert!(is_progress_line("out_time_us=15000000"));
        assert!(is_progress_line("progress=continue"));
        assert!(!is_progress_line(
            "[rtsp @ 0x55] method DESCRIBE failed: 401 Unauthorized"
        ));
    }
}
