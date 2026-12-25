#!/usr/bin/env bash
# scripts/mavis_power.sh
# What the power key does, for binding in your compositor where the
# desktop has no shortcuts portal for mavis-key: starts MAVIS when it isn't
# running, closes it when it is. Closing is the same as Ctrl+C (memory saved,
# the worker stopped); if it hasn't closed after 15 seconds, stop_mavis.sh
# ends it.
set -uo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo="$(dirname "$here")"

if [ -n "${XDG_RUNTIME_DIR:-}" ] && [ -d "$XDG_RUNTIME_DIR" ]; then
    socket="$XDG_RUNTIME_DIR/mavis/hotkey.sock"
else
    socket="$HOME/.cache/mavis/mavis/hotkey.sock"
fi
notify() { if command -v notify-send >/dev/null 2>&1; then notify-send -a MAVIS "MAVIS" "$1"; fi; }

if pgrep -u "$(id -u)" -x mavis_core >/dev/null; then
    python3 -c '
import socket, sys
s = socket.socket(socket.AF_UNIX)
s.connect(sys.argv[1])
s.sendall(b"quit\n")
' "$socket" 2>/dev/null
    for _ in $(seq 30); do
        pgrep -u "$(id -u)" -x mavis_core >/dev/null || { notify "Closed"; exit 0; }
        sleep 0.5
    done
    bash "$here/stop_mavis.sh" >/dev/null
    notify "Closed (it wasn't responding)"
    exit 0
fi

# Started the way it was installed: the login service, the mavis command,
# or else straight from this copy.
if [ -f "$HOME/.config/systemd/user/mavis.service" ]; then
    systemctl --user start mavis.service
elif [ -x "$HOME/.local/bin/mavis" ]; then
    setsid -f "$HOME/.local/bin/mavis" </dev/null >/dev/null 2>&1
else
    binary="$repo/mavis_core/target/release/mavis_core"
    [ -x "$binary" ] || { notify "Not built yet: run scripts/install.sh"; exit 1; }
    mkdir -p "$repo/logs"
    (
        cd "$repo/mavis_core" || exit 1
        [ -x "$repo/.venv/bin/python" ] && export MAVIS_PYTHON_PATH="$repo/.venv/bin/python" PATH="$repo/.venv/bin:$PATH"
        export RUST_LOG="${RUST_LOG:-info}"
        setsid -f "$binary" </dev/null >>"$repo/logs/mavis.log" 2>&1
    )
fi
notify "Starting"