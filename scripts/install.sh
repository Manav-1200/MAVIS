#!/usr/bin/env bash
# scripts/install.sh
# Installs MAVIS for this user: system packages, Rust, the Python worker
# with a model runtime built for this computer's graphics card, the models,
# and a `mavis` command. Works from a clone, or on its own:
#   curl -fsSL https://raw.githubusercontent.com/Manav-1200/MAVIS/main/scripts/install.sh | bash
# Run again to update; --uninstall removes the command, menu entry, root service and
# autostart (models and memory stay); --root-service installs only the root service;
# --backups sets up memory backups again; --keys chooses the power key again.
set -euo pipefail

REPO_URL="${MAVIS_REPO_URL:-https://github.com/Manav-1200/MAVIS.git}"
# Where MAVIS is fetched to when the installer runs on its own (MAVIS_REPO_URL
# fetches a fork instead).
HOME_DIR="${MAVIS_HOME:-$HOME/.local/share/mavis/MAVIS}"
BIN="$HOME/.local/bin"
LAUNCHER="$BIN/mavis"
# Named by MAVIS's app id, which the desktop's shortcuts portal goes by.
DESKTOP="$HOME/.local/share/applications/io.github.Manav1200.MAVIS.desktop"
OLD_DESKTOP="$HOME/.local/share/applications/mavis.desktop"
SERVICE="$HOME/.config/systemd/user/mavis.service"
KEY_SERVICE="$HOME/.config/systemd/user/mavis-key.service"
RUST_MIN="1.85"
# The voice (Kokoro) is published for Python 3.10 to 3.12 only.
PYTHON_VERSIONS=(3.12 3.11)
UV_HOME="$HOME/.cache/mavis/uv-tool"
# The root service: root-owned, so it can't be swapped for another program.
ROOT_BIN="/usr/local/lib/mavis/mavis-root"
ROOT_CONF="/etc/mavis/root.conf"
ROOT_UNIT="/etc/systemd/system/mavis-root.service"
SETTINGS="${MAVIS_CONFIG_DIR:-$HOME/.config/mavis}/config/settings.toml"
PASSFILE="$HOME/.config/mavis/backup-passphrase"
DATA="${MAVIS_DATA_DIR:-${XDG_DATA_HOME:-$HOME/.local/share}/mavis}"

say() { printf '\n\033[1m%s\033[0m\n' "$*"; }
warn() { printf '\033[33m%s\033[0m\n' "$*" >&2; }
die() { printf '\033[31m%s\033[0m\n' "$*" >&2; exit 1; }
have() { command -v "$1" >/dev/null 2>&1; }
ask_yes() { # ask_yes "question" default(y|n)
    local answer
    read -r -p "$1 [$([ "$2" = y ] && echo Y/n || echo y/N)] " answer || answer=""
    answer="${answer:-$2}"
    [[ "$answer" =~ ^[Yy] ]]
}
# version_ok HAVE NEED: HAVE is at least NEED.
version_ok() { [ "$(printf '%s\n%s\n' "$2" "$1" | sort -V | head -n1)" = "$2" ]; }

uninstall() {
    say "Removing the mavis command, menu entry, power key and autostart"
    for unit in "$SERVICE" "$KEY_SERVICE"; do
        if [ -f "$unit" ]; then
            systemctl --user disable --now "$(basename "$unit")" 2>/dev/null || true
            rm -f "$unit"
        fi
    done
    systemctl --user daemon-reload 2>/dev/null || true
    rm -f "$LAUNCHER" "$DESKTOP" "$OLD_DESKTOP"
    if [ -f "$ROOT_UNIT" ] || [ -f "$ROOT_BIN" ]; then
        say "Removing the root service (you may be asked for your password)"
        sudo systemctl disable --now mavis-root.service 2>/dev/null || true
        sudo rm -f "$ROOT_UNIT" "$ROOT_BIN" "$ROOT_CONF"
        sudo rmdir "$(dirname "$ROOT_BIN")" "$(dirname "$ROOT_CONF")" 2>/dev/null || true
        sudo systemctl daemon-reload 2>/dev/null || true
    fi
    echo "Done. Models and MAVIS's memory ($DATA), its backups and settings"
    echo "(~/.config/mavis) are kept; remove them yourself if you want."
    exit 0
}

