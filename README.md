<!-- README.md -->
# MAVIS
**Modular Autonomous Virtual Intelligence System**

A persistent desktop-native AI companion. Not a chatbot. Not a web app.

**Always present. Never intrusive.**

## What MAVIS Is

- A **local-first, privacy-first** desktop companion that stays alive forever
- A **Rust runtime** (~50 MB) that owns the desktop: the orb, the event bus, the context engine
- A **Python AI worker** that runs your local models, and takes the graphics card only while you're talking to it and there's room (see "The graphics card")
- **Light on resources:** everyday work uses at most half the processor's cores ([worker] cpu_share), the orb draws 30 frames a second, and nothing heavy runs while it's idle
- A **living orb**, a glass marble that shows what MAVIS is doing and moves with its voice
- A system that **remembers**, **plans**, and **assists** without taking control
- **Voice-enabled**: speak naturally, MAVIS listens, thinks, and speaks back
- **Cross-platform**: Linux (primary), Windows, macOS — same runtime, different backends

## What MAVIS Is Not

- A browser-based chat interface
- A cloud-dependent service
- An autonomous agent that acts without permission
- A memory-hungry process that slows your desktop
- A chatbot in a window

## Architecture

```
+-------------+     +-------------+
| Living Orb  |---->|   Context   |
|   (Rust)    |     |   Engine    |
+-------------+     |   (Rust)    |
       ^            +------+------+
       |                   |
       |            +------v------+        +-------------+
       |            |   Planner   |<------>|  AI Worker  |
       |            |   (Rust)    |  UDS   |  (Python)   |
       |            +------+------+        +-------------+
       |                   | PlanReady
       |            +------v------+
       |            | Permission  |---> audit.db
       |            |    Gate     |
       |            +------+------+
       |                   | PlanApproved
       |            +------v------+
       +------------|   Executor  |
                    |   (Rust)    |
                    +-------------+

  Sentinel (Rust) --SystemChange--> Context Engine
```

**Runtime split:**
- **`mavis_core` (Rust):** UI, event bus, context engine, memory, safety, system integration. ~50 MB. Always on.
- **`mavis_worker` (Python):** AI inference, model weights, voice. Spawned on demand. Killed when idle.

**Protocol:** subsystems talk over an in-process event bus. The Python worker is reached over a Unix domain socket with length-prefixed JSON. No HTTP. No gRPC.

**Nothing runs unreviewed.** Every plan passes a permission gate that scores its risk and records it in an append-only audit log before the executor sees it.

**Nothing dies silently.** Each subsystem runs under a supervisor. If one panics, it's logged loudly and restarted, rather than quietly disappearing while the rest of MAVIS carries on.

**Platform layer:** Abstracted traits for window tracking, screen capture, and project detection. The clipboard is never read. Linux (Wayland/X11) implemented. Windows and macOS stubbed. TTS engine selection (`MAVIS_TTS_ENGINE=piper|kokoro`) is handled in the executor, not the platform layer.

## Status

| Phase | What | Status |
|-------|------|--------|
| 1 — Foundation | Rust runtime, event bus, orb window | :white_check_mark: Complete |
| 2 — Core Runtime | Context engine, memory, system integration | :white_check_mark: Complete |
| 3 — AI Worker | Local LLM, Rust–Python bridge | :white_check_mark: Complete |
| 4 — Integration | Voice pipeline, intent system, automations | :white_check_mark: Complete |
| 5 — Interaction Polish | TTS queue, barge-in, personality | :white_check_mark: Complete |
| 6 — Context Awareness | Active window, workspace, clipboard, IDE, terminal, project, calendar | :white_check_mark: Complete |
| 6.5 — Action Execution | App launching, search, system control | :construction: Built; launching not yet seen working on hardware |
| 7 — Memory & Learning | Recall with decay, daily consolidation, replay, entity graph, context compression | :white_check_mark: 7.1–7.2 complete; learning engine deferred |
| 8 — Safety & Permissions | Risk scoring, permission gate, confirmation, undo, audit log | :white_check_mark: Built |
| 8.5 — System Sentinel | Notices what changed on the machine | :construction: Built; awaiting a hardware run |
| 9 — Skills Platform | Plugin API, manifest, sandboxing | Not started |
| 10 — Automation & Wellness | Rule engine, proactive suggestions, wellness | Not started |
| 11 — Vision & Advanced UX | OCR, screenshot understanding, dashboard | Not started |
| 12 — Multi-Model & Cross-Platform | Model routing, Windows, macOS | Not started |

