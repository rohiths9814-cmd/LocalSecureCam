#!/usr/bin/env bash
# Installs or updates LocalSecureCam on a Raspberry Pi (or any Debian-based Linux).
#
#   git clone -b claude https://github.com/rohiths9814-cmd/LocalSecureCam.git
#   cd LocalSecureCam
#   ./scripts/install.sh
#
# Run it as your normal user (it uses sudo when it needs to). Running it again
# after a `git pull` rebuilds the server and restarts it, and keeps your
# settings and password.
#
# The recorder runs as a user of its own, "localsecurecam", so other programs
# on the Pi can't read the clips or passwords. To run it as you instead, the
# way older versions did:
#
#   ./scripts/install.sh --as-me
set -euo pipefail

# shellcheck source=lib.sh
. "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
MIN_RUST="1.85.0" # edition 2024

[ "$(id -u)" -ne 0 ] || die "run this as your normal user, not with sudo. It asks for sudo itself."
[ -f "$REPO/server/Cargo.toml" ] || die "can't find server/Cargo.toml. Run this from inside the LocalSecureCam folder."
AS_ME=0
case "${1:-}" in
  '') ;;
  --as-me) AS_ME=1 ;;
  *) die "unknown option $1. The only one is --as-me." ;;
esac
command -v apt-get >/dev/null || die "this script needs a Debian-based system such as Raspberry Pi OS."

case "$(uname -m)" in
  aarch64|x86_64) ;;
  armv7l|armv6l) warn "this is a 32-bit system. It should work, but Raspberry Pi OS 64-bit is recommended." ;;
  *) warn "untested CPU type $(uname -m)." ;;
esac

# --- 1. System packages ------------------------------------------------------
say "Installing ffmpeg and build tools"
sudo apt-get update
sudo apt-get install -y ffmpeg build-essential pkg-config curl ca-certificates

# --- 2. Rust -----------------------------------------------------------------
version_ge() { [ "$(printf '%s\n%s\n' "$2" "$1" | sort -V | head -n1)" = "$2" ]; }

# shellcheck disable=SC1091
[ -f "$HOME/.cargo/env" ] && . "$HOME/.cargo/env"
if command -v rustup >/dev/null; then
  say "Updating Rust"
  rustup update stable
elif command -v cargo >/dev/null && version_ge "$(rustc --version | awk '{print $2}')" "$MIN_RUST"; then
  say "Using the installed Rust ($(rustc --version))"
else
  say "Installing Rust with rustup"
  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal
  # shellcheck disable=SC1091
  . "$HOME/.cargo/env"
fi
version_ge "$(rustc --version | awk '{print $2}')" "$MIN_RUST" \
  || die "Rust $MIN_RUST or newer is needed, found $(rustc --version)."

# --- 3. Build ----------------------------------------------------------------
say "Building the server (the first build can take 15 to 30 minutes on a Pi)"
MEM_MB=$(awk '/MemTotal/ {print int($2/1024)}' /proc/meminfo)
JOBS_ARG=()
if [ "$MEM_MB" -lt 1500 ]; then
  warn "only ${MEM_MB} MB of memory, so building one file at a time."
  JOBS_ARG=(-j 1)
elif [ "$MEM_MB" -lt 3000 ]; then
  JOBS_ARG=(-j 2)
fi
(cd "$REPO/server" && cargo build --release "${JOBS_ARG[@]}")

sudo install -m 755 "$REPO/server/target/release/localsecurecam" "$BIN"
echo "Installed $BIN"

# --- 3b. Person detection model ---------------------------------------------
# YOLOX-Nano (Apache-2.0, by Megvii), about 3.6 MB. Only used when
# [detection] is turned on, but fetched now so it's ready.
MODEL_DIR=/usr/local/share/localsecurecam
MODEL="$MODEL_DIR/yolox_nano.onnx"
MODEL_URL=https://github.com/Megvii-BaseDetection/YOLOX/releases/download/0.1.1rc0/yolox_nano.onnx
MODEL_SHA=c789161ed43c8269fcd4e67c67eeeb4e80c622da2eb296a20bc6007bd18a0b7d
if [ -f "$MODEL" ] && echo "$MODEL_SHA  $MODEL" | sha256sum -c --status; then
  say "Person detection model is already in place"
else
  say "Downloading the person detection model"
  TMP_MODEL="$(mktemp)"
  if curl --proto '=https' --tlsv1.2 -fsSL --retry 3 -o "$TMP_MODEL" "$MODEL_URL" \
      && echo "$MODEL_SHA  $TMP_MODEL" | sha256sum -c --status; then
    sudo mkdir -p "$MODEL_DIR"
    sudo install -m 644 "$TMP_MODEL" "$MODEL"
    echo "Saved $MODEL"
  else
    warn "couldn't download the person model; person detection stays off until this script runs again."
  fi
  rm -f "$TMP_MODEL"
fi

# --- 3c. The user it runs as ---------------------------------------------------
if [ "$AS_ME" = 1 ]; then
  use_user "$ME"
  warn "running the recorder as $ME, so anything else that runs as $ME can read its clips and passwords."
else
  make_own_user
  use_user "$OWN_USER"
fi

# --- 4. Settings ---------------------------------------------------------------
sudo mkdir -p "$ETC"
NEW_CONFIG=0
if sudo test -f "$CONFIG"; then
  say "Keeping your settings in $CONFIG"
else
  say "Creating $CONFIG from the example"
  sudo install -m 640 -o root -g "$RUN_GROUP" "$REPO/server/config.example.toml" "$CONFIG"
  NEW_CONFIG=1
fi

if [ "$NEW_CONFIG" = 1 ] && [ -t 0 ]; then
  echo
  echo "Now set your camera addresses (the [[cameras]] entries) and where footage goes."
  echo "Camera passwords can go in $ENVFILE as NAME=value and be written \${NAME} in the config."
  read -r -p "Open the settings in nano now? [Y/n] " ans
  case "${ans:-y}" in
    [Nn]*) warn "edit $CONFIG later, then run: sudo systemctl restart localsecurecam" ;;
    *) sudo nano "$CONFIG" ;;
  esac
fi

# --- 5. Dashboard password ---------------------------------------------------
sudo touch "$ENVFILE"
sudo chown "root:$RUN_GROUP" "$ENVFILE"
sudo chmod 640 "$ENVFILE"
if sudo grep -q '^LSC_PASSWORD_HASH=' "$ENVFILE" || sudo grep -q '^[[:space:]]*password_hash[[:space:]]*=' "$CONFIG"; then
  say "Keeping your dashboard password"
elif [ -t 0 ]; then
  say "Choose the dashboard password (10 characters or more)"
  HASH=""
  for _ in 1 2 3; do
    if HASH="$("$BIN" hash-password)"; then break; fi
    HASH=""
  done
  [ -n "$HASH" ] || die "no password was set. Run this script again to try once more."
  printf "LSC_PASSWORD_HASH='%s'\n" "$HASH" | sudo tee -a "$ENVFILE" >/dev/null
  unset HASH
  echo "Saved the password hash in $ENVFILE."
else
  warn "no password set. The server will make a temporary one at each start and print it in its log."
fi

# --- 6. Check the settings and start --------------------------------------
check_and_start ./scripts/install.sh
echo "After changing settings: ./scripts/restart.sh (no rebuild)."
echo "To update the app:       git pull, then ./scripts/install.sh"