# A small service run as root that does only these: update the system,
# install and remove packages, list, make and delete snapshots. Each is
# checked before and after it runs; it never takes a command.
install_root_service() {
    { [ "$(uname -s)" = Linux ] && have systemctl && [ -d /run/systemd/system ]; } || return 0
    local binary="$REPO/mavis_core/target/release/mavis-root"
    [ -x "$binary" ] || { warn "The root service wasn't built; skipping it."; return 0; }
    if [ ! -f "$ROOT_UNIT" ]; then
        echo "MAVIS can update the system, install and remove packages, and make snapshots"
        echo "without asking for your password, through a small service that does only those."
        echo "Each change is shown in a terminal as it runs. Removing packages and deleting a"
        echo "snapshot are still asked about first."
        ask_yes "Install it?" y || return 0
    fi
    say "Installing the root service (you may be asked for your password)"
    sudo install -D -m 0755 -o root -g root "$binary" "$ROOT_BIN"
    sudo mkdir -p "$(dirname "$ROOT_CONF")"
    printf '# Who mavis-root answers. Written by scripts/install.sh.\nowner = %s\n' "$(id -u)" | sudo tee "$ROOT_CONF" >/dev/null
    sudo tee "$ROOT_UNIT" >/dev/null <<EOF
[Unit]
Description=MAVIS root service (updates, packages, snapshots)

[Service]
ExecStart=$ROOT_BIN
Restart=on-failure
RestartSec=5
RuntimeDirectory=mavis
RuntimeDirectoryMode=0755
# Stopping or restarting the service never stops an update part-way.
KillMode=process

[Install]
WantedBy=multi-user.target
EOF
    sudo systemctl daemon-reload
    sudo systemctl enable mavis-root.service >/dev/null 2>&1
    # Restarted, so an update's new program is the one running.
    sudo systemctl restart mavis-root.service
}

# --root-service: only build and install the root service, for running
# MAVIS from a clone without installing the rest.
root_service_only() {
    have cargo || die "Rust (cargo) is needed to build it."
    say "Building the root service"
    (cd "$REPO/mavis_core" && cargo build --release --bin mavis-root) || die "The build failed."
    install_root_service
    exit 0
}

# A section of settings.toml written again; the rest of the file stays.
write_section() { # write_section name "lines"
    local rest=""
    mkdir -p "$(dirname "$SETTINGS")"
    [ -f "$SETTINGS" ] && rest="$(awk -v head="[$1]" '/^\[/{skip=($0==head)} !skip' "$SETTINGS" \
        | grep -v '^# Your own MAVIS settings' | sed '/./,$!d' || true)"
    {
        echo "# Your own MAVIS settings, kept across reinstalls. Written by scripts/install.sh."
        [ -n "$rest" ] && printf '%s\n\n' "$rest"
        echo "[$1]"
        printf '%s\n' "$2"
    } >"$SETTINGS.partial" && mv "$SETTINGS.partial" "$SETTINGS"
}

# A numbered choice; Enter takes the first. Prints the number chosen.
ask_number() { # ask_number "question" "option" ...
    local question="$1" answer i
    shift
    echo "$question" >&2
    for i in $(seq "$#"); do
        echo "  $i. ${!i}" >&2
    done
    while :; do
        read -r -p "Choose a number, or press Enter for 1: " answer || answer=""
        answer="${answer:-1}"
        [[ "$answer" =~ ^[0-9]+$ ]] && [ "$answer" -ge 1 ] && [ "$answer" -le "$#" ] && break
        echo "That isn't one of the numbers." >&2
    done
    echo "$answer"
}

passphrase_set() {
    { have secret-tool && [ -n "$(secret-tool lookup service mavis purpose backup 2>/dev/null)" ]; } || [ -s "$PASSFILE" ]
}

