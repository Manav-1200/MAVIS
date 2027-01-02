<!-- CHANGELOG.md -->
# Changelog

What changed in MAVIS, and why, in plain words.

- **The design reasons** behind the bigger changes are in [`DECISIONS.md`](DECISIONS.md); **what's built and what's next** is in [`PHASES.md`](PHASES.md).
- **Each area below** first says how MAVIS works now, then how it got there (each change with the reason for it), then the bugs that were fixed.
- **A bug that came back** is listed once, by its latest fix.

> **Versions:** only `v0.3.0-ai-worker` (August 2026) was ever tagged; `0.1.0` and `0.2.0` mark phases. The two halves also disagree: `mavis_core` says `0.1.0`, `mavis_worker` says `0.3.0`. Everything since the tag (over 1,000 commits, Phases 4 to 8.9) is under Unreleased.

---

## [Unreleased]

### Understanding requests and acting

**Now:**
- **The model understands, code checks.** Every request goes to the model, which answers in words or with calls from a catalogue of actions. A grammar holds the calls to that catalogue. Code checks each call before it runs: the action exists, its arguments fit, and any app or site it names was said by you. Nothing is decided by phrase lists.
- **Several parts in one request** ("open Firefox on workspace 2 and make it full screen") get one call each, up to three. They run in order, each after the one before worked, and a launched app's window is waited for. If a part fails, the rest don't run, and only what really ran is told.
- **Questions about the computer:**
  - Device state is a fact read for every request: battery, volume, brightness, Wi-Fi and its network, Bluetooth and paired devices, what's playing, system usage and free disk space.
  - Anything else is found with a command the model writes. It reads the output and answers, up to three tries.
  - Every question is first sorted by where its answer is: the facts, this computer, or the internet. The facts are answered at once, the internet is always looked up, and nothing on this computer is looked up online.
  - A question can "answer" instead of acting, so it never changes anything.
- **MAVIS says everything in its own words,** including failures, refusals, questions and system news. Actions report facts; the model tells them.
- **No claims without actions:** a reply saying it did or tried something, when nothing ran, is worded again.
- **Bigger jobs are worked through step by step.** A request that needs commands is a task, like "install Steam and open it" or "move yesterday's PDF to Documents". After each step, the model sees everything so far and picks the next step, tries another way if one failed, or answers when it's done or stuck: the quick model for small jobs, the work model for the rest. That's up to 12 steps. Every step goes through the safety gate, a yes to its question carries the task on, and a closed password box ends it.
- **A program used wrongly has its own help read** (`<program> --help`) before the next try, once a task: the next step sees the failure and the help together, so options aren't guessed twice. A program's help on its own only reads, and runs without asking.
- **Apps MAVIS opens stay open** when MAVIS or its terminal is closed.
- **"Stop" is heard at once,** without the model: said on its own ("stop", "would you stop?", "shut up", "that's enough"), it stops MAVIS talking, drops every reply and step still being worked on, and lets a waiting question go. Anything more ("stop the music") goes to the model as before.
- **Answers you can check:** numbers (battery time left, temperatures, prices, counts) come only from the facts, a command or a look-up. The battery's time left is now measured, so "how long will it last?" has a real answer.
- **Command hints for the system:** the facts say which command answers what where it isn't obvious (packages not from the official repositories, damaged packages, the graphics card).

**How it got here:**
1. **Phrase matching (Phases 6–6.5).** Known requests were matched by patterns. It only worked for the sentences written into it: "it's way too loud" or "kill the browser" weren't understood.
2. **The model picks a command, the rules carry it out.** This understood other wordings, but needed word lists to tell requests from questions, and those kept failing.
3. **`DO <action>` / `SAY <reply>`, enforced by a grammar.** Every request went to the model once, and the remaining phrase lists were removed: yes and no, stop, time references and the Sentinel's questions. On Qwen, the format made replies come out as fragments ("your name."), because the model read it as a command language.
4. **Qwen's own tool calls**, the format it was trained on. Replies were full sentences again, and outcomes are told after the action runs.
5. **Commands the model writes** (`run_command`) replaced hand-written look-ups for volume, battery, what's playing and the clipboard. Nobody can write a look-up for everything people will ask.
6. **Several parts per request.** The first version asked the model after each step whether anything was left, and the small model often said no too early. Now every part is picked at once.
7. **Tasks.** Commands were limited to three tries, enough to answer a question but not to do a job. A request with commands now runs as a task, and the work model, not the small one, chooses each next step after seeing what happened.

