<!-- PHASES.md -->
# MAVIS — Phases

> **Goal:** a local-first, privacy-first desktop AI companion. Rust owns the runtime (about 50 MB, always on); Python owns the AI (models, hearing, voice).
>
> **Repo:** `github.com/Manav-1200/MAVIS`
>
> **Stack:** Rust 1.85+ (tokio, smithay-client-toolkit with minifb as fallback, fontdue, serde, rusqlite, notify, cpal, sha2), Python 3.11–3.12 (llama-cpp-python, sherpa-onnx for Parakeet, faster-whisper, Kokoro, Piper).
>
> **Platforms:** Linux now; Windows and macOS in Phase 12. Linux first, never Linux only: each feature sits behind an interface the other two can fill in.
>
> This file says what MAVIS does and what's left. Why each thing is the way it is: [`DECISIONS.md`](DECISIONS.md). What changed and when: [`CHANGELOG.md`](CHANGELOG.md).

---

## Overview

| Phase | Name | Delivers | Status |
|-------|------|----------|--------|
| 1–2 | Foundation and runtime | Event bus, subsystems, orb, supervision | :white_check_mark: Built |
| 3 | AI worker | The Python worker, models chosen per computer | :white_check_mark: Built |
| 4–5 | Voice | Hearing, speaking, listening modes, interruption | :white_check_mark: Built |
| 6 | Context | What's on screen and how the computer is doing | :white_check_mark: Built |
| 6.5 | Actions | Apps, media, settings, the web | :white_check_mark: Built |
| 7 | Memory | Recall, daily summaries, replay, entities | :white_check_mark: Built |
| 8 | Safety | Risk scoring, the gate, hard limits, undo, audit | :white_check_mark: Built (per-skill permissions with Phase 9) |
| 8.5 | System Sentinel | What changed on the machine | :white_check_mark: Built (Windows and macOS parts untested) |
| 8.6 | Understanding | The model decides what was meant; code checks | :construction: In progress |
| 8.7 | Work engine | Long tasks and whole projects | :construction: Started |
| 8.8 | Daily use | The installer, older hardware, the 2B/4B split | :white_check_mark: Built (installer runs on Arch and Fedora, and the older laptop, to come) |
| 8.9 | Software control | Each app known by its standards; media in any app | :white_check_mark: Built (other apps through accessibility to come) |
| 8.10 | Execution integrity | What runs is exactly what was approved | :white_check_mark: Built |
| 8.11 | System knowledge | Kernel, drivers, CUDA and boots, checked | :white_check_mark: Built |
| 8.12 | Privileged service | Root work through typed operations only | :white_check_mark: Built |
| 8.13 | Update intelligence | Updates read and their risks said before they run | :white_check_mark: Built |
| 8.14 | Companion | Replies that sound like a person; the orb that goes with them | :white_check_mark: Built (to be heard on hardware) |
| 9 | Skills | Plugin API, manifests, sandboxed skills | Not started |
| 10 | Proactive | Rules, suggestions, workflows, reminders | Not started |
| 11 | Vision | OCR, screen understanding, dashboard | Not started |
| 12 | Cross-platform | Model routing, Windows and macOS | Not started |

**Not sure when:** planned, but waiting on something outside the code.

| Phase | Name | Delivers | Waiting on |
|-------|------|----------|------------|
| 13 | Linked machines | Two or more machines as one MAVIS; working with other people's | A second laptop for the final checks |

---

## Architecture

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
       |                   | PlanReady
       |            +------v------+
       |            | Permission  |---> audit.db
       |            |    gate     |
       |            +------+------+
       |                   | PlanApproved (sealed)
       |            +------v------+        +-------------+
       +------------|  Executor   |------->|  mavis-root |
                    |   (Rust)    |  UDS   | (root, Rust)|
                    +-------------+        +-------------+

  Sentinel (Rust) --SystemChange--> Context engine
