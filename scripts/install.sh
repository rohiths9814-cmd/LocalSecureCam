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
set -euo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ETC=/etc/localsecurecam
CONFIG="$ETC/config.toml"
ENVFILE="$ETC/env"
BIN=/usr/local/bin/localsecurecam
UNIT=/etc/systemd/system/localsecurecam.service
MIN_RUST="1.85.0" # edition 2024

say()  { printf '\n\033[1m==> %s\033[0m\n' "$*"; }
warn() { printf '\033[33mNote:\033[0m %s\n' "$*"; }
die()  { printf '\033[31mError:\033[0m %s\n' "$*" >&2; exit 1; }

[ "$(id -u)" -ne 0 ] || die "run this as your normal user, not with sudo. It asks for sudo itself."
[ -f "$REPO/server/Cargo.toml" ] || die "can't find server/Cargo.toml. Run this from inside the LocalSecureCam folder."
command -v apt-get >/dev/null || die "this script needs a Debian-based system such as Raspberry Pi OS."

RUN_USER="$(id -un)"
RUN_GROUP="$(id -gn)"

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

WAS_RUNNING=0
if [ -d /run/systemd/system ] && systemctl is-active --quiet localsecurecam 2>/dev/null; then
  WAS_RUNNING=1
fi
sudo install -m 755 "$REPO/server/target/release/localsecurecam" "$BIN"
echo "Installed $BIN"

# --- 4. Settings ---------------------------------------------------------------
sudo mkdir -p "$ETC"
NEW_CONFIG=0
if sudo test -f "$CONFIG"; then
  say "Keeping your settings in $CONFIG"
else
  say "Creating $CONFIG from the example"
  sudo install -m 644 "$REPO/server/config.example.toml" "$CONFIG"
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

# --- 6. Check the settings ---------------------------------------------------
say "Checking the settings"
# Reads the env file the way systemd does (no shell expansion), so ${NAME}
# in the config resolves exactly as it will for the service.
check_config() {
  local line key val
  while IFS= read -r line || [ -n "$line" ]; do
    line="${line#"${line%%[![:space:]]*}"}"
    case "$line" in ''|'#'*|';'*) continue ;; esac
    case "$line" in *=*) ;; *) continue ;; esac
    key="${line%%=*}"; val="${line#*=}"
    key="${key%"${key##*[![:space:]]}"}"
    val="${val#"${val%%[![:space:]]*}"}"
    if [ "${#val}" -ge 2 ]; then
      case "$val" in \'*\') val="${val:1:${#val}-2}" ;; \"*\") val="${val:1:${#val}-2}" ;; esac
    fi
    export "$key=$val"
  done < "$1"
  exec "$2" check-config --config "$3"
}
if ! sudo bash -c "$(declare -f check_config); check_config \"\$@\"" _ "$ENVFILE" "$BIN" "$CONFIG"; then
  die "the settings have a problem (shown above). Fix $CONFIG or $ENVFILE, then run this script again."
fi

# Footage folder: make sure the service user can write to it.
REC_DIR=$(sudo sed -n 's/^[[:space:]]*recordings_dir[[:space:]]*=[[:space:]]*"\(.*\)".*/\1/p' "$CONFIG" | head -n1)
MOUNT=$(sudo sed -n 's/^[[:space:]]*require_mount[[:space:]]*=[[:space:]]*"\(.*\)".*/\1/p' "$CONFIG" | head -n1)
if [ -n "$MOUNT" ] && ! mountpoint -q "$MOUNT"; then
  warn "$MOUNT is not a mounted drive, so nothing will record until one is mounted there."
  warn "Mount your pendrive or SSD there (see \"The recording drive\" in README.md), or remove require_mount"
  warn "from $CONFIG to record to the SD card. Then run this script again."
elif [ -n "$REC_DIR" ]; then
  sudo mkdir -p "$REC_DIR"
  sudo chown "$RUN_USER:$RUN_GROUP" "$REC_DIR"
fi

# --- 7. Service --------------------------------------------------------------
[ -d /run/systemd/system ] || die "systemd isn't running here, so the service can't be set up. Start it by hand: $BIN --config $CONFIG"

say "Setting up the service to run as $RUN_USER"
sed -e "s/^User=.*/User=$RUN_USER/" -e "s/^Group=.*/Group=$RUN_GROUP/" \
  "$REPO/systemd/localsecurecam.service" | sudo tee "$UNIT" >/dev/null
sudo systemctl daemon-reload
sudo systemctl enable localsecurecam >/dev/null 2>&1
if [ "$WAS_RUNNING" = 1 ]; then
  sudo systemctl restart localsecurecam
else
  sudo systemctl start localsecurecam
fi

sleep 3
if ! systemctl is-active --quiet localsecurecam; then
  sudo journalctl -u localsecurecam -n 30 --no-pager || true
  die "the service didn't start. The last log lines are above."
fi

PORT=$(sudo sed -n 's/^listen[[:space:]]*=[[:space:]]*".*:\([0-9]*\)".*/\1/p' "$CONFIG" | head -n1)
IP=$(hostname -I 2>/dev/null | awk '{print $1}')
say "LocalSecureCam is running"
echo "Dashboard: http://${IP:-<pi-address>}:${PORT:-8080}"
echo "Live log:  journalctl -u localsecurecam -f"
echo "To update later: git pull, then run ./scripts/install.sh again."
