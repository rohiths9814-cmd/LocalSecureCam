# Shared by install.sh and restart.sh. Not meant to be run on its own.
# shellcheck shell=bash

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ETC=/etc/localsecurecam
CONFIG="$ETC/config.toml"
ENVFILE="$ETC/env"
BIN=/usr/local/bin/localsecurecam
UNIT=/etc/systemd/system/localsecurecam.service
STATE=/var/lib/localsecurecam
RCLONE_CONF="$STATE/rclone/rclone.conf"

say()  { printf '\n\033[1m==> %s\033[0m\n' "$*"; }
warn() { printf '\033[33mNote:\033[0m %s\n' "$*"; }
die()  { printf '\033[31mError:\033[0m %s\n' "$*" >&2; exit 1; }

# The person running the script, and the user the recorder has to itself.
ME="$(id -un)"
OWN_USER=localsecurecam
# The user the service runs as; use_user sets both.
RUN_USER=""
RUN_GROUP=""

use_user() {
  RUN_USER="$1"
  RUN_GROUP="$(id -gn "$1" 2>/dev/null || echo "$1")"
}

# The user the installed service runs as now (empty if there's no service).
unit_user() {
  [ -f "$UNIT" ] || return 0
  sed -n 's/^User=//p' "$UNIT" | head -n1
}

# A text setting from the config: setting NAME.
setting() {
  sudo sed -n "s/^[[:space:]]*$1[[:space:]]*=[[:space:]]*\"\\([^\"]*\\)\".*/\\1/p" "$CONFIG" | head -n1
}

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

# --- The recorder's own user --------------------------------------------------

# Prints why the recorder can't have its own user on this Pi, if anything.
own_user_problem() {
  local name path rec_dir probe
  # The service can't look inside people's home folders.
  for name in recordings_dir state_dir service_account model ffmpeg rclone; do
    path="$(setting "$name")"
    case "$path" in
      /home/*|/root/*) echo "$name in $CONFIG is inside a home folder ($path)"; return ;;
    esac
  done
  # Drives formatted as FAT, exFAT or NTFS don't remember who owns a file.
  rec_dir="$(setting recordings_dir)"
  if [ -n "$rec_dir" ] && sudo test -d "$rec_dir"; then
    probe="$rec_dir/.owner-check"
    if ! sudo touch "$probe" 2>/dev/null \
        || ! sudo chown "$OWN_USER" "$probe" 2>/dev/null \
        || [ "$(sudo stat -c %U "$probe" 2>/dev/null)" != "$OWN_USER" ]; then
      echo "the drive at $rec_dir can't change who owns its files (use ext4)"
    fi
    sudo rm -f "$probe"
  fi
}

make_own_user() {
  id "$OWN_USER" >/dev/null 2>&1 && return
  say "Making a user for the recorder"
  sudo useradd --system --user-group --home-dir "$STATE" --no-create-home \
    --shell /usr/sbin/nologin "$OWN_USER"
}

# Gives a folder and all in it to the service's user, and keeps other users
# out. Skips the work when that's already so.
hand_over() {
  sudo test -d "$1" || return 0
  if [ -n "$(sudo find "$1" \( ! -user "$RUN_USER" -o ! -group "$RUN_GROUP" \) -print -quit)" ]; then
    echo "Handing $1 to $RUN_USER"
    sudo chown -R "$RUN_USER:$RUN_GROUP" "$1"
  fi
  if [ -n "$(sudo find "$1" ! -type l -perm /o+rwx -print -quit)" ]; then
    sudo chmod -R o-rwx "$1"
  fi
}

# Copies the backup's sign-in (rclone's settings) from the person who set it
# up to the recorder's own user. The original stays where it is.
carry_backup_login() {
  local mine remote
  [ "$RUN_USER" = "$OWN_USER" ] || return 0
  # Only when backup is on. Turned on later, restart.sh gets here again.
  sudo sed -n '/^\[backup\]/,/^\[/p' "$CONFIG" | grep -Eq '^[[:space:]]*enabled[[:space:]]*=[[:space:]]*true' || return 0
  remote="$(setting remote)"
  if [ -z "$remote" ] || sudo test -f "$RCLONE_CONF"; then return 0; fi
  command -v rclone >/dev/null || return 0
  mine="$(rclone config file 2>/dev/null | tail -n1)"
  if [ ! -f "$mine" ]; then
    warn "no rclone settings found for $ME, so backup can't sign in yet. Set it up with:"
    warn "  sudo -u $OWN_USER rclone --config $RCLONE_CONF config"
    sudo install -d -m 700 -o "$RUN_USER" -g "$RUN_GROUP" "$(dirname "$RCLONE_CONF")"
    return 0
  fi
  say "Copying the backup sign-in to the recorder's user"
  sudo install -d -m 700 -o "$RUN_USER" -g "$RUN_GROUP" "$(dirname "$RCLONE_CONF")"
  sudo install -m 600 -o "$RUN_USER" -g "$RUN_GROUP" "$mine" "$RCLONE_CONF"
  if (cd / && sudo -u "$RUN_USER" timeout 60 rclone --config "$RCLONE_CONF" lsf --max-depth 1 "$remote" >/dev/null 2>&1); then
    echo "Backup can still reach $remote."
    warn "programs that run as $ME can still use the old copy in $mine."
    warn "Once new clips show as backed up, remove it there with: rclone config delete ${remote%%:*}"
  else
    warn "couldn't reach $remote just now. If backups fail, check with:"
    warn "  sudo -u $RUN_USER rclone --config $RCLONE_CONF lsd ${remote%%:*}:"
  fi
}

# Makes sure the service's user owns, or can read, everything it needs.
hand_over_files() {
  local rec_dir="$1" key live state
  state="$(setting state_dir)"
  sudo install -d -m 700 -o "$RUN_USER" -g "$RUN_GROUP" "${state:-$STATE}"
  hand_over "${state:-$STATE}"
  if [ -n "$rec_dir" ]; then hand_over "$rec_dir"; fi
  # Live view's pieces, in memory: left over from the last run.
  live="$(sudo sed -n '/^\[live\]/,/^\[/s/^[[:space:]]*dir[[:space:]]*=[[:space:]]*"\([^"]*\)".*/\1/p' "$CONFIG" | head -n1)"
  hand_over "${live:-/dev/shm/localsecurecam-live}"
  # The Firebase key for app alerts: only root may change it.
  key="$(setting service_account)"
  if [ -n "$key" ] && sudo test -f "$key"; then
    sudo chown "root:$RUN_GROUP" "$key"
    sudo chmod 640 "$key"
  fi
  carry_backup_login
}

