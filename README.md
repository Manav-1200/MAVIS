<!-- README.md -->
<div align="center">

# MAVIS

**Modular Autonomous Virtual Intelligence System**

A voice assistant that lives on your Linux desktop, runs on your own machine, and never acts without your say.

**Always present. Never intrusive.**

<img src="docs/images/question-bubble.png" alt="The MAVIS orb with a question bubble beside it, listing the files it would move to the Trash" width="640">

</div>

## Why MAVIS

Most assistants live in a browser tab and send everything you say to someone else's servers. MAVIS lives on your desktop as a small glowing orb. You talk to it, it talks back, and it helps with your computer: your apps, settings, files, media and questions, and longer jobs of several steps.

- **Private.** Speech recognition, language models and voice all run locally, so nothing you say leaves your computer. If your computer is too small for a good model, you can choose an online service instead.
- **Capable.** It knows what's open, what's playing and how your computer is doing, and it can act on it.
- **Trustworthy.** Every action is checked against fixed safety rules before it runs. You always see exactly what it's about to do.
- **Light.** The core uses about 50 MB, and it borrows the graphics card only while you're talking to it.

## Highlights

**Natural conversation.** Speak the way you normally would. MAVIS answers only what's said to it, follows up without needing its name again, and stops mid-sentence when you talk over it.

**Your language.** Speak any of 99 languages: MAVIS hears which one, and answers and speaks in it. No setting per language.

**Knows your computer.** Open apps and windows, volume, brightness, battery, Wi-Fi, Bluetooth, what's playing, and what's using the processor, memory and graphics card, always up to date.

**Gets things done.** Opens and closes apps, plays music and videos, changes settings, arranges windows across workspaces, looks things up online when a question needs it, and works through bigger jobs step by step.

**Shows before it acts.** Anything that matters opens a small chat bubble beside the orb: what you asked for, and exactly what will happen. One click to go ahead, one to cancel.

**Remembers you.** What you tell it is kept across sessions, on your machine.

**Watches your system.** The System Sentinel tells you about new software, new accounts and permissions, and system files that changed.

## Quick start

On Linux (Wayland or X11), with Arch, Debian, Ubuntu, Fedora or openSUSE, run this as yourself (not root):

```bash
curl -fsSL https://raw.githubusercontent.com/Manav-1200/MAVIS/main/scripts/install.sh | bash
```

It fetches MAVIS into `~/.local/share/mavis/MAVIS` and sets everything up for this computer. To read the installer before running it, open [`scripts/install.sh`](scripts/install.sh). If you'd rather work from your own clone, run `bash scripts/install.sh` inside it instead.

The installer:
- installs what MAVIS needs from your distribution, and Rust if it's missing or too old;
- uses Python 3.12 or 3.11 for MAVIS's own environment, fetching it into your home folder if your system only has a newer one;
- builds the model runtime for your graphics card (CUDA, Vulkan, or the processor alone);
- asks how MAVIS should think: with a model on this computer (recommended), or through an online service with your API key;
- for a model on this computer, looks at your processor, memory and graphics card and suggests the models that fit, or uses a model you already have (from Ollama, LM Studio, the Hugging Face cache, or any GGUF file);
- asks whether you'll speak English or any language, suggests what hears and the voice, asks for an American or British accent, and downloads what's needed;
- asks which key starts and closes MAVIS: the Copilot key (recommended), one of your own, or none;
- asks where and how often to back up MAVIS's memory, and for the passphrase the backups are encrypted with;
- builds MAVIS and adds a `mavis` command, a menu entry and the power key, and can start MAVIS when you log in.

Then start it:

```bash
mavis
```

The orb appears in the top-right corner. Say **"Mavis, what can you do?"**