Full roadmap in [`PHASES.md`](PHASES.md). **Why** each thing is built the way it is — and every problem hit along the way — is in [`DECISIONS.md`](DECISIONS.md).

## Tech Stack

| Layer | Tools |
|-------|-------|
| Runtime | Rust, tokio, serde, rusqlite |
| UI | minifb |
| System | DBus, inotify, global hotkeys |
| AI | Python, llama-cpp-python (0.3.38 or later); one or two GGUF models, chosen with `python -m mavis.choose` (suggested: Qwen3.5-2B built in, Qwen3.5-4B for work) |
| STT | NVIDIA Parakeet TDT 0.6B through sherpa-onnx, on the processor, or faster-whisper; chosen the same way |
| TTS | piper, kokoro |
| Audio | cpal |
| Memory search | SQLite FTS5 |
| Bridge | UDS + length-prefixed JSON |
| Platform | Traits for Linux/Windows/macOS |

## Development

```bash
# Rust core — run from inside mavis_core/ (memory lives at ../memory, relative to here)
cd mavis_core
cargo run --release   # everyday use: about 2–3 times less work for the processor
cargo run             # while changing the code: builds much faster

# Python worker (in separate terminal, or auto-spawned by bridge)
cd mavis_worker
python -m venv .venv
source .venv/bin/activate
pip install -e .
# The language models need llama-cpp-python 0.3.38 or later, built for the graphics card:
CMAKE_ARGS="-DGGML_CUDA=on" pip install "llama-cpp-python>=0.3.38" --force-reinstall --no-cache-dir
python -m mavis
```

**Choosing the models.** Run this once, in the worker's environment:

```bash
python -m mavis.choose
```

It asks:
- **How many language models:** one for everything, or two (a quick one for everyday requests, a bigger one for work). It suggests what fits your graphics card.
- **Which ones,** from `config/models.toml`. Add a model there and it's offered too; any GGUF file's path can also go straight into `config/config.toml`.
- **What hears you:** Parakeet (English, or 25 European languages) or Whisper.

It downloads what's missing into `~/.local/share/mavis/models` and saves the choice for this computer only, in `~/.config/mavis/config/chosen.toml`, which overrides the empty model lines in `config/config.toml`. Nobody who clones the repository inherits someone else's choice. An installer can pass everything at once, for example `python -m mavis.choose --one qwen3.5-4b --speech parakeet-en --yes`.

With two models:
- **The built-in model** (`[builtin]`): everyday things such as actions, questions about the computer, chat, and the yes check. Loaded whenever the work model isn't, on the graphics card when `[card]` allows it.
- **The work model** (`[model]`): what the built-in model hands over, such as thinking something through, commands, look-ups, files and plans. Loaded only then, in place of the built-in model so the two never share the graphics card, and unloaded 90 seconds after the last job handed to it (`work_idle_timeout` under `[worker]`).

With one model, `[builtin]`'s path is empty and the model under `[model]` does everything, staying loaded.

