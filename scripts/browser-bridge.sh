#!/usr/bin/env bash
# scripts/browser-bridge.sh
# Lets each installed browser start `mavis-bridge` for MAVIS's extension
# (native messaging), for this user only. Run after building MAVIS;
# --remove takes it away again. The extension itself is added in the
# browser: see browser/README.md.
set -euo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BRIDGE="$REPO/mavis_core/target/release/mavis-bridge"
NAME="mavis.bridge"
# Fixed by the "key" in browser/extension/manifest.json.
CHROMIUM_ID="kkpgmgaloihgebkbjhlfelflcjdjiddk"
FIREFOX_ID="browser-bridge@mavis.local"

case "$(uname -s)" in
    Darwin)
        SUPPORT="$HOME/Library/Application Support"
        CHROMIUM_DIRS=("$SUPPORT/Google/Chrome" "$SUPPORT/Chromium" "$SUPPORT/BraveSoftware/Brave-Browser" "$SUPPORT/Vivaldi" "$SUPPORT/Microsoft Edge")
        FIREFOX_DIRS=("$SUPPORT/Mozilla" "$SUPPORT/LibreWolf")
        ;;
    *)
        CONFIG="${XDG_CONFIG_HOME:-$HOME/.config}"
        CHROMIUM_DIRS=("$CONFIG/google-chrome" "$CONFIG/chromium" "$CONFIG/BraveSoftware/Brave-Browser" "$CONFIG/vivaldi" "$CONFIG/microsoft-edge")
        FIREFOX_DIRS=("$HOME/.mozilla" "$HOME/.librewolf")
        ;;
esac

# Where each browser family looks for the host's description.
chromium_hosts() { printf '%s/NativeMessagingHosts' "$1"; }
firefox_hosts() {
    case "$(uname -s)" in
        Darwin) printf '%s/NativeMessagingHosts' "$1" ;;
        *) printf '%s/native-messaging-hosts' "$1" ;;
    esac
}

if [ "${1:-}" = "--remove" ]; then
    for dir in "${CHROMIUM_DIRS[@]}"; do rm -f -- "$(chromium_hosts "$dir")/$NAME.json"; done
    for dir in "${FIREFOX_DIRS[@]}"; do rm -f -- "$(firefox_hosts "$dir")/$NAME.json"; done
    echo "Browsers can no longer reach MAVIS."
    exit 0
fi

[ -x "$BRIDGE" ] || { echo "Build MAVIS first (cargo build --release in mavis_core): $BRIDGE is missing." >&2; exit 1; }

found=0
# Only browsers that are installed (their settings folder exists).
for dir in "${CHROMIUM_DIRS[@]}"; do
    [ -d "$dir" ] || continue
    mkdir -p "$(chromium_hosts "$dir")"
    cat >"$(chromium_hosts "$dir")/$NAME.json" <<EOF
{
  "name": "$NAME",
  "description": "MAVIS browser bridge",
  "path": "$BRIDGE",
  "type": "stdio",
  "allowed_origins": ["chrome-extension://$CHROMIUM_ID/"]
}
EOF
    echo "Connected: $dir"
    found=1
done
for dir in "${FIREFOX_DIRS[@]}"; do
    [ -d "$dir" ] || continue
    mkdir -p "$(firefox_hosts "$dir")"
    cat >"$(firefox_hosts "$dir")/$NAME.json" <<EOF
{
  "name": "$NAME",
  "description": "MAVIS browser bridge",
  "path": "$BRIDGE",
  "type": "stdio",
  "allowed_extensions": ["$FIREFOX_ID"]
}
EOF
    echo "Connected: $dir"
    found=1
done
[ "$found" = 1 ] || echo "No supported browser found for this user."