```

- **`mavis_core`** (Rust, always on): the orb, event bus, context engine, planner, permission gate, executor, memory and Sentinel. Subsystems talk over an in-process `tokio::sync::broadcast` bus, and each runs under `util::supervise`: a panic is logged, and the subsystem rebuilt and restarted, up to five times.
- **`mavis_worker`** (Python): the language models, hearing and voice, reached over a socket in the session's private runtime folder (`$XDG_RUNTIME_DIR/mavis/worker.sock`, owner-only) with length-prefixed JSON.
- **`mavis-root`** (Rust, a system service run as root): updates, packages and snapshots, through typed operations only, on `/run/mavis/root.sock`.

---

## Phases 1–2 — Foundation and runtime

- One MAVIS at a time: a lock socket (`util::claim`) in the runtime folder; a second start leaves, and a lock left by a crash is taken over.
- Event bus with clean shutdown: the power key (or Ctrl+C in its terminal) closes it, every subsystem stops, and working memory is saved.
- The power key: `mavis-key` (`src/bin/mavis-key.rs`, logic in `src/power.rs`), a user service from login that only listens for the key and starts or closes MAVIS. The Copilot key by default (Super+Shift+F23 in one tap: X11 key code 201, `SHIFT+LOGO+XF86Assistant` to the portal), Control+Option+Q on macOS; the user's own choice in `[keys] power` in `settings.toml` (`none` for no key), checked by `mavis-key --check`. Wayland through the GlobalShortcuts portal (app id `io.github.Manav1200.MAVIS`), X11 by a root-window grab; `scripts/mavis_power.sh` does the same from a compositor binding.
- The orb: a layer-shell overlay on Wayland (above every window, on every workspace, never taking focus), a window on GNOME and X11. Drag anywhere; `MAVIS_ORB_POS` sets where it starts.
- Hotkey socket `$XDG_RUNTIME_DIR/mavis/hotkey.sock` (owner-only): `scripts/toggle_listen.sh` switches listening; the power key sends `quit`; `scripts/stop_mavis.sh` ends MAVIS at once.
- The file watcher (`~/Downloads`, `~/Desktop`) feeds the context engine.

## Phase 3 — AI worker

- Started with MAVIS, checked every 30 s, restarted when stuck; models unloaded after 30 minutes of quiet.
- llama-cpp-python, built for the card (CUDA or Vulkan) or the processor.
- Where it thinks, chosen per computer with `python -m mavis.choose` and saved in `~/.config/mavis/config/chosen.toml`:
  - **A model on this computer** (recommended): downloaded from the offer in `config/models.toml`, the best fit for the hardware suggested; or one already here (MAVIS's folder, Ollama, LM Studio, the Hugging Face cache, or any GGUF file, known by its first bytes). On the development machine: Qwen3.5-2B (quick) and Qwen3.5-4B (work), one loaded at a time, with saved prompt states.
  - **An online service** (`[api]` url, model, name): `inference/api.py`, any OpenAI-format chat service. The key from the keyring (`secret-tool`, service `mavis`, purpose `api`) or `~/.config/mavis/api-key` (0600). One engine does everything; the yes check is asked on its own as with a local model, and calls to anything not on offer are dropped. Checked with one request before it's kept; https only, except to this computer.
- `[card]` decides how the models share the graphics card: only while talking to MAVIS (default), always, or never.

## Phases 4–5 — Voice

- **Hearing:** Parakeet TDT 0.6B (sherpa-onnx) on the processor, or Whisper (`small.en`). Silero speech detection decides what's speech; the detector follows the room's noise floor.
- **Speaking:** Kokoro (default) or Piper, a sentence at a time while the next is made.
- **Accent** (`[voice_out] accent`, `voice`, `piper_voice`, asked at install, British suggested where English is British): American (Kokoro `af_heart`, Piper `en_US-lessac-medium`) or British (Kokoro `af_heart*0.25+bf_isabella*0.75` read the British way, Piper `en_GB-cori-medium`), a woman's voice in each, as MAVIS is. Without an accent set, Kokoro's pronunciation follows the voice's first letter. The core asks for the chosen voice: names or a mix of them, never a path.
- **Any language** (`[stt] language = "auto"`, asked at install): a multilingual Whisper (`small`, or `large-v3-turbo` with a card of 8 GB or more) hears which language it is, and how sure (under 0.5, it's not used). The notes tell the model to answer in it; the system message says to answer in the language spoken. The voice follows the text (`languages.py`): Kokoro for English, Spanish, French, Hindi, Italian and Portuguese, otherwise a Piper voice for the language, picked from Piper's list (this region's first, then by quality), fetched in the background as soon as the language is heard (`tts/voices.py`, md5-checked) and waited for up to 12 s. A text in plain English (written by code) is spoken in English. In the core, the name in other scripts (read in Latin letters: m, v, s) and "stop" in common languages.
- **Listening:** `always` (answers only what's said to it: its name anywhere in a sentence, or a follow-up within 20 s) or `push`. During a call, only its name counts. Speech not meant for MAVIS is dropped, never kept or logged.
- **Interrupting:** talking over MAVIS pauses its voice; "stop" works at once, without the model. Media pauses while MAVIS speaks and resumes after.
- `MAVIS_AUDIO_DEVICE` and `MAVIS_AUDIO_OUTPUT` pick the microphone and speakers.

**Next:**
- What code says (safety questions, file lists, its "on it" lines, errors) in the language spoken: exact wording per language, a few languages at a time.
- Kokoro's Japanese and Chinese (they need extra packages); a voice for Japanese.

## Phase 6 — Context

| Source | How |
|---|---|
| Focused window, open windows, workspaces | The compositor, resolved once at startup: niri and MangoWC fully; sway, Hyprland and X11 read |
| Project | The focused window's process tree, up to the nearest `.git`: name, path, branch |
| Devices and usage | Volume, brightness, battery, Wi-Fi, Bluetooth, processor, memory, graphics card, temperatures, disk |
| What's playing | MPRIS, every player |
| Calendar | Evolution's local calendar (off by default) |
| Date and time | Always |

- Each source is switched in `[context]`; the clipboard is never read.
- `PlatformProvider` and `WindowTracker` traits: Linux built; Windows and macOS written, untested.

## Phase 6.5 — Actions

- Apps from their desktop entries: name, kind (category and search words), their own actions, window class; open, close (its windows), full screen, move between workspaces.
- Media in any app through MPRIS: what's playing (title, artist or site, position and length), play, pause, next, previous, seek. "Play X" uses the site in `[media]`.
- Settings: volume, brightness (brightnessctl, or systemd-logind without it), Wi-Fi, Bluetooth (connect, disconnect, forget), lock, log out, suspend, shut down, restart.
- Web: a search page (`[web]`), or a look-up online answered in words (DuckDuckGo, the top pages read).

## Phase 7 — Memory

| Tier | Holds | Kept | Store |
|------|-------|------|-------|
| Working | This session, the screen | Saved on shutdown; a restart starts a new conversation | `working_memory.json` |
| Recall | What the user said and MAVIS replied | By importance: replies 7 days, questions 30, statements 90, stated facts always | `recall.db` (FTS5) |
| Long-term | One summary per day | Always | `long_term.db` (FTS5) |
| Entities | Projects, apps, files and what's used together | Always | `entities.db` |

- Facts are kept when the model chooses `remember`; only stated facts reach the prompt.
- Days are summed up by an hourly check for days not yet summarised.
- "What was I doing yesterday?" is answered from that period.
- Older conversation is folded into a running summary.
- Memory is in `~/.local/share/mavis/memory` (`MAVIS_DATA_DIR` moves it), outside the repository.
- Backups: one gpg-encrypted file each (`memory/backup.rs`), on the schedule in `settings.toml` (`[backup] folder`, `every`), checked hourly; the newest seven of its own are kept. The passphrase comes from the keyring (`secret-tool`, service `mavis`, purpose `backup`) or `~/.config/mavis/backup-passphrase` (0600). A `mavis-memory-*.backup` in `~/.local/share/mavis/` is restored at start, the old memory moved aside.

## Phase 8 — Safety

Nothing reaches the executor unreviewed: the planner publishes `PlanReady`, and the permission gate scores it, records it, and publishes `PlanApproved`, sealed (Phase 8.10).

- **Scores, 0–10, the worst step deciding.** Allow runs at once; Confirm asks; Deny refuses at any score.
  - Asked questions are written by code from the plan. From 6 they're in code's words, with every file listed, in the bubble beside the orb, and a click there is the yes. From 8, a tap on the orb isn't enough.
  - A question stays answerable for 45 s after it's said. The model understands the answer, however it's put.
  - One question at a time; a newer one closes the older.
- **Hard limits** ([DECISIONS §7](DECISIONS.md#7-safety-and-permissions)):
  - nothing is deleted by a command, in any guise; `trash` moves named things in the home folder to the Trash, never keys, passwords, browser profiles, `.git` or MAVIS's memory, and asks about dot files;
  - commands change only the home folder and `/tmp`, in a bubblewrap sandbox with no network unless needed (without bubblewrap, every changing command is asked in its own words);
  - root never deletes, overwrites or runs code that can't be read, and never comes after a failed step;
  - disks, filesystems, boot and snapshots are only looked at by command;
  - package changes never run as commands: they go through the root service (8.12); AUR helpers, package files, Flatpak and Snap are left to the user;
  - code that can't be read first (a download or a decoded string piped into an interpreter) is refused;
  - a job says its plan back before changing anything.
- **Undo:** before a command changes files, the files it names are copied; "undo that" puts them back within five minutes (up to 200 MB and 5,000 files). A command whose files can't be told from it says so.
- **Audit log:** `audit.db`, append-only: every decision, and what ran and how it went.

Left: per-skill permissions, with Phase 9.

## Phase 8.5 — System Sentinel

Notices what changed on the machine. Severity is static; MAVIS reports facts, never malware verdicts. On by default (`[sentinel]`).

| Severity | What | Told |
|---|---|---|
| Critical | New setuid/setgid binary, sudoers change, new UID-0 user, new SSH key, changed packaged file, a scanner's detection | A notification at once, spoken next time |
| Notable | A package you didn't ask for, a removal or downgrade, a new login account, an enabled service | Spoken next time you talk to MAVIS |
| Routine | Upgrades, packages you asked for | Recorded; answered when asked |

- Packages from the package manager's own log (pacman, dpkg, dnf), one sentence per update; the first run is silent.
- Privilege surfaces diffed each minute; integrity (`pacman -Qkk`, `rpm -Va`, `dpkg --verify`) daily; advisories (`arch-audit`, `debsecan`) with `MAVIS_SENTINEL_ADVISORIES=1`.
- "What changed recently?" and "what did that update do?" are answered from the record.
- Windows (Appx, the uninstall registry, scheduled tasks, startup items, Defender) and macOS (Homebrew, launchd, `pkgutil`): written, untested.

## Phase 8.6 — Understanding

The model decides what was meant; code checks every action ([DECISIONS §3](DECISIONS.md#3-understanding-the-model-decides-code-checks)).

Built:
- Requests become tool calls from a catalogue in code, each checked before it runs; up to three actions from one request.
- Two models: the quick model for replies, named actions, look-ups and small jobs; the work model for thinking, commands and projects ([DECISIONS §4](DECISIONS.md#4-models)).
- Every word said comes from the model, from the facts of what happened; a quick line while a slow answer is worked out (`[persona]`).
- Questions sorted by where the answer is: the facts, the computer, or online.
- Tasks with commands worked through a step at a time, up to 12 steps; the plan said back first; a program's own `--help` read when it's used wrongly.
- Personality: warm, friendly, cheeky ([DECISIONS §12](DECISIONS.md#12-personality)).

Next, in order:
1. **Progress updates** during long tasks.
2. **Learning from use:** from the owner's confirmed actions, stated facts and daily patterns, never from undone or corrected ones or other voices. Kept as data that can be read out and forgotten; the model's weights never change.
3. **Voice and face for owner-only actions** (rules below).
4. **Files and projects:** find and read files of any format, explain them, and build a project from a document with a plan, a time estimate and progress reports.
5. **Understanding in one step:** one decision per thing said, with everything in view; follow-ups and corrections; only the actions that fit shown to the model; settings for machines without a graphics card.
6. **Every desktop:** Hyprland and sway (their own control), X11 desktops (`wmctrl`, `xdotool`), KDE Plasma (KWin scripts over D-Bus), GNOME (a small Shell extension).
7. **Every distribution:** each one checked in a fresh install.

Who can approve what:

| Anyone | Owner only |
|---|---|
| Media, opening and closing apps, volume, brightness, workspaces, search, questions, conversation, locking the screen | Root, installing or removing software, system settings, users and services, anything irreversible, logging out, suspend, shut down, restart, deleting files |

Voice and face:
- Enrolled for the owner at installation. Only templates are stored, locally; never recordings or photos. Re-enrolled or deleted at any time.
- Voice is checked in whatever the owner says at that moment, never a fixed phrase.
- The face check runs only at owner-only moments, for a second or two, with no window; the camera light always shows. Frames are discarded at once.
- Liveness from natural movement, or a blink if unsure; the system password is the fallback. Without a camera, voice alone.

## Phase 8.7 — Work engine

**Goal:** a task, a whole application included, carried through to a finished, verified result over minutes, hours or days, paused and continued without losing or repeating work. Nothing is called done without evidence ([DECISIONS §14](DECISIONS.md#14-direction)).

Built:
- The quick model keeps answering while the work model is busy.

To do:
- **Task record** on disk, outside the model's context: requirements and acceptance criteria, decisions, tasks and dependencies, files touched, commands run, test and build results, known issues, the checkpoint and next action.
- **Lifecycle:** running, pausing, paused, resuming, completed; blocked, failed, cancelled. Pause at a safe boundary and release the model; resume by checking the workspace against the record and carrying on from the next unfinished task. "Pause the project", "continue", "how's it going?", "cancel it".
- **Evidence log:** each step's command, exit code, output and files changed; reports built from it, not from the model's memory.
- **Project workspace:** a folder per project under version control, every checkpoint a commit; commands confined to it where they can be.
- **Build loop:** clarify, write acceptance criteria and a plan, wait for the go-ahead; then small steps, each checked (write, build, test, read failures, fix); launch, package, and write install notes. Stop only at a real blocker, and say what it is.
- **Context:** each step gets its task, the relevant decisions and files, and recent results; older material summarised.
- **A builder model** loaded only while a project runs, as large as the machine allows (Qwen3.5-4B the floor).
- **Resources:** at most about 60–70% of the machine, paced; a break when the processor or card runs hot.
- Acceptance: a small Linux desktop app built from a one-paragraph brief, installable, tests passing, reported truthfully; a task paused mid-step and resumed after a restart finishes with no repeated or lost work.

## Phase 8.8 — Daily use

- **Installer** (`scripts/install.sh`) for Arch, Debian/Ubuntu, Fedora and openSUSE: system packages, Rust, Python 3.12 or 3.11 (fetched with uv if needed), where MAVIS thinks (asked first: a model here, or an online service), the model runtime for the card (for the processor only when thinking online), processor-only PyTorch for the voice, the chooser, the build, the root service (asked), memory backups, the power key (the Copilot key, one of the user's, or none), a `mavis` command, menu entry and optional start at login. `--uninstall` removes them; `--root-service` installs only the root service; `--backups` and `--keys` set those again.
- **One line:** `curl -fsSL https://raw.githubusercontent.com/Manav-1200/MAVIS/main/scripts/install.sh | bash` fetches MAVIS into `~/.local/share/mavis/MAVIS` and installs; run again, it updates.
- **Older hardware:** the chooser fits processor and memory as well as the card, suggests Vulkan for older cards, and Piper on older computers.
- **The 2B/4B split:** code decides from the commands which model a job is for ([DECISIONS §4](DECISIONS.md#4-models)).

To do:
- Installer run on Arch, then Fedora (tried on Ubuntu 24.04).
- A run on the older laptop (4-core 10th-gen i5, 8 GB, MX230): speeds and memory measured.

## Phase 8.9 — Software control

No app names in code: everything is learned from the standards the desktop provides.

- **Identifying software:** desktop entries (name, kind, search words, actions, `TryExec`), the package manager (which package owns a program, what a package is), and the compositor's windows (desktop id, window class).
- **A program's commands** learned from its own `--help`.
- **Media in any app** through MPRIS, as in 6.5.
- Browsers are left to the user: MAVIS opens them and controls what plays, but never reaches inside ([DECISIONS §9](DECISIONS.md#9-the-desktop-apps-windows-and-media)).

To do:
- **Other apps** through the accessibility interface (AT-SPI): their buttons and menus. Chat and email apps (desktop entry categories `Chat`, `InstantMessaging`, `Email`) are read-only: MAVIS reads and tells, after asking, and never writes, sends or posts. Elsewhere, buying, posting or deleting goes to the bubble.

## Phase 8.10 — Execution integrity

- **Approval bound to the plan:** the gate seals each plan with a SHA-256 fingerprint of exactly what would run; the executor runs only a sealed plan, once. A click in the bubble counts only for the question it was on.
- **Re-checked before running:** the safety check runs again at the last moment, paths re-resolved; a plan refused now, or riskier than approved, doesn't run.
- **Results recorded:** each step that ran, failed or was refused goes in the audit log beside its approval, with what it printed; a move to the Trash records what went where.
- **Files listed:** a command that changes files lists them with their sizes and says whether it can be undone.

## Phase 8.11 — System knowledge

- **Boots kept:** each boot's kernel and NVIDIA driver, whether the graphics card answered, and how many services failed.
- **Checks**, found from the system: the running kernel against what's installed, its modules and headers; DKMS for this kernel; the NVIDIA module loaded against the one installed and its driver; the CUDA toolkit against what the driver supports; failed services; the initramfs tool and bootloader.
- **"Why is my GPU not working?"** says what was checked, what doesn't fit, what changed since the boot before, and the last kernel and driver that worked.
- Linux only; elsewhere MAVIS says it can't check yet.

## Phase 8.12 — Privileged service

`mavis-root` runs as root and takes only typed operations, never a command ([DECISIONS §7](DECISIONS.md#7-safety-and-permissions)).

- **Who:** only the user in `/etc/mavis/root.conf`, read from the socket, not claimed. One operation at a time; a connection that asks nothing is closed after 10 s. No password.
- **Operations:** update the system; install packages from the repositories; remove packages, after a preview of everything that would go (asked first); list snapshots, make one, and delete one by its exact name, never the newest or the only one (asked first). pacman, apt, dnf and zypper; Timeshift or Snapper. No restore.
- **Shown in a terminal:** every change opens a terminal (one that's open, `xdg-terminal-exec`, or an installed one) showing the exact command and everything it prints, then what was checked. Nothing runs if it doesn't open. After a Timeshift change, Timeshift's own app opens, and snapshots are said by date.
- **Verified:** packages there or gone, every installed package compared with before (anything else removed is said), nothing waiting after an update, a restart needed said (8.11), a new snapshot found, only the deleted one gone. A removal that would now take more than approved, or anything the system needs to update, start or log in, doesn't run. `apt` never removes to install.
- **Never stopped part-way:** a change runs to the end; restarting the service leaves it running.
- **Kept current:** MAVIS and the service carry the ID of the service's code; when the installed one is older, the next job that needs it builds the new one and installs it with one password prompt.

## Phase 8.13 — Update intelligence

- **Read first:** the update's list (`checkupdates`, which doesn't sync pacman's own database, or apt, dnf and zypper's own); nothing runs when nothing waits.
- **Risks with evidence:** *known issue* (a warning in the distribution's news, linked), *potential risk* (a new kernel, graphics driver, DKMS module, boot package or core system part, or a removal, with why), *unknown* (the list couldn't be read). Code decides the class; any risk is said and asked first, and an update with none just runs.
- **The news:** "read the Arch news" reads it online only when asked, and keeps it; warnings from the last 30 days are said before an update without going online again. News is told, never acted on.
- **Stable distributions:** Debian, Ubuntu and Mint's package names are known too, and apt runs unattended: changed settings files kept, new kernels taken in without removing anything, another update's lock waited for, services never restarted by needrestart. What apt holds back is said. dnf and zypper (Leap) are handled the same way; Tumbleweed's `zypper dup` is left to the owner.
- **Tried for real** on Ubuntu 24.04 through the root service: a preview, an update with a changed settings file and a new kernel-style package, removals (the protected ones refused), and an install waiting on another apt's lock. dnf and zypper are covered by tests of their output only.
- **Checked after:** what still waits, and the machine's checks (8.11).

## Phase 8.14 — Companion

**Goal:** talking to MAVIS feels like talking to a companion, not an assistant, while it stays honest that it's MAVIS: it never claims feelings it doesn't have or tries to make anyone depend on it.

Replies:
- **Shown, not described:** the personality taught by pairs of a stilted reply beside a natural one (opened something, thanked, greeted, something failed, frustrated, teased), which a small model follows far better than rules.
- **Sized to the moment:** a few words for a yes, a no or something done, sentences only for what needs explaining. Filler lines ("keep things moving", "that's what I'm here for") are dropped from what's said, like offers to help.
- **Matching the mood and sounding spoken:** short when they're busy or annoyed, chattier when relaxed; short sentences, a comma or a dash where a person would pause.
- **Quick reactions:** "On it", "One sec" after 3 s while a look-up or a job is still under way (`[persona]`).
- **Picking up where things were left:** a new conversation keeps what the last was about (its summary, or the user's last few lines) and when; for its first three requests the model is told, to mention it only when it fits.

The orb:
- **In step with the voice:** speaking shows once the voice is heard, and its pulse follows the words, allowing for a Bluetooth speaker's delay (`[orb] voice_delay_ms` to set it by hand).
- **Hiding itself** (`[orb] hide_after`, seconds, off by default): fades after that long with nothing happening; MAVIS taking up a request, speaking, asking, working or erring brings it back. Hidden, clicks go through it and it's drawn four times a second. In the settings screen once there is one.
- **Colours:** blue, amber and red are the orb's own; thinking, working, celebrating and asleep are blended from them round the colour wheel.

---

## Waiting for a hardware run

Built and tested, but not yet run on real hardware:
- Phases 4–5: hearing any language and answering in it (Whisper's detection, Kokoro's other languages, a Piper voice fetched for a new one).

- Phase 8.8: the installer on Arch and Fedora; the older laptop.
- Phase 8.9: identifying software, `--help` reading, media seeking.
- Phases 8.10–8.13: sealed plans, the files list, boot records and checks, the root service and its terminal, update risks, the news.
- Phase 8.5: Sentinel speaking, privilege surfaces, integrity and advisories; Windows and macOS.
- Barge-in on real speakers; the orb in step with a Bluetooth speaker's delay, hiding itself, and its blended colours; Phase 8.14's replies; calendar events; daily summaries across a day boundary.
- Phase 7: memory moved out of the repository, backups with the keyring's passphrase, restoring a dropped backup.
- Phases 1–2: the power key through the Wayland shortcuts portal (niri with Dux Shell); the X11 grab has been tried on a virtual display.

---

## Phase 9 — Skills platform

**Goal:** modular capabilities, each a Rust crate or Python module with a manifest.

- **Manifest** (`mavis-skill.toml`): name, version, capabilities requested, entry points.
- **Lifecycle hooks:** `on_load`, `on_unload`, `on_intent`, `on_context_change`.
- **Capabilities granted per skill;** the runtime refuses what wasn't granted, and every action still goes through the gate.
- **Versions:** semantic versioning; incompatible skills are warned about.
- **Sandboxing:** Python skills in their own process; Rust skills in-process but capability-gated.
- **Discovery:** `~/.config/mavis/skills/`, scanned at startup; hot reload with `MAVIS_DEV=1`.

Core skills:

| Skill | Does |
|---|---|
| `filesystem` | Read, find and organise files in the home folder |
| `git` | Status, log, branches, commits; nothing pushed without asking |
| `editor` | Open files, read recent projects, run tasks |
| `calendar` | Read local calendars; the next event in context |
| `email`, `chat` | Read-only: what came in, after asking; never writes, sends or posts |

## Phase 10 — Proactive

- **Rules:** triggers (time, events, voice, context), conditions, and actions through the gate; scheduled and event-driven.
- **Suggestions:** likely next actions, files and projects, and shortcuts for things done often.
- **Workflows:** "record this" captures window switches, file opens and (opted in) commands; replayed with values swapped in.
- **Daily briefing** and an end-of-day summary.
- **Wellness:** water, meals, stretching, sleep and screen breaks, each snoozable or off, and quiet in Do Not Disturb.

## Phase 11 — Vision

- **Screenshots** (Wayland `screencopy` or `grim`) to the worker; local OCR; a small vision model to describe what's on screen; UI elements found for the accessibility work.
- **A dashboard** on a second monitor: memory, recent actions, skills.
- **Conversation history** to search, local and encrypted at rest.

## Phase 12 — Cross-platform

- **Models by task:** chat, code and vision each to the model that suits it, from a local registry, benchmarked on the machine.
- **Windows:** window tracking through Win32, voice and hearing as on Linux; the power key through `RegisterHotKey` (the Copilot key, Win+Shift+F23, if Windows' own Copilot setting leaves it free).
- **macOS:** the accessibility API for windows, voice and hearing as on Linux; the power key through `RegisterEventHotKey` (Control+Option+Q).
- The platform traits (`AudioCapture`, `WindowTracker`, `ScreenGrabber`) filled in per OS; the root service's operations for each OS's own package and backup tools.
- **Personality kept in data,** shaping tone, humour and length, surviving model changes, and adapting to what the user prefers.

---

## Not sure when

### Phase 13 — Linked machines

**Goal:** MAVIS doesn't stop at the edge of one computer. Machines linked on purpose act as one: one voice, one conversation, and work and files moving to wherever the work is. It takes the friction out of working across two laptops, helping someone fix their machine, group projects and classrooms.

**Example:** "Move my MAVIS project to the Dell. I want to continue working there."

**Three kinds of link:**
- **My machines:** one MAVIS across them. Projects, files and actions, each approved on the machine it runs on.
- **Other people:** two MAVISes working together, each answering only its own owner. Whoever asked to link leads: the shared session stays on their machine, and the guest sees it live rather than getting copies. Files are offered and accepted, fixes are proposals the other owner approves in their own bubble, and MAVIS says plainly that anything shared can't be taken back.
- **Managed machines** (after Phase 12): a school's or workplace's own machines, enrolled on purpose and always showing it. The hub has a fixed list of powers (send files, open apps, lock screens for attention, collect work), never "run anything". Every request is signed and checked by each machine. Never a personal device.

**Connecting:**
- Only by hand: nothing is announced on the network unless pairing is started, and the other side has to accept. Both screens show the same code.
- MAVIS's own protocol over whatever network is there (Wi-Fi, ethernet, a phone hotspot), using the Noise protocol with each device's key fixed at pairing. Local only, never through the internet. Wi-Fi Direct later, where the system supports it, for networks that keep devices apart.
- **Devices:** list, rename, block and unblock, and forget (the key is deleted, so a lost laptop can never connect again).

**One voice:**
- The machine with headphones answers, then the one with a Bluetooth speaker, then the closer one: whichever heard you more clearly against its own background noise, evened out at pairing. If it's close, the machine being used wins. The other stays quiet and keeps the conversation in step.
- **Memory:** only the current session is shared, while linked. Permanent memory never leaves its machine, and the session's copy is deleted when the link ends.

**Projects across machines:** the same ideas as git's merge and cherry-pick, without needing git.
- MAVIS reads both copies and says in plain words what each has that the other doesn't: features, fixes, changes.
- Then you choose: **merge both**, **make one match the other** (its own changes kept aside), **move** (the original stays until you say otherwise), or **copy chosen changes** ("just the bug fixes"), bringing along anything a change needs.
- The last version both agreed on is kept, so "added here or deleted there?" has an answer. When it's still unclear, MAVIS asks.
- **Checked before anything changes:** the merge is done in a scratch copy, built and tested in the sandbox with the project's own checks, and read for clashes that still build. Problems are said before you confirm. Someone else's project isn't built without asking.
- Uncommitted work is never committed for you or overwritten. Files that can't be merged by line (documents, images) are kept side by side. Every sync can be undone.
- A hardware check on arrival: space, missing tools (installed through that machine's root service), and its graphics card, so the build suits it. Build folders and virtual environments aren't copied; each machine builds its own.
- Folders that aren't git projects get the same, through a history MAVIS keeps in its own data.

**Testing:** most of it on one machine.
- Two MAVISes on the same computer, each with its own settings, memory and keys, over a simulated network (network namespaces).
- Bad Wi-Fi made on purpose (`tc netem`): delay, lost packets, a link cut mid-sync.
- A light virtual machine as the second laptop.
- Project sync as logic between folders, with regression tests.
- Who speaks, from recorded audio and simulated headphones and speakers.
- The second laptop only for a short final check: real pairing, who speaks in a real room, headphones and speaker, one real sync.

**Order:** pairing and the connection, then one voice and the shared session, devices, project sync, other people, then managed machines.

---

## Appendices

### A. Constraints

1. **Rust runtime:** all system work, UI, audio and window tracking live in Rust.
2. **Python for AI only:** models, hearing and voice, in the worker.
3. **The context engine holds the state;** subsystems publish events.
4. **The planner never executes;** the executor carries out what the gate approved.
5. **Event bus in process;** the worker and the root service over Unix sockets. No HTTP, no gRPC, no cloud APIs.
6. **Local only:** no telemetry, no cloud models; online only when a request needs it.
7. **The orb is the identity,** not the voice.
8. **Layered memory:** working, recall, long-term and entities.
9. **Model-agnostic:** prompts work with any local model the chooser offers.
10. **Always present, never intrusive.**
11. **The model understands; code checks.** Risk scores and Sentinel severity are static: no model may lower them.
12. **Fail loud, degrade gracefully:** a missing microphone costs MAVIS its ears, not its life.

### B. Definition of done

- `cargo test` and `cargo clippy` pass with no warnings; Python passes `ruff`.
- A Rust test for each behaviour, and a regression test for each fix, seen failing against the old code.
- Documented here, with the reasons in `DECISIONS.md` and the change in `CHANGELOG.md`.
- Run on hardware before the next step builds on it.

### C. Resources (development machine: Ryzen 5 7235HS, 15 GB RAM, RTX 4050 6 GB)

| Component | RAM | Graphics memory | Notes |
|---|---|---|---|
| Language model (Qwen3.5-2B or 4B) | 3–4 GB | 0–4 GB | One at a time; on the card only within `[card]`, 1 GB left free |
| Voice (Kokoro) | 1 GB | 0 | Processor |
| Hearing (Parakeet TDT 0.6B, int8) | 1 GB | 0 | Processor |
| Core and orb | 200 MB | 0 | Always on |
| **Idle** | **about 200 MB** | **0** | Models unloaded |

---

## Development rules

- Every Rust module has tests before it's done; Python is checked with `ruff`.
- A regression test isn't proven until it has been seen failing against the old code.
- Fix the class, not the instance: search for the same pattern elsewhere.
- Verify before trusting a "success" message.
- Record decisions in `DECISIONS.md` in the same change that makes them.
- Credentials never in code. Privacy is the default.
- Never block the async runtime; no circular dependencies.
- No scripts: phrase lists, sample sentences, run logs and pre-written replies never decide what MAVIS does or says. The one exception is "stop" said on its own ([DECISIONS §3](DECISIONS.md#3-understanding-the-model-decides-code-checks)).
- Fix the ability behind a problem, not the one sentence that failed. Run history goes in `DECISIONS.md`, never in code.
- Test data is neutral: no real people, machines or session transcripts.
- Comments explain why, briefly.