# The service file for the user it runs as. Run as a person, it may use that
# person's home, where rclone keeps its settings, unless the recorder already
# has its own copy: the one in the home folder may be gone by then.
render_unit() {
  local drop=()
  if [ "$RUN_USER" = "$OWN_USER" ]; then
    cat "$REPO/systemd/localsecurecam.service"
    return
  fi
  sudo test -f "$RCLONE_CONF" || drop=(-e '/^Environment=RCLONE_CONFIG=/d')
  sed -e "s/^User=.*/User=$RUN_USER/" -e "s/^Group=.*/Group=$RUN_GROUP/" \
    -e '/^ProtectHome=/d' "${drop[@]}" "$REPO/systemd/localsecurecam.service"
}

# --- Checking and starting ----------------------------------------------------

# Checks the settings, makes the footage folder, installs the service if
# needed and (re)starts it. $1 is the script to run again after a fix.
check_and_start() {
  local again="$1" problem
  if [ "$RUN_USER" = "$OWN_USER" ]; then
    problem="$(own_user_problem)"
    if [ -n "$problem" ]; then
      warn "the recorder can't have its own user yet: $problem."
      warn "It runs as $ME for now. Fix that, then run ./scripts/install.sh again."
      use_user "$ME"
    fi
  fi
  # The settings can hold camera passwords: only root and the service may read them.
  sudo chown "root:$RUN_GROUP" "$CONFIG"
  sudo chmod 640 "$CONFIG"
  if sudo test -f "$ENVFILE"; then
    sudo chown "root:$RUN_GROUP" "$ENVFILE"
    sudo chmod 640 "$ENVFILE"
  fi

  say "Checking the settings"
  if ! sudo bash -c "$(declare -f check_config); check_config \"\$@\"" _ "$ENVFILE" "$BIN" "$CONFIG"; then
    die "the settings have a problem (shown above). Fix $CONFIG or $ENVFILE, then run $again again."
  fi

  [ -d /run/systemd/system ] || die "systemd isn't running here, so the service can't be set up. Start it by hand: $BIN --config $CONFIG"

  local before
  before="$(unit_user)"
  if [ -n "$before" ] && [ "$before" != "$RUN_USER" ]; then
    say "The service now runs as $RUN_USER instead of $before"
    echo "Recording stops for a moment while its files are handed over."
    sudo systemctl stop localsecurecam || true
  fi

  # Footage folder: make sure the service user can write to it.
  local rec_dir mount port ip
  rec_dir="$(setting recordings_dir)"
  mount="$(setting require_mount)"
  if [ -n "$mount" ] && ! mountpoint -q "$mount"; then
    warn "$mount is not a mounted drive, so nothing will record until one is mounted there."
    warn "Mount your pendrive, SD card or SSD there (see \"The recording drive\" in README.md), or remove"
    warn "require_mount from $CONFIG to record to the system drive. Then run $again again."
    rec_dir=""
  elif [ -n "$rec_dir" ]; then
    sudo mkdir -p "$rec_dir"
  fi
  # In a subshell, so a file that can't be handed over is noticed without
  # leaving the recorder stopped.
  local rc
  set +e
  (set -e; hand_over_files "$rec_dir")
  rc=$?
  set -e
  if [ "$rc" -ne 0 ] && [ "$RUN_USER" = "$OWN_USER" ]; then
    warn "not everything could be handed over (see above), so the recorder keeps running as ${before:-$ME}."
    use_user "${before:-$ME}"
    sudo chown "root:$RUN_GROUP" "$CONFIG" "$ENVFILE"
    hand_over_files "$rec_dir"
  elif [ "$rc" -ne 0 ]; then
    die "some files couldn't be handed to $RUN_USER (see above)."
  fi

  if ! render_unit | sudo cmp -s - "$UNIT"; then
    say "Setting up the service to run as $RUN_USER"
    if [ -f "$UNIT" ]; then sudo cp "$UNIT" "$UNIT.old"; fi
    render_unit | sudo tee "$UNIT" >/dev/null
    sudo systemctl daemon-reload
    sudo systemctl enable localsecurecam >/dev/null 2>&1
  fi

  say "Restarting LocalSecureCam"
  sudo systemctl restart localsecurecam
  sleep 4
  if ! systemctl is-active --quiet localsecurecam; then
    sudo journalctl -u localsecurecam -n 30 --no-pager || true
    if [ "$RUN_USER" = "$OWN_USER" ]; then
      warn "to run the recorder as $ME again, as before: ./scripts/install.sh --as-me"
    fi
    die "the service didn't start. The last log lines are above."
  fi
  if sudo journalctl -u localsecurecam --since "-6 s" --no-pager 2>/dev/null | grep -i "permission denied"; then
    warn "the recorder was refused a file (shown above). Run $again again; if it stays, send me these lines."
  fi

  port=$(sudo sed -n 's/^listen[[:space:]]*=[[:space:]]*".*:\([0-9]*\)".*/\1/p' "$CONFIG" | head -n1)
  ip=$(hostname -I 2>/dev/null | awk '{print $1}')
  say "LocalSecureCam is running"
  if sudo grep -Eq '^[[:space:]]*https[[:space:]]*=[[:space:]]*false' "$CONFIG"; then
    echo "Dashboard:     http://${ip:-<pi-address>}:${port:-8080}"
    warn "https = false, so passwords and video aren't encrypted, and the phone app can't connect."
  else
    echo "Dashboard:     https://${ip:-<pi-address>}:${port:-8080}"
    # The first start makes the certificate, which can take a few seconds.
    local code="" _
    for _ in $(seq 20); do
      if code="$(sudo "$BIN" security-code --config "$CONFIG" 2>/dev/null)"; then break; fi
      sleep 1
    done
    echo "Security code: ${code:-not ready yet; see it with: sudo localsecurecam security-code}"
    echo "               The phone app shows this code when you sign in. Check that it's the same."
    echo "               A browser warns about the certificate, because the Pi made it itself."
  fi
  echo "Live log:      journalctl -u localsecurecam -f"
}
