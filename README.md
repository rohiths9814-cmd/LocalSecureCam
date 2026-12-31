# LocalSecureCam

A small recorder (NVR) for IP cameras, built to run on a Raspberry Pi. It records each RTSP camera to 5-minute MP4 files on a mounted drive, and serves a web dashboard with:

- **Live view** of each camera in the browser, and a light picture view for a TV.
- **Playback**: a 24-hour timeline per day, a clip list, download links, and auto-play of the next clip.
- **Motion detection**: motion events are saved next to the recordings, marked on the timeline and clip list, with a "motion only" filter.
- **Login**: a password-protected dashboard over HTTPS, with lockout after repeated wrong passwords.
- **Phone alerts** through Telegram or ntfy, with a picture: motion (optionally only at night), a camera going offline and coming back, and the drive missing or nearly full.
- **Health**: a panel showing when each camera last wrote video, today's clips and size, restarts and the last error, plus a `/health` check for uptime monitors.
- **Thumbnails**: a small picture for each clip in the list, and a preview when you move the mouse along the timeline.
- **Export with tamper evidence**: pick a time range and get one MP4 plus a report with SHA-256 hashes. Every clip's hash is chained when it's finished, so a changed or deleted clip shows up.
- **Schedules and pausing alerts**: record only in set hours per camera, and pause motion alerts from the dashboard while you're home.
- **Sound** (optional, per camera) and **off-site backup** of motion clips to Google Drive or any other rclone remote.
- **Encrypted drive support**: a guide for LUKS, and an option to refuse to record unless the drive is encrypted.
- **Phone app** (Flutter, in `app/`) for live view, recordings, health and pausing alerts.
- **Everything in one config file**: cameras, retention, motion and alerts, with per-camera overrides and passwords kept in a separate env file.

The server is written in Rust (`server/`) and uses `ffmpeg` for all video work. It uses about 25 MB of RAM.

## How it works

- One `ffmpeg` per camera copies the video stream (no re-encoding) into `recordings_dir/<camera>/<YYYY-MM-DD>/<YYYY-MM-DD_HH-MM-SS>.mp4`. Files are fragmented MP4, so a file cut short by a power loss still plays.
- The same `ffmpeg` also writes a short live HLS stream into `/dev/shm` (RAM), so live view adds no CPU and doesn't wear the SD card.
- If a camera stops sending video for `stall_timeout_seconds`, ffmpeg is restarted. It is also restarted every `forced_restart_minutes`, and at midnight so each day gets its own folder.
- With `require_mount` set, nothing is recorded unless that path is a mounted drive, so an unplugged pendrive can't fill the SD card. The camera shows `NO_STORAGE` instead.
- Cleanup runs every `cleanup_interval_minutes`: day folders older than `keep_days` are deleted, then the oldest days until free space is above `min_free_percent`. Today's folder is never deleted. With backup on, a day that still has clips waiting to upload is kept past `keep_days`; when space runs low, backed-up days go first, and a day that isn't backed up yet goes only when nothing else is left.
- Motion detection runs a second, light `ffmpeg` per camera that looks at keyframes only and logs scene changes to `events.jsonl` in each day folder.
- When a clip is finished, the app rewrites it as a normal MP4 (copying the video, no re-encoding) so phones can jump to any point in it. Clips are recorded in fragments so a power cut can't spoil them, but some players, including Android's, can't seek in those. Turn this off with `seekable_clips = false` under `[recording]`.
- When a clip is finished, the app makes its thumbnail (`<clip>.mp4.jpg`), adds its SHA-256 to the day's `hashes.log`, and queues it for backup if that's on.

## Install on the Raspberry Pi

### Quick install

On the Pi (Raspberry Pi OS 64-bit recommended), as your normal user:

```
sudo apt install -y git
git clone -b claude https://github.com/rohiths9814-cmd/LocalSecureCam.git
cd LocalSecureCam
./scripts/install.sh
```

The script installs ffmpeg and Rust, builds the server, copies the example settings to `/etc/localsecurecam/config.toml` and opens them in nano for your camera addresses, asks you to choose the dashboard password, makes a user for the recorder, checks the settings and starts the service. The first build takes 15 to 30 minutes on a Pi. At the end it prints the dashboard address and the security code for the phone app.

After you change the settings (`/etc/localsecurecam/config.toml` or `/etc/localsecurecam/env`), run `./scripts/restart.sh`. It checks the settings, sets up the service if it isn't there yet and restarts it, without rebuilding. If the settings have a mistake it shows the line and leaves the running service alone.

