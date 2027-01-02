<!-- DECISIONS.md -->
# MAVIS — Decisions

The major decisions behind MAVIS: what was chosen, why, and what was tried and dropped. It's here so nobody undoes a decision without knowing the problem it solved.

- **What exists** is in [`PHASES.md`](PHASES.md); **what changed** in each release is in [`CHANGELOG.md`](CHANGELOG.md).
- **Bug fixes and small changes** go in the changelog only. An entry here is for a design choice, a change of direction, or something easy to undo by accident.
- **The full, run-by-run log** this file was condensed from (entries §1–§99: every bug and every hardware run up to December 2026) is in git history: `git show 664b634:DECISIONS.md`.

### Contents

1. [Principles](#1-principles)
2. [Architecture](#2-architecture)
3. [Understanding: the model decides, code checks](#3-understanding-the-model-decides-code-checks)
4. [Models](#4-models)
5. [Hearing and speaking](#5-hearing-and-speaking)
6. [Conversation and memory](#6-conversation-and-memory)
7. [Safety and permissions](#7-safety-and-permissions)
8. [System Sentinel](#8-system-sentinel)
9. [The desktop: apps, windows and media](#9-the-desktop-apps-windows-and-media)
10. [The internet](#10-the-internet)
11. [The orb](#11-the-orb)
12. [Personality](#12-personality)
13. [How the project is worked on](#13-how-the-project-is-worked-on)
14. [Direction](#14-direction)

---

## 1. Principles

- **The model understands; code checks and acts.** No phrase lists, sample sentences or pre-written replies decide what MAVIS does or says. A fix improves the ability behind a problem, not the one sentence that failed.
- **Anything with consequences is checked by code.** Risk, severity and whether an action is allowed are decided by rules, never by the model alone.
- **Measure, don't guess.** Audio thresholds, model choices and timings were settled by measurements on the target machine. A number without a measurement is labelled a guess.
- **A fix is done when it's seen working, or a test fails without it.** Several fixes in the old log were "done" in review and still broken on hardware.
- **Fix the class, not the instance.** When a bug is found, the same pattern is searched for everywhere.
- **Private by default.** Context sources are opt-in; nothing leaves the machine unless a request needs the internet.
- **Always present, never intrusive.** MAVIS speaks when it has something worth saying.
- **Few dependencies.** A dependency has to earn its place: SQLite FTS5 instead of embeddings, the standard library for web look-ups.
- **Fail loud, degrade gracefully.** A missing microphone costs MAVIS its ears, not its life.

---

## 2. Architecture

- **Rust core, Python worker.** `mavis_core` (Rust) is always on and cheap: orb, audio capture, window tracking, memory, planning, safety. `mavis_worker` (Python) holds the models: speech recognition, the language models and the voice. Models belong in the Python ecosystem; always-on work belongs where there are no GC pauses.
- **An event bus**, not a pipeline. Every subsystem publishes and subscribes (`tokio::sync::broadcast`). That's what let the permission gate be added between planner and executor without touching either. A linear pipeline was considered in Phase 7 and rejected.
- **The planner decides, the executor acts.** The planner never runs anything; the executor never decides anything.
- **Unix socket with length-prefixed JSON** between core and worker. Local only by construction, several connections at once, no extra dependencies. The socket is owner-only.
- **Each request to the worker goes on its own connection, side by side.** The core used to send one and wait for its answer before the next, so a "stop" or a look-up queued behind a reply being worked out. The worker orders the model's own work, and a summary gives way to a reply.
- **Leaving never waits.** On Ctrl+C the worker ends first (a model mid-reply or unloading kept MAVIS up), everything is out within three seconds, and a second Ctrl+C leaves at once. `scripts/stop_mavis.sh` ends it from outside, for a key binding.
- **MAVIS has its own key, not Ctrl+C.** Ctrl+C is pressed all day in terminals; a MAVIS that's always on can't be closed by it. One key works like a power button: it starts MAVIS when it's off and closes it, gracefully, when it's on. It's built in, not a compositor binding, so it's the same everywhere: the Copilot key on Linux and Windows, and Control+Option+Q on macOS. The Copilot key is barely used on Linux, and window managers bind ordinary chords like Super+Shift+Q, so it can't clash. It's taken alone: it sends Super+Shift+F23 as one tap, already released before another key could be pressed, so Copilot+Q can't be told apart. Control+Option+Q suits macOS. The key is the user's choice at install (`--keys` changes it): the Copilot key is recommended, any other is accepted if it has Super, Ctrl or Alt, so it's never pressed while typing, and there can be none. Control+Option+Q suits macOS, which has no Command key to slip into quitting an app. A key can't be heard by a program that isn't running, so a small program (`mavis-key`) runs from login and only listens for it. On Wayland it asks through the desktop's shortcuts portal, so the desktop stays in charge of its keys; MAVIS never edits the compositor's config.
- **Every subsystem is supervised.** A panic in a spawned task used to silently end that subsystem while the orb kept animating. Now it's logged and the subsystem rebuilt, up to five times.
- **Strings are cut at character boundaries** (`util::truncate_bytes`). Byte slicing panicked on curly apostrophes and accents in transcripts.
- **Linux first, never Linux only** (December 2026). MAVIS is for Linux, Windows and macOS. Linux is built and tested first; every new feature goes behind an interface the other two can fill in (Phase 12), rather than being built around something only Linux has.

---

## 3. Understanding: the model decides, code checks

**How it got here.** MAVIS started with pattern matching for known requests, which only worked for the sentences written into it. That was replaced step by step:
1. the model picking from a list of commands;
2. a `DO`/`SAY` format;
3. and finally Qwen's own tool calls.

`DO`/`SAY` was dropped because a 3B model treated it as a command language and replied in fragments. Every phrase list was removed along the way, including those for yes and no, stop, and time references.

**How it works now:**
- **A catalogue of actions** (`ACTIONS` in `planner.rs`): a name, its arguments and what it does. Nothing in it is a way of asking.
- **Tool calls in Qwen's trained format**, held to the catalogue by a GBNF grammar. A level is 0–100, an app is an installed app or open window, and a call can't name an action that doesn't exist.
- **Checks before anything runs:** the action exists, its arguments fit, and an app or site it names was actually said by the user. A failed check becomes a fact the model tells, never a guess.
- **MAVIS says everything in its own words.** Actions report facts ("You have just done this: …", "Nothing was done: Firefox isn't open"), and the model tells them. Only the two lines said when the worker itself has failed are written in code.
- **Questions about the computer:**
  - Device state (battery, volume, brightness, Wi-Fi, Bluetooth, media, system usage) is a fact in every prompt, read in parallel while the user speaks.
  - Anything else is found with `run_command`. The model writes the command, reads the output and answers, trying another command if needed (three steps at most).
- **A request with several parts gets one call per part, picked at once,** up to three. They run in order, each after the one before worked. After an app is launched, the next part waits for its window. Only what really ran is told.
  - Replaced a check after each step ("is any of it left?"), which the small model often answered wrongly.
- **A request that needs commands is a task, worked through step by step** (up to 12 steps). After each step, done or failed, the model sees everything so far and picks the next step or answers: the work model for projects, the quick model for small jobs until two steps fail (see Models). The quick model once judged "is anything left?" badly, which is why it keeps only the small jobs.
  - A yes to a step's question carries the task on.
  - A failed root command (often a closed password box) ends it.
  - "Stop", or anything new said, ends it, and a step already on its way is dropped.
  - A task's step thinks briefly (192 tokens): what happened is already in front of the model, and every thought token is time on a laptop card.
  - Apps are opened with `open`, never through a command. Each app gets its own process group, so it outlives MAVIS.
- **A question is sorted by where its answer is before any action is picked:** the facts, this computer (a command or a look-up), or online. It's a one-word check with worked examples, like the do/tell/chat check.
  - The facts are answered in words; online always looks it up; for this computer, the online look-up isn't on offer.
  - Left to the action pick among some 45 functions, the quick model looked the time up online and read the update history for "how much battery is left". Choosing one of three words, it tells them apart.
  - The time and the device's state are also said again right before the question, apart from what the computer is (its system and tools), which crowded them out.
- **A question can pick "answer"** instead of an action, so a question is never forced into changing something.
- **No claims without actions.** A reply that says it did or tried something, when nothing ran, is worded again.
- **"Stop" is the one request heard without the model.** Said on its own ("stop", "would you stop?", "shut up"), code recognises it and stops everything: speech, requests being worked on (the worker drops them), a waiting question. Everything else still goes through the model. Through the model, a stop waited for it and came after the reply it was meant to stop; a stop that may not work is a safety problem, which is why this one exception is made.

---

## 4. Models

- **Two models.**
  - **The built-in model** (Qwen3.5-2B on the owner's machine) handles what the user wants, named actions, replies, the yes check and summaries.
  - **The work model** (Qwen3.5-4B) is loaded only for what the built-in model hands over: thinking, plans, and commands for anything more than a small job. It's unloaded 90 seconds after its last job.
  - **Small jobs are the quick model's, projects the work model's** (December 2026). Small jobs are replies, named actions, look-ups online, and commands that only read or install and update software: checking for updates, updating, package look-ups, reading logs and summing them up. Everything else that runs commands (removing software, changing files, project work) is the work model's, and so is a small job after two failed steps. Code decides from the commands themselves (`safety::risk::small_job`), not the model: the quick model's pick of a bigger command is asked of the work model instead. Choosing commands was where the small model went wrong, so it's given only the ones that are easy to get right; what may run is still the gate's to decide.
  - Only one is loaded at a time. With one model chosen, it does everything.
- **Why these: Qwen3.5-2B and Qwen3.5-4B** (December 2026), replacing Qwen3-1.7B and Qwen3-4B. Most bugs over a month of runs were the 1.7B choosing wrong among some 45 actions; each was fixed with more help around it, and the next run found another. Qwen3.5-4B came top in a public test of 13 local models on tool calling (97.5%, against 85% for Qwen3-8B), including declining when no action fits. Earlier, in fixed checks, Qwen3-4B had beaten Qwen2.5-3B (8 of 10 against 5); Qwen3-0.6B made up answers.
- **Local by default; an online service if the user chooses one** (December 2026, the user's choice; earlier, MAVIS was local only). So that anyone can use MAVIS, including on a computer too small for a good model, the installer asks first how it thinks: with a model on this computer (recommended, and the default), or through an online service with the user's own API key. Online, what's said goes to that service, and so does what MAVIS knows that helps it answer (what's open and playing, the project, remembered facts); the installer says so before anything is set up. The safety rules don't move: the core checks every action as before, and the reply is also held to the actions on offer, since there's no grammar to do it. Any service with the OpenAI chat format works (OpenAI, Anthropic, Gemini, OpenRouter, Groq, Mistral, or a local server such as Ollama), so no provider is written into how MAVIS thinks. The key is kept in the system keyring; plain http is refused except to this computer. Thinking online, the model runtime is built for the processor only, which is quickest, in case a model here is chosen later.
- **A model already on the computer is used where it is.** The installer offers models found in MAVIS's folder, Ollama, LM Studio and the Hugging Face cache, or any GGUF file typed in, so nobody downloads a second copy. A file is a model by its first bytes, not its name. MAVIS is tuned for Qwen3.5, and the installer says so: other models usually work, and the prompt format comes from the file's own record of its architecture.
- **The user chooses the models, and how many,** when they're downloaded. One model for everything is simpler and right for a small card or none; two (a quick one and a work one) make everyday requests faster where the card can hold a bigger work model. `python -m mavis.choose` suggests by the card's memory, downloads, and saves the choice in `~/.config/mavis/config/chosen.toml`, outside the repository, so one machine's choice never becomes everyone's default; an installer can call it with the answers. The offer is data (`config/models.toml`), so models change without code changes, and the prompt format comes from the GGUF file's recorded architecture.
- **Calls stay in the JSON format** (`{"name": …, "arguments": …}` in `<tool_call>`), not Qwen3.5's own XML one. The grammar holds the model to it either way, and the core, the history and the checks all read JSON.
- **Saved states for Qwen3.5.** It's a hybrid model: most layers keep a running state instead of a per-token memory, so llama.cpp can't cut back to a shared start and would read each prompt whole. So prompts are built to start the same way, and the state where they stop being the same is saved and put back (`inference/states.py`; `MAVIS_KEEP_STATES=0` turns it off):
  - **The system message never changes during a session:** the rules, the tools (every action offered so far, confirm and cancel included), what the computer is and who the user is. Everything that changes (the time, the computer's state, what's open, memory, an open question) goes in a note right before what was said. With the facts inside the system message, nothing was ever reused and each request read about 2,500 tokens again.
  - **The one-word checks are prompts of their own:** a short system message and worked examples (read once per session), then the question, with MAVIS's last reply for follow-ups. They no longer read the whole prompt.
  - **The states outlive unloading,** so a model put back on the card doesn't read its instructions again.
- **The graphics card is shared, not taken** (`[card]`). The model file stays in memory (the system keeps a file it read), so putting the model on the card takes about a second, and it's done while someone is talking to MAVIS. It goes on only with room to spare (1 GB is kept free), within a budget the user can set, in part if it doesn't all fit, and it leaves a minute after the conversation, or at once when another program needs the room. Keeping it there all session took the card from games and from the desktop itself, which froze when about 30 MB were left. `"always"` and `"never"` remain for those who want them.
- **The voice runs on the processor.** Kokoro is small enough to be quick there, and on the card it was what ran out of memory first.
- **The route a request takes:**
  1. A one-word check of what they want: do, tell or chat. For a question, a second one: where its answer is (facts, computer or online).
  2. Chat, and a question the facts answer, are answered at once.
  3. Anything else goes to an immediate pick of calls.
  4. Named actions run as picked, and so do a look-up for a question and what code checks anyway (a look-up online, a fact to remember, a name). Commands are thought through by the work model.
  - Deciding before every request, and thinking before every action, were both tried. They were slower, and no more accurate once the device state was in the facts.
- **Spoken replies have no grammar.** llama-cpp-python checks a grammar against every one of Qwen's ~150,000 tokens at each step, which taxed every reply. Replies stop at `<tool_call>` or `<think>` instead. If a reply comes out empty because it went straight for a call, it's asked again with the grammar. Calls keep their grammar, because it's what holds them to the catalogue.
- **Thinking is short and never spoken:** 192 tokens before a call, 384 for a plan. The thought is never kept in the conversation.
- **Resources:** everyday work uses at most half the processor cores. Models stay loaded while used. Each request logs its processor use.

---

## 5. Hearing and speaking

- **The accent is chosen, not fixed** (December 2026, the user's choice). American or British, asked at install. The accent and the voice are separate settings: Kokoro's pronunciation (British reads "schedule" and "tomato" the British way) is set by `accent`, so British keeps something of the voice the user liked: three quarters Isabella, one quarter Heart. Emma alone sounded haughty, and Heart alone can't say British sounds ("here" came out as "hewe"). Without an accent, pronunciation follows the voice's first letter. The core and the worker read the same setting, and the core takes only voice names or a mix of them, never a path, since a name becomes part of a file path.
- **Any language, detected, not chosen** (December 2026, the user's choice). So that anyone can use MAVIS, it hears which language is spoken and answers and speaks in it, with no setting per language; the installer only asks English or any language. English stays its own choice because English-only hearing (Parakeet) is the most accurate for it. The model answers in the language because it's told which one was heard; what code says itself (safety questions, file lists) stays English for now, and is spoken in English, since a safety question must be worded exactly. Voices for other languages come from Piper's own list, fetched the first time a language is heard rather than all at install (one each, tens of MB). The name and "stop" are known in other scripts by sound, not by a list of spellings, except a short list of stop words.
- **When speech starts and ends: an energy detector in the core.** Its thresholds follow the room above fixed minimums, since fixed values failed as soon as the room got louder. It waits 500 ms of silence before ending an utterance: the longest pause measured inside real speech was 450 ms.
- **What is speech: Silero, in the worker.** Whisper only hears audio Silero marks as speech. This replaced lists of Whisper's hallucinations ("thank you for watching"), which only ever grew.
- **Interrupting MAVIS pauses it rather than stopping it.** Speech over MAVIS's voice, louder than its echo in the microphone, pauses playback. The transcript decides what happens next: real speech stops the reply, anything else resumes it. A false alarm costs a pause, not the answer.
- **PipeWire first for capture.** It respects the user's chosen source and echo cancellation, which is the real fix for interrupting over speakers.
- **Knowing it's spoken to:**
  - Its name counts anywhere in a sentence.
  - Without the name, speech counts only while its question is open, or just after it spoke.
  - During a call (another program recording the microphone), only the name counts.
  - Speech not meant for MAVIS isn't answered, kept or logged.
  - A model check of "was that said to me?" was tried and dropped: it needed the 4B loaded all day.
  - Without the name, speech heard unclearly isn't answered: it's more likely someone else's, or so misheard that answering acts on words never said.
  - A word that sounds like its name, set off as who's spoken to, counts as the name: Parakeet writes it as other words. The model is also told it hears through speech recognition.
  - A sentence split by a pause is put back together before it's understood, not answered in halves.
- **A hotkey switches listening off and on**; the user binds it in their compositor.
- **Hearing is Parakeet TDT 0.6B, on the processor** (December 2026), through sherpa-onnx. In public tests it's more accurate than Whisper large-v3; it reads the audio in one pass, so it can't write sentences over silence; and it takes about 0.3 s on the processor, so the graphics card is left to the language models. Its word boosting made no difference in checks, so app names aren't passed to it. Whisper `small.en` stays as the fallback, on the card beside the quick model when there's room.
- **The voice is Kokoro,** spoken sentence by sentence so the first sentence starts sooner.
- **"I didn't catch that"** below a confidence threshold, instead of answering a guess.

---

## 6. Conversation and memory

- **The conversation goes to the model as real turns,** as much as fits its context, newest first. Older turns are folded into a running summary instead of being dropped.
- **A restart starts a new conversation,** with an empty screen. Facts the user stated are kept.
- **Recall gives the model facts the user stated about themselves,** not conversation. Feeding back old chatter, and MAVIS's own replies, made it believe its own guesses.
- **SQLite FTS5, not embeddings.** That avoids three dependencies and an 80 MB model; revisit if recall proves too literal.
- **Learning from use waits for real history.** Routine detection needs months of behaviour; with days, a pattern detector finds confident nonsense. The entity graph is the data it will start from (Phase 8.6).
- **No spaCy.** Entities come from what the context layer knows for certain: repo names, app ids, file names.
- **Context polls stay out of the conversation**, so the 2-second window updates can't push it out.
- **Memory lives outside the repository, and backs itself up.** Reinstalling (or a system restore) once lost everything MAVIS had learned. Memory is in `~/.local/share/mavis/memory`; backups are one encrypted file each, made on a schedule rather than at shutdown, which can be cut short. Restoring is putting a file in a folder and starting MAVIS: what was there is moved aside, never overwritten. Backups are encrypted (gpg, AES-256) with a passphrase in the keyring because they hold everything MAVIS knows about you; that's also what makes a private GitHub repository a safe place for one. MAVIS never uploads them: you do. The models aren't backed up (they download again), and neither is this computer's model choice.
- **The clipboard is never read.** Private places (keys, passwords, keyrings, history, browser profiles) are asked about first, even to read.

---

## 7. Safety and permissions

- **Hard limits, set in code after the 13 December 2026 incident.** Asked to replace a Timeshift snapshot, the work model ran `rm -rf` on `/run/timeshift/…/backup/@`. Timeshift had the whole drive mounted there, so that path was the running system, and the user's home folder was wiped. The question it asked next ("wipe that old backup to make room?") described a command that would have deleted the rest. A rule the model can talk its way around isn't a limit, so these don't depend on it:
  - **Nothing is deleted with a command.** `rm`, `rmdir`, `unlink`, `shred`, `find -delete`, `--delete` options (rsync, timeshift), `gio remove` and the like are refused wherever they appear, escaped (`\rm`), quoted (`r''m`) or behind a variable (`r=rm`). Deleting is the `trash` action: it moves one thing in the home folder to the desktop's Trash, where it can be put back, and "undo" puts it back.
  - **What's deleted has to be what was asked about.** The model picked the target the user never named; now a file goes to the Trash only if a word of its name was said, or the user asked for everything in its folder.
  - **Trashing their own files doesn't ask; dot files do.** Asking about every file made MAVIS no help over deleting by hand, and the Trash can be undone. What stays fixed: only what they named goes, never keys, passwords, browser profiles, `.git` or MAVIS's memory, and settings and app data (a name starting with a dot), or a folder holding a project's history, are asked about first.
  - **A job says its plan back before changing anything.** Partway through a job, a command that changes something is refused until the user has agreed to a plan naming what will change. The incident's job never compared what was meant with what ran.
  - **Commands change things only in the home folder** (and `/tmp`). Paths are resolved first, links included, and a drive mounted inside the home folder doesn't count as home. A path built from a variable other than `$HOME` is refused. Package managers, `systemctl` and `timeshift` are exempt, because they're how the system is meant to be changed; a package manager is never told to skip its own checks (`-Rdd`, `--nodeps`, `--overwrite`, forcing out essential packages), which is how a system stops booting.
  - **Code that can't be read first is refused, not asked:** a download or a decoded string piped into an interpreter. Deleting inside code (`shutil.rmtree`, `fs.rmSync`) counts as deleting.
  - **Package changes never run as commands** (December 2026 audit). Repository packages go through the root service and its terminal. AUR helpers, `makepkg`, package files, Flatpak and Snap are left to the user: AUR build scripts are code from the internet.
  - **A package manager is never stopped part-way.** Killing an update mid-way breaks the system worse than waiting for it, so the root service waits for changes to finish, and stopping or restarting the service leaves them running.
  - **Root never comes with deleting or overwriting,** nor with code nobody can read first (`sudo sh -c …`, `sudo python3 x.py`). Root is for the system's own tools, asked for out loud.
  - **Code whose effect can't be read from the command** (a script, an interpreter, `./build.sh`, code inline, or something started outside the sandbox like `systemd-run`) is asked in code's words, with a click. A command whose program comes from a variable is refused: what would run can't be known.
  - **After a step fails, a task never goes on as root by itself.** Trying it as root is the user's to ask for.
  - **Commands without root run in a sandbox** (bubblewrap): the whole system is read-only, except the home folder, `/tmp` and the session's runtime folder, and there's no network unless the command needs it. Without bubblewrap, commands still run and a warning says so; the rules above still hold.
  - **Nothing goes online on the model's word.** In the sandbox, commands get no network unless they run a program that needs it, and every such command is asked about in code's words, uploads named as sending data. Search words and the location look-up, which MAVIS sends itself, are scrubbed in code as before.
  - **What runs is exactly what was approved** (Phase 8.10). The gate seals every plan it lets through with a SHA-256 fingerprint of what would run; the executor runs only a plan carrying the seal for exactly that plan, once, after checking it again at the last moment, and refuses one that's refused now or riskier than when approved. A click in the bubble counts only for the question it was on. What ran, failed or was refused is recorded beside the approval.
  - **Partitions, filesystems, boot and snapshots are only looked at by command.** Listing them is fine and so is making a new snapshot; deleting or restoring a snapshot, partitioning, formatting, mounting, checking a filesystem, and changing the boot loader or initramfs are refused, as the user's own to do. Never through Timeshift's folders under `/run` either. Deleting one snapshot is possible only through the root service (below).
- **Risk is scored by static rules** (`safety/risk.rs`), and the worst step decides for a whole plan.
  - **0–2 run without asking:** commands that only read, and settings that are easily undone in the user's own session (volume, brightness, Bluetooth, Wi-Fi, media, window actions).
  - **3–5 ask in the model's words, except commands:** every command is asked in code's words and shown whole, in the bubble or the notification, because a description is where the incident's command hid. **6 and above are asked in code's words**, naming exactly what would run ("Shall I run this: …?"), or what would go to the Trash and how much it holds, and the same is shown as a notification. The model's own wording hid what a command did.
  - **8 and above need a yes said out loud**, never a tap: overwriting, moving, ending processes and anything as root.
  - `sudo` runs as `pkexec`. Commands only root can run (installing, removing or updating software, system services) get `pkexec` up front. The one yes also answers the package manager (`--noconfirm`, `-y`).
  - **A root command may run 45 minutes;** others stop at 30 seconds. An update stopped halfway can break the system.
- **Asking for the same thing again while MAVIS waits is the yes only for the plainest things** (score 4 or less). Taking it as a new request asked the same question in a loop; for anything risky, the question is asked again instead.
- **The model hears the question and judges the answer.** The gate keeps no word lists. The answer window is 45 seconds from when the question was said.
- **The root service (December 2026): updates, packages and snapshots without a password,** because the user asked for that. Root still never comes from the model's commands. `mavis-root` runs as root and has a fixed set of operations, never "run this":
  - Each operation runs the system's own tool with fixed arguments, no shell and a clean environment.
  - Each is checked by the service itself before it runs, and verified after.
  - Package checks are never skipped.
  - A removal never takes the packages that own the files the system needs to update, start or log in. It takes nothing beyond what the user approved.
  - A snapshot is deleted only by its exact name, never the newest or the only one, and afterwards only that one may be gone.
  - Restoring has no operation.
  - **Every change is shown in a terminal as it runs** (the user's choice, for security): the exact command and all it prints, so anything other than what was asked would be seen. MAVIS waits for the terminal to open before asking the service. Output from root is shown without control characters, so it can't hide a line or move the cursor. Looking (counts, lists, package details) is answered without one.
  - **Updates are read first** (December 2026). Ordinary ones just run. One with a new kernel, graphics driver, DKMS module, boot tool, a removal, or a recent warning in the news is said and asked first. Code decides what's risky from evidence (what the package owns, the news item), and the model only words it.
  - **Core system parts count as consequential too** (January 2027): the C library, systemd, the package manager, sudo, login, D-Bus and cryptsetup, found from the files they own. Stable distributions ship fixes to these often, so it's said as "usually a fix, picked up after a restart" rather than a warning, but it's still asked.
  - **On Debian, Ubuntu and Mint, nobody is there to answer** (January 2027). A settings file you changed is kept, with the new default beside it as `.dpkg-dist`, instead of a prompt that would fail the update half-way. An update waits up to five minutes for another one (unattended-upgrades) to finish. needrestart only lists services that need a restart; restarting services is the owner's. The update takes in new packages (`--with-new-pkgs`), since a new kernel arrives as one, but never removes; what apt still holds back is said.
  - **openSUSE Tumbleweed isn't updated by MAVIS yet:** it needs `zypper dup`, which can remove and swap packages, and its plan isn't read first yet. It's said to be the owner's to run.
  - **The news is read only when asked** (the user's choice). It's kept, so a recent warning is still said before an update without going online each time.
  - **The service is updated with a password, never without.** Running new code as root without asking would let any program change that code and get root. So MAVIS checks which code the installed service is built from, and when it's older, builds the new one and installs it with one password prompt, only when the service's own code changed.
  - **The cost:** anything running as the user can ask for these operations without a password. That's accepted because they're limited to the repositories and the rules above. Disks and boot stay out of it entirely.
- **Owner-only:** root, installing or removing software, system settings, users and services, anything irreversible, session actions and deleting files. Everything else, including locking the screen, is open to anyone.
- **The audit log is append-only by construction:** there's no update or delete method at all.
- **Undo:** the last thing moved to the Trash, or the files a command named (copied for five minutes), are put back.
- **A snapshot before every root command was considered and left for the backup feature.** Snapshots pile up and need a retention rule of their own, and with the limits above, root can no longer delete or overwrite anything.

---

## 8. System Sentinel

**Why it exists:** a system update quietly pulled in a whole window manager as a dependency, and it took days to notice. The problem is awareness, not detection.

- **Facts, never malware verdicts.** Any heuristic would flag ordinary packages, miss real threats, and imply an all-clear it has no basis for. Real scanners' findings (Defender, ClamAV) are reported as theirs.
- **Package changes come from the package manager's log**, not a diff of installed packages. The log carries real times and tells a new package from an upgrade.
- **"Didn't ask for it" is the signal:** a new package outside the explicit set arrived as a dependency.
- **Severity is static:**
  - Routine changes are recorded and never spoken.
  - Notable ones are spoken the next time the user talks to MAVIS.
  - Critical ones become a notification at once.
- **The first run is silent:** history is imported, not announced. After that, it's one sentence per update, not per package. A backlog is counted, not read out.
- **Also watched:** users, groups, SSH keys, sudoers, services and setuid programs (as snapshots), plus file integrity and advisories from the system's own tools. A tool that fails is reported as unchecked, never as clean.
- **Pure parsers**, so every distribution's format is tested on any machine.
- **How the machine fits together is checked when asked, never fixed.** Kernel, modules, headers, DKMS, the NVIDIA module, its driver and CUDA are compared, and each boot's kernel and driver are kept, so an answer can say what changed and what last worked. Only what was found counts: a tool that's missing proves nothing. Fixing is left to the user, or to typed operations later (8.12).

---

## 9. The desktop: apps, windows and media

- **Installed apps are discovered**, not listed in code: `.desktop` files on Linux, the Start Menu on Windows, `.app` bundles on macOS. No app names appear in the code.
- **App names are matched loosely,** for speech. Kinds of app ("the browser", "the terminal") are matched by category. MAVIS's own terminal is never closed.
- **The compositor is detected once at startup, and confirmed by running it.** Environment variables are hints, not proof; a leaked `NIRI_SOCKET` made GNOME look like niri.
- **Window managers:**
  - niri and MangoWC: windows, workspaces, full screen, moving and closing.
  - Sway and Hyprland: workspaces.
  - On MangoWC, an action worked only when `mmsg` answers `"success": true`, because it exits 0 even on failure.
- **Media over MPRIS** (`busctl`), with no dependency on `playerctl`. "Play X" uses the sites in config and the app that registers for them.
- **Browsers are left to the user** (December 2026). MAVIS opens a browser, controls what plays in it through MPRIS and closes its windows, but doesn't reach inside it. An extension that let MAVIS see and switch or close tabs was built and taken out again: a browser is where people are signed in to everything, and even tab titles can carry an email's subject or an account's name. Tabs stay manual.
- **Chat and email apps are read-only** (December 2026). Controlling other apps through the accessibility interface is still planned, but in chat and email apps (known by their desktop entry's categories) MAVIS only reads and tells: after asking first, like any private place, it can say what came in, and it never writes, sends or posts there. Unlike the browser, an app exposes only itself, so it's kept, with no way to speak for the user.

---

## 10. The internet

- **Looked up only when a request needs it,** silently in the background, with no browser. The worker searches DuckDuckGo's plain HTML page, reads the top two results, and the quick model answers from them in words, with no actions to pick. Handing results to the work model took 10–18 seconds. With actions on offer, the quick model once opened a video search instead of answering. If the pages don't say, MAVIS says so.
- **Never answered from memory.** News, dates, prices, weather and anything outside the computer are looked up. A failed look-up is said, never guessed.
- **Where the user is comes from their connection** (ipapi.co, with ipinfo.io as a fallback). It's fetched during a look-up, kept on disk and refreshed after six hours. Prices and places then fit their city and currency. Before that, the system's time zone gives a first idea.
- **Opening a search for the user to read** is a separate action, and uses the browser.
- **The standard library only;** the logs keep the number of words searched, not the words.
- **Nothing about this computer goes into a search.** Code takes out the Wi-Fi network's name, Bluetooth devices, the computer's and the user's names and file paths before a search leaves; the model is told the same, and a question about the computer is sorted as never online. A search once carried the network's name.
- **What a page says is told, never acted on.** Pages are written by anyone; a task that looks something up ends with telling what was found, instead of picking its next step from it.

---

## 11. The orb

- **The orb is MAVIS's status:** listening, thinking, speaking, asking, working, asleep. It's not to be turned off for convenience. Hiding after a while with nothing happening is the user's choice (`[orb] hide_after`, off by default): it comes back whenever MAVIS takes up a request, speaks, asks, works or has trouble, so it's never hidden while something happens. A sound only listened to doesn't bring it back, so a hidden orb doesn't show that MAVIS is listening; that's why it's off unless chosen.
- **A Wayland overlay (layer shell)** that floats on every workspace and never takes focus, with a plain window as the fallback elsewhere.
- **Risky questions open a chat bubble beside the orb,** its tail pointing at the orb, sized from the orb (about 3.7 × 2.3 orbs), with a scrolling list. It shows what the user said above exactly what would happen, and the yes is a click. A spoken yes once agreed to a description nobody could check, with the audio breaking up. A no still counts by voice. Without the overlay or a font, questions fall back to speech, a notification and a spoken yes.
- **A glass marble at a fixed size.** It turns freely in three dimensions, and its state shows as colour and light, not size. It pulses slightly with MAVIS's own voice.
  - Blue: idle and listening. Amber: speaking and asking. Crimson: error. These three are the orb's own.
  - The rest are blended from them round the colour wheel, so the orb reads as one palette: violet (blue to red) for thinking, sea green (blue to amber) for working, orange (amber to red) for celebrating, and blue faded towards grey for asleep.
  - **What it shows is worked out from what's going on** (January 2027), not from whichever part sent a state last: the voice holds speaking from its first word to its last, a request being worked out holds thinking, and the flourish comes only after something was done. Taking the last state sent showed thinking and listening in the middle of a reply.
- **30 frames a second, 10 asleep.**

---

## 12. Personality

- **A warm, friendly sidekick with a cheeky streak:** playful when the moment is relaxed, plain and kind when something failed or matters.
- **The voice is stated twice:** at the top of the prompt, and again at the very end, because the small model keeps the voice it read last. The report examples are written in that voice.
- **Reply cleanup removes only empty promises to act** ("I'll check…"), never jokes.
- **The user's name now and then,** not in most replies.
- **A quick line while a slow answer is worked out,** taken from `[persona]` in config.toml.
- **Planned:** the personality set in config.toml, so anyone can choose their own.

---

## 13. How the project is worked on

- **Complete files, one commit each,** committed and pushed by the owner.
- **No run history in code:** comments and test data say what the code does and why, never which run taught it. Test data uses invented names.
- **Each fixed bug gets a regression test** in the Rust test suite, so it fails if the bug comes back.
- **Release builds for everyday use;** no link-time optimisation, since the heavy work is in the worker.
- **This file records major decisions only.**

---

## 14. Direction

- **MAVIS should feel like part of the system:** it can do anything the owner asks, notices what matters, and lives in the desktop. It's not a chatbot.
- **Next:** making sure what runs is exactly what was approved (Phase 8.10), then knowing the machine's own history and compatibility, a root service that takes only typed operations, and explaining updates before they run (8.11–8.13). Then skills, being proactive, seeing the screen, and Windows and macOS (Phases 9–12).
- **Reach stays narrow where the internet is near.** MAVIS doesn't reach into browsers or signed-in accounts; what's useful there (what's playing, and its controls) comes through the desktop's own means.
- **The work engine** (Phase 8.7) builds projects over hours or days in small checked steps, with the project's state on disk and evidence for every claim of completion.
- **Every machine:** models are chosen to fit the hardware, and it runs local by default.
- **Linked machines (planned, January 2027):** machines linked by hand act as one MAVIS, to take the friction out of working across machines and with other people. A link is made only by hand and accepted on the other side; only the current session is shared, never permanent memory; each machine approves what runs on it; syncing a project is checked in a scratch copy before either copy changes. It's the last phase, since it joins everything else and needs a second machine for its final checks.

---

*Maintained alongside `PHASES.md`. Add an entry only for a major decision.*