# Memory backups: where, how often, and the passphrase they're encrypted
# with (kept in the system keyring, or a file only you can read).
setup_backups() {
    local folder every pass again current
    # No settings file yet is no setting, not a failure.
    current="$(sed -n 's/^every *= *"\(.*\)"/\1/p' "$SETTINGS" 2>/dev/null | head -n1 || true)"
    if [ -n "$current" ] && [ "${1:-}" != again ]; then
        echo "Memory backups are set up ($current); 'bash scripts/install.sh --backups' changes them."
        return 0
    fi
    say "Memory backups"
    echo "MAVIS backs up its memory (what it knows about you, this computer and your"
    echo "preferences) as one encrypted file, keeping the newest seven. To bring it back"
    echo "after a reinstall, put a backup file in $DATA and start MAVIS."
    read -r -p "Folder for backups [$DATA/backups]: " folder || folder=""
    folder="${folder:-$DATA/backups}"
    folder="${folder/#\~/$HOME}"
    read -r -p "How often: daily, weekly or never [daily]: " every || every=""
    case "${every:-daily}" in
        w*|W*) every=weekly ;;
        n*|N*) every=never ;;
        *) every=daily ;;
    esac
    local set_pass=n
    if [ "$every" != never ]; then
        if passphrase_set; then
            # A new one only opens backups made from now on.
            ask_yes "Keep the backup passphrase you set before?" y || set_pass=y
        else
            set_pass=y
        fi
    fi
    if [ "$set_pass" = y ]; then
        echo "Backups are encrypted with a passphrase. Without it they can't be opened, so"
        echo "keep it somewhere safe. To restore old backups, use the same one as before."
        while :; do
            read -r -s -p "Passphrase: " pass || pass=""; echo
            read -r -s -p "Again: " again || again=""; echo
            [ -n "$pass" ] && [ "$pass" = "$again" ] && break
            warn "They didn't match (or were empty); try again."
        done
        if have secret-tool && printf '%s' "$pass" | secret-tool store --label="MAVIS memory backups" service mavis purpose backup 2>/dev/null; then
            rm -f "$PASSFILE"
            echo "Kept in the system keyring."
        else
            mkdir -p "$(dirname "$PASSFILE")"
            (umask 077 && printf '%s\n' "$pass" >"$PASSFILE")
            echo "No keyring answered; kept in $PASSFILE (only you can read it)."
        fi
    fi
    mkdir -p "$folder"
    write_section backup "folder = \"$folder\"
# daily, weekly or never
every = \"$every\""
    echo "Backups: $every, into $folder."
}

# The power key: the Copilot key (recommended), one of their own, or none.
# Says whether there is one.
choose_key() {
    local current key choice
    current="$(awk '/^\[/{inside=($0=="[keys]")} inside && /^power *=/' "$SETTINGS" 2>/dev/null \
        | sed 's/^power *= *"\(.*\)"/\1/' | head -n1 || true)"
    if [ -n "$current" ] && [ "${1:-}" != again ]; then
        echo "The power key is $current; 'bash scripts/install.sh --keys' changes it."
        [ "$current" != none ]
        return
    fi
    say "The power key"
    echo "One key starts MAVIS when it's off and closes it when it's on."
    choice="$(ask_number "Which key?" \
        "The Copilot key (recommended: few people use it, and no window manager binds it)" \
        "Another key of your own" \
        "No power key")"
    case "$choice" in
        1) key=Copilot ;;
        3) key=none ;;
        *)
            while :; do
                read -r -p "Your key, such as Ctrl+Alt+M (Super, Ctrl or Alt, then a letter, digit or F-key): " key \
                    || key=""
                [ -z "$key" ] && continue
                key="$("$REPO/mavis_core/target/release/mavis-key" --check "$key")" && break
            done
            ;;
    esac
    write_section keys "# Copilot, none, or a key such as Ctrl+Alt+M
power = \"$key\""
    echo "Power key: $key."
    [ "$key" != none ]
}

# --keys: choose the power key again.
keys_only() {
    [ -x "$REPO/mavis_core/target/release/mavis-key" ] || die "MAVIS isn't built yet: run the whole installer first."
    if choose_key again; then
        if [ -f "$KEY_SERVICE" ]; then
            systemctl --user restart mavis-key.service && echo "It's listening for the new key."
        else
            echo "Run the whole installer to start listening for it."
        fi
    elif [ -f "$KEY_SERVICE" ]; then
        systemctl --user disable --now mavis-key.service >/dev/null 2>&1
        rm -f "$KEY_SERVICE"
        echo "The power key is off."
    fi
    exit 0
}

# --backups: set up memory backups again.
backups_only() {
    have gpg || die "gpg is needed for backups; install it (or run the whole installer)."
    setup_backups again
    exit 0
}

