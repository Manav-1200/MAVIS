#!/usr/bin/env bash
# scripts/stop_mavis.sh
# Ends MAVIS at once, even when it isn't responding: its core, its worker
# (and the models with them) and its voice. Apps it opened keep running,
# and so does an update the root service is in the middle of.
# Bind it to a key in your compositor; the README shows how.
pkill -KILL -x mavis_core
pkill -KILL -f -- '-m mavis\.worker'
pkill -KILL -f 'mavis_tts_'
if [ -n "${XDG_RUNTIME_DIR:-}" ] && [ -d "$XDG_RUNTIME_DIR" ]; then
    rm -f "$XDG_RUNTIME_DIR/mavis/worker.sock"
else
    rm -f "$HOME/.cache/mavis/mavis/worker.sock"
fi
echo "MAVIS stopped."