**Working out what you want, then acting.** First the built-in model works out in one word whether you want something done, want to be told something, or are just talking:
- **Talk** is answered straight away.
- **Something to do:** it picks straight away. One of its actions (open, close, volume, brightness, Bluetooth, Wi-Fi, workspace, lock, media…) is done, about half a second on a graphics card and two seconds on the processor.
- **A question:** it still picks first. A look-up (the system's history, an update's packages) is used straight away; a question the facts answer (battery, volume, brightness, Wi-Fi, Bluetooth, usage, what's playing, the windows, read each time) is answered from them.
- **A command** (a file, anything the facts don't say): handed to the work model, which thinks it through, then replies or acts.
- **A reply that only says your words back** ("Mavis." to "Mavis.") is asked for again.
- **Several things in one request:** one action for each part, up to three, run in order; an app just opened is waited for before the next part.

More details:
- Setting something to what it already is changes nothing; MAVIS says so ("Bluetooth is already on").
- If an answer takes more than five seconds, MAVIS says a quick line ("On it."), picked from `[persona]` in `config/config.toml`; empty the list to turn it off.
- A plain yes to one of its questions is recognised first and goes straight ahead.
- The thought is written to the log, never spoken, and isn't kept in the conversation.
- `think = false` under `[model]` turns thinking off. `n_ctx` and `n_gpu_layers` under `[builtin]` and `[model]` set how much conversation each model sees and how much of it runs on the graphics card.
- **Quick from one request to the next:** everything that changes (the time, the computer's state, what's open, memory) goes in a note just before what you said, never in the instructions. The instructions, and the worked examples of the one-word checks, are read once per session and their model state kept, so each request reads only what's new.

### The graphics card

MAVIS shares the card with everything else you run, as set under `[card]` in `config/config.toml`:
- **`mode = "free"`** (the default): the language model goes on the card only while you're talking to MAVIS, and only if `reserve_mb` (1 GB) stays free for the desktop, games and other programs. A minute after you stop talking (`release_after`), or as soon as another program needs the room, it leaves the card. The model file stays in memory, so the next time you speak it's back in about a second, while you're still talking.
- **Not enough room for all of it:** as much of it as fits goes on the card, the rest runs on the processor; with too little room, all of it runs on the processor (slower, but the card is untouched).
- **`budget_mb`** caps how much of the card MAVIS may ever use (0: no cap beyond the room).
- **`mode = "always"`** keeps it on the card (fastest); **`"never"`** keeps it on the processor.
- **The voice** (Kokoro) runs on the processor (`[voice_out] device = "cpu"`), so it never takes the card's memory.

`cargo test` runs the unit tests. `cargo clippy` passes with warnings — mostly Sentinel code waiting for its next step, and platform stubs.

### The orb

A glass marble with rings of light inside, turning slowly in every direction. It keeps the same size; what it's doing shows inside the glass.

| Colour | State | What moves |
|---|---|---|
| Blue | Idle | Turns slowly |
| Blue | Listening | A ring spreads from the centre; the centre follows your voice |
| Violet | Thinking: from when you've asked until the answer starts, "one moment" included | Pulses of light run outward along the rings |
| Amber | Speaking, or asking "Shall I?" | Moves with MAVIS's voice: a slight pulse, the centre and rings brighten, and the rings light further out the louder it speaks |
| Green | Working: doing something (a command, opening an app, a setting), not just about to speak | A light sweeps round the rim |
| Pale, dim | Asleep (listening switched off) | Almost still |
| Red | Error | Turns fast |

**The question bubble.** For anything risky, a chat bubble opens beside the orb, its tail pointing at it: what you said, then exactly what would happen. That's every file that would go to the Trash with its size, or the whole command. It ends with why it's asked and two buttons. It's sized from the orb (about 3.7 times as wide with its tail, 2.3 times as tall), and a long list scrolls with the mouse wheel instead of making it bigger. The yes is a click on the button; saying no or "stop" still works by voice. It needs the overlay (niri, Sway, KDE…) and a system font found with `fc-match`. Without either, questions are asked aloud with a notification, and a yes said out loud counts.

### Listening

Settings live in `config/config.toml`. A `~/.config/mavis/config/config.toml`, if you create one, replaces it for the Python worker (speech model, LLM).

Set `listen_mode` under `[voice]` in `config/config.toml`:

- **Always** (the default) — MAVIS hears everything but answers only what's said to it:
  - **Its name counts anywhere:** "Mavis, what's the battery at?" or "…, Mavis?".
  - **Replies without its name count for 15 seconds** after MAVIS finished speaking or was last called, while it's still working on what you asked (up to 45 seconds), and while it waits for an answer to its question, so follow-ups like "and the brightness?" work. After that, say its name. Talking over MAVIS's answer needs its name too, unless you'd been talking to it just before, or started before it did; its own voice coming back through the speakers is recognised and ignored.
  - **A reply heard too unclearly isn't answered** unless it has MAVIS's name: misheard that badly, it's more likely someone else's, or words you never said.
  - **A sentence split by a pause** is put back together: the second part, coming within a second, is heard with the first.
  - **Its name misheard** as a word that sounds like it, set off with a comma at the start or end, still counts as its name.
  - **During a call, only its name counts.** A call means another program is recording from your microphone (a browser call, Discord, a phone-link app), as PipeWire reports it.
  - **Speech not said to MAVIS is dropped:** not answered, not kept in the conversation, and not written to the log.
  - **Your hotkey (or a tap on the orb) switches listening off,** and on again. While it's off, MAVIS hears nothing at all and the orb sleeps. Use it for calls, meetings, or whenever you want quiet.
- **Push to talk** — the microphone is ignored until you press your hotkey or tap the orb. MAVIS then hears one thing you say (you have 8 seconds to start), and stops listening again. Pressing again before you speak cancels.

`MAVIS_LISTEN_MODE=push` or `always` overrides the file for one run.

For the hotkey, bind a key to `scripts/toggle_listen.sh` in your compositor:

```
niri      Mod+Space { spawn "bash" "/path/to/MAVIS/scripts/toggle_listen.sh"; }
sway      bindsym $mod+space exec bash /path/to/MAVIS/scripts/toggle_listen.sh
Hyprland  bind = SUPER, SPACE, exec, bash /path/to/MAVIS/scripts/toggle_listen.sh
```

**The Copilot key** works well for this, since Linux has no other use for it. It isn't a key of its own: the laptop sends Super+Shift+F23. Many keyboard layouts also rename F23 to `XF86TouchpadOff`. Press it in `wev` (or `xev` on X11) to see which name yours uses, then bind that:

```
niri      Mod+Shift+F23 { spawn "bash" "/path/to/MAVIS/scripts/toggle_listen.sh"; }
          Mod+Shift+XF86TouchpadOff { spawn "bash" "/path/to/MAVIS/scripts/toggle_listen.sh"; }
sway      bindsym Mod4+Shift+F23 exec bash /path/to/MAVIS/scripts/toggle_listen.sh
Hyprland  bind = SUPER SHIFT, F23, exec, bash /path/to/MAVIS/scripts/toggle_listen.sh
```

Many laptops send the Copilot key's press and release together however long it's held, which is why push to talk is a press to start rather than a hold.

### Stopping MAVIS

- **"Stop"** (or "Mavis, stop it", "shut up", "that's enough") works at once, however busy MAVIS is: it stops talking, drops whatever it was working on, and lets a question it asked go. It's the one thing heard without the model, so it's never stuck behind a reply.
- **Ctrl+C** in its terminal ends it within a second or two; a second Ctrl+C ends it at once.
- **`scripts/stop_mavis.sh`** ends MAVIS and its worker immediately, even when it isn't responding. Bind it to a key:

```
niri      Mod+Shift+Escape { spawn "bash" "/path/to/MAVIS/scripts/stop_mavis.sh"; }
sway      bindsym $mod+Shift+Escape exec bash /path/to/MAVIS/scripts/stop_mavis.sh
Hyprland  bind = SUPER SHIFT, ESCAPE, exec, bash /path/to/MAVIS/scripts/stop_mavis.sh
```

Apps MAVIS opened keep running either way.

### Voice commands

What MAVIS can do. Say it however you like: the model works out what you mean, so the phrasings below are only examples.

| For example | MAVIS does |
|-----|------------|
| "open the browser", "launch terminal", "can you open the file manager for me" | Launches the app; a name misheard by a letter or two still finds it |
| "open the terminal", "close the browser" | Finds the app by what it is (from its launcher's GenericName and Categories); asks "Which one?" when several fit |
| "play lofi hip hop" | Plays it in the app you last played something in; the first time, your default browser. In a browser it plays the top result from the site under `[media]` in `config/config.toml` (YouTube as shipped; needs `curl`, else the search page opens) |
| "play <song> on <site> using <browser>", "play <song> in <music app>" | Plays it in that app, and remembers the app for next time. What happens depends on what the app registers for: a browser gets the site; a media player gets a matching file from your Music or Videos folder; an app with its own link type gets a search inside it; any other app is just opened |
| "search <site> for lofi", "search <music app> for lofi" | That site's or app's search, without playing |
| "google rust async traits", "look up …" | A web search on the site under `[web]` in `config/config.toml` |
| "volume up", "louder", "mute" | Adjusts volume |
| "volume to 50%", "brightness to 30 percent" | Sets that level |
| "turn off bluetooth", "turn on Wi-Fi" | Switches the radio (`bluetoothctl` or `rfkill`; `nmcli` or `rfkill`) |
| "connect my earbuds", "disconnect the keyboard" | Connects or disconnects a paired Bluetooth device by its name, turning Bluetooth on first (`bluetoothctl`). A misheard name still finds the device; a device nobody named isn't guessed, MAVIS asks which |
| "forget the keyboard", "remove my earbuds from the paired list" | Asks first, then unpairs that device (`bluetoothctl remove`) |
| "what Wi-Fi am I on?", "what's connected over Bluetooth?", "what song is playing?" | Answered from the facts: the Wi-Fi network's name, the connected devices and the paired ones that aren't connected, and the track and artist in your media player |
| "what's eating my RAM?", "how hot is the CPU?", "what's using the GPU?", "how much disk space is free?" | Answered from the facts: how busy the processor was while you asked, memory, the graphics cards, the five apps using the most of each, free disk space, and the temperatures (`/proc`, `/sys`, `nvidia-smi` when there's an NVIDIA card). Measured while you speak, so the answer doesn't wait for it |
| "lock the screen", "log out", "suspend", "shut down", "restart the computer" | Locks at once; the others ask first. Only as the whole request: "how do I log out of my mail" is a question |
| "switch to workspace 2", "full screen the file manager", "make it full screen", "move Firefox to workspace 3" | Window-manager actions (niri and MangoWC; switching workspaces also on Sway and Hyprland, moving windows also on Sway). Moving an app that isn't open opens it on that workspace |
| "open Firefox on workspace 2 and make it full screen" | Several actions from one request, up to three, run in order; if one fails, the rest don't run |
| "install Steam and open it", "move yesterday's PDF to Documents", "why is my laptop slow?" | Worked through step by step: MAVIS runs a step, sees what happened, and picks the next, up to 12 steps. Each step goes through the same permission rules, and it tells you what it did at the end. Apps it opens stay open after MAVIS stops |
| "when does the new Avengers film come out?", "how much are tickets?", "what's the weather tomorrow?" | Looked up online: a DuckDuckGo search, the top two pages read, and the answer from what they say. Where you are comes from your internet connection, so prices and places fit your city and currency. Only when a request needs it: the search words go to DuckDuckGo, and your connection's address to ipapi.co (or ipinfo.io) at most every six hours. Nothing else leaves the computer |
| "pause", "resume", "next song" | Media control |
| "close the browser", "quit the file manager" | Asks first, then closes that app's windows (niri and MangoWC for now) |
| "close it", "close this window" | Asks first, then closes the focused window. The terminal MAVIS runs in is never closed |
| "open <site>.com" | Opens that site in your default browser |
| "open <music app> and play lofi" | Plays it in the app just opened, if that app can play anything |
| "brighter", "dim the screen" | Adjusts brightness |

Applications are discovered from what's actually installed, so this tracks your setup rather than a fixed list. Everything you say goes to the local model once, with the conversation, what's on screen and the list of MAVIS's actions. It either replies in its own words or calls one of the actions, in Qwen's own tool-calling format, and llama.cpp's grammar keeps every call well-formed. No phrase lists decide what you meant. Before a call runs, the code checks it: the action must be on the list, levels must be 0–100, and an app or site must be one you mentioned or described ("the browser"). Closing apps, logging out and shutting down still ask first. Once an action has run, what happened goes back to the model, and MAVIS tells you in its own words; the same goes for what it couldn't do and why, and what failed.

An utterance that starts with an explicit action is never treated as system control — "google how to mute a tab" searches rather than muting your machine.

### Anything else: commands

For anything none of those actions covers, and anything about your computer it wasn't told, the model writes a shell command itself, the way you would: `df -h` to say how much space is left, `wpctl get-volume` for the volume. It reads what the command prints and answers from that, and may run up to three commands for one request. No question has a hand-written answer in the code.

Every command goes through the permission gate first:
- **Commands that only read** (`ls`, `df`, `cat`, `pacman -Q`, `systemctl status` and the like, with no `>` redirect, no `$(…)` and nothing that writes) run without asking.
- **Settings that are easily undone and only touch your session** run without asking too: volume and mute, brightness, Bluetooth on or off and connecting devices, Wi-Fi on or off and joining networks you've already set up, play, pause and skip, and moving between workspaces. Closing windows, quitting and launching programs through the window manager still ask.
- **Anything else** is asked about first. Overwriting, moving, ending processes and anything as root need a yes said out loud, and the question names the exact command.
- **`sudo`** becomes `pkexec`, so the system asks for your password.
- **Nothing is deleted with a command.** `rm` and the like are refused; MAVIS moves things to the Trash instead, tells you how much would go, and "undo" brings it back.
- **Commands only change your home folder** (and `/tmp`). Anything under `/run`, `/mnt`, `/media`, the system's folders, or a drive mounted inside your home folder is refused, except through the package manager, `systemctl` or `timeshift`. Root never deletes or overwrites anything.
- **Private places ask first, even to read:** keys and passwords (`~/.ssh`, `~/.gnupg`, password stores, keyrings), shell and browser history, browser profiles, the clipboard, and any variable other than `$HOME`, `$USER` or `$XDG_…`. What a command prints could be spoken aloud.

- **Nothing goes online without asking.** Commands have no internet unless they run something that needs it (`git push`, `curl`, `ssh`, `ping`…), and those are always asked about with the exact command; pushes and uploads are named as sending data. Package queries and network views (`pacman -Qu`, `checkupdates`, `ip`) run as before.

- **Moving your own files to the Trash doesn't ask.** Anything you name in your home folder goes straight to the Trash, and "undo" or the Trash itself brings it back. Only dot files (settings and app data, like `~/.config` or `.env`) are asked about first, in the bubble. Keys, passwords, browser profiles, a project's `.git` and MAVIS's own memory never go at all. "Free up some space" lists caches, build output (`target`, `node_modules`, `.venv`…), old installers and logs, biggest first, and moves nothing until you choose.
- **A job says its plan first.** Partway through anything of several steps, MAVIS says what it will do, naming exactly what it will change, and waits for you to agree before changing anything. If your words could mean more than one thing, it asks which.

**Install bubblewrap** (`sudo pacman -S bubblewrap`, `sudo apt install bubblewrap`, `sudo dnf install bubblewrap`). Commands without root then run in a sandbox where only your home folder, `/tmp` and your session's runtime folder can be written to. Without it, MAVIS logs a warning and the rules above are the only guard. AUR helpers like `yay` can't ask for your password inside the sandbox; ask MAVIS to install with `pacman`, or run them yourself.

Commands run from your home folder. A command still running after 30 seconds is stopped. Its output stays on your machine and goes only to the local model.

### Interrupting

MAVIS listens while it speaks. Start talking and it stops mid-sentence, then answers what you just said. Ask it to be quiet, however you put it, and it simply goes quiet. When MAVIS isn't speaking, that pauses whatever is playing instead.

Music or a video playing while MAVIS answers is paused for the answer and picks up afterwards. If you pause, resume or open something yourself in between, it's left as you set it.

It measures how loud its own voice arrives at your microphone and only treats you as speaking when you're clearly louder, so it doesn't interrupt itself. The first three-quarters of a second of audible speech can't be interrupted — that's the part it spends measuring.

An interruption **pauses** the reply rather than ending it. If what it heard turns out to be its own voice or background noise, it carries on from the same word; only real speech ends the reply for good. So a false alarm costs a short pause, not the answer.

How well this works depends on how much of MAVIS's own voice reaches your microphone. Headphones make it immediate. With speakers, either turn them down or set up echo cancellation, which removes MAVIS's voice from the microphone entirely:

```bash
# PipeWire: enable the echo-cancel module, then make its source the default
systemctl --user restart wireplumber pipewire
wpctl status | grep -i echo
wpctl set-default <id of the echo-cancel source>
```

MAVIS prefers an echo-cancelled source, then PipeWire, then the raw card. `MAVIS_BARGE_IN=0` goes back to a muted microphone while it speaks.

### Permissions

Every plan is scored for risk before anything runs:

| Risk | What happens |
|------|--------------|
| 0–2 | Runs silently — speaking, notifications, volume, launching an app |
| 3–5 | Asks first in its own words, and waits 45 seconds from when it finished asking for your answer, or a tap on the orb |
| 6–7 | Asks in fixed words, naming exactly what would run or how much would go to the Trash, and shows the same as a notification |
| 8–9 | The same, and only a spoken answer counts; a tap is not enough |
| 10 | Refused, whatever you say: deleting with a command, changing things outside your home folder, root that deletes or overwrites |

Answer however you like: the model decides whether you said yes, no, or something else, with the question in front of it. Say "undo that" within five minutes to get back what went to the Trash, or the files a command changed. Every decision is written to `memory/audit.db`, which MAVIS can add to but never edit.

### Memory

MAVIS remembers across sessions. Four tiers, all local SQLite:

| Tier | Contents | Lifetime |
|------|----------|----------|
| Working | current session, context snapshot; older turns kept as one short line | in-RAM + JSON; the conversation starts fresh each run |
| Recall | what you said, importance-scored | 7–90 days by importance; stated facts kept |
| Long-term | one summary per day | permanent |
| Entities | projects, apps, files and what co-occurs | permanent |

Search uses SQLite FTS5 rather than vector embeddings — no extra dependency, no model download. Entities come from observed facts (git repo names, app IDs, filenames), not inference. MAVIS recalls what *you* said, never its own earlier replies — otherwise one guess becomes a remembered "fact".

### System Sentinel

With the Sentinel on (`[sentinel] enabled` in `config/config.toml`, on as shipped), MAVIS reads your package manager's own log and notices what changed — especially packages that arrived as a dependency of something else, which is how you end up with software you never chose.

- Works with **pacman**, **dpkg/apt** and **dnf** (dnf untested on real hardware)
- The first run imports your history silently; only changes after that are reported
- One sentence per update, not one per package
- Ordinary upgrades are never mentioned
- It reports facts. It does not judge whether anything is malware.

It also watches:

- **Who can do what** — new accounts, group membership, SSH keys, sudoers, enabled services, setuid programs
- **File integrity** — once a day, whether packaged files still match their packages
- **Advisories** — with `MAVIS_SENTINEL_ADVISORIES=1` and `arch-audit` (Arch) or `debsecan` (Debian) installed, new high-risk advisories, reported as that tool's finding

Changes worth knowing are said the next time you speak to MAVIS; anything that gives someone new power over the machine also raises a desktop notification. Ask what changed, over whatever stretch of time, for the rest. Everything since package detection is tested but not yet run on real hardware — see [`PHASES.md` Phase 8.5](PHASES.md#phase-85--system-sentinel).

### Context sources

Each source is switched on or off under `[context]` in `config/config.toml`. Nothing leaves your machine. A `MAVIS_CONTEXT_*` variable overrides its line for one run (`1` on, `0` off).

| Setting | Shipped | Gives MAVIS |
|---------|---------|-------------|
| `active_window` | on | Focused window, the list of open apps and their workspaces, and the current git project (name, path, branch) |
| `calendar` | off | Next event from Evolution's local calendar |
| `browser` | off | Tab URL/title, if something writes to `/tmp/mavis_browser.sock` |

The date and time, which system this is (its name and the tools installed), and the volume, brightness, battery, Wi-Fi, Bluetooth, what's playing and how busy the computer is are always there. Anything else the model looks up with a command when you ask; to count updates it uses `checkupdates` when installed, as `pacman -Qu` only knows of updates since the last sync.

### All environment variables

| Variable | Default | Effect |
|----------|---------|--------|
| `MAVIS_CONTEXT_*` | from config | The four context sources above, for one run |
| `MAVIS_SENTINEL` | from config | The System Sentinel, for one run |
| `MAVIS_SENTINEL_ADVISORIES` | off | Also ask `arch-audit` / `debsecan` for security advisories — they download the advisory list |
| `MAVIS_SENTINEL_CHECK_NOW` | off | Run the Sentinel's daily checks at startup even if they ran recently — for testing |
| `MAVIS_TTS_ENGINE` | `kokoro` | `kokoro` (natural voice, via the worker) or `piper` (lighter, flatter). Kokoro runs on the processor by default (`[voice_out] device`; "auto" uses the graphics card when it has room), and sounds the same either way; Piper is used only if Kokoro can't load at all |
| `MAVIS_VOICE_MODEL` | `~/.local/share/piper-voices/en_US-lessac-medium.onnx` | Piper voice model |
| `MAVIS_KOKORO_VOICE` | `af_heart` | Kokoro voice, e.g. `af_bella`, `af_nicole`, `am_michael`, `am_fenrir` (American English) |
| `MAVIS_AUDIO_DEVICE` | auto | Exact microphone name as cpal reports it |
| `MAVIS_AUDIO_OUTPUT` | system default | Playback device for speech, passed to `pw-play`/`paplay`/`aplay` |
| `MAVIS_PYTHON_PATH` | `python3` | Interpreter for the worker, e.g. your venv's |
| `MAVIS_ORB` | on | `off` runs without the orb — headless use only; the orb is how you see what MAVIS is doing. `window` keeps it a normal window even where it could float |
| `MAVIS_ORB_POS` | top right | `x,y` start position from the top-left corner |
| `MAVIS_VAD_DEBUG` | off | Logs microphone level and the current start/end thresholds, every ~3 s |
| `MAVIS_SPEECH_GATE` | on | `0` sends audio to Whisper even when no speech was detected in it — for diagnosing dropped speech only; it lets hallucinations back in |
| `MAVIS_LISTEN_MODE` | from `config/config.toml`, else `always` | `push` listens only after a hotkey press or an orb tap |
| `MAVIS_PROMPT_DEBUG` | off | `1` logs the whole prompt sent to the model on every turn |
| `MAVIS_BARGE_IN` | on | `0` mutes the microphone while MAVIS speaks, so it can't be interrupted by voice |

## Troubleshooting

**MAVIS doesn't hear you, or takes ages to answer.** MAVIS measures the room for its first second of listening and adjusts to it, so keep quiet for a moment after starting. Then check what the microphone is producing:

```bash
wpctl status | grep -A3 Sources          # which source is the default
MAVIS_VAD_DEBUG=1 cargo run               # logs levels every ~3 s
```

`VAD: calibrated — noise_floor=…` shows what MAVIS measured. While you talk, `peak=` should clearly exceed `start=`; while you're silent, `level=` should sit below `end=`. If speech barely clears `start=`, raise the mic (`wpctl set-volume @DEFAULT_AUDIO_SOURCE@ 0.5`, say). If the room alone is near `start=`, lower it or reduce the noise — MAVIS can follow a noisy room, but it can't hear speech that isn't much louder than it. `room got louder mid-utterance` in the log means it caught itself listening to the room and recovered. `No speech in N s of audio` means the worker's speech detector heard only noise, so nothing was transcribed — which is how MAVIS avoids inventing words.

**MAVIS often says it didn't catch what you said.** Check that Parakeet is in use: the worker's log says "Hearing with Parakeet" at start. If it says Whisper hears instead, run `python -m mavis.choose` to get it. Also check the microphone level, below.

**A video opens but doesn't start.** Some browsers block videos with sound from starting on their own. Allow autoplay for the site in your browser's site settings.

**"Play X in <app>" only opens the app.** The app registers no way to be handed a search or a file. Which apps can do what comes from their launcher files, so nothing is listed in MAVIS itself.

**MAVIS hears you wrong more than it used to.** Check `VAD: calibrated — noise_floor=…` near the start of the log. In a quiet room it should be below about 0.07; at 0.15 or more the background is drowning your voice. Turn Mic Boost down rather than up, and keep fans and music down while testing.

**The log says `Input at 2.2× full scale`.** The microphone is too hot before PipeWire sees it, so `wpctl set-volume` alone won't fix it. Open `alsamixer`, press F6 to pick your sound card and F4 for capture controls, and lower **Capture** and any **Mic Boost** until the warning stops. Too loud a microphone clips your voice (worse transcription), and makes MAVIS's own voice through the speakers sound like you interrupting.

**Replies are slow.** Each reply logs `Reply: N tokens in Xs (first token Ys)`. A long first-token time is prompt processing; the rest is generation. If both are slow, the model may be running mostly on CPU — see `n_gpu_layers` in the worker config.

**A subsystem stops working mid-session.** Look for `PANICKED — restarting` in the log. The panic message just above it is the bug worth reporting.

**Where the orb floats.** On Wayland desktops with the layer shell (niri, Hyprland, Sway, KDE and others) the orb floats above every window, on every workspace, and never takes keyboard focus. Drag it anywhere; it moves when you let go. On GNOME and X11 it's a small borderless window instead.

## Requirements

- Linux (Wayland or X11), Windows, or macOS
- NVIDIA GPU with 6GB+ VRAM recommended (RTX 4050 tested)
- Python 3.10+
- bubblewrap, recommended on Linux: commands run in a sandbox (see [Anything else: commands](#anything-else-commands))
- **Rust 1.85+**. [rustup](https://rustup.rs) is the simplest route everywhere. Default distribution packages are often too old: Debian 12 ships 1.63, and Ubuntu 24.04's default `rustc` is 1.75 — though Ubuntu also offers versioned packages (`sudo apt install rustc-1.85 cargo-1.85`).
- Build dependencies — a C compiler, `pkg-config` and the ALSA headers:
  - Debian/Ubuntu: `sudo apt install build-essential pkg-config libasound2-dev`
  - Arch: `sudo pacman -S --needed base-devel alsa-lib`
  - Fedora: `sudo dnf install gcc pkg-config alsa-lib-devel`

  X11 and Wayland headers are *not* needed: the orb loads those libraries at runtime, and any desktop already has them.

## License

MAVIS Source-Available License — see [`LICENSE`](LICENSE).

You are free to use, modify, and share MAVIS. Selling MAVIS as a standalone
product or service is strictly prohibited.