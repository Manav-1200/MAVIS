<!-- README.md -->
<div align="center">

# MAVIS

**Modular Autonomous Virtual Intelligence System**

A voice assistant that lives on your Linux desktop, runs entirely on your own machine, and never acts without your say.

**Always present. Never intrusive.**

<img src="docs/images/question-bubble.png" alt="The MAVIS orb with a question bubble beside it, listing the files it would move to the Trash" width="640">

</div>

## Why MAVIS

Most assistants live in a browser tab and send everything you say to someone else's servers. MAVIS lives on your desktop as a small glowing orb. You talk to it, it talks back, and it helps with your computer: your apps, settings, files, media and questions, and longer jobs of several steps.

- **Private.** Speech recognition, language models and voice all run locally. Nothing you say leaves your computer.
- **Capable.** It knows what's open, what's playing and how your computer is doing, and it can act on it.
- **Trustworthy.** Every action is checked against fixed safety rules before it runs. You always see exactly what it's about to do.
- **Light.** The core uses about 50 MB, and it borrows the graphics card only while you're talking to it.

## Highlights

**Natural conversation.** Speak the way you normally would. MAVIS answers only what's said to it, follows up without needing its name again, and stops mid-sentence when you talk over it.

**Knows your computer.** Open apps and windows, volume, brightness, battery, Wi-Fi, Bluetooth, what's playing, and what's using the processor, memory and graphics card, always up to date.

**Gets things done.** Opens and closes apps, plays music and videos, changes settings, arranges windows across workspaces, looks things up online when a question needs it, and works through bigger jobs step by step.

**Shows before it acts.** Anything that matters opens a small chat bubble beside the orb: what you asked for, and exactly what will happen. One click to go ahead, one to cancel.

**Remembers you.** What you tell it is kept across sessions, on your machine.

**Watches your system.** The System Sentinel tells you about new software, new accounts and permissions, and system files that changed.

## Quick start

You'll need Linux (Wayland or X11), [Rust 1.85+](https://rustup.rs), Python 3.10+, and build tools:

```bash
# Arch
sudo pacman -S --needed base-devel alsa-lib bubblewrap
# Debian / Ubuntu
sudo apt install build-essential pkg-config libasound2-dev bubblewrap
# Fedora
sudo dnf install gcc pkg-config alsa-lib-devel bubblewrap
```

Then install MAVIS:

```bash
git clone https://github.com/Manav-1200/MAVIS.git
cd MAVIS

python -m venv .venv
source .venv/bin/activate
pip install -e mavis_worker

# With a graphics card, build the model runtime for it
# (Vulkan instead of CUDA for AMD, Intel and NVIDIA cards from before 2018):
CMAKE_ARGS="-DGGML_CUDA=on" pip install "llama-cpp-python>=0.3.38" --force-reinstall --no-cache-dir

python -m mavis.choose
```

`mavis.choose` looks at your processor, memory and graphics card, suggests the models that fit, and downloads them. If the model runtime needs building differently for your card, it tells you how. Then start MAVIS:

```bash
cd mavis_core
MAVIS_PYTHON_PATH=../.venv/bin/python cargo run --release
```

The orb appears in the top-right corner. Say **"Mavis, what can you do?"**

An NVIDIA card with 6 GB or more gives the quickest replies. Without one, MAVIS runs on the processor, more slowly.

## Everyday use

Say it however you like. These are only examples.

| You say | MAVIS |
|---------|-------|
| "Mavis, open the browser" | Opens it, found by name or by what it is |
| "Play some lofi", "pause", "skip this" | Plays and controls music and videos |
| "Volume to 50%", "dim the screen", "connect my earbuds" | Changes settings |
| "Put Firefox on workspace 3 and make it full screen" | Arranges windows, several steps at once |
| "What's eating my RAM?", "how hot is the CPU?" | Checks and tells you |
| "What's the weather tomorrow?" | Looks it up online |
| "Install Steam and open it" | Works through it, telling you the plan first |
| "Clear out my old logs", "free up some space" | Tidies up, to the Trash |
| "Lock the screen", "restart the computer" | Session actions |
| "Undo that" | Puts back what it just changed |
| "Stop" | Stops whatever it's doing, at once |

### Listening

By default MAVIS listens all the time but answers only what's meant for it: say its name anywhere in a sentence, or follow up right after it answers. During a call, only its name counts. Speech not meant for it is dropped, never kept or logged.

Prefer push to talk? Set `listen_mode = "push"` under `[voice]` in `config/config.toml`.

Bind a key to `scripts/toggle_listen.sh` to switch listening off and on (or to talk, in push-to-talk mode):

```
niri      Mod+Space { spawn "bash" "/path/to/MAVIS/scripts/toggle_listen.sh"; }
sway      bindsym $mod+space exec bash /path/to/MAVIS/scripts/toggle_listen.sh
Hyprland  bind = SUPER, SPACE, exec, bash /path/to/MAVIS/scripts/toggle_listen.sh
```

A laptop's Copilot key (Super+Shift+F23) makes a good hotkey. `scripts/stop_mavis.sh` closes MAVIS at once; it's worth a key of its own.

### The orb