**Fixed:**
- Sums looked up online ("what's 28 times 57?" went to a web search and came back credited to a calculator site): a sum said out loud is now worked out exactly in code and answered from that.
- Explaining something ("what's a kernel?") ran commands on the computer first, then searched online, for ten seconds. What anyone knows (what a thing is, how it works, meanings, advice) is answered straight away now.
- A question about its own last answer ("whose calculator?") was searched online. It's answered from what it just said.
- "What's the temperature right now?" read the processor's temperature and gave that as the weather. The temperature outside is looked up online; the processor's is asked for as the processor's.
- "Which updates are waiting?" got only a count, however often it was asked: the list was longer than the room given to tell it. An outcome now gets room in proportion to its length, up to 30 updates are named, and a list asked for is said whole.
- Talk ("my system's stable, I can't complain", "why are you so slow?") was taken as a question about the system and answered with its history ("nothing changed today"). Remarks are now told apart from questions, and questions about MAVIS itself or the conversation are answered from them.
- An app named a moment ago was opened by whatever came next ("never mind that", "come start"). Opening now needs the app named in what you just said, or an opening word pointing back at it ("open another one").
- "How many updates are waiting?" read the update history instead. There's now an action for updates still waiting: it counts them and names them, with versions, read as you (or through the root service where it's installed), installing nothing.
- Questions that only need a look (the waiting updates, the system check, the snapshots, the distribution's news) were answered in words without looking. They're now used as picked.
- "Do you know who created you?" was searched for online. MAVIS knows what it is and who made it, and answers that itself.
- "What time is it?" looked up online, and "how much battery is left?" read the update history. Choosing among some 45 functions, the quick model picked the wrong kind. A question is now first sorted by where its answer is (one word: facts, computer or online), and the time and device state are repeated right before what you asked. What the computer is (its system and tools) used to crowd them out of that note; it's now kept apart.
- A part that was already so ("already on workspace 2") stopped the rest of the request. It now counts as done, and the next part runs.
- "Stop" said when MAVIS wasn't talking was answered with "I'll stop talking"; it's now taken as something to do.
- "Hello, Mavis!": MAVIS calling you by its own name. Its name is taken out of its replies, however it's written.
- "Make Firefox full screen" when Firefox wasn't open: it's opened first, then made full screen once its window is there. The model often left out the "open".
- "Try again" refused as naming nothing: an app named in your last few requests now counts as named.
- "Firefox is open, all yours" said when Firefox wasn't open. The report examples all had one shape, which the small model copied; they're now worded differently, and one shows a half-done request told as half done.
- Saying something else while MAVIS was asking carried on the task that question was for, instead of starting fresh.
- "Mavis." on its own answered as a request; it's now taken as someone getting its attention.
- Questions acted on: "What's the active window?" offered to close it, "How many workspaces?" switched workspace, "What's my volume?" set it, and "Is your speech model loaded?" listed updates.
- Thanks and apologies triggering actions, such as locking the screen on "thank you".
- Promising instead of doing ("I'll start the update", "let me check"): asked to do something, it acts.
- Claiming actions it never did ("closing the terminal now", "I've tried that, but it's not working").
- Made-up facts: system changes, update counts, levels and keyboard shortcuts that weren't in the facts.
- Loose calls such as `volume_set <80>`, invented arguments, and actions read out loud.
- Words meant for the model read out ("Ask the user whether you should…"), and reports worded from your side ("You've opened it for me").
- "No, it's still not full screen" taken as chat. A complaint that something wasn't done now counts as a request.
- "Can you open Mavis?" losing the name. Only a name set off by a comma is dropped.
- "Open Firefox and play X" doing only the first part, and the same action done twice for one request.
- Bare answers like "79%", lists cut to their first line, and stock closers ("let me know if…").
- Setting something to what it already is: it now says so instead of running.
- Apps MAVIS opened closing when MAVIS was stopped with Ctrl+C. They ran in MAVIS's process group, which Ctrl+C reaches; each app now gets its own.
- An app installed during a task couldn't be opened, because it wasn't in the list read at startup. Its program is now found by name.
- "Stop" came ten seconds late, after the reply it was meant to stop: it waited for the model behind other requests. It's now heard without the model, and the requests before it are dropped.
- "How long will the battery last?" answered with a made-up "a few more hours", then repeated. The time left is now in the facts when it can be measured, and figures that aren't anywhere are never given.
- Asked about "corrupted packages", it listed orphans (`pacman -Qtd`), and asked to read a terminal showing `nvidia-smi`, it kept offering `pacman -Qq | grep`. The facts now say which commands answer those.
- Replies mentioning their source ("the Bluetooth status in the facts says…") and opening with "You're right" when you weren't correcting it.
- A question asked again ("What's my name?" twice) got "I'm here to help you with whatever you need": the same answer was blocked as a repeat. Asked again, it's answered again.

### Models and speed

**Now:**
- **Think with a model here, or an online service.** The installer asks first. A model on this computer stays the recommendation; an online service, with your own API key, is for computers too small for a good model. Any service with the OpenAI chat format works: OpenAI, Anthropic, Gemini, OpenRouter, Groq, Mistral, or a local server such as Ollama or LM Studio. MAVIS lists the service's models to pick from, checks the key with one short request before keeping it, and keeps it in the system keyring. The installer says plainly what goes to the service. Every action is still checked by MAVIS, and a call to anything not on offer is dropped. If the service can't be reached, MAVIS says so.
- **Use a model you already have.** Instead of downloading, pick a model already on the computer: MAVIS finds those in its own folder, Ollama, LM Studio and the Hugging Face cache, or takes any GGUF file you type in, and says how it fits the graphics card and memory. Nothing is downloaded twice.
- **Two models.**
  - **Built-in: Qwen3.5-2B,** always loaded. It handles what you want, named actions, chat, the yes check and summaries, and runs on any computer.
  - **Work: Qwen3.5-4B,** loaded only for what's handed to it (thinking, plans, and commands for anything more than a small job) and unloaded 90 seconds after its last job.
  - **Small jobs stay with the quick model:** commands that only read or install and update software (checking for updates, updating, package look-ups, reading and summing up logs). Removing software, changing files and project work go to the work model, and so does a small job after two failed steps. Code tells them apart from the commands; a bigger command the quick model picks is asked of the work model instead.
  - Only one is on the graphics card at a time. With one model chosen, it does everything.
- **You choose the models:** `python -m mavis.choose` asks whether to use one model for everything or two (quick and work), which ones, and what hears you. It suggests the most capable quick and work models that fit the graphics card (on 6 GB: Qwen3.5-2B at Q8 and Qwen3.5-4B at Q6), downloads what's missing and saves the choice for that computer only (`~/.config/mavis/config/chosen.toml`); the model lines in `config/config.toml` stay empty, so nobody inherits another machine's choice. The models on offer are listed in `config/models.toml`, not in the code; any GGUF file works. The prompt format is read from the file's own architecture, not its name.
- **The chooser fits the whole computer,** not just the graphics card. It shows the processor and how many threads MAVIS uses, and leaves 4 GB of memory for the desktop, a browser, hearing and the voice before suggesting a model; one too big for the memory is marked so. On tight memory it says so and points to the lighter voice. Older NVIDIA cards (before 2018, which current CUDA no longer builds for), Intel and AMD cards are told to build the model runtime with Vulkan instead of CUDA, and the card's maker comes from the card itself instead of being taken as AMD.
- **The voice is chosen per computer:** Kokoro (natural) or Piper (lighter), asked by the chooser with a suggestion from memory and processor, and saved as `[voice_out] engine`. Both the core and the worker read it; `MAVIS_TTS_ENGINE` still overrides it for one run. Piper now comes with the worker, and its voice is downloaded when chosen.
- **A work model on the processor** where none fits the graphics card but memory and an 8-thread processor allow: the quick model for everyday requests, and the work model loaded only for jobs. Earlier models stay on offer but are never suggested.
- **Qwen3.5 can't keep part of a read prompt** the way Qwen3 did, so MAVIS saves the model's state where prompts stop being the same, and puts it back:
  - **The instructions never change during a session:** everything that does (the time, the computer's state, what's open, memory) goes in a note right before what you said. So the instructions are read once, not with every request.
  - **The one-word checks** (what you want, where the answer is, yes or no) are short prompts of their own, with worked examples read once per session; each check reads only your words.
  - **The conversation so far** is saved too, for the next request.
  - **Warm-up** (while you talk) now only loads the model; there's nothing left to read.
- **The graphics card is shared** (`[card]` in `config/config.toml`): the language model goes on the card only while you're talking to MAVIS and there's room, leaving 1 GB free; a minute after you stop, or when another program needs the room, it leaves. The file stays in memory, so it's back in about a second. A budget can cap it; with too little room, as much as fits goes on the card, or none. "always" and "never" are settings too.
- **The voice runs on the processor,** leaving the card to the language model and everything else.
- **Requests to the worker run side by side:** a reply being worked out no longer holds up a look-up, a "stop" or the next request, and a summary gives way to a reply.
- **The route a request takes:** first a one-word check of what you want (do, tell or chat), and for a question, where its answer is. Chat, and questions the facts answer, are answered straight away. Calls are picked at once; only commands are thought through.
- **Simple tasks take under a second of model time** (0.6–0.9 s in checks, against 2–4.5 s before).
- **Spoken replies have no grammar:** a grammar checks all of Qwen's 150,000 tokens at every step. Replies end at a call or a thought instead. If a reply starts with a call, it's asked again with the grammar.
- **Lighter on the machine:** at most half the processor cores for everyday work, and models kept loaded while they're used. Each request logs its processor use.
- **"One moment"** (lines under `[persona]`) if an answer takes more than 5 seconds.

**How it got here:**
1. **Phi-3-mini, 4K context:** couldn't hold a conversation, and was unreliable with formats.
2. **Qwen2.5-3B:** longer conversations and tool calls.
3. **Qwen3-4B,** with thinking. In fixed checks it chose right 8 of 10 times, against 5 for Qwen2.5-3B.
4. **Deciding before every request, then thinking before every action:** more accurate on questions, but every action took 2–4 seconds.
5. **Device state as facts, and named actions picked straight away:** the same choices, in under a second.
6. **The 1.7B for everyday work, the 4B for heavy work.** A "was that said to me?" model check was dropped, because it needed the 4B loaded all day.
7. **Qwen3.5-2B and Qwen3.5-4B (December 2026).** After a month of fixing the small model's wrong choices one at a time, the models were replaced. Qwen3.5-4B came top in a public test of 13 local models on picking the right action (97.5%, against 85% for Qwen3-8B).
8. **Models chosen, not written in (December 2026).** Model files, download links and fallbacks were in the code. They're now a list in `config/models.toml`, and the choice, including one model or two, is made with `python -m mavis.choose`.

**Fixed:**
- A look-up's result with the full list of actions overflowed the quick model's context ("Requested tokens (8482) exceed context window of 8192"). When leaving out old turns isn't enough, the longest message now loses its middle, keeping how it starts and what it asks.
- Why a reply was worded again is now in the log ("not fit to say (their words said back)"), so a slow answer can be traced.
- Thinking online, MAVIS's own instructions to the service (answer with the action only, or in words) were sent as a system message after the conversation, which some services refuse. They're added to the last message instead, and a reply in an unexpected shape is taken as the service being unreachable rather than stopping the request.
- A model download the server reported as already whole was taken as whole even when the piece on disk wasn't that file's size. It's checked against the size now, and started again if it doesn't match.
- "Hello, Mavis" taking 3 seconds: hearing took 1.1–1.5 s on the processor, and every spoken reply paid for a grammar. Hearing now runs on the graphics card while there's room, and replies run without a grammar.
- The work model running mostly on the processor: two language models and the voice didn't fit on a 6 GB card.
- Simple questions staying slow after a long job: the work model now leaves 90 seconds after its last job, and the quick model is loaded again right then, not at your next request.
- "Look up …" and "remember that …" loading the work model for several seconds. They're checked by code anyway (a fact must be what you said), so the quick model's pick is used.
- "One moment" coming just before a quick answer, cancelled by another request's answer, or kept in the conversation.
- A long pause after answers while it had more to say.
- Release builds taking minutes: link-time optimisation is off.
- Everyday replies taking 1.5–2 seconds on the 2B, and 4–5 on the 4B: the facts that change every request were part of the instructions, so all of them (about 2,500 tokens) were read again every time, and the one-word checks read them too. The saved states never matched twice.
- Every start of speech re-reading the instructions (0.6 s on the 2B, 1.6–2 s on the 4B), even speech not meant for MAVIS, with your request waiting behind it.
- The desktop freezing, DMS restarting and apps not opening while MAVIS ran: the 4B and the voice left about 30 MB of the 6 GB card, so the desktop had none to draw with, and the voice itself ran out.
- Every request to the worker waited for the one before it to be answered, so "stop", look-ups and replies queued behind each other.
- Summaries running in the middle of a conversation and holding up the next reply for 2–4 seconds.

### Hearing

**Now:**
- **Any language, heard and answered in.** Choose "any language" at install and MAVIS hears which of 99 languages you speak (Whisper small, or large-v3-turbo on a bigger graphics card), answers in it, and speaks it. Kokoro speaks English, Spanish, French, Hindi, Italian and Portuguese; for other languages a Piper voice is fetched by itself the first time you speak one. Its name is heard in other scripts too (मेभिस, Мавис, メイビス), and "stop" in common languages. What MAVIS's own code says, like safety questions, is still in English.
- **When speech starts and stops:** an energy detector in the core, with thresholds that follow the room's noise above fixed minimums.
- **What counts as speech:** Silero, in the worker. Only audio Silero marks as speech is transcribed.
- **Transcribing is NVIDIA's Parakeet TDT 0.6B,** on the processor, in about 0.3 seconds. It's more accurate than Whisper large-v3, and it reads the audio in one pass, so it doesn't invent sentences over silence. Whisper is the other choice, and the fallback when Parakeet's files are missing (`engine` under `[stt]`).
- **Who it's for:**
  - Its name counts anywhere in a sentence.
  - Without the name, speech counts only while its question is open or just after it spoke.
  - During a call, only the name counts.
  - Speech not meant for MAVIS isn't answered, kept or logged; the worker logs only word counts.
- **Talking over MAVIS pauses it.** Real speech stops the reply; anything else resumes it from where it paused.
- **"Sorry, I didn't catch that"** below a confidence threshold, instead of answering a guess. Without MAVIS's name, speech heard that unclearly isn't answered at all.
- **A sentence split by a pause** is put back together: the second part, coming within a second, is heard with the first.
- **Its name misheard** as a word that sounds like it, set off with a comma at the start or end, still counts as its name; the model is told the words come from speech recognition and that its name is often misheard.
- **The quiet-microphone notice** is only said outside a conversation.
- **A hotkey or a tap on the orb** switches listening off and on. Push to talk is a setting (`listen_mode = "push"`).
- **Whisper, when it's used,** runs on the graphics card beside the quick model (about 0.2 s), and moves to the processor while the work model needs the room (about 1.3 s).
- **Settings:** the speech engine, its files, and Whisper's model and device are under `[stt]`.

**How it got here:**
1. **Fixed thresholds** were measured in one quiet room. With fans running, utterances never ended, so the thresholds now follow the room.
2. **Lists of Whisper's hallucinations** ("thank you for watching") only ever grew; speech detection replaced them.
3. **Interrupting used to kill the reply,** so one false alarm lost the answer. Now it pauses, and a false alarm costs a second.
4. **A model check of "was that said to me?"** was replaced by timing and the name, since no small model judged it reliably.
5. **Whisper to Parakeet (December 2026).** Whisper `small.en` misheard app names ("open Timeshift" as "open time"), and needed the graphics card to be quick. Parakeet hears better on the processor alone, which also ends the juggling of the card between hearing and the work model.

**Fixed:**
- The last word of a reply, still coming out of a Bluetooth speaker after playback had ended, could be heard as you and answered. Its echo is now allowed for 600 ms after it stops, not 250.
- Its name heard as "Mahabas", "Mohabius" or "Navis" wasn't taken as its name, so what you said was dropped. A word with its name's sounds (m or n, then v, b or w, then s) counts when it's set off as who you're talking to; real words with those sounds ("movies", "moves") don't.
- Talking while MAVIS started set the room's noise level at your voice, so quieter speech went unheard for a while. The room is now measured from the quieter part of that first second.
- A microphone giving no sound at all (a Bluetooth headset's input chosen by default) left MAVIS silently deaf. It now tells you the input is probably the wrong one.
- Hearing on the graphics card failed with "libcublas.so.12 not found": the CUDA libraries PyTorch brings weren't on the system's library path. They're now loaded from PyTorch's own packages first.
- "Stop" never working: a lone "stop" (about half a second) was dropped as too short (under 0.8 seconds) before it was transcribed. The minimum is now 0.3 seconds; the worker's speech check still drops clicks. Stopping also ends a running task, so a step already on its way isn't run.
- 60-second replies: listening never ended in a noisy room, Whisper invented sentences, and the model generated far more than it kept.
- Hearing nothing at all:
  - the microphone was routed to a dead device;
  - silence sat above the threshold;
  - a quiet microphone was under the minimums (now lower);
  - the speech model couldn't download because the worker had gone offline.
- MAVIS answering or interrupting its own voice: its echo, pieces of names it read out, its voice after a quiet passage, and transcripts that arrived after it stopped.
- Its first words lost when you replied straight after it spoke, and its closing flourish counted as still speaking.
- Follow-ups dropped while it was thinking or saying "one sec", and a sentence split by a pause answered by halves.
- MAVIS taking its own microphone stream for a call.
- Real speech dropped as too short or as room noise, and correct sentences rejected as unclear.
- "Mavis" heard as "movies" or "maybe", and open app names misheard. Both are now given to Whisper as expected words.
- Audio arriving above full scale, integer-format microphones refused, and `MAVIS_AUDIO_DEVICE` breaking playback.
- Sitting deaf without saying so: a too-quiet microphone now gets one spoken warning.
- Answering words never said: "Yeah, I closed it myself" was split in two and misheard as "The former that I created" and "I did a mountain", and MAVIS answered the mountain. Unclear speech without its name is now dropped.
- A request split by a pause losing its first half: "Now close it." then "I don't want a project." only got "no project then".
- Its name misheard as "Margus" and taken for yours ("You're Manav, Doc Margus") for minutes after you corrected it.
- The quiet-microphone notice spoken mid-conversation, cutting off what you were saying, which was then dropped as not said to MAVIS. It's held back in a conversation now, and speech that started before MAVIS began talking isn't taken for talking over it.

### Speaking

**Now:**
- **A British accent.** The installer asks: American or British, a woman's voice in both, as MAVIS is (British is suggested where English is British). British is mostly the British voice Isabella, with a quarter of the American voice Heart for warmth; the accent is its own setting (`[voice_out] accent`). Voices can be mixed by shares in `[voice_out] voice` ("af_heart*0.25+bf_isabella*0.75"). Piper has British voices to match.
- **The voice is Kokoro,** spoken a sentence at a time, on the processor (`[voice_out]`). A long first sentence starts at its first pause, so the voice begins sooner.
- **Media pauses** while MAVIS speaks.
- **Replies are up to three full sentences;** it repeats itself only when asked.

**Fixed:**
- The British voice (Emma) sounded haughty, and Heart reading British words said "here" as "hewe". British is now three quarters Isabella, one quarter Heart.
- MAVIS cut itself off mid-sentence: its own voice, heard back with an "Ah" in front, wasn't recognised as its own and was answered. Sounds like "ah" and "oh" are now left out when telling its voice from yours.
- MAVIS's clean-up of the model's replies only knew English sentences: a reply in Nepali or Chinese wasn't held to three sentences, a long one with no "." was cut mid-word, and a line ending in "।" or "。" got a "." added after it. Other scripts' sentence ends count now, and Chinese and Japanese sentences are joined without spaces.
- A reply in Nepali, Hindi, Chinese or Japanese was spoken as one long piece, so its first word came late: only ".", "!" and "?" before a space ended a sentence. The danda (।), the Arabic question mark and the full-width marks (。！？) end one too now.
- Piper had no time limit: one that hung kept MAVIS silent for the rest of the run. It's stopped after a minute now.
- Piper not found unless MAVIS was started from inside its own environment: both the core and the worker looked for it only on PATH, while the Piper that comes with the worker is in the worker's environment. They look there first now.
- "Wolfram|Alpha" and other names with a bar in them upset the voice: the bar is read as a space now.
- Lists cut to their first item: each numbered line counted as a sentence, so nine updates became one. A list is now said whole, as one sentence ("a, b and c").
- Arrows read out ("46.2-3 → 46.2-4"): they're now said as "to".
- The flat Piper voice playing while Kokoro sat loaded.
- Replies clipped to two sentences and 180 characters.
- Saying it had no voice, and narrating itself in the third person.
- Music under its voice read as you interrupting, making it stutter.
- "Hmm" said as "hum", and markdown or emoji read out.
- "Mavis." getting the previous answer again, and its last answer repeated on unclear input.
- "Sorry, how was that?" getting a different answer.
- "I can check those with . Should I run it?": a command in code marks was cut out of the sentence whole. The marks go, the command stays.

### Conversation and memory

**Now:**
- **Picks up where you left off:** a new conversation keeps what the last one was about and when, and for its first few requests MAVIS can mention it when it fits ("Back on the build from last night?"), not every time.
- **The conversation goes in as real turns,** as much as fits, and older turns are folded into a running summary.
- **A restart starts a fresh conversation** with an empty screen. Facts you stated, summaries and projects carry over.
- **Recall gives the model only facts you stated about yourself.** Your name is learned only when you actually say it.
- **"What was I doing yesterday?"** is answered from memory of that time.
- **Memory lives outside the repository,** in `~/.local/share/mavis/memory`, so reinstalling or cleaning the clone never loses it. Memory in the repository's old `memory` folder is moved there once.
- **Encrypted backups.** The installer asks where and how often (daily, weekly or never) and for a passphrase, kept in the system keyring. Each backup is one gpg file (AES-256), the databases copied whole while MAVIS runs; the newest seven are kept, and nothing else in the folder is touched. "Back up your memory" makes one now; `install.sh --backups` changes the settings.
- **Restoring is putting a file back.** A backup dropped in `~/.local/share/mavis/` is restored at start. What was there is kept in `memory.before-restore-…`, and a backup that can't be opened changes nothing. Keeping backups on GitHub is yours to do; MAVIS never uploads them.

**Fixed:**
- Replies to things nobody said ("You're very welcome" to its name misheard), or carrying on its own last line, sounded like MAVIS talking to itself. It answers only what was just said, and its name alone gets a short "I'm listening".
- "M-A-N-A-V" spelled out was ignored and the name kept as heard ("Manov"). A spelled-out name is now the one kept, and telling it your name counts as something to do.
- "My notes say your name is Azazel": the computer account's name, read from a path, used as yours, and its notes named out loud. A name in a path or a window title isn't what to call you, and a reply naming "my notes" is worded again.
- While a backup was made, the unencrypted copy of the memory sat in the shared `/tmp`, readable by other users of the computer. It's made beside the memory now, in a folder only you can read, and removed once packed. Restoring unpacks there too.
- A dropped backup that couldn't be opened (the wrong passphrase, or not a backup) was tried again at every start, and gpg's passphrase window could hold MAVIS's start for as long as nobody answered it. The window is given up on after two minutes, and a file that couldn't be restored is renamed `….not-restored`, so it isn't tried again; rename it back to try once more.
- Days were UTC days, not yours. "What was I doing today?" missed the first hours after your midnight (five and three-quarters at UTC+5:45, ten in Brisbane), because a window on your clock was compared as text with times stored in UTC. A day's summary also covered the wrong hours, and left out its last second. Both use your own midnight now.
- A fresh start answering with the last session's conversation, clipboard and windows.
- Recall feeding back old commands, your own questions, and MAVIS's own guesses as if they were facts.
- "The user's name is Using" (and "Sorry", "Not"…).
- Window polling pushing the conversation out of memory.
- Command results forgotten, so a failed command was tried again.

### Safety and permissions

**Now:**
- **Updates, packages and snapshots without your password**, through the root service. It takes only its own operations, never a command:
  - update the system; install from the repositories; remove packages (asked first, with everything else that would go);
  - list snapshots, make one, and delete one older snapshot by its exact name (asked first);
  - nothing that restores a snapshot, or touches disks or boot.
- **Each job is checked after it runs:** the packages are there or gone, nothing waits after an update (and a restart is said when one is needed), a new snapshot exists, and a deleted one is the only one gone.
- **A removal never takes what the system needs** to update, start, log in or ask for a password. Those packages are found from the files they own. If it would now take more than was approved, nothing is removed.
- **Every change opens in a terminal:** updating, installing, removing, and making or deleting a snapshot. The terminal shows the exact command and everything it prints as it runs, then what was checked. It's the terminal that's open, the desktop's choice (`xdg-terminal-exec`) or an installed one, found by its desktop entry. If it doesn't open, nothing runs. Looking (how many updates, which ones, a package's details) is just answered.
- **Updates are read before they run.** Nothing runs when nothing waits. A new kernel, graphics driver, DKMS module or boot tool, or a removal, is said with why, and the update waits for your yes; an ordinary update just runs.
- **Updates on Debian, Ubuntu, Mint, Fedora and openSUSE are sorted like Arch's.** A new kernel, graphics driver (`nvidia-driver-*`, `linux-modules-nvidia-*`, `akmod-nvidia`), DKMS module or boot package (GRUB, shim, initramfs-tools, dracut) is said and asked first, and so is a core system part (the C library, systemd, the package manager, sudo, login, D-Bus, cryptsetup), said as usually a fix that a restart picks up. App and library updates just run. What apt holds back, and settings files it kept for you, are said.
- **"Read the Arch news"** reads the distribution's own news only when you ask, and tells you what's new. A warning from the last 30 days is said again before your next update, with its link, without going online again.
- **After a Timeshift snapshot is made or deleted, Timeshift's own app opens** to show it, and MAVIS says what changed by date and time: the new one, the one removed, and which is now the newest. To replace a snapshot, the new one is made first, then the old one is deleted.
- **The root service keeps itself up to date.** Installed once; when MAVIS's code for it changes, the next job that needs it builds the new one, installs it with one password prompt from the desktop, and restarts it. An update still running carries on.
- **Root package commands go through the service**, never `sudo` and a password. Without the service, MAVIS says how to install it: `bash scripts/install.sh --root-service`, which installs only that.
- **Nothing is deleted with a command.** `rm`, `rmdir`, `unlink`, `shred`, `find -delete`, `--delete` options and tools' own deletes are refused, however they're written. Deleting is the new `trash` action: one thing in the home folder goes to the Trash, the question says how many files and how much it holds, and "undo" puts it back.
- **Commands only change the home folder** (and `/tmp`). Paths are resolved, links included; a drive mounted inside the home folder, `/run`, `/mnt`, `/media` and the system's folders are refused. The package managers, `systemctl` and `timeshift` are exempt.
- **Root never comes with deleting or overwriting,** nor with code nobody can read first, and after a failed step a task never goes on as root by itself.
- **Scripts and code inside a command are asked in code's words, with a click.** A command whose program comes from a variable is refused.
- **What runs is exactly what was approved:** every plan the gate lets through is sealed with a fingerprint of what would run, and runs only with that seal, once, after the safety check is made again at the last moment. A click in the bubble counts only for the question it was on. What ran, and what moved to the Trash and where, is recorded beside the approval.
- **A command that changes files lists exactly which,** with their sizes, and whether it can be undone. Copies for undo cover copying over, permissions, owners, edits in place, `tee` and links, as well as moves.
- **Partitions, filesystems, boot and snapshots are only looked at;** a new snapshot can still be made. Package tools are never told to skip their own checks.
- **Commands without root run in a sandbox** (bubblewrap) where only the home folder, `/tmp` and the session's runtime folder can be written to. Without bubblewrap, a warning says so at the first command.
- **Risky questions open a chat bubble beside the orb,** its tail pointing at the orb: what you said, then every file that would go with its size, or the whole command, why it's asked, and two buttons. It's sized from the orb and its list scrolls. The yes is a click; a no still counts by voice. Without the overlay or a font, it's speech, a notification and a spoken yes as before.
- **A job says its plan back first.** Partway through a job, nothing is changed until you've agreed to a plan that names what will change. MAVIS is told to look before acting, to change only what you named or it just looked up, and to ask which one when your words could mean more than one thing.
- **Moving your own files to the Trash doesn't ask;** dot files (settings and app data) do, in the bubble. Keys, passwords, browser profiles, `.git` folders and MAVIS's memory are never trashed, and a folder holding a project's history is asked about first. A new `find_space` look-up lists caches, build output, old installers and logs that could go, biggest first, and moves nothing. The file kinds and the Trash are one module, `safety/files.rs`.
- **Only what you asked about goes to the Trash.** A word of the file's name has to be one you said ("the old logs" covers `2026-01.log`), or you asked for everything in its folder. Anything else the model picks is refused before it's asked about, and it's told to say what it would move instead.
- **Commands have no internet unless they run a program that needs it** (`git push`/`pull`, `curl`, `ssh`, `ping`…), and those are always asked about in code's words: "sends data over the internet" for uploads and pushes, "uses the internet" otherwise, never a repeated request as the yes. Code run inside a command (`sh -c`, `xargs`, `$(…)`) that reaches a network program is asked about as unknown. Package tools and interface views (`pacman`, `checkupdates`, `ip`) get the network without a question of their own.
- **Risky questions are asked in code's words** (score 6 and above): the exact command, or what would go to the Trash, said aloud and shown as a notification. Every command is, whatever its score, and it's shown whole.
- **Timeshift is handled only with its own commands, to look or make a snapshot**; the model is told never to touch its folders under `/run`.
- **Every plan is scored by fixed rules and recorded** before anything runs:
  - Commands that only read, and easily undone settings (volume, brightness, Bluetooth, Wi-Fi, media, workspaces), run without asking.
  - Anything else asks once; one yes runs it. Overwriting, moving, ending processes and root need a spoken yes, not a tap.
  - Installing, removing or updating software and changing system services get the password prompt (`pkexec`) up front.
  - `sudo` goes through `pkexec`.
- **Private places ask first,** even to read: keys, passwords, keyrings, history, browser profiles and secret-looking variables. The clipboard is never read.
- **The model judges yes and no;** the gate keeps no word lists. A plain yes goes straight ahead, and a tap on the orb answers ordinary questions.
- **The answer window starts once the question has been said, and lasts 45 seconds.** A late answer is told which question timed out.
- **Asking for the same thing again while MAVIS waits is the yes** only for the plainest things; anything risky is asked again.
- **"Stop" lets a waiting question go,** quietly.
- **Every package query only reads** (`pacman -Q…`, searches, package information), and a pattern in quotes is one argument, so `grep -E 'a|b'` isn't taken for a pipeline.
- **The audit log is append-only.** "Undo" restores the files a command named, within five minutes.

**How it got here:**
1. High-risk actions first needed the words "yes, administrator".
2. Then they were asked about twice.
3. Now they're asked once: the owner shouldn't have to say yes twice. In the run that settled it, "update my system" was asked about three times, because the update ran without root, failed, and was asked about again with `sudo`, then a second time for that.

The yes/no word lists were replaced by the model.

**Fixed:**
- A command could reach MAVIS's own sockets: one talking to the root service could have installed or removed packages without asking or showing a terminal, since the service answers any program of yours. Inside the sandbox those folders are now empty, and a command naming them is refused.
- A command to kill MAVIS's own processes (`pkill -f mavis_core`) could be planned as a step of closing a window. Any command that kills or stops a process named for MAVIS is now refused outright.
- MAVIS's sockets were in the shared `/tmp`, where another user on the computer could make `/tmp/mavis_worker.sock` first and answer in the worker's place, or stop MAVIS from starting. They're in the session's private runtime folder now, and the hotkey socket, which takes typed requests, is the owner's only.
- Deleting could still get through in other guises: `git clean`, archivers that move files in (`tar --remove-files`, `zip -m`, `7z -sdel`), `rclone sync/delete/purge`, `trash-put` or a move into the Trash folder by hand (which skipped what MAVIS's own trash keeps safe), and deleting code inside an interpreter (`python3 -c "shutil.rmtree(…)"`, `node -e "fs.rmSync(…)"`). All are refused now.
- Code that can't be read first ran when asked: a download or a decoded string piped into a shell (`curl … | sh`, `base64 -d | bash`). Refused now. Editors given commands to run (`vim -c ':!…'`, `emacs --eval`) are asked like any code, and ending the session (`loginctl terminate-user`) is asked out loud.
- Package changes by command could still run outside the root service and its terminal: without `sudo`, through an AUR helper (`yay`, `paru`), `makepkg`, a package file (`pacman -U`, `dpkg -i`), Flatpak or Snap. Repository packages now always go through the service; the rest is left to the user. AUR build scripts are never run by MAVIS.
- An update or install that ran past its time limit was killed part-way, which can leave a broken system; restarting the service (re-running the installer) did the same. Changing commands are now never stopped part-way, and the service's restart leaves them running.
- `apt-get -y install` could remove other packages to make room, answered yes by `-y`. It's `--no-remove` now. After every install, removal and update, all installed packages are compared with before, and anything else removed is said.
- On Debian, Ubuntu and Mint, a settings file you had changed stopped the update half-way: dpkg asked whether to keep it, nobody could answer, and the package was left half set up. Your version is kept now, with the new default beside it as `.dpkg-dist`, and that's said.
- On Ubuntu and Debian, new kernels never arrived: `apt-get upgrade` keeps back an update that needs a new package, and each kernel is one. The update and its preview use `--with-new-pkgs` now, which still never removes anything.
- An apt update while unattended-upgrades ran failed at once on the lock. It waits up to five minutes now. needrestart only lists what needs a restart; it doesn't restart services itself.
- On Ubuntu 24.04 and other merged-/usr systems, the C library wasn't protected from removal: the package database knows it as `/usr/lib/…/libc.so.6`, not `/lib/…`. Each file is now looked up by both names, and kernels in Debian's `/boot` are found too.
- zypper's "done, a restart is needed" (102) was reported as a failed update, and "zypper updated itself, run again" (103) stopped there. The first is said as a restart, the second runs once more. On Tumbleweed, the update is left to you (it needs `zypper dup`).
- An `apt-get -o Dpkg::Options::=--force-depends` command got past the check for skipped package checks when `-o` was a separate word. Any forcing option is refused now, except keeping changed settings files.
- Without systemd (a container), systemctl's own error was read as two failed services, "System" and "Failed". Its output is read only when it ran.
- With pacman and no `checkupdates`, an update read as "nothing waits" from an old sync never ran. It runs now, and says the list was old.
- The Arch news, in a task, went to the model to pick a next step from, so what an item said could be acted on. Like a page online, it's now only told.
- Without bubblewrap, commands that change things were asked like anywhere else, though nothing sandboxed them. Now each is asked with its exact words and never taken as yes from the same request said again.
- The root service kept a connection open forever when nothing was asked on it.
- A click in the bubble counted for whatever question was open when it arrived: one on a bubble that a newer question was replacing could approve the newer one. It now counts only for the question it was on.
- The executor ran any approved-plan event on the bus, trusting it had passed the gate, and ran it as it was then. Now only a plan sealed by the gate runs, exactly as approved and once.
- Deleting by command could still get through written another way: escaped (`\rm`), quoted (`r''m`), behind a variable (`r=rm; $r -rf ~`), or through a tool's own delete (`rsync --delete`, `gio remove`, `crontab -r`, `btrfs subvolume delete`). All are refused now, and so is any command whose program comes from a variable.
- `sudo timeshift --delete`, `--delete-all` and `--restore` were asked about like an update, and a yes ran them: root deleting backups, or restoring over the running system. Partitions, filesystems, boot and snapshots are now only looked at; making a new snapshot is still fine.
- Scripts and code inside a command (`python3 -c …`, `bash build.sh`, `./build.sh`, `cat x | sh`) were asked in the model's words, like any plain command, and could run as root. They're asked in code's words with a click now, and never as root.
- Package commands that skip the package manager's own checks (`pacman -Rdd`, `--nodeps`, `--overwrite`, forcing out essential packages) were asked about like any install. They're refused: that's how a system stops starting.
- Plain commands (score 4) were asked about in the model's words, the way the incident's command was described as wiping an old backup. Every command is now asked in its own words and shown whole, in the bubble or the notification; a long one was cut short in both.
- "No root after a failed step" only noticed `sudo` or `pkexec` at the very start: `cd /x && sudo …` or `doas …` slipped past it. Root is found anywhere in the command now, as whole words.
- A folder holding a project's history (a `.git` inside) went to the Trash without asking, history and all. It's asked about first now.
- Asked to replace a Timeshift snapshot, the work model deleted `/run/timeshift/…/backup/@`, which was the running system, and the user's home folder with it. Its next step, `sudo rm -rf` on the whole mount, was held with a question that called it wiping an old backup. Deleting by command is now refused everywhere, changes outside the home folder are refused, root never deletes, the question is written by code, and commands run in a sandbox.
- A failed step in a task leading the model on to `sudo`.
- The worker couldn't be installed on Python 3.13 or newer (Arch and Fedora's default): Kokoro, the voice, is only published for 3.10 to 3.12. The worker now says so in its requirements, and the installer uses Python 3.12 or 3.11, fetching one with uv into the home folder where the system has neither.
- On Arch, the installer couldn't find the CUDA compiler: Arch's CUDA profile relies on `append_path`, which only a login shell has, so it fell back to Vulkan. It now defines it before loading the profile.
- The chooser stopped with an error when nobody could answer its questions (run from a script); it now takes the suggestion.
- With Piper chosen, the worker still loaded Kokoro at start, taking about a gigabyte for nothing.
- A newer question that wasn't shown in the bubble left the older question's bubble open.
- Browser profiles were found by browser name and folder, so a profile kept somewhere else, like Firefox's newer `~/.config/mozilla`, was neither private nor protected. They're now known by what's in them (saved logins, cookies, the browser's own state), whatever the browser is called or wherever it keeps them.
- `git push --force` and `git reset --hard` asking for an ordinary yes when written `git -C <folder> …` or `git push -f`.
- `git branch -D` and `git remote remove` running without asking, as if they only read; `git -C <folder> status` asking first.
- Words matched inside other words: "add" counted as `dd` and "scp" as `cp`.
- `rm` needing only an ordinary yes, and the same request asked again counting as that yes.
- "Update my system" asked about three times: it ran without root, failed, and was asked about again with `sudo`, then a second time for that. Root-only commands now get the password prompt up front, and one yes is enough.
- Updates and installs stopped after 30 seconds, which could leave the system half updated, and the package manager waiting for a "y" nobody could type. Root commands now get 45 minutes, the one yes is passed on as the answer (`--noconfirm`, `-y`), `sudo …` commands get the same, and other actions no longer wait behind an update.
- Questions that said nothing ("Should I run pacman -Syu? It might do something."): MAVIS now says in plain words what would run.
- "Never mind that" to a question taken as something else; it's a no.
- A plan wrapped differently being asked about instead of refused (`rm -rf /` needed only a "yes").
- Commands launched as an "app" skipping risk scoring.
- "Okay, so what about…" counting as consent, and something other than a yes confirming.
- A no being taken for something else, and a no that didn't say what wasn't done.
- A request made while MAVIS was asking being lost.
- The worker socket open to every local user (now owner-only), and speech audio in shared `/tmp`.
- The deny-list refusing to delete a project folder while `curl … | bash` slipped through.
- The audit log recording held actions as "blocked".
- "Should I close Timeshift?" / "Yes, close it" / "Should I close Timeshift?": an answer that wasn't a plain yes was planned as a new request, which asked again. Asking for the same thing again is now the yes.
- "There we start." taken as yes to closing an app. Words that aren't about the question are now an example of what isn't a yes.
- "I missed that answer, so I didn't close Firefox" when the question was about Timeshift: the time-out didn't say what had been asked, and the model guessed.
- Questions running out in 20 seconds, before an answer to "should I run the update?" came.
- Commands that only read asking first: `pacman -Qtd` wasn't on the list of queries, and `pacman -Qq | grep -iE 'nvidia|amdgpu'` was split at the `|` inside the quotes, so "amdgpu" looked like a program. The same check was asked three times in a row.
- A search that found nothing (exit 1, nothing printed) turning the orb red and logged as an error.

### System Sentinel

**Now:**
- **It reads the package manager's log** (pacman, dpkg, dnf). It notices packages you didn't ask for, removals and downgrades, in one sentence per update.
- **It watches who can do what:** accounts, groups, SSH keys, sudoers, services and setuid programs.
- **Once a day it checks file integrity,** and relays advisories if you turn that on.
- **The first run is silent.** Routine upgrades are never mentioned; pending news is said the next time you speak.
- **"What changed?"** is answered from its record.
- **Update counts use `checkupdates`** when it's installed.
- **Windows and macOS sources** are written but untested.
- **"Why is my GPU not working?"** checks how the machine fits together and says what it checked:
  - the running kernel against what's installed, its modules, headers and DKMS;
  - the NVIDIA module against its driver, and CUDA against what the driver supports;
  - services that failed.
- **Each boot is kept:** its kernel and driver, and whether the graphics card answered. Answers say what changed since the boot before, and which pair last worked.

**Fixed:**
- A false downgrade alarm that would have fired on every Ubuntu machine.
- Log entries lost in the same second as the watermark.
- Packages named twice, and file names read out that a voice can't say.
- A setuid program that moved folder raised as a new critical one.
- "Nothing to update" reported as a failure.
- "Yesterday" missing yesterday.

### The desktop: apps, windows and media

**Now:**
- **Apps are discovered from what's installed**, matched loosely for speech, and by kind ("the browser", "the terminal"). MAVIS asks which when several fit, and never closes its own terminal.
- **Each app is known by its desktop entry:** its id and window class say which open window is whose, even for an app started through `flatpak run`; its own actions ("New Private Window") open by name; its search words count toward its kind. An entry left behind by an uninstalled app (its `TryExec` program gone) isn't offered.
- **Which package an app comes from, and what a package is,** is looked up with the package manager's own commands (`pacman -Qo` and `-Qi`, `dpkg -S`, `rpm -qf`).
- **Window managers:**
  - niri and MangoWC: workspaces, full screen, moving and closing windows, and opening an app on a workspace.
  - Sway and Hyprland: workspaces.
- **Browsers are opened, played and closed, never reached into:** tabs stay yours to handle.
- **Media through MPRIS,** with no `playerctl` needed. "Play X" works in any app, using sites from `[media]`. MAVIS knows what's playing (title, artist or site, how far in and how long) and can skip forward or back by seconds ("go back 10 seconds").
- **Bluetooth:** connecting, disconnecting and forgetting paired devices by name, misheard names included.
- **Small fixes for small models:** "open Brave" opens the app even if the model picks the website, and "close what you just opened" works.

**Fixed:**
- Turning the volume up again and again went past 100% (to 150% with pactl). It now stops at 100%, and a volume asked for above it is 100%.
- Turning the brightness down with brightnessctl, or setting it to 0, could leave the screen black. It stays at 5% or more, as it already did without brightnessctl.
- "Stop" with nothing playing answered "that didn't work, no media player is open". Pausing nothing is now quiet.
- "Search for X" with no site opening YouTube: it now opens a web search. The web search action itself never opened anything, because its step reached the executor unresolved.
- Launches and closes going to the wrong app:
  - "Open Thunar" opened Bulk Rename.
  - "Open tuner" didn't find Thunar.
  - "Close Timeshift" said it wasn't open.
- Launchers with quoted paths not starting.
- After a root command failed because of a wrong option, the task stopped as if a password box had been closed. A failure that says how the program is used now carries on, still never as root again. That check also only noticed `sudo` or `pkexec` at the very start.
- An unfinished browser listener ran at every start on a socket in `/tmp`, where any user on the computer could connect and feed MAVIS a tab. It's gone, with browser control left to the user.
- "Close <app>" for an app run through `flatpak run`, or whose window class differs from its program, said it wasn't open: windows were matched only by the program's name.
- On MangoWC, a failed action reported as done, because `mmsg` exits 0 on errors.
- MangoWC not detected, because its window list is an object, not an array.
- Window lists read out ids like "org.kde.haruna", and wrong counts of windows and workspaces.
- Switching window or workspace pulling you back, and the orb taken for the active window.
- "Play X" only searching, ignoring the app you named, or swallowing the rest of the sentence.
- Bluetooth: paired devices called connected, and connection errors read out as codes.
- A GNOME session crash from rescanning `/proc`, and compositor misdetection from leaked environment variables.

### The internet

**Now:**
- **Questions about the world are looked up online,** silently and with no browser. That covers news, release dates, prices, weather, opening times and sports.
- **Where you are comes from your connection,** so prices and places fit your city and currency.
- **It only goes online when a request needs it.** A failed look-up is said, never guessed.
- **Opening a search for you to read** is a separate request, and uses the browser.
- **Nothing about this computer goes into a search:** the Wi-Fi network's name, Bluetooth devices, the computer's name, your login name and file paths are taken out in code, and a question about this computer is never looked up online.
- **What a page says is only told, never acted on:** a task that looked something up ends with telling what was found.

**How it got here:** a film's release date and ticket prices were made up. Saying "I can't look that up" stopped the guessing but wasn't the answer you wanted, so MAVIS now looks it up.

**Fixed:**
- With Parakeet hearing, MAVIS went online at every start to check the voice's files: Whisper, unused then and never downloaded, counted as missing, so MAVIS never switched to working offline. Only the models in use count now.
- What a look-up found went to the small model with actions on offer, and it opened a video search instead of answering. Handing it to the work model then made answers take 10–18 seconds (loading the model, then thinking). Now the quick model tells the answer in words, with no actions to pick, in about a second.
- "But what about Wi-Fi?" was looked up online, with your Wi-Fi network's name in the search.

### The orb

**Now:**
- **One palette:** blue, amber and red are the orb's own; violet (thinking), sea green (working), orange (done) and faded blue (asleep) are blended from them round the colour wheel.
- **Hiding itself, if you choose** (`[orb] hide_after`, seconds, off by default): it fades after that long with nothing happening and comes back when MAVIS takes up something you said, speaks, asks or works. Hidden, clicks go through to what's under it (where it floats as an overlay).
- **A glass marble** that floats on every workspace (Wayland layer shell), never takes focus, and can be dragged anywhere.
- **It turns freely and stays one size;** its state shows as colour and light, with a slight pulse to MAVIS's voice:
  - blue: idle, and listening while you speak;
  - violet: thinking, from what you said until the voice starts, and between the steps of a job;
  - amber: speaking, from the first word to the last, or asking;
  - sea green: working;
  - orange: done, after something was done (a plain reply just ends);
  - faded blue: asleep;
  - red: error.
- **30 frames a second,** 10 while asleep.

**Fixed:**
- Violet in the middle of speaking: between one sentence and the next it showed thinking, and its own voice picked up by the microphone showed listening, then idle. What the orb shows is now worked out from what's going on, not from whichever part spoke last: the voice holds it on speaking until its last word, and a request keeps it thinking through noise heard and steps finishing.
- Orange after every reply, even "Hey. What's up?". It's kept for something done.
- Out of step with the voice: it showed speaking while the words were still being made, a second or two of silence, pulsed ahead of a Bluetooth speaker and stopped before its last word. It now shows speaking once the voice is heard, and follows it with the speaker's delay allowed for (about 300 ms for Bluetooth, set by hand with `[orb] voice_delay_ms`).
- Couldn't be dragged, or only on X11.
- Red with no explanation when MAVIS couldn't hear.
- Green for too long after work ended.
- Not showing thinking until the answer started.

### Personality

**Now:**
- **Talks like a friend at the next desk:** taught by pairs of a stiff reply and a natural one, as long as the moment needs (often a few words), matching your mood, with filler lines ("keep things moving", "that's what I'm here for") dropped from what's said.
- **"On it" only while something slow is under way:** after 3 s, while a look-up or a job runs. Once the answer is known, its wording comes within a second, so no "one moment" goes in front of it.
- **A warm sidekick with a cheeky streak,** plain when something failed.
- **Your name now and then,** not in most replies.

**Fixed:**
- "You're very welcome, that's what I'm here for" said when nobody thanked it: it was one of the personality's own examples.
- The personality never coming through:
  - its jokes were cut as if they were empty promises;
  - its report examples were flat;
  - its description was buried at the top of a long prompt.
- Your name said in almost every reply.
- "Let me see" or "On it" in front of nearly every answer to a question about the computer, just before the answer itself: the wait counted from the question, not from what was still to come.
- Making up a life of its own ("just a lot of work, mostly on the MAVIS project") and then repeating those words in later replies. It has no work or projects of its own, says so when asked how it's been, and doesn't reuse an earlier reply's words.

### Reliability

**Now:**
- **Choose your own power key.** The installer asks: the Copilot key (recommended), a key of your own such as Ctrl+Alt+M, or none. A key that would be pressed while typing is refused. `install.sh --keys` changes it.
- **The power key starts and closes MAVIS,** like a power button: the Copilot key (Control+Option+Q on macOS), set up by the installer and changed under `[keys]`. Closing is graceful, like Ctrl+C, and if MAVIS hasn't closed in 15 seconds it's ended. A small program from login, `mavis-key`, listens for it: through the desktop's shortcuts portal on Wayland, which asks once to allow it, and directly on X11. A press while it's starting or closing is ignored. `scripts/mavis_power.sh` does the same from a compositor binding. Before, only Ctrl+C closed MAVIS, from its own terminal, and pressing it there for anything else closed it.

**Fixed:**
- A worker that crashed twice in a minute was given up on until MAVIS was restarted, leaving it deaf and mute. It now rests for two minutes and is tried again.
- The worker's health check held the worker's lock for as long as it waited (up to two minutes on a busy worker), holding up every request behind it, "stop" included. It's now asked without the lock, and waits 10 seconds at most.
- A worker that didn't answer held up everything said after one utterance for up to nine minutes (five tries, the first of five minutes). Now it's three tries: 90 seconds for the first, which allows for the speech model loading, and 20 for the others.
- A sound server or media tool that didn't answer could hold up what was heard, or a volume change, for good. They now have a few seconds.
- A second MAVIS could start beside the first (the menu while it ran from login, say): two orbs, both listening and answering, the second taking the hotkey socket. A second start now says MAVIS is already running and leaves. The power key's listener uses the same claim.
- MAVIS started within 10 seconds of the computer booting (logging in automatically) would stop at once: the time of the last save was set 10 seconds before the clock's start.
- The repository's own Python project (`pyproject.toml`, `.python-version`, `uv.lock`) asked for Python 3.14, while the worker runs on 3.11 or 3.12 in the same `.venv`: `uv sync` in the repository would have rebuilt `.venv` on 3.14, where the voice can't install. They say 3.12 now. A stale `requirements.txt`, which named the wrong voice package and Python 3.14, is gone.
- `[logging] level` did nothing: the worker always logged at INFO. It's applied now, and a mistyped level is told and taken as INFO instead of stopping the worker.
- Without `config/config.toml`, the worker ignored the models chosen for this computer, so it had none to answer with. The choice is read either way now.
- The log file of a MAVIS started from the menu or at login grew without end. It starts afresh past 20 MB, keeping the one before.
- Root-service jobs held up everything else: while an update ran, opening an app or changing the volume waited for all of it. They run beside other actions now; the service keeps its own jobs one at a time.
- Working memory written straight over itself: MAVIS ended mid-write (`scripts/stop_mavis.sh` at the wrong moment) left half a file, and the name you'd told it was lost. It's written beside and moved into place.
- A saved location that wasn't whole stopped look-ups online with an error.
- The installer didn't install polkit, which the password prompt for root commands and for updating the root service needs.
- `cargo clippy` warned 24 times, and code for platforms other than the one built showed as unused. No warnings now: what's used only on Windows or macOS, or only in tests, is marked so.
- Started without `MAVIS_PYTHON_PATH` set, the worker ran on the system's Python, which has none of its libraries, and never started. It now uses the project's own `.venv` when the variable isn't set.
- The worker's fallback settings, used only when `config/config.toml` is missing, still named a Llama 3.1 8B model and old timeouts. They now match `config.toml`.
- MAVIS stopping mid-session: byte-index string slicing panicked on accented or curly characters, and the panic silently ended that subsystem. Every subsystem is now supervised and restarted.
- One panic poisoning the event bus, an audio-thread deadlock, and a missing microphone taking down the whole process.
- One failed request restarting the whole worker and every model with it.
- The worker unloading a model mid-reply, staying alive after Ctrl+C, and `kill` losing the conversation.
- Errors read out as jargon: they're said plainly now, and logged in full.
- The worker's logs never appearing, and the full prompt filling the log (now only with `MAVIS_PROMPT_DEBUG=1`).
- The speech model setting in `config/config.toml` being ignored.
- Ctrl+C taking a long time: the worker finished the reply it was on and unloaded every model before leaving, and MAVIS waited for it. The worker now leaves at once, MAVIS ends it first, everything is out within three seconds, and a second Ctrl+C leaves immediately. `scripts/stop_mavis.sh` ends MAVIS even when it isn't responding.
- The worker claiming to run on Python 3.10, which can't read its settings (they need `tomllib`, from 3.11). It now asks for 3.11 or later, which Ubuntu 24.04, Mint 22 and Debian 12 all have.

### Installing

**Now:**
- **One line installs MAVIS:** `curl -fsSL https://raw.githubusercontent.com/Manav-1200/MAVIS/main/scripts/install.sh | bash` fetches MAVIS into `~/.local/share/mavis/MAVIS` (run again, it updates it) and runs the installer, asking its questions at the terminal; `bash scripts/install.sh` does the same from a clone. The installer works on Arch, Debian, Ubuntu, Fedora and openSUSE. It installs the system packages and Rust if needed, finds a Python the voice supports, builds the model runtime for the graphics card (CUDA where the toolkit is installed, Vulkan for other and older cards, the processor otherwise), installs the processor-only PyTorch for the voice, which runs on the processor (several GB smaller than the standard one), runs the chooser, builds MAVIS, and adds a `mavis` command, a menu entry and, if wanted, a start at login. Run again, it keeps what's already done and the models already chosen; `--uninstall` removes the command, entry, autostart and root service.
- **The installer asks where MAVIS thinks before it builds:** thinking online, the model runtime is built for the processor only, which is much quicker.
- **Your settings outlast a reinstall:** the installer writes backups to `~/.config/mavis/config/settings.toml`, beside the models in `chosen.toml`. MAVIS reads `chosen.toml`, then `settings.toml`, then `config/config.toml`.
- **The root service** is offered by the installer: `mavis-root`, installed root-owned in `/usr/local/lib/mavis` with a system service, answering only your user.

**Fixed:**
- A first install stopped without a word after the root service: reading settings that didn't exist yet counted as a failure, and the installer ends at any failure. No settings file now means no settings; the same went for reading the power key.
- The closing message named the Copilot key whatever key was chosen. It names the one chosen, or says how to set one.
- The voice failing to start with PyTorch 2.16: spacy loads every add-on it finds, and the transformer add-on that Kokoro's pronouncer brings along, used only by spacy's large English model, no longer works with it. The installer removes it, and fetches the English data without spacy's own command, which loaded it too.
- With CUDA, the installer took the standard PyTorch, about 6 GB of CUDA libraries the voice never used, and pip kept another 3 GB copy of the downloads. PyTorch is now the processor-only one everywhere, and nothing is kept.

### Removed
- **Every phrase list for understanding requests:** command tables, yes/no words, time phrases, request filters and hallucination lists.
- **App and site names in code,** and run history in comments and test data.
- **Hand-written look-ups,** replaced by commands the model writes.
- **Leftover scripts and settings:** `scripts/ensure_piper_voices.sh` (the chooser downloads Piper's voice), `test_worker_direct.py`, `requirements.txt`, `config/default.toml` (never read), and settings nothing read: `[application]`, `[ui] theme`, `[ai] provider`, `[model] verbose`.
- **Dead code:** `episodic.db` (an existing `memory/episodic.db` can be deleted), `PermanentStore`, `SessionStore`, duplicate Python VAD and microphone code, and unused platform traits.
- **Browser control:** an extension for seeing and switching tabs was built and taken out again, with the unfinished browser listener, the browser-tab context and the `browser` line in `[context]`. MAVIS knows what's playing in a browser, not its tabs or pages.

### Known issues
- **Not yet run on hardware:** the shared graphics card, "stop" without the model, requests to the worker side by side, the faster shutdown, small jobs on the quick model, reading a program's help, apps known by their desktop entries, seeking in media, the December safety rules, sealed plans, boot checks, the root service and its terminal, update risks and the news, memory backups and restoring, and the power key through a Wayland portal (it's been tried on X11). The full list is in PHASES, "Waiting for a hardware run".
- **The first look-up has no location yet:** where you are is found during it, so its search words can't include your city. Later look-ups can.
- **Windows and workspaces are fully handled on niri and Mango only:** Hyprland and Sway in part, X11 desktops barely, GNOME and KDE Plasma on Wayland not at all (PHASES, Phase 8.6).
- **Run day to day only on Arch so far;** the installer has been tried on Ubuntu 24.04, and Mint, Debian, Fedora and openSUSE are still to be checked (PHASES, Phase 8.6).
- **Windows and macOS** app discovery and Sentinel sources are untested. The Fedora (RPM) parser is unverified.
- **On the user's machine, every build recompiles all dependencies;** the cause hasn't been found yet.
- **The personality isn't configurable yet.**
- **MAVIS can't see the screen yet:** asked to read a terminal, it can only run the command itself. Reading what's on screen (a terminal's text, or a screenshot read by Qwen3.5) is planned, asking first.
- **When MAVIS leaves the graphics card,** the card's driver keeps about 300 MB for it until the worker ends.
- **Long tasks don't give progress updates yet;** MAVIS speaks when the task is done (or says "one moment" after 5 seconds).
- **The version numbers of the two halves don't match,** and nothing has been tagged since August.

---

## [0.3.0] — 2026-08-12 · `v0.3.0-ai-worker`

### Added
- Rust ↔ Python bridge over a Unix domain socket with length-prefixed JSON.
- Local LLM via llama-cpp-python (Phi-3-mini, Q4_K_M) with CUDA offload.
- Worker lifecycle: eager spawn, health checks, idle model unload, crash recovery with auto-respawn.
- Prompt system with a defined MAVIS personality and working-memory injection.
- `MAVIS_PYTHON_PATH` for the worker's interpreter.

## [0.2.0] — 2026-08-06 · *Phase 2, not tagged*

### Added
- Context engine routing every event type, with working memory.
- SQLite-backed memory layers.
- Planner and executor, with `shell`, `app`, `notify`, `say` and `system` actions.
- System integration: DBus media, volume and brightness; hotkey socket; file watcher.
- Orb state machine.

## [0.1.0] — 2026-08-04 · *Phase 1, not tagged*

### Added
- Project scaffold with Rust runtime and Python worker.
- Async event bus (tokio broadcast).
- Subsystem stubs for all Phase 1 modules.