To update the program itself, run `git pull` and then `./scripts/install.sh` again. It keeps your settings and password, rebuilds and restarts the service.

### Updating from a version before HTTPS

Older versions served plain HTTP and ran as your own user. The first `install.sh` after the update changes both. Do it when you have your phone and laptop at hand, because **the old phone app can't connect once the Pi is updated**:

1. Build the new app on your laptop first (see `app/README.md`), but don't install it yet: it can't connect to the old version.
2. On the Pi: `git pull`, then `./scripts/install.sh`. Recording stops for a moment. The clips, sign-ins, phones, Firebase key and backup sign-in move to the recorder's own user. Note the security code it prints.
3. Install the new app over the old one, sign in, and check that the code is the same. Until then, app alerts still come, with the small picture.
4. Change the dashboard password (see "Passwords and tokens"), since the old one has gone over the network unencrypted. This also cuts off any phone that isn't yours any more.

To go back to how it was, run `./scripts/install.sh --as-me`, which hands everything back to your user. Do that before switching to a version older than this one. If only the app is the problem, `https = false` at the top of `config.toml` and `./scripts/restart.sh` turn encryption off, and the old app works again. Take the line out once the new app is on your phone.

### Who can read what

The service runs as `localsecurecam`, a user that nothing else on the Pi uses and nobody can log in as. Clips, settings, camera passwords, the Firebase key and the backup sign-in can be read only by it and by root. So another program on the Pi, such as a website running as `pi`, can't get at them if someone breaks into it.