The orb floats above your windows on every workspace and never takes focus. Drag it wherever suits you. Its colour tells you what MAVIS is doing:

| Colour | MAVIS is |
|--------|----------|
| Blue | Ready, or listening (a ring follows your voice) |
| Violet | Thinking |
| Amber | Speaking, or asking you something |
| Green | Working on it |
| Pale | Asleep, with listening off |
| Red | Having trouble |

## Safety

MAVIS can act on your computer, so its limits are built into its code. The language model can't argue its way past them.

- **You see it first.** Anything risky opens the bubble: your words, every file with its size or the exact command, and why it's asking. Going ahead takes a click.
- **Nothing is ever deleted.** Deleting means moving to the Trash, where it can be restored, and only what you named. Settings and app data are asked about first. Keys, passwords, browser profiles, project history and MAVIS's own memory are never touched.
- **Your home folder only.** Commands can't change anything outside it, and they run in a sandbox with no internet unless they need it. Administrator access is only for installing, updating and system services, and never deletes or overwrites anything.
- **A plan before a job.** For anything of several steps, MAVIS tells you what it will change and waits for your OK.
- **Everything is recorded.** Every decision goes into an audit log that MAVIS can add to but never change.

## Privacy

- **Everything runs locally:** speech recognition, the language models and the voice.
- **Online only when you ask** something that needs the internet. Then only the search words go to DuckDuckGo, and your rough location comes from your connection, checked at most every six hours. Nothing about your computer is ever included.
- **Private places stay private.** Keys, passwords, history and browser profiles are only read when you agree. The clipboard is never read.
- **Speech not meant for MAVIS is forgotten** as soon as it's heard.
- **Your memory is yours:** stored in SQLite on your machine, in the `memory` folder.

## Configuration

Everything is set in `config/config.toml`:

| Section | Sets |
|---------|------|
| `[voice]` | Always listening or push to talk |
| `[voice_out]` | MAVIS's voice |
| `[card]` | How MAVIS shares the graphics card with games and other programs |
| `[builtin]`, `[model]` | The everyday and work models |
| `[worker]` | How much of the processor MAVIS may use |
| `[context]` | What MAVIS knows about your screen and calendar |
| `[sentinel]` | The System Sentinel |
| `[media]`, `[web]` | The sites used for playing media and searching |
| `[persona]` | Its short "on it" lines |

To change the models, run `python -m mavis.choose` again. A few settings can also be set for one run:

| Variable | Effect |
|----------|--------|
| `MAVIS_LISTEN_MODE` | `always` or `push` |
| `MAVIS_KOKORO_VOICE` | Voice, e.g. `af_heart`, `am_michael` |
| `MAVIS_TTS_ENGINE` | `kokoro` (natural) or `piper` (lighter) |
| `MAVIS_AUDIO_DEVICE`, `MAVIS_AUDIO_OUTPUT` | Microphone and speakers |
| `MAVIS_ORB_POS` | Where the orb starts, `x,y` |
| `MAVIS_BARGE_IN` | `0` to stop voice interruptions |
| `MAVIS_PYTHON_PATH` | The Python environment MAVIS uses |

## Troubleshooting

**It doesn't hear you.** Keep quiet for a moment after starting while it measures the room. If it still misses you, raise the microphone: `wpctl set-volume @DEFAULT_AUDIO_SOURCE@ 0.5`.

**It mishears you.** Run `python -m mavis.choose` and pick Parakeet for hearing. If the log warns the input is above full scale, lower Capture and Mic Boost in `alsamixer`.

**It interrupts itself.** Its own voice is reaching the microphone. Use headphones, lower the speakers, or turn on PipeWire's echo cancellation.

**Replies are slow.** The model is probably running on the processor. Check that `llama-cpp-python` was built for your graphics card, and see `[card]` in the configuration.

**A video opens but doesn't play.** Allow autoplay for that site in your browser.

## How it's built

```
+-------------+     +-------------+
| Living orb  |---->|   Context   |
|   (Rust)    |     |   engine    |
+-------------+     +------+------+
       ^                   |
       |            +------v------+        +-------------+
       |            |   Planner   |<------>|  AI worker  |
       |            |   (Rust)    |  UDS   |  (Python)   |
       |            +------+------+        +-------------+
       |                   | plan
       |            +------v------+
       |            | Permission  |---> audit log
       |            |    gate     |
       |            +------+------+
       |                   | approved plan
       |            +------v------+
       +------------|  Executor   |
                    |   (Rust)    |
                    +-------------+
```

- **`mavis_core` (Rust):** the orb, context engine, planner, permission gate, executor, memory and System Sentinel.
- **`mavis_worker` (Python):** the language models, speech recognition and voice, reached over a Unix socket.

Built with Rust (tokio, rusqlite, smithay-client-toolkit), llama.cpp, NVIDIA Parakeet or Whisper, Kokoro, SQLite FTS5 and bubblewrap.

The reasoning behind every design choice is in [`DECISIONS.md`](DECISIONS.md), and the history of changes in [`CHANGELOG.md`](CHANGELOG.md).

## License

MAVIS Source-Available License — see [`LICENSE`](LICENSE).

You are free to use, modify, and share MAVIS. Selling MAVIS as a standalone product or service is strictly prohibited.