To update, run the same line again: it fetches the latest MAVIS and rebuilds, and lets you choose differently. To remove the command, menu entry, autostart and root service (your models and MAVIS's memory stay):

```bash
bash ~/.local/share/mavis/MAVIS/scripts/install.sh --uninstall
```

MAVIS is for Linux today; Windows and macOS are planned.

MAVIS runs on older computers too: on a laptop with 8 GB of memory and no usable graphics card, it uses a small model and a light voice on the processor. A graphics card with 6 GB or more gives the quickest replies.

## Everyday use

Say it however you like. These are only examples.

| You say | MAVIS |
|---------|-------|
| "Mavis, open the browser" | Opens it, found by name or by what it is |
| "Play some lofi", "pause", "skip this", "go back 10 seconds" | Plays and controls music and videos, in any app |
| "What's playing?" | Says the title, artist or site, and how far in it is |
| "Volume to 50%", "dim the screen", "connect my earbuds" | Changes settings |
| "Put Firefox on workspace 3 and make it full screen" | Arranges windows, several steps at once |
| "What's eating my RAM?", "how hot is the CPU?" | Checks and tells you |
| "Any updates?", "what's waiting to update?", "what's in my error logs?" | Looks and tells you, changing nothing |
| "What's the weather tomorrow?" | Looks it up online |
| "Update my system", "install htop", "remove htop" | Opens a terminal and does it there, so you see exactly what changes. No password; removing is asked first, with everything else that would go |
| "Read the Arch news" | Reads the distribution's own news and tells you what's new. A recent warning is said again before your next update |
| "Make a snapshot", "replace my old snapshot", "list my snapshots" | Through Timeshift or Snapper. A change is shown in a terminal, then Timeshift's own app opens, and MAVIS says by date which snapshot is new and which went |
| "Install Steam and open it" | Works through it, telling you the plan first |
| "Clear out my old logs", "free up some space" | Tidies up, to the Trash |
| "Lock the screen", "restart the computer" | Session actions |
| "Undo that" | Puts back what it just changed |
| "Stop" | Stops whatever it's doing, at once |

### Listening

By default MAVIS listens all the time but answers only what's meant for it: say its name anywhere in a sentence, or follow up right after it answers. During a call, only its name counts. Speech not meant for it is dropped, never kept or logged.

Prefer push to talk? Set `listen_mode = "push"` under `[voice]` in `config/config.toml`.

### Keys

**The power key** starts MAVIS when it's off and closes it when it's on, like a power button, with memory saved. It's the **Copilot key** on Linux and Windows, a key few people use and no window manager binds, and **Control+Option+Q** on macOS. The Copilot key is pressed on its own: it's one tap, so nothing can be held with it. The installer asks which key you want: the Copilot key (recommended), one of your own, or none. Your own needs Super, Ctrl or Alt with a letter, digit or F-key, such as Ctrl+Alt+M, so it's never pressed while typing. To change it: `bash scripts/install.sh --keys`. On Wayland your desktop asks once to allow it (if the key it shows isn't yours, press yours there).

On Wayland the key goes through the desktop's shortcuts portal: KDE, GNOME 48 or later, Hyprland, and a recent niri with Dux Shell (DMS 2.2 or later) or GNOME Settings. Where there's none, the log says so; bind `scripts/mavis_power.sh` in your compositor instead, which does the same. In niri the Copilot key is `Mod+Shift+XF86Assistant` (on older keyboard data, `Mod+Shift+F23`; `wev` shows which). Like the rest of MAVIS, the power key is for Linux today; on Windows and macOS it's planned.

Two more you can bind yourself:

| Script | Does |
|--------|------|
| `scripts/toggle_listen.sh` | Switches listening off and on (or talks, in push-to-talk mode) |
| `scripts/stop_mavis.sh` | Ends it at once, if it stops responding |

```
niri      Mod+Space { spawn "bash" "/path/to/MAVIS/scripts/toggle_listen.sh"; }
sway      bindsym $mod+space exec bash /path/to/MAVIS/scripts/toggle_listen.sh
Hyprland  bind = SUPER, SPACE, exec, bash /path/to/MAVIS/scripts/toggle_listen.sh
```

Ctrl+C closes MAVIS only when it runs in the foreground of a terminal.

### Memory and backups

MAVIS's memory (what it knows about you, your computer and your preferences) is kept in `~/.local/share/mavis/memory`, so reinstalling MAVIS never touches it. It's backed up as one encrypted file, daily or weekly as you chose, and the newest seven are kept. "Back up your memory" makes one now. To change the folder, how often, or the passphrase: `bash scripts/install.sh --backups`.

To restore after a fresh install, put a backup file (`mavis-memory-….backup`) in `~/.local/share/mavis/` and start MAVIS. It opens it with the passphrase you set when installing (use the same one as before), or asks for it. The memory that was there is kept beside it, in `memory.before-restore-…`.

To keep backups on GitHub, put one in a **private** repository yourself. They're encrypted, but MAVIS never uploads anything.

### The orb

The orb floats above your windows on every workspace and never takes focus. Drag it wherever suits you. Its colour tells you what MAVIS is doing:

| Colour | MAVIS is |
|--------|----------|
| Blue | Ready, or listening (a ring follows your voice) |
| Violet | Thinking |
| Amber | Speaking, or asking you something |
| Sea green | Working on it |
| Orange | Done, a moment after finishing |
| Faded blue | Asleep, with listening off |
| Red | Having trouble |