# What this distribution calls the packages MAVIS needs.
detect_packages() {
    if have pacman; then
        distro=arch
        packages=(base-devel git cmake pkgconf alsa-lib python python-pip bubblewrap polkit fontconfig curl
            gnupg libsecret)
        vulkan=(vulkan-headers vulkan-icd-loader shaderc)
        install_cmd=(sudo pacman -S --needed --noconfirm)
    elif have apt-get; then
        distro=debian
        packages=(build-essential git cmake pkg-config libasound2-dev python3 python3-venv python3-dev
            python3-pip bubblewrap pkexec fontconfig curl gnupg libsecret-tools)
        vulkan=(libvulkan-dev glslc)
        install_cmd=(sudo apt-get install -y)
    elif have dnf; then
        distro=fedora
        packages=(gcc gcc-c++ git cmake pkgconf alsa-lib-devel python3 python3-devel python3-pip
            bubblewrap polkit fontconfig curl gnupg2 libsecret)
        vulkan=(vulkan-headers vulkan-loader-devel glslc)
        install_cmd=(sudo dnf install -y)
    elif have zypper; then
        distro=opensuse
        packages=(gcc gcc-c++ git cmake pkg-config alsa-devel python3 python3-devel python3-pip
            bubblewrap polkit fontconfig curl gpg2 libsecret-tools)
        vulkan=(vulkan-devel shaderc)
        install_cmd=(sudo zypper install -y)
    else
        die "No supported package manager found (pacman, apt, dnf or zypper)."
    fi
}

# The folder this script is in, if it's inside a copy of MAVIS.
local_repo() {
    local self="${BASH_SOURCE[0]:-}"
    [ -n "$self" ] && [ -f "$self" ] || return 1
    local dir
    dir="$(cd "$(dirname "$self")/.." && pwd)"
    [ -f "$dir/mavis_core/Cargo.toml" ] && echo "$dir"
}

# Run on its own (piped from curl): fetch MAVIS, or update the copy fetched
# before, then run the installer that came with it.
fetch_and_run() {
    detect_packages
    if ! have git; then
        say "Installing git"
        [ "$distro" = debian ] && sudo apt-get update
        "${install_cmd[@]}" git
    fi
    if [ -d "$HOME_DIR/.git" ]; then
        say "Updating MAVIS in $HOME_DIR"
        git -C "$HOME_DIR" pull --ff-only --quiet || warn "Couldn't update it (changed by hand?); installing what's there."
    else
        say "Fetching MAVIS into $HOME_DIR"
        mkdir -p "$(dirname "$HOME_DIR")"
        git clone --quiet "$REPO_URL" "$HOME_DIR"
    fi
    exec bash "$HOME_DIR/scripts/install.sh" "$@"
}

