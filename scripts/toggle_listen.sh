#!/usr/bin/env bash
# scripts/toggle_listen.sh
# Always listening: switch listening off, or back on. Push to talk: start
# (or stop) listening for one utterance. Bind it to a key in your
# compositor; the README shows how.
set -euo pipefail
# MAVIS's sockets live in the session's private runtime folder.
if [ -n "${XDG_RUNTIME_DIR:-}" ] && [ -d "$XDG_RUNTIME_DIR" ]; then
    socket="$XDG_RUNTIME_DIR/mavis/hotkey.sock"
else
    socket="$HOME/.cache/mavis/mavis/hotkey.sock"
fi
exec python3 -c '
import socket, sys
s = socket.socket(socket.AF_UNIX)
try:
    s.connect(sys.argv[1])
except OSError:
    sys.exit("MAVIS is not running")
s.sendall(b"toggle_listen\n")
' "$socket"