Blue, amber and red are its own colours; the others are blended from them, so the orb reads as one palette. It can hide itself after a while with nothing happening (`[orb] hide_after`, in seconds; off by default): it comes back as soon as MAVIS takes up something you said, speaks or needs you. Where it floats as an overlay, clicks go through it while it's hidden.

## Safety

MAVIS can act on your computer, so its limits are built into its code. The language model can't argue its way past them.

- **You see it first.** A command that changes anything is asked about in its own words, shown whole, never described for it. Anything risky opens the bubble: your words, every file with its size or the exact command, and why it's asking. Going ahead takes a click.
- **Nothing is ever deleted.** Deleting means moving to the Trash, where it can be restored, and only what you named. Settings and app data are asked about first. Keys, passwords, browser profiles, project history and MAVIS's own memory and its backups are never touched.
- **Your home folder only.** Commands can't change anything outside it, and they run in a sandbox with no internet unless they need it. Administrator commands are only for the system's own tools, and never delete, overwrite or run a script. Code that can't be read first, such as a download piped into a shell, never runs.
- **Disks and boot are only looked at.** Partitions, filesystems and the boot loader are never changed by MAVIS.
- **Snapshots are kept safe.** MAVIS can list them and make new ones. It deletes one only by its exact name, never the newest or the only one, after you say yes, and checks afterwards that nothing else went. It never restores one.
- **Updates and packages without your password.** A small service run as root does only these: update the system, install and remove packages from your distribution's repositories, and snapshots. It takes no commands, never skips the package manager's checks, never removes what the system needs to start or log in, and checks each job afterwards, including that nothing else was removed. AUR packages, package files, Flatpak and Snap are left to you.
- **Every change in a terminal.** Updating, installing, removing and snapshots open a terminal showing the exact command and everything it prints. If the terminal doesn't open, nothing runs.
- **Risky updates asked first.** An update is read before it runs: a new kernel or graphics driver, a boot tool, a removal, or a warning in the news you last read is said, and waits for your yes.
- **The root service is installed once** by the installer (or `bash scripts/install.sh --root-service` from a clone). When MAVIS's code for it changes, MAVIS updates it the next time it's needed, asking for your password once.
- **A plan before a job.** For anything of several steps, MAVIS tells you what it will change and waits for your OK.
- **Exactly what you approved.** What runs is sealed to what you said yes to and checked again just before it runs; anything changed in between doesn't run.
- **Everything is recorded.** Every decision, and what ran and how it went, goes into an audit log that MAVIS can add to but never change.

## Privacy

- **Everything runs locally:** speech recognition, the language models and the voice.
- **Unless you choose an online service.** Then what you say goes to it, with what MAVIS knows that helps it answer: what's open and playing, your project, and things it remembers about you. Hearing, the voice, memory and the safety rules stay on your computer, and your key is kept in the system keyring. Change your mind any time by running the installer again.
- **Online only when you ask** something that needs the internet. Then only the search words go to DuckDuckGo, and your rough location comes from your connection, checked at most every six hours. The Arch news is fetched from archlinux.org only when you ask for it. A voice for a language is fetched from Piper's collection the first time you speak it. Nothing about your computer is ever included.
- **Private places stay private.** Keys, passwords, history and browser profiles are only read when you agree. The clipboard is never read.
- **Your browser stays yours.** MAVIS opens it and controls what's playing in it, but never sees your tabs, pages or accounts.
- **Speech not meant for MAVIS is forgotten** as soon as it's heard.
- **Your memory is yours:** stored in SQLite on your machine, in `~/.local/share/mavis/memory`. Backups are encrypted with your passphrase (AES-256, through gpg) and stay where you chose.

## Configuration

Everything is set in `config/config.toml`. Your own choices are kept in `~/.config/mavis/config`, so they outlast a reinstall: the models in `chosen.toml`, backups and the power key in `settings.toml`.