main() {
    # Piped from curl, the script itself arrives on standard input: questions
    # are asked at the terminal instead.
    if [ ! -t 0 ] && (: </dev/tty) 2>/dev/null; then
        exec </dev/tty
    fi
    [ "$(id -u)" -eq 0 ] && die "Run this as yourself, not as root: it asks for your password when it needs it."
    [ "$(uname -s)" = "Linux" ] || die "This installer is for Linux."

    if ! REPO="$(local_repo)"; then
        fetch_and_run "$@"
    fi
    VENV="$REPO/.venv"
    [ "${1:-}" = "--uninstall" ] && uninstall
    [ "${1:-}" = "--root-service" ] && root_service_only
    [ "${1:-}" = "--backups" ] && backups_only
    [ "${1:-}" = "--keys" ] && keys_only
    detect_packages
    # --- System packages --------------------------------------------------------

    say "Installing system packages ($distro)"
    [ "$distro" = debian ] && sudo apt-get update
    "${install_cmd[@]}" "${packages[@]}"

    # --- Python -----------------------------------------------------------------

    py_version() { "$1" -c 'import sys; print("%d.%d" % sys.version_info[:2])' 2>/dev/null; }
    suitable() { local v; v="$(py_version "$1")" && [[ " ${PYTHON_VERSIONS[*]} " == *" $v "* ]]; }
    # It can make an environment of its own (Debian splits that into python3.X-venv).
    can_venv() { "$1" -c 'import venv, ensurepip' 2>/dev/null; }

    # A Python MAVIS's voice runs on: the system's if it suits, another one
    # installed beside it, or else one fetched with uv into your home folder.
    find_python() {
        local candidate
        for candidate in python3 "${PYTHON_VERSIONS[@]/#/python}"; do
            if have "$candidate" && suitable "$(command -v "$candidate")" && can_venv "$(command -v "$candidate")"; then
                command -v "$candidate"
                return
            fi
        done
        local system
        system="$(command -v python3 || true)"
        [ -n "$system" ] || return 1
        if [ ! -x "$UV_HOME/bin/uv" ]; then
            "$system" -m venv "$UV_HOME" >&2 && "$UV_HOME/bin/pip" install --quiet uv >&2 || return 1
        fi
        "$UV_HOME/bin/uv" python install "${PYTHON_VERSIONS[0]}" >&2 || return 1
        "$UV_HOME/bin/uv" python find "${PYTHON_VERSIONS[0]}"
    }

    say "Finding Python ${PYTHON_VERSIONS[0]} (the voice doesn't run on newer versions yet)"
    PYTHON="$(find_python)" || die "No Python ${PYTHON_VERSIONS[*]} found, and uv couldn't fetch one."
    echo "Using $PYTHON ($(py_version "$PYTHON"))"

    # --- Rust -------------------------------------------------------------------

    # rustup's cargo, if it was installed before, isn't on PATH in a new shell yet.
    # shellcheck source=/dev/null
    [ -f "$HOME/.cargo/env" ] && . "$HOME/.cargo/env"
    rust_version="$(rustc --version 2>/dev/null | awk '{print $2}' || true)"
    if [ -z "$rust_version" ] || ! version_ok "$rust_version" "$RUST_MIN"; then
        say "Rust $RUST_MIN or newer is needed${rust_version:+ (this system has $rust_version)}"
        if have rustup; then
            rustup update stable
            rustup default stable
        elif ask_yes "Install it with rustup, into your home folder (https://rustup.rs)?" y; then
            curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal
            # shellcheck source=/dev/null
            . "$HOME/.cargo/env"
        else
            die "Install Rust $RUST_MIN or newer, then run this again."
        fi
    fi

    # --- The worker and its model runtime ----------------------------------------

    say "Setting up the Python environment in $VENV"
    # An environment made with an unsuitable Python is made again.
    if [ -x "$VENV/bin/python" ] && ! suitable "$VENV/bin/python"; then
        echo "The existing environment uses Python $(py_version "$VENV/bin/python"); making it again."
        rm -rf "$VENV"
    fi
    [ -x "$VENV/bin/python" ] || "$PYTHON" -m venv "$VENV"
    "$VENV/bin/python" -m pip install --upgrade --quiet pip wheel

    # --- Where MAVIS thinks ---------------------------------------------------------

    chosen="${MAVIS_CONFIG_DIR:-$HOME/.config/mavis}/config/chosen.toml"
    # Every model file this computer's choice names is on disk, or it thinks
    # through an online service.
    models_present() {
        "$VENV/bin/python" - "$chosen" <<'PY'
import sys, tomllib
from pathlib import Path
chosen = tomllib.loads(Path(sys.argv[1]).read_text())
paths = [chosen.get(s, {}).get("path", "") for s in ("builtin", "model")]
paths.append(chosen.get("stt", {}).get("parakeet_path", ""))
online = bool(chosen.get("api", {}).get("url"))
sys.exit(0 if (online or any(paths[:2])) and all(Path(p).expanduser().exists() for p in paths if p) else 1)
PY
    }
    keep_models=n
    think=local
    if [ -f "$chosen" ] && models_present && ! ask_yes "Models are already chosen for this computer. Choose again?" n; then
        keep_models=y
        grep -q '^\[api\]' "$chosen" && think=api
    else
        say "How MAVIS thinks"
        if [ "$(ask_number "How should MAVIS think?" \
            "With a model on this computer (recommended): private, nothing you say leaves it" \
            "Through an online service, with your API key")" = 2 ]; then
            think=api
        fi
    fi

    # Which build of the model runtime suits this computer, decided by the same
    # code that suggests the models. Thinking online, it's only built for the
    # processor (the quickest build), in case a model here is chosen later.
    build="$(PYTHONPATH="$REPO/mavis_worker/src" "$VENV/bin/python" -m mavis.choose --build)" \
        || die "Couldn't tell which build suits this computer (mavis.choose --build failed)."
    [ "$think" = api ] && build=""
    cmake_args=""
    case "$build" in
        cuda)
            # Arch keeps the CUDA compiler outside PATH until its profile runs;
            # the profile uses append_path, which only a login shell defines.
            # shellcheck disable=SC2317
            append_path() { case ":$PATH:" in *":$1:"*) ;; *) PATH="${PATH:+$PATH:}$1" ;; esac; }
            # shellcheck source=/dev/null
            [ -f /etc/profile.d/cuda.sh ] && . /etc/profile.d/cuda.sh
            if have nvcc; then
                # Built for this card only: much quicker than for every generation.
                cmake_args="-DGGML_CUDA=on -DCMAKE_CUDA_ARCHITECTURES=native"
            else
                warn "The NVIDIA card would be quickest with the CUDA toolkit (the 'cuda' package),"
                warn "which isn't installed. Using Vulkan instead; install CUDA and run this again"
                warn "for the best speed."
                build=vulkan
            fi
            ;;
    esac
    if [ "$build" = vulkan ]; then
        say "Installing Vulkan build tools"
        "${install_cmd[@]}" "${vulkan[@]}"
        cmake_args="-DGGML_VULKAN=on"
    fi
    if [ -z "$build" ] && [ "$think" = local ] && have lspci && lspci | grep -qi 'vga.*nvidia\|3d.*nvidia'; then
        warn "An NVIDIA card is here, but its driver isn't working (nvidia-smi failed), so"
        warn "MAVIS will use the processor. Install the driver and run this again to use the card."
    fi

    # Only build the runtime when it isn't already built this way: it takes a while.
    marker="$VENV/.llama-build"
    if [ "$(cat "$marker" 2>/dev/null)" != "${build:-cpu}" ]; then
        say "Building the model runtime for ${build:-the processor} (this takes several minutes)"
        CMAKE_ARGS="$cmake_args" "$VENV/bin/pip" install --quiet --force-reinstall --no-cache-dir \
            "llama-cpp-python>=0.3.38"
        echo "${build:-cpu}" >"$marker"
    fi

    # The voice (Kokoro) needs PyTorch but runs on the processor; the language
    # model reaches the card through llama.cpp. The standard PyTorch brings
    # several GB of CUDA libraries that nothing here uses.
    if ! "$VENV/bin/python" -c 'import torch' 2>/dev/null; then
        say "Installing PyTorch for the processor"
        "$VENV/bin/pip" install --quiet --no-cache-dir torch --index-url https://download.pytorch.org/whl/cpu \
            || warn "The processor-only PyTorch didn't install; the standard one will be used."
    fi

    say "Installing the MAVIS worker"
    "$VENV/bin/pip" install --quiet --no-cache-dir -e "$REPO/mavis_worker"
    # Kokoro's pronouncer brings spacy's transformer add-on, used only by the large
    # English model. spacy loads every add-on it finds, and this one fails with
    # current PyTorch, so it goes.
    "$VENV/bin/pip" uninstall --quiet -y spacy-curated-transformers curated-transformers \
        curated-tokenizers >/dev/null 2>&1 || true
    # Through the function: spacy's own command loads the add-ons as well.
    "$VENV/bin/python" -c "import spacy.cli; spacy.cli.download('en_core_web_sm')" >/dev/null 2>&1 \
        || warn "The voice's English data didn't download; Kokoro fetches it on first use."

    # --- Models -------------------------------------------------------------------

    if [ "$keep_models" = y ]; then
        echo "Keeping the models chosen before."
    else
        say "Choosing the models"
        "$VENV/bin/python" -m mavis.choose "--$think" || die "No models were chosen; run this again to choose."
    fi

    # --- The core -------------------------------------------------------------------

    say "Building MAVIS (this takes a few minutes the first time)"
    mkdir -p "$REPO/logs"
    if ! (cd "$REPO/mavis_core" && cargo build --release) >"$REPO/logs/build.log" 2>&1; then
        tail -n 30 "$REPO/logs/build.log" >&2
        die "The build failed; the whole output is in $REPO/logs/build.log."
    fi

    install_root_service
    setup_backups

    # --- The mavis command, menu entry and autostart -------------------------------

    say "Adding the mavis command"
    mkdir -p "$BIN" "$(dirname "$DESKTOP")" "$REPO/logs"
    cat >"$LAUNCHER" <<EOF
