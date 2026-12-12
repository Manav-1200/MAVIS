#!/usr/bin/env bash
# scripts/toggle_listen.sh
# Always listening: switch listening off, or back on. Push to talk: start
# (or stop) listening for one utterance. Bind it to a key in your
# compositor; the README shows how.
set -euo pipefail
exec python3 -c '
import socket, sys
s = socket.socket(socket.AF_UNIX)
try:
    s.connect("/tmp/mavis_hotkey.sock")
except OSError:
    sys.exit("MAVIS is not running")
s.sendall(b"toggle_listen\n")
'