# LocalSecureCam

A small recorder (NVR) for IP cameras, built to run on a Raspberry Pi. It records each RTSP camera to 5-minute MP4 files on a mounted drive, and serves a web dashboard with:

- **Live view** of each camera in the browser.
- **Playback**: a 24-hour timeline per day, a clip list, download links, and auto-play of the next clip.
- **Motion detection**: motion events are saved next to the recordings, marked on the timeline and clip list, with a "motion only" filter.
- **Login**: a password-protected dashboard, with lockout after repeated wrong passwords.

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
   ```

4. Set the dashboard password. This asks for a password (10 characters or more) and prints its hash:

   ```
   localsecurecam hash-password
   ```

   Put the hash in `/etc/localsecurecam/env`, in single quotes because it contains `$`:

   ```
   LSC_PASSWORD_HASH='$argon2id$v=19$...'
   ```

   Then `sudo chmod 600 /etc/localsecurecam/env`. (You can put it in `config.toml` as `password_hash` instead.) If no password is set, the server makes a temporary one at each start and prints it in the log.

5. Run it as a service:

   ```
   sudo cp ../systemd/localsecurecam.service /etc/systemd/system/
   sudo systemctl daemon-reload
   sudo systemctl enable --now localsecurecam
   journalctl -u localsecurecam -f
   ```

6. Open `http://<pi-address>:8080` and sign in as `admin`.

## Settings worth knowing

- **Motion sensitivity**: `motion.threshold` (0 to 1, default 0.02). Lower catches smaller movement and more false alarms (trees, rain, night noise). If the camera has a low-resolution sub-stream, set `motion_url` for that camera to make detection much cheaper.
- **Live view** uses hls.js from the jsDelivr CDN for Chrome and Firefox (Safari plays HLS natively), so the viewing device needs internet access for live view. Recordings play without it.
- **H.265 cameras**: recordings are saved as-is. Chrome and Firefox usually can't play H.265, so set the camera to H.264 if you want playback and live view in the browser.
- **Behind a reverse proxy with HTTPS**: set `auth.secure_cookies = true`. The login lockout counts by client IP, which will be the proxy's address.
- **ffmpeg version**: motion detection needs ffmpeg 4.1 or newer (Raspberry Pi OS Bullseye and later are fine).
- Log detail: `LSC_LOG=debug` in the env file.

## API

All `/api` routes need a signed-in session. Changing requests (`POST`) also need the `X-CSRF-Token` header from `GET /api/session`, which the dashboard sends for you.

| Method | Path | What it does |
| --- | --- | --- |
| GET | `/health` | Disk free %, storage ready, each camera's status (no login needed) |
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
