#!/usr/bin/env bash
# Checks the settings and restarts LocalSecureCam, without building anything.
# Use it after editing /etc/localsecurecam/config.toml or env:
#
#   ./scripts/restart.sh
#
# If the setup script stopped at the settings check, this also finishes the
# setup (installs and starts the service). After a `git pull`, use
# ./scripts/install.sh instead so the new code is built.
set -euo pipefail

# shellcheck source=lib.sh
. "$(dirname "${BASH_SOURCE[0]}")/lib.sh"

[ "$(id -u)" -ne 0 ] || die "run this as your normal user, not with sudo. It asks for sudo itself."
[ -x "$BIN" ] || die "$BIN isn't installed yet. Run ./scripts/install.sh first."
sudo test -f "$CONFIG" || die "$CONFIG doesn't exist yet. Run ./scripts/install.sh first."

# Keep the user the service runs as; only install.sh changes it.
USER_NOW="$(unit_user)"
if [ -z "$USER_NOW" ]; then
  make_own_user
  USER_NOW="$OWN_USER"
fi
use_user "$USER_NOW"

check_and_start ./scripts/restart.sh
