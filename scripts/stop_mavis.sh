#!/usr/bin/env bash
# scripts/stop_mavis.sh
# Ends MAVIS at once, even when it isn't responding: its core, its worker
# (and the models with them) and its voice. Apps it opened keep running.
# Bind it to a key in your compositor; the README shows how.
pkill -KILL -x mavis_core
pkill -KILL -f -- '-m mavis\.worker'
pkill -KILL -f 'mavis_tts_'
rm -f /tmp/mavis_worker.sock
echo "MAVIS stopped."