- To look at the clips yourself, use `sudo`: `sudo ls /mnt/cctv/recordings`.
- If your own user can use `sudo` without a password (common on Raspberry Pi OS), a program running as that user can too, and gets past all of this. Add `NoNewPrivileges=true` under `[Service]` in that program's service, or give it a user of its own.
- ffmpeg gets the camera address on its command line, so a camera password in it still shows in `ps` to every user on the Pi.
- `install.sh` keeps the recorder running as you, and says why, if the drive is FAT, exFAT or NTFS (they don't remember who owns a file) or if a path in the settings is inside a home folder.

### The recording drive

By default footage goes to `/mnt/cctv/recordings`, and nothing records unless a drive is mounted at `/mnt/cctv` (so the SD card can't fill up). To mount a pendrive or SSD there every boot:

```
lsblk -o NAME,SIZE,MODEL,MOUNTPOINT      # find it, e.g. sda1
sudo blkid /dev/sda1                     # note its UUID and TYPE
sudo mkdir -p /mnt/cctv
```

Add a line to `/etc/fstab` with that UUID and type, for example:

```
UUID=1234-ABCD  /mnt/cctv  ext4  defaults,nofail  0  2
```

Then `sudo mount -a`, and run `./scripts/restart.sh` so it makes the recordings folder with the right owner. A drive formatted as ext4 works best; to encrypt it, see "Encrypting the drive" below.

### Step by step

If you'd rather do it by hand:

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

   Then `sudo chown root:localsecurecam /etc/localsecurecam/* && sudo chmod 640 /etc/localsecurecam/*` (after step 5 has made the user), so only root and the service can read them. (You can put it in `config.toml` as `password_hash` instead.) If no password is set, the server makes a temporary one at each start and prints it in the log.

5. Run it as a service, with a user of its own:

   ```
   sudo useradd --system --user-group --home-dir /var/lib/localsecurecam --no-create-home --shell /usr/sbin/nologin localsecurecam
   sudo mkdir -p /mnt/cctv/recordings
   sudo chown -R localsecurecam:localsecurecam /mnt/cctv/recordings
   sudo cp ../systemd/localsecurecam.service /etc/systemd/system/
   sudo systemctl daemon-reload
   sudo systemctl enable --now localsecurecam
   journalctl -u localsecurecam -f
   ```

6. Open `https://<pi-address>:8080` and sign in as `admin`. The browser warns about the certificate; see the next section.

## HTTPS and the security code

Everything between the Pi and your phone or browser is encrypted: the password, the sign-in and the video. The Pi makes its own certificate the first time it starts and keeps it in `https.pem` in the state folder.

- **Phone app:** at the first sign-in it shows a security code, like `3F2A 91C3 0B7E D4A1 55C0`, before it sends your password. Compare it with the code `install.sh` printed, or run `sudo localsecurecam security-code` on the Pi. After that the app only talks to that certificate, and tells you if it ever changes.
- **Browser:** it warns that the connection isn't private, because no authority vouches for a certificate the Pi made itself. It is encrypted. Choose **Advanced** and go on. To be sure it's your Pi, open the certificate's details: its SHA-256 fingerprint starts with the security code.
- An address typed with `http://` is sent on to `https://`. Nothing is served without encryption.
- To make a new certificate, run `sudo rm /var/lib/localsecurecam/https.pem` and then `./scripts/restart.sh`. Every phone then asks to check the new code.
- Behind a reverse proxy with its own certificate, set `https = false` at the top of the config and `secure_cookies = true` under `[auth]`.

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

Logins last `session_days` (7 by default) and survive restarts: sessions are kept in `sessions.json` in the state folder, saved as hashes of their tokens and readable only by the service user. Changing the username or password signs everyone out, and stops app alerts to every phone until someone signs in on it again. So if you lose a phone, change the password: make a new hash with `localsecurecam hash-password`, put it in `/etc/localsecurecam/env` as `LSC_PASSWORD_HASH='...'`, and run `./scripts/restart.sh`.

After `max_failed_logins` wrong passwords (5), an address is locked out for `lockout_minutes` (15). Guesses sent at the same time count too.

When you run `check-config` or `test-alert` by hand, load the env file first: `sudo bash -c 'set -a; . /etc/localsecurecam/env; localsecurecam check-config --config /etc/localsecurecam/config.toml'`.

## Phone alerts

Set up any of these services: ntfy, Telegram, or alerts in the LocalSecureCam app (see below), set `enabled = true` under `[alerts]`, and restart the service.

- **ntfy** (simplest): install the ntfy app, subscribe to a topic with a long random name, and set `url = "https://ntfy.sh/<that-topic>"` under `[alerts.ntfy]`. Anyone who knows the topic name can read it, so make it hard to guess, or use your own ntfy server with a `token`.
- **Telegram**: create a bot with @BotFather and copy its token into the env file as `TELEGRAM_BOT_TOKEN`. Send your bot a message, then open `https://api.telegram.org/bot<token>/getUpdates` to find your chat id. Put both under `[alerts.telegram]`.

To check the setup, press **Send test alert** on the dashboard's Health panel (it attaches a picture from the selected camera), or run `localsecurecam test-alert camera1`. The test works even while `enabled = false`.

What you get:

| Alert | When | Sound |
| --- | --- | --- |
| Person: *camera* | Person detection sees someone (inside `detection.hours`); at most one per camera per `motion_cooldown_minutes` | yes |
| Motion: *camera* | A new motion event starts (outside `detection.hours` when person detection is on), within `motion_hours` if set; at most one per camera per `motion_cooldown_minutes` | yes |
| Camera offline | A camera that should be recording hasn't recorded for `offline_after_minutes` | yes |
| Camera video off | The camera is on the network, but its video (RTSP) has stayed off for a minute or more, as some V380 cameras do after a restart. Turn the RTSP (or ONVIF) setting off and on in the camera's own app. Sent instead of **Camera offline**, or after it if the camera comes back without video | yes |
| Camera back | It's recording again | quiet |
| Recording drive missing / back | `require_mount` isn't mounted, or is mounted again | yes / quiet |
| Recording drive nearly full | Free space falls below `low_disk_percent` | yes |

Alerts include a picture where possible. While live view is running the picture comes from it, so no extra connection is made to the camera. A failed send is retried twice; the last failure shows on the Health panel. Set `motion_alerts = false` on a camera that faces a busy street.

### Person detection

With `[detection] enabled = true`, each time motion starts (and every `every_seconds` while it goes on) the Pi takes one picture and checks it for people with YOLOX-Nano, a small open model (Apache-2.0, by Megvii) that `install.sh` downloads to `/usr/local/share/localsecurecam/`. One check takes well under a second on a Pi 4 and only one runs at a time.

- Inside `detection.hours` (or all day if empty), plain motion alerts stop and you get **Person: *camera*** instead, with the picture and a red box around each person. Trees, rain, cats and headlights no longer wake you up.
- Every sighting is saved beside that day's clips (`people/` in the date folder) and listed in the app's **Alerts** tab. Clips with a person get a red **Person** tag. They are cleaned up with the footage.
- Test the model on any photo: `localsecurecam find-people photo.jpg` prints what it found and saves `photo.people.jpg` with the boxes.
- Too many false alarms: raise `min_score` (say 0.6). Missing people far from the camera: lower it (say 0.4).
- Camera mounted on its side or upside down (people lie sideways in the picture): the model misses most of them. Set `person_rotate` on that camera to 90, 180 or 270 (degrees clockwise) so people stand upright. Try each with `localsecurecam find-people photo.jpg --rotate 270` to see which finds you. The saved picture and the alert are turned the same way.

### Watch zones

A camera that sees a road or a neighbour's yard sends alerts for every passer-by. In the app, tap a camera, then **Watch zones**, and drag on the picture to mark the part to watch, such as your gate and driveway. Up to 8 zones per camera.

- A person counts only when their feet (the bottom middle of their box) are inside a zone, so include the ground where people walk.
- With no zones, the whole picture counts, as before.
- Zones only decide person alerts and sightings. Recording, motion and backups are not affected.
- People seen outside every zone show in the log as `nobody seen (1 outside the watch zones)`.
- Zones are saved in `cameras.json` in the state folder and survive restarts. `POST /api/cameras/{id}/zones` with `{"zones":[{"x":0.1,"y":0.5,"w":0.5,"h":0.4}]}` (fractions of the picture) sets them; an empty list clears them.

### Tamper alerts

Once a minute the Pi shrinks each recording camera's picture to a tiny grey grid and compares it with the views that are normal for that camera. If the picture goes almost blank, or shows something different from usual, for 3 checks in a row, you get an urgent alert with the picture:

- **Camera covered or dark:** someone covered the lens, or its night vision stopped.
- **Camera view changed:** it was turned or knocked.

A quiet alert follows when the view is back to normal. If a changed view stays for an hour, it's kept as a new normal view and you're told once, so a camera you moved on purpose stops alerting. A blank picture is never kept as normal.

- For the first day (`learn_hours`, 24 by default) it only learns, so it sees both daylight and night vision. Nothing alerts during that time. The log says `learning what the camera normally sees`.
- Brightness changes, people and animals passing don't count, since pictures are compared by their pattern and one odd picture isn't enough.
- While a camera looks tampered with, the app and dashboard show it as a problem.
- Learned views are kept in `tamper.json` in the state folder. Delete that file and restart to learn again, for example after re-aiming every camera.
- Turn it off with `[tamper] enabled = false`.

### Morning summary

With alerts on, the Pi sends one quiet alert each morning (07:00 by default) about the last 24 hours:

```
Morning summary: a person was seen
Seen: Front gate 02:40.
Both cameras are recording.
Backup: 38 clips saved to the cloud.
Drive 64% free.
```

- The title says **all quiet**, **a person was seen**, or **needs a look** when a camera isn't recording, the drive is missing or nearly full, or backups are stuck.
- Change the time or turn it off in the app (**System > Morning summary**), which also has **Send one now**. Or set `summary_time` under `[alerts]` (`""` turns it off); the app's choice wins and is kept in `summary.json` in the state folder.
- It comes even while you're home or alerts are paused, since it's quiet and only once a day. If the Pi was off at that time, it is sent when the Pi comes back, up to two hours late.

### Pause alerts while you're home

List your phones under `[home]` and motion and person alerts stop while any of them is on the home Wi-Fi. Recording carries on, and camera and drive alerts still come. Person checks stop too, which saves the Pi's CPU.

```toml
[home]
phones = ["192.168.31.50"]
away_after_minutes = 10
```

- Every `check_every_seconds` (30) the Pi sends each phone one tiny packet and looks in `/proc/net/arp` for its answer. A phone on the Wi-Fi answers even while asleep. Nothing needs installing on the phone.
- Phones drop off the Wi-Fi now and then, so alerts only come back once no phone has been seen for `away_after_minutes`.
- Find the phone's address in its Wi-Fi settings, or in your router's list of devices. Give it a fixed address in the router (DHCP reservation), or the Pi may lose track of it. On Android, also check that the phone uses the same private address for your home Wi-Fi each time (Wi-Fi > your network > Privacy), which is the default.
- `localsecurecam check-config` shows the phones, and the log says `you're home` and `alerts back on` as you come and go. The dashboard and the app show **Home** while alerts are paused this way.

### Alerts in the phone app (Firebase)

The phone app can get alerts itself, with the picture, through your own free Firebase project. The Pi sends to Google, Google wakes the phone. At home the notification shows the full picture from the Pi; away from home it shows a small preview that travels inside the message.

1. Go to console.firebase.google.com and create a project (Analytics not needed).
2. **Add app > Android**, package name `com.lomivara.localsecurecam`. Download `google-services.json` and put it in `app/android/app/`, then build the app again. (It's in `.gitignore`.)
3. **Project settings > Service accounts > Generate new private key**. Copy the file to the Pi and install it: `sudo install -m 640 -o root -g localsecurecam firebase-key.json /etc/localsecurecam/firebase.json`, then delete the copy. This key can send messages to your app, so keep it private.
4. In the config add `[alerts.fcm]` with `service_account = "/etc/localsecurecam/firebase.json"`, set `[alerts] enabled = true`, and run `./scripts/restart.sh`.
5. Open the app, go to **Alerts** and allow notifications. The tab says when alerts will come to this phone. **Send test alert** on the dashboard checks the whole path.

A phone that signs out stops getting alerts, and so does every phone when the password changes, until someone signs in on it again. A build without `google-services.json` works as before, just without app alerts.

## Health monitoring

The dashboard's **Health** panel shows, for each camera: its state, when it last wrote video, today's clip count and size, how many times ffmpeg had to be restarted, and the last error. It also shows drive space and alert status.

`GET /health` (no login) answers **200** when everything is fine and **503** when a camera can't record, has stopped writing video, or the drive is missing or nearly full. Point Uptime Kuma or a similar monitor at the `https://` address, and tell it to accept the Pi's own certificate. `GET /api/health` (login required) gives the full details.

### When a camera's address changes

Home routers hand out addresses that can change, for example after a power cut, and a camera at a new address stops recording. The Pi follows it:

- While a camera records, the Pi notes its hardware (MAC) address and saves it in `camera_addresses.json` in the state folder.
- If the camera can't be reached for a minute, the Pi looks for that hardware address on the network: first in its neighbour table, then by sending one tiny packet to every address in the camera's /24 network. It searches at most every 5 minutes per camera.
- When it finds the camera at a new address, recording, motion detection, live view and pictures switch to it, a **Camera found** alert says where it went, and the Health page shows the new address. It keeps using it after a restart. config.toml isn't changed; if you edit the camera's address there, yours wins.
- This works for cameras given by IP address on the same network as the Pi. A fixed address for each camera in the router (DHCP reservation) is still the best fix.

## Export and tamper evidence

Under **Recordings**, pick a day, set **From** and **to** (playing a clip fills them in) and press **Make one video**. You get one MP4 of that range (up to `export.max_minutes`, default 120) and a text report to download. Exports are kept for `export.keep_hours` (default 24) in `recordings_dir/.exports`.

How the evidence works:

- About a minute after each clip is finished, its size and SHA-256 are written to `hashes.log` in the day folder. Each line also holds the hash of the line before it, so the lines form a chain.
- If someone edits a clip, its hash no longer matches. If someone deletes a clip, the chain still lists it. If someone also deletes its line from `hashes.log`, the chain breaks at the next line.
- Clips you delete with the Delete button (in the dashboard or the phone app) are noted in `deleted.log` in the day folder, with who deleted them and when. The check then shows them as deleted on purpose rather than missing. The clip being recorded right now can't be deleted.
- **Check this day's footage** re-hashes every clip and reports how many match, changed, are missing or aren't hashed yet (the clip being recorded).
- The export report lists each source clip with its hash and whether it still matches, the day's last chain hash, and the SHA-256 of the exported file. Keep the report with the video; anyone can check the video later with `sha256sum`.

This shows footage wasn't changed after it was recorded. It can't stop someone with full control of the Pi from rewriting both the clips and a whole new chain; for that, keep a copy elsewhere (the backup below, or the report's last chain hash sent to yourself).

## Schedules and pausing alerts

- `record_hours = "18:00-08:00"` on a camera records only in those hours (the window can cross midnight). The app starts and stops the camera when the window opens and closes; if you start or stop it by hand in between, that holds until the next change. Health shows "Outside its recording hours" instead of a problem.
- The **Motion alerts on / paused** button at the top of the dashboard pauses motion alerts without stopping recording (camera-offline and drive alerts still go out). The choice is saved in `/var/lib/localsecurecam/state.json`, so it survives a restart. `alerts.motion_hours` still applies on top of it.

## Sound

Turn sound on or off for each camera with the **Sound** button on the dashboard, or from the camera's menu in the phone app. The change applies straight away (the current clip ends and a new one starts) and is remembered across restarts, in `cameras.json` in the state folder. `audio = true` in the config sets where a camera starts before you've used the button. Sound is converted to AAC (64 kbit/s, 16 kHz), which costs a little CPU; video is still copied as-is. A camera without sound just records video. Recording sound may be restricted where you live, especially facing a street or a neighbour's property, so check the rules before turning it on.

## Off-site backup

Clips can be copied as they finish to Google Drive (or anything [rclone](https://rclone.org) supports), so footage survives the Pi or the pendrive being stolen.

1. Install rclone and set up the remote **as the recorder's user**, whose rclone settings are kept in the state folder:

   ```
   sudo apt install -y rclone
   sudo install -d -m 700 -o localsecurecam -g localsecurecam /var/lib/localsecurecam/rclone
   sudo -u localsecurecam rclone --config /var/lib/localsecurecam/rclone/rclone.conf config
   ```

   If you had set it up as your own user before, `install.sh` copies that over once. The old copy in `~/.config/rclone` still works for anything running as you, so remove it there once backups go through: `rclone config delete gdrive`.

   Choose `n` (new remote), name it `gdrive`, storage `drive`, leave client id and secret empty, and pick scope `drive.file` (rclone can then see only the files it makes). The Pi has no browser, so answer `n` to "Use web browser" and run the `rclone authorize "drive" ...` line it shows on a computer that has rclone and a browser, then paste the result back.

2. Check it works: `sudo -u localsecurecam rclone --config /var/lib/localsecurecam/rclone/rclone.conf lsd gdrive:`

   Once it's on, each clip in the dashboard and the phone app shows **Backed up**, **Uploading soon** or **Upload failed**, and the phone app can list only the backed-up clips.

3. In the config:

   ```toml
   [backup]
   enabled = true
   remote = "gdrive:LocalSecureCam"
   motion_only = true       # false copies every clip (a lot of upload)
   bandwidth_limit = "1M"   # keep some upload speed for everything else
   remote_keep_days = 30
   hours = "18:00-06:00"    # only clips from these hours; leave out for any time
   delete_after_backup = true  # remove each clip from the Pi once it's uploaded
   ```

   To leave a camera out of the backup, add `backup = false` to its `[[cameras]]` block.

With `delete_after_backup = true`, a clip is removed from the Pi only after rclone has uploaded it and checked it arrived whole. It's noted in `deleted.log` (by `backup`), so the clip check shows it as deleted on purpose, and it no longer appears in the dashboard or app: watch it in Google Drive instead. Clips outside the backup hours stay on the Pi as usual.

### A small copy for the cloud (less data)

Full clips can be large. Most cameras also send a second, low-quality stream; give it as `backup_url` and the Pi records it beside the full clips and uploads that instead:

```toml
[[cameras]]
id = "camera1"
url = "rtsp://192.168.31.196:554/"
backup_url = "rtsp://192.168.31.196:554/live/ch00_1"   # V380: ch00_0 is full, ch00_1 is small
```

- The small copy is copied as it comes from the camera, so it costs the Pi almost no CPU. It's recorded only during `backup.hours`, into a `small` folder inside each day folder, and has the same name in the cloud as its full clip.
- The full clip stays on the Pi until `keep_days`, even with `delete_after_backup = true`, because the cloud only has the small copy. Each small copy is removed from the Pi once it's uploaded.
- If a small copy is missing (the second stream was down), the full clip is uploaded instead and the log says so.
- See what your camera offers with `ffprobe -v error -rtsp_transport tcp -show_entries stream=codec_name,width,height -of compact "rtsp://CAMERA/live/ch00_1"`. The log shows each upload's size, like `backed up ... (small copy, 9 MB)`.

If the Health panel shows `rateLimitExceeded`, Google is limiting rclone's shared app. Make your own free client ID ([rclone's guide](https://rclone.org/drive/#making-your-own-client-id)), then run the `rclone ... config` command from step 1, edit `gdrive`, and enter the client id and secret.

Uploads run one at a time. rclone gives up on a connection that goes quiet for 2 minutes, and a clip's upload is stopped after 15 minutes plus a minute per 12 MB (at most an hour). A failed clip is tried again after 10 minutes, then 20, 40 and so on up to 2 hours, so it can't hold up the others, and the last error, with rclone's own reason, shows on the Health panel. Clips from earlier days that never went up are tried again every 10 minutes, oldest first. Once a day, backups older than `remote_keep_days` are deleted from the remote. Clips are copied as they are, so anyone with access to that Google account can watch them.

## Encrypting the drive

If the pendrive is stolen, encrypted footage can't be watched. This uses LUKS, the standard Linux disk encryption. **Formatting erases everything on the drive**, so copy off anything you want to keep first, and check the device name twice.

```
sudo apt install -y cryptsetup
lsblk -o NAME,SIZE,MODEL,MOUNTPOINT      # find the pendrive, e.g. sda1
sudo systemctl stop localsecurecam
sudo umount /mnt/cctv
sudo cryptsetup luksFormat /dev/sda1     # ERASES the drive; pick a long passphrase and write it down
sudo cryptsetup open /dev/sda1 cctv      # asks for that passphrase
sudo mkfs.ext4 -L cctv /dev/mapper/cctv
```

So the Pi can unlock the drive by itself after a reboot, add a key file:

```
sudo dd if=/dev/urandom of=/root/cctv.key bs=64 count=1
sudo chmod 400 /root/cctv.key
sudo cryptsetup luksAddKey /dev/sda1 /root/cctv.key
sudo blkid -s UUID -o value /dev/sda1    # note this UUID
```

Add to `/etc/crypttab` (with your UUID):

```
cctv  UUID=your-uuid-here  /root/cctv.key  luks,nofail
```

In `/etc/fstab`, remove any old line for the pendrive (or `/mnt/cctv`) and add:

```
/dev/mapper/cctv  /mnt/cctv  ext4  defaults,noatime,nofail  0  2
```

Then reboot, check `lsblk` shows `cctv` mounted on `/mnt/cctv`, make the folder (`sudo mkdir -p /mnt/cctv/recordings && sudo chown localsecurecam: /mnt/cctv/recordings`), and set `require_encryption = true` so the app refuses to record onto a drive that isn't encrypted. `localsecurecam check-config` and the Health panel show whether the drive is encrypted.

What it protects, honestly: with the key file on the SD card, someone who takes the **pendrive alone** can't watch anything, but someone who takes the **whole Pi** can. To protect against that too, leave out the key file and the `/etc/crypttab` line (and add `noauto` to the options in the fstab line) and unlock by hand after each reboot (`sudo cryptsetup open /dev/sda1 cctv && sudo mount /mnt/cctv`); nothing records until you do. Keep the passphrase safe: without it and the key file, the footage can't be recovered.

## On a TV

Open `https://<pi-address>:8080/tv` in the TV's browser. It shows every camera as a run of still pictures, which any TV can display, and which cost the Pi far less than making video for it.

- **Signing in:** the TV has a sign-in of its own that can only watch. It can't open recordings or change anything, so it doesn't matter who picks up the remote. It lasts 180 days, or until the password changes.
- **Certificate:** the TV warns about it once, like any browser (see "HTTPS and the security code"). Choose to go on.
- **One camera on the whole screen:** press it, and press again to go back.
- **An old picture is marked:** if nothing new comes for 15 seconds, the page says since when, so you don't take a frozen picture for live.

Pictures are made only while a TV is showing the page, and stop 15 seconds after it closes. Several TVs share the same pictures. By default they come from the live view, one for each keyframe (about every 2 to 4 seconds, depending on the camera), so the camera needs no extra connection. For a smoother view, give the camera's low-quality stream:

```toml
[[cameras]]
tv_url = "rtsp://192.168.31.196:554/live/ch00_1"
```

That makes 2 pictures a second. Change it with `pictures_per_second` under `[tv]` (0 means keyframes only, the least work), and the picture size with `height`. If that stream gives no pictures, the page goes back to the live view. A camera with `person_rotate` is shown upright.

On a test computer the Pi's part of the work took 3 to 4% of one processor core per camera. A Pi's cores are slower, so expect a few times that; `top` on the Pi shows it as `ffmpeg` while the TV is on.

## Phone app

`app/` has a Flutter app for Android (it should also build for iPhone) with live view, an **Alerts** tab with everyone the Pi has seen, phone notifications through Firebase (see *Alerts in the phone app*), recordings with thumbnails and Person tags (save any clip to the phone's gallery with the download button), the health summary and the motion alerts on/paused switch. It signs in with the same username and password as the dashboard. See `app/README.md` to build it.

## Settings worth knowing

- **Motion sensitivity**: `motion.threshold` (0 to 1, default 0.02). Lower catches smaller movement and more false alarms (trees, rain, night noise). If the camera has a low-resolution sub-stream, set `motion_url` for that camera to make detection much cheaper.
- **Live view** uses hls.js from the jsDelivr CDN for Chrome and Firefox (Safari plays HLS natively), so the viewing device needs internet access for live view. Recordings play without it.
- **H.265 cameras**: recordings are saved as-is. Chrome and Firefox usually can't play H.265, so set the camera to H.264 if you want playback and live view in the browser.
- **Behind a reverse proxy with HTTPS**: set `https = false` and `auth.secure_cookies = true`. The login lockout counts by client IP, which will be the proxy's address.
- **ffmpeg version**: motion detection needs ffmpeg 4.1 or newer (Raspberry Pi OS Bullseye and later are fine).
- **Per-camera settings**: `keep_days`, `motion`, `motion_threshold`, `motion_alerts`, `autostart`, `record_hours`, `audio`, `backup`, `person_rotate` and `enabled` can be set on each `[[cameras]]` block. See `config.example.toml`.
- **Adding a camera**: add a `[[cameras]]` block and run `./scripts/restart.sh`. No rebuild is needed.
- **Thumbnails and the hash chain** can be turned off with `recording.thumbnails = false` and `recording.hash_chain = false`.
- Log detail: `LSC_LOG=debug` in the env file.

## API

All `/api` routes need a signed-in session. Changing requests (`POST`) also need the `X-CSRF-Token` header from `GET /api/session`, which the dashboard sends for you.

| Method | Path | What it does |
| --- | --- | --- |
| GET | `/health` | `ok`, disk free %, storage ready, each camera's status; 503 when something needs attention (no login needed) |
| GET | `/api/health` | Full health details for each camera, the drive and alerts |
| POST | `/api/login` | JSON sign-in for apps: `{"username", "password"}` gives `{"csrfToken"}` and the session cookie (no login needed) |
| POST | `/api/alerts/test?camera={id}` | Send a test alert, with a picture if a camera is given |
| POST | `/api/alerts/arm`, `/api/alerts/disarm` | Turn motion alerts on or pause them |
| GET | `/api/cameras` | Cameras with status, live availability, last motion |
| POST | `/api/cameras/{id}/start` | Start recording |
| POST | `/api/cameras/{id}/audio` | Turn sound on or off, body `{"on": true}` |
| POST | `/api/cameras/{id}/stop` | Stop recording |
| GET | `/api/cameras/{id}/dates` | Days that have recordings |
| GET | `/api/cameras/{id}/recordings?date=YYYY-MM-DD` | Clips for a day, with motion flags |
| GET | `/api/cameras/{id}/recordings/{file}` | Play a clip (`?download=1` to download) |
| DELETE | `/api/cameras/{id}/recordings/{file}` | Delete a finished clip and its thumbnail |
| GET | `/api/cameras/{id}/events?date=YYYY-MM-DD` | Motion events for a day |
| GET | `/api/cameras/{id}/live/index.m3u8` | Live HLS stream |
| GET | `/api/cameras/{id}/picture` | The camera's next picture (JPEG) for the TV page; waits up to 8 seconds for it |
| GET | `/api/cameras/{id}/thumbs/{file}` | Thumbnail (JPEG) of a clip |
| GET | `/api/cameras/{id}/verify?date=YYYY-MM-DD` | Re-hash a day's clips and check the hash chain |
| POST | `/api/cameras/{id}/export` | Export `{"from": "YYYY-MM-DDTHH:MM:SS", "to": ...}` as one MP4 and a report |
| GET | `/api/exports`, `/api/exports/{file}` | List exports, download one |
| GET | `/api/people?date=YYYY-MM-DD` | People seen that day, all cameras, newest first |
| GET | `/api/cameras/{id}/people/{date}/{file}` | A sighting's picture (JPEG, with boxes) |
| GET | `/api/push` | Whether app alerts and person detection are on, and how many phones get alerts |
| POST | `/api/push/register`, `/api/push/unregister` | Add or remove a phone's Firebase token, body `{"token"}` |

The old `GET /camera/{id}/start` and `/stop` links are gone: start and stop are now `POST` and need a login.

## Development

```
cd server
cargo test
cargo run -- --config config.example.toml
```
