# LocalSecureCam

A small recorder (NVR) for IP cameras, built to run on a Raspberry Pi. It records each RTSP camera to 5-minute MP4 files on a mounted drive, and serves a web dashboard with:

- **Live view** of each camera in the browser.
- **Playback**: a 24-hour timeline per day, a clip list, download links, and auto-play of the next clip.
- **Motion detection**: motion events are saved next to the recordings, marked on the timeline and clip list, with a "motion only" filter.
- **Login**: a password-protected dashboard, with lockout after repeated wrong passwords.
- **Phone alerts** through Telegram or ntfy, with a picture: motion (optionally only at night), a camera going offline and coming back, and the drive missing or nearly full.
- **Health**: a panel showing when each camera last wrote video, today's clips and size, restarts and the last error, plus a `/health` check for uptime monitors.
- **Everything in one config file**: cameras, retention, motion and alerts, with per-camera overrides and passwords kept in a separate env file.

The server is written in Rust (`server/`) and uses `ffmpeg` for all video work. It uses about 25 MB of RAM.

## How it works

- One `ffmpeg` per camera copies the video stream (no re-encoding) into `recordings_dir/<camera>/<YYYY-MM-DD>/<YYYY-MM-DD_HH-MM-SS>.mp4`. Files are fragmented MP4, so a file cut short by a power loss still plays.
- The same `ffmpeg` also writes a short live HLS stream into `/dev/shm` (RAM), so live view adds no CPU and doesn't wear the SD card.
- If a camera stops sending video for `stall_timeout_seconds`, ffmpeg is restarted. It is also restarted every `forced_restart_minutes`, and at midnight so each day gets its own folder.
- With `require_mount` set, nothing is recorded unless that path is a mounted drive, so an unplugged pendrive can't fill the SD card. The camera shows `NO_STORAGE` instead.
- Cleanup runs every `cleanup_interval_minutes`: day folders older than `keep_days` are deleted, then the oldest days until free space is above `min_free_percent`. Today's folder is never deleted.
- Motion detection runs a second, light `ffmpeg` per camera that looks at keyframes only and logs scene changes to `events.jsonl` in each day folder.

## Install on the Raspberry Pi

1. Install ffmpeg and Rust (Raspberry Pi OS 64-bit recommended):

   ```
   sudo apt install -y ffmpeg build-essential
   curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
   ```

2. Build (the first build takes a while on a Pi; you can also cross-compile on a PC for `aarch64-unknown-linux-gnu`):

   ```
   cd server
   cargo build --release
   sudo install -m 755 target/release/localsecurecam /usr/local/bin/
   ```

3. Settings:

   ```
   sudo mkdir -p /etc/localsecurecam
   sudo cp config.example.toml /etc/localsecurecam/config.toml
   sudo nano /etc/localsecurecam/config.toml
   localsecurecam check-config --config /etc/localsecurecam/config.toml
   ```

   `check-config` says whether the file is valid and lists the cameras (passwords hidden), retention and alerts.

4. Set the dashboard password. This asks for a password (10 characters or more) and prints its hash:

   ```
   localsecurecam hash-password
   ```

   Put the hash in `/etc/localsecurecam/env`, in single quotes because it contains `$`:

   ```
   LSC_PASSWORD_HASH='$argon2id$v=19$...'
   ```

   Then `sudo chown root:pi /etc/localsecurecam/env && sudo chmod 640 /etc/localsecurecam/env`, so only root and the service can read it. (You can put it in `config.toml` as `password_hash` instead.) If no password is set, the server makes a temporary one at each start and prints it in the log.

5. Run it as a service:

   ```
   sudo cp ../systemd/localsecurecam.service /etc/systemd/system/
   sudo systemctl daemon-reload
   sudo systemctl enable --now localsecurecam
   journalctl -u localsecurecam -f
   ```

6. Open `http://<pi-address>:8080` and sign in as `admin`.

## Passwords and tokens

Any camera URL or alert setting can use `${NAME}`, which is replaced at start-up with `NAME` from the environment. The systemd service reads `/etc/localsecurecam/env`, so camera passwords and bot tokens can live there instead of in `config.toml`:

```
# /etc/localsecurecam/env
LSC_PASSWORD_HASH='$argon2id$v=19$...'
CAMERA1_PASSWORD=...
TELEGRAM_BOT_TOKEN=...
```

```toml
url = "rtsp://admin:${CAMERA1_PASSWORD}@192.168.31.196:554/"
```

If a variable is missing, the app refuses to start and names it. Passwords are hidden in logs and on the health panel. The app warns at start-up if a password is written straight into a config file that every user on the Pi can read.

When you run `check-config` or `test-alert` by hand, load the env file first: `sudo bash -c 'set -a; . /etc/localsecurecam/env; localsecurecam check-config --config /etc/localsecurecam/config.toml'`.