| Section | Sets |
|---------|------|
| `[voice]` | Always listening or push to talk |
| `[voice_out]` | MAVIS's voice: Kokoro (natural) or Piper (lighter), which of its voices (`voice`, `piper_voice`, mixable by shares) and the accent (`accent`): American or British, a woman's voice in both |
| `[orb]` | Hiding after a while with nothing happening (`hide_after`, seconds; off by default), and how long the voice takes to reach the speaker (`voice_delay_ms`), so the orb pulses with the words; found by itself for Bluetooth |
| `[stt]` | What hears you, and `language`: `"en"`, or `"auto"` to hear which language is spoken and answer in it |
| `[card]` | How MAVIS shares the graphics card with games and other programs |
| `[builtin]`, `[model]` | The everyday and work models, in `chosen.toml` |
| `[api]` | The online service, if you chose one (`url`, `model`), in `chosen.toml` |
| `[worker]` | How much of the processor MAVIS may use |
| `[context]` | What MAVIS knows about your screen and calendar |
| `[sentinel]` | The System Sentinel |
| `[media]`, `[web]` | The sites used for playing media and searching |
| `[persona]` | Its short "on it" lines |
| `[backup]` | Where memory backups go (`folder`) and how often (`every`: `daily`, `weekly` or `never`), in `settings.toml` |
| `[keys]` | The power key (`power`), in `settings.toml` |

To change how MAVIS thinks, the models or the voice, run the installer again, or `python -m mavis.choose` in MAVIS's environment (`.venv`). A few settings can also be set for one run:

| Variable | Effect |
|----------|--------|
| `MAVIS_LISTEN_MODE` | `always` or `push` |
| `MAVIS_KOKORO_VOICE` | Voice, e.g. `af_heart`, `am_michael` |
| `MAVIS_TTS_ENGINE` | `kokoro` (natural) or `piper` (lighter), for one run |
| `MAVIS_AUDIO_DEVICE`, `MAVIS_AUDIO_OUTPUT` | Microphone and speakers |
| `MAVIS_ORB_POS` | Where the orb starts, `x,y` |
| `MAVIS_BARGE_IN` | `0` to stop voice interruptions |

## Troubleshooting

**It doesn't hear you.** Keep quiet for a moment after starting while it measures the room. If it still misses you, raise the microphone: `wpctl set-volume @DEFAULT_AUDIO_SOURCE@ 0.5`.

**It answers in the wrong language.** Short phrases are hardest to tell apart; a full sentence settles it. Whisper large-v3-turbo tells languages apart best, if your graphics card has room.

**The first answer in a new language is silent.** Its voice was still downloading (tens of MB); the next one speaks.

**It mishears you.** Run the install line again, choose again, and pick Parakeet for hearing (in English) or Whisper large-v3-turbo (in any language). If the log warns the input is above full scale, lower Capture and Mic Boost in `alsamixer`.

**It interrupts itself.** Its own voice is reaching the microphone. Use headphones, lower the speakers, or turn on PipeWire's echo cancellation.

**"I can't reach the online service."** The service didn't answer or refused the key. Check your connection, or run the installer again to enter the key or choose another model.

**Replies are slow.** The model is probably running on the processor. If you've installed a graphics driver or CUDA since installing MAVIS, run the install line again so it builds for the card, and see `[card]` in the configuration.

**A video opens but doesn't play.** Allow autoplay for that site in your browser.

**The power key does nothing.** Run `journalctl --user -u mavis-key` to see why. Usually the desktop has no shortcuts portal, or another program has the key: set another under `[keys]`, or bind `scripts/mavis_power.sh` in your compositor.

**A backup wasn't restored.** It couldn't be opened, usually with another passphrase than the one set now. The log says why, and the file is renamed `….not-restored`; set the passphrase it was made with (`bash scripts/install.sh --backups`), rename the file back, and start MAVIS again.

**A backup wasn't made.** The log says why. Usually no passphrase is set: run `bash scripts/install.sh --backups`.

**The log says commands run without a sandbox.** Install `bubblewrap` from your distribution (on Arch it can go with Flatpak): `sudo pacman -S bubblewrap`, `sudo apt install bubblewrap` or `sudo dnf install bubblewrap`.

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
       |            +------v------+        +-------------+
       +------------|  Executor   |------->| Root service|
                    |   (Rust)    |  UDS   | (Rust, root)|
                    +-------------+        +-------------+
```

- **`mavis_core` (Rust):** the orb, context engine, planner, permission gate, executor, memory and System Sentinel.
- **`mavis_worker` (Python):** the language models, speech recognition and voice, reached over a Unix socket.
- **`mavis-root` (Rust):** the root service, for updates, packages and snapshots through its own operations only.

Built with Rust (tokio, rusqlite, smithay-client-toolkit), llama.cpp, NVIDIA Parakeet or Whisper, Kokoro, SQLite FTS5 and bubblewrap.

The reasoning behind every design choice is in [`DECISIONS.md`](DECISIONS.md), and the history of changes in [`CHANGELOG.md`](CHANGELOG.md).

## License

MAVIS Source-Available License — see [`LICENSE`](LICENSE).

You are free to use, modify, and share MAVIS. Selling MAVIS as a standalone product or service is strictly prohibited.