#!/usr/bin/env bash
# Starts MAVIS. Written by scripts/install.sh.
cd "$REPO/mavis_core" || exit 1
export MAVIS_PYTHON_PATH="$VENV/bin/python"
export PATH="$VENV/bin:\$PATH"
export RUST_LOG="\${RUST_LOG:-info}"
if [ -t 1 ]; then
    exec "$REPO/mavis_core/target/release/mavis_core" "\$@"
fi
# Started from the menu or at login: the log goes to a file, which starts
# afresh past 20 MB (the one before is kept as mavis.log.old).
log="$REPO/logs/mavis.log"
if [ -f "\$log" ] && [ "\$(stat -c %s "\$log")" -gt 20971520 ]; then
    mv -f "\$log" "\$log.old"
fi
exec "$REPO/mavis_core/target/release/mavis_core" "\$@" >>"\$log" 2>&1
EOF
    chmod +x "$LAUNCHER"

    rm -f "$OLD_DESKTOP"
    cat >"$DESKTOP" <<EOF
[Desktop Entry]
Type=Application
Name=MAVIS
GenericName=Voice assistant
Comment=Your local desktop assistant
Exec=$LAUNCHER
Icon=audio-input-microphone
Terminal=false
Categories=Utility;
EOF

    if have systemctl && systemctl --user show-environment >/dev/null 2>&1; then
        if ask_yes "Start MAVIS automatically when you log in?" n; then
            mkdir -p "$(dirname "$SERVICE")"
            cat >"$SERVICE" <<EOF