## Phone alerts

Set up either service (or both), set `enabled = true` under `[alerts]`, and restart the service.

- **ntfy** (simplest): install the ntfy app, subscribe to a topic with a long random name, and set `url = "https://ntfy.sh/<that-topic>"` under `[alerts.ntfy]`. Anyone who knows the topic name can read it, so make it hard to guess, or use your own ntfy server with a `token`.
- **Telegram**: create a bot with @BotFather and copy its token into the env file as `TELEGRAM_BOT_TOKEN`. Send your bot a message, then open `https://api.telegram.org/bot<token>/getUpdates` to find your chat id. Put both under `[alerts.telegram]`.

To check the setup, press **Send test alert** on the dashboard's Health panel (it attaches a picture from the selected camera), or run `localsecurecam test-alert camera1`. The test works even while `enabled = false`.

What you get:

| Alert | When | Sound |
| --- | --- | --- |
| Motion: *camera* | A new motion event starts, within `motion_hours` if set; at most one per camera per `motion_cooldown_minutes` | yes |
| Camera offline | A camera that should be recording hasn't recorded for `offline_after_minutes` | yes |
| Camera back | It's recording again | quiet |
| Recording drive missing / back | `require_mount` isn't mounted, or is mounted again | yes / quiet |
| Recording drive nearly full | Free space falls below `low_disk_percent` | yes |

Alerts include a picture where possible. While live view is running the picture comes from it, so no extra connection is made to the camera. A failed send is retried twice; the last failure shows on the Health panel. Set `motion_alerts = false` on a camera that faces a busy street.

## Health monitoring

The dashboard's **Health** panel shows, for each camera: its state, when it last wrote video, today's clip count and size, how many times ffmpeg had to be restarted, and the last error. It also shows drive space and alert status.

`GET /health` (no login) answers **200** when everything is fine and **503** when a camera can't record, has stopped writing video, or the drive is missing or nearly full. Point Uptime Kuma or a similar monitor at it. `GET /api/health` (login required) gives the full details.

## Settings worth knowing

- **Motion sensitivity**: `motion.threshold` (0 to 1, default 0.02). Lower catches smaller movement and more false alarms (trees, rain, night noise). If the camera has a low-resolution sub-stream, set `motion_url` for that camera to make detection much cheaper.
- **Live view** uses hls.js from the jsDelivr CDN for Chrome and Firefox (Safari plays HLS natively), so the viewing device needs internet access for live view. Recordings play without it.
- **H.265 cameras**: recordings are saved as-is. Chrome and Firefox usually can't play H.265, so set the camera to H.264 if you want playback and live view in the browser.
- **Behind a reverse proxy with HTTPS**: set `auth.secure_cookies = true`. The login lockout counts by client IP, which will be the proxy's address.
- **ffmpeg version**: motion detection needs ffmpeg 4.1 or newer (Raspberry Pi OS Bullseye and later are fine).
- **Per-camera settings**: `keep_days`, `motion`, `motion_threshold`, `motion_alerts`, `autostart` and `enabled` can be set on each `[[cameras]]` block. See `config.example.toml`.
- **Adding a camera**: add a `[[cameras]]` block and run `sudo systemctl restart localsecurecam`. No rebuild is needed.
- Log detail: `LSC_LOG=debug` in the env file.

## API

All `/api` routes need a signed-in session. Changing requests (`POST`) also need the `X-CSRF-Token` header from `GET /api/session`, which the dashboard sends for you.

| Method | Path | What it does |
| --- | --- | --- |
| GET | `/health` | `ok`, disk free %, storage ready, each camera's status; 503 when something needs attention (no login needed) |
| GET | `/api/health` | Full health details for each camera, the drive and alerts |
| POST | `/api/alerts/test?camera={id}` | Send a test alert, with a picture if a camera is given |
| GET | `/api/cameras` | Cameras with status, live availability, last motion |
| POST | `/api/cameras/{id}/start` | Start recording |
| POST | `/api/cameras/{id}/stop` | Stop recording |
| GET | `/api/cameras/{id}/dates` | Days that have recordings |
| GET | `/api/cameras/{id}/recordings?date=YYYY-MM-DD` | Clips for a day, with motion flags |
| GET | `/api/cameras/{id}/recordings/{file}` | Play a clip (`?download=1` to download) |
| GET | `/api/cameras/{id}/events?date=YYYY-MM-DD` | Motion events for a day |
| GET | `/api/cameras/{id}/live/index.m3u8` | Live HLS stream |

The old `GET /camera/{id}/start` and `/stop` links are gone: start and stop are now `POST` and need a login.

## Development

```
cd server
cargo test
cargo run -- --config config.example.toml
```
