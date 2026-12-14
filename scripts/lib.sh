# Shared by install.sh and restart.sh. Not meant to be run on its own.
# shellcheck shell=bash

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ETC=/etc/localsecurecam
CONFIG="$ETC/config.toml"
ENVFILE="$ETC/env"
BIN=/usr/local/bin/localsecurecam
UNIT=/etc/systemd/system/localsecurecam.service

say()  { printf '\n\033[1m==> %s\033[0m\n' "$*"; }
warn() { printf '\033[33mNote:\033[0m %s\n' "$*"; }
die()  { printf '\033[31mError:\033[0m %s\n' "$*" >&2; exit 1; }

RUN_USER="$(id -un)"
RUN_GROUP="$(id -gn)"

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

# Checks the settings, makes the footage folder, installs the service if
# needed and (re)starts it. $1 is the script to run again after a fix.
check_and_start() {
  local again="$1"
  # The settings can hold camera passwords: only root and the service may read them.
  sudo chown "root:$RUN_GROUP" "$CONFIG"
  sudo chmod 640 "$CONFIG"

  say "Checking the settings"
  if ! sudo bash -c "$(declare -f check_config); check_config \"\$@\"" _ "$ENVFILE" "$BIN" "$CONFIG"; then
    die "the settings have a problem (shown above). Fix $CONFIG or $ENVFILE, then run $again again."
  fi

  # Footage folder: make sure the service user can write to it.
  local rec_dir mount port ip
  rec_dir=$(sudo sed -n 's/^[[:space:]]*recordings_dir[[:space:]]*=[[:space:]]*"\(.*\)".*/\1/p' "$CONFIG" | head -n1)
  mount=$(sudo sed -n 's/^[[:space:]]*require_mount[[:space:]]*=[[:space:]]*"\(.*\)".*/\1/p' "$CONFIG" | head -n1)
  if [ -n "$mount" ] && ! mountpoint -q "$mount"; then
    warn "$mount is not a mounted drive, so nothing will record until one is mounted there."
    warn "Mount your pendrive, SD card or SSD there (see \"The recording drive\" in README.md), or remove"
    warn "require_mount from $CONFIG to record to the system drive. Then run $again again."
  elif [ -n "$rec_dir" ]; then
    sudo mkdir -p "$rec_dir"
    sudo chown "$RUN_USER:$RUN_GROUP" "$rec_dir"
  fi

  [ -d /run/systemd/system ] || die "systemd isn't running here, so the service can't be set up. Start it by hand: $BIN --config $CONFIG"

  if [ ! -f "$UNIT" ] || ! grep -q "^User=$RUN_USER\$" "$UNIT"; then
    say "Setting up the service to run as $RUN_USER"
    sed -e "s/^User=.*/User=$RUN_USER/" -e "s/^Group=.*/Group=$RUN_GROUP/" \
      "$REPO/systemd/localsecurecam.service" | sudo tee "$UNIT" >/dev/null
    sudo systemctl daemon-reload
    sudo systemctl enable localsecurecam >/dev/null 2>&1
  fi

  say "Restarting LocalSecureCam"
  sudo systemctl restart localsecurecam
  sleep 3
  if ! systemctl is-active --quiet localsecurecam; then
    sudo journalctl -u localsecurecam -n 30 --no-pager || true
    die "the service didn't start. The last log lines are above."
  fi

  port=$(sudo sed -n 's/^listen[[:space:]]*=[[:space:]]*".*:\([0-9]*\)".*/\1/p' "$CONFIG" | head -n1)
  ip=$(hostname -I 2>/dev/null | awk '{print $1}')
  say "LocalSecureCam is running"
  echo "Dashboard: http://${ip:-<pi-address>}:${port:-8080}"
  echo "Live log:  journalctl -u localsecurecam -f"
}