[Unit]
Description=MAVIS desktop assistant
PartOf=graphical-session.target
After=graphical-session.target

[Service]
ExecStart=$LAUNCHER
Restart=on-failure
RestartSec=5

[Install]
WantedBy=graphical-session.target
EOF
            systemctl --user daemon-reload
            systemctl --user enable mavis.service
            echo "It starts at your next login; 'systemctl --user start mavis' starts it now."
        fi
    fi

    # The power key: a small program from login that only listens for it.
    if have systemctl && systemctl --user show-environment >/dev/null 2>&1; then
        if choose_key; then
            mkdir -p "$(dirname "$KEY_SERVICE")"
            cat >"$KEY_SERVICE" <<EOF
[Unit]
Description=MAVIS power key
PartOf=graphical-session.target
After=graphical-session.target

[Service]
ExecStart=$REPO/mavis_core/target/release/mavis-key
Restart=on-failure
RestartSec=10

[Install]
WantedBy=graphical-session.target
EOF
            systemctl --user daemon-reload
            systemctl --user enable mavis-key.service >/dev/null 2>&1
            # Restarted, so an update's new program is the one listening.
            systemctl --user restart mavis-key.service 2>/dev/null \
                || echo "The power key starts at your next login."
        elif [ -f "$KEY_SERVICE" ]; then
            systemctl --user disable --now mavis-key.service >/dev/null 2>&1
            rm -f "$KEY_SERVICE"
        fi
    fi

    case ":$PATH:" in
        *":$BIN:"*) ;;
        *) warn "$BIN isn't on your PATH yet: add it in your shell's settings, or run $LAUNCHER." ;;
    esac

    say "MAVIS is installed"
    local power
    power="$(awk '/^\[/{inside=($0=="[keys]")} inside && /^power *=/' "$SETTINGS" 2>/dev/null \
        | sed 's/^power *= *"\(.*\)"/\1/' | head -n1 || true)"
    printf 'Start it with:  mavis\nThen say:       "Mavis, what can you do?"\n\n'
    case "${power:-none}" in
        none) echo "There's no power key; 'bash $REPO/scripts/install.sh --keys' sets one." ;;
        Copilot) echo "The Copilot key starts and closes MAVIS. Your desktop may ask once to allow it." ;;
        *) echo "$power starts and closes MAVIS. Your desktop may ask once to allow it." ;;
    esac
    cat <<EOF
Keys you can bind in your compositor:
    bash $REPO/scripts/toggle_listen.sh   switches listening off and on
    bash $REPO/scripts/stop_mavis.sh      ends it at once, if it stops responding
EOF
}

# The whole script is read before any of it runs (it may arrive through a pipe).
main "$@"; exit