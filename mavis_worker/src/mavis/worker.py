# mavis_worker/src/mavis/worker.py
import asyncio
import base64
import json
import os
import signal
import struct
import sys
import threading
import time
import uuid
from concurrent.futures import ThreadPoolExecutor
from datetime import UTC, datetime
from pathlib import Path

from mavis.card import Card
from mavis.core.config import load_config
from mavis.core.logger import setup_logging
from mavis.inference import (
    ANSWER_ACTION,
    REPLY_GRAMMAR,
    SYSTEM_PROMPT,
    ApiEngine,
    LlamaEngine,
    asked_again,
    build_chat_messages,
    claims_done,
    drop_name,
    name_used_lately,
    open_question,
    parse_action,
    promise_only,
    report_messages,
    reword_messages,
    spoken,
    steady_system,
    summary_messages,
    tidy,
    tool_grammar,
    unbacked_messages,
    unfit,
    user_name,
    with_tools,
)
from mavis.languages import KOKORO, voice_language
from mavis.languages import note as language_note
from mavis.resources import DEFAULT_SHARE, Usage, threads
from mavis.stt.engine import STTEngine
from mavis.stt.parakeet import ParakeetEngine
from mavis.stt.parakeet import missing as parakeet_missing
from mavis.tts import voices
from mavis.tts.engine import TTSEngine, voice_engine
from mavis.web import describe, known_location, look_up

# How often the idle monitor looks: the card is handed back within this.
IDLE_CHECK = 5


def _now_iso() -> str:
    return datetime.now(UTC).isoformat()


def _make_event(payload: dict, event_type: str = "WorkerResponse") -> dict:
    return {
        "id": str(uuid.uuid4()),
        "timestamp": _now_iso(),
        "source": "mavis_worker",
        "event_type": event_type,
        "payload": payload,
    }


def _cached(repo_id: str) -> bool:
    """A Hugging Face model already in the local cache."""
    hub = Path(os.environ.get("HF_HOME", Path.home() / ".cache" / "huggingface")) / "hub"
    snapshots = hub / f"models--{repo_id.replace('/', '--')}" / "snapshots"
    return snapshots.is_dir() and any(snapshots.iterdir())


def _prefer_local_models(whisper_model: str | None, voice: str = "kokoro") -> None:
    """
    Work offline only when every model in use is already downloaded.

    Switching offline as soon as one model's weights are cached would stop
    a newly chosen model from ever downloading. Whisper counts only when it
    hears (None while Parakeet does): Whisper's files, never fetched then,
    would keep every start going online.
    """
    if os.environ.get("HF_HUB_OFFLINE") is not None:
        return
    needed = set() if voice_engine(voice) == "piper" else {"hexgrad/Kokoro-82M"}
    if whisper_model and not Path(whisper_model).expanduser().exists():
        needed.add(STTEngine.repo_for(whisper_model))
    missing = sorted(r for r in needed if not _cached(r))
    if missing:
        print(
            f"[worker] Not downloaded yet, fetching on first use: {', '.join(missing)}", flush=True
        )
        return
    os.environ["HF_HUB_OFFLINE"] = "1"
    # huggingface_hub reads the variable once, at import; if something
    # imported it already, tell it directly.
    hub = sys.modules.get("huggingface_hub.constants")
    if hub is not None:
        hub.HF_HUB_OFFLINE = True


def _builtin_engine(config, threads: int, card: Card) -> LlamaEngine | None:
    """The built-in model ([builtin] in config.toml), or None when it isn't
    set or its file is missing: then the work model does everything."""
    path = config.get("builtin.path")
    if not path:
        print("[worker] One model: the work model does everything.", flush=True)
        return None
    if not Path(path).expanduser().exists():
        print(
            f"[worker] No built-in model at {path}; the work model does everything. "
            "Choose models with: python -m mavis.choose",
            flush=True,
        )
        return None
    return LlamaEngine(
        model_path=path,
        n_gpu_layers=config.get("builtin.n_gpu_layers", -1),
        n_ctx=config.get("builtin.n_ctx", 8192),
        think=config.get("model.think", True),
        threads=threads,
        card=card,
    )


def _heard(messages: list[dict]) -> str:
    """What the user just said; a note from MAVIS isn't theirs."""
    last = str(messages[-1].get("content", "")) if messages else ""
    return "" if last.startswith("[Not from the user") else last


def _before(messages: list[dict]) -> str:
    """MAVIS's last reply, when the user has just spoken: a reply that says
    it again is held back. Not when they asked the same again: then the
    same answer is right."""
    heard = _heard(messages)
    if not heard:
        return ""
    for i in range(len(messages) - 2, -1, -1):
        if messages[i].get("role") == "assistant":
            earlier = next(
                (
                    str(m.get("content", ""))
                    for m in reversed(messages[:i])
                    if m.get("role") == "user"
                    and not str(m.get("content", "")).startswith(("[", "<"))
                ),
                "",
            )
            return "" if asked_again(heard, earlier) else str(messages[i].get("content", ""))
    return ""


def _socket_path() -> str:
    """Where MAVIS reaches the worker: the path it gives, or its private
    runtime folder (never the shared /tmp)."""
    given = os.environ.get("MAVIS_WORKER_SOCKET")
    if given:
        return given
    runtime = os.environ.get("XDG_RUNTIME_DIR")
    base = Path(runtime) if runtime and Path(runtime).is_dir() else Path.home() / ".cache" / "mavis"
    folder = base / "mavis"
    folder.mkdir(mode=0o700, parents=True, exist_ok=True)
    return str(folder / "worker.sock")


class WorkerServer:
    def __init__(self, socket_path: str | None = None):
        self.socket_path = socket_path or _socket_path()
        self.config = load_config()
        # Everyday work uses a share of the processor, not all of it.
        share = threads(self.config.get("worker.cpu_share", DEFAULT_SHARE))
        print(f"[worker] Using up to {share} processor threads for everyday work", flush=True)
        # How much of the graphics card the models may use ([card]).
        self.card = Card.configured(self.config)
        print(
            f"[worker] Graphics card: {self.card.mode}, keeping {self.card.reserve_mb} MB free"
            + (f", using at most {self.card.budget_mb} MB" if self.card.budget_mb else ""),
            flush=True,
        )
        api_url = self.config.get("api.url")
        if api_url:
            # An online service, chosen at install, thinks: one engine for all.
            self.builtin = None
            self.engine = ApiEngine(
                api_url, self.config.get("api.model", ""), self.config.get("api.name", "")
            )
            print(f"[worker] Thinking through {self.engine.name} ({self.engine.model})", flush=True)
        else:
            # Two models: the built-in one for everyday things; the work
            # model for what it hands over, loaded only then.
            self.builtin = _builtin_engine(self.config, share, self.card)
            self.engine = LlamaEngine(
                model_path=self.config.get("model.path"),
                n_gpu_layers=self.config.get("model.n_gpu_layers", 20),
                n_ctx=self.config.get("model.n_ctx", 4096),
                think=self.config.get("model.think", True),
                threads=share,
                card=self.card,
            )
        # [stt] in config.toml. "small.en" hears English better than
        # "small" at the same speed.
        stt_model = self.config.get("stt.model", "small.en")
        # "auto": hearing on the graphics card while there's room (the quick
        # model beside it), on the processor while the work model needs the
        # room. On the processor alone it took 1.1–1.5 s of every answer.
        stt_device = self.config.get("stt.device", "auto")
        # Parakeet hears on the processor, in about 0.3 s; Whisper is the
        # fallback, and its own setting.
        parakeet = self._parakeet(share)
        if parakeet is not None:
            stt_device = "cpu"
        _prefer_local_models(
            None if parakeet is not None else stt_model,
            self.config.get("voice_out.engine", "kokoro"),
        )
        # "auto": the language is heard, and answered in.
        language = self.config.get("stt.language", "en")
        self.stt_engine = parakeet or STTEngine(
            model_size=stt_model,
            device="cpu" if stt_device == "auto" else stt_device,
            compute_type="int8"
            if stt_device == "auto"
            else self.config.get("stt.compute_type", "int8"),
            confidence_threshold=0.45,
            threads=share,
            language=language,
        )
        self.stt_gpu = (
            STTEngine(
                model_size=stt_model,
                device="cuda",
                compute_type="int8_float16",
                confidence_threshold=0.45,
                language=language,
            )
            if stt_device == "auto" and parakeet is None
            else None
        )
        # Held while the card's copy hears, so it's never freed mid-word.
        self.stt_gpu_lock = threading.Lock()
        # The voice on the processor unless set otherwise: on the card beside
        # the work model it left the desktop too little, and ran out itself.
        self.tts_engine = TTSEngine(
            device=self.config.get("voice_out.device", "cpu"),
            threads=share,
            engine=self.config.get("voice_out.engine", "kokoro"),
            voice=self.config.get("voice_out.voice", "af_heart"),
            piper_voice=self.config.get("voice_out.piper_voice", "en_US-lessac-medium"),
            accent=self.config.get("voice_out.accent", ""),
        )

        # Separate executors so STT never blocks behind TTS warm-up or LLM inference.
        self.llm_executor = ThreadPoolExecutor(max_workers=1, thread_name_prefix="llm")
        self.stt_executor = ThreadPoolExecutor(max_workers=1, thread_name_prefix="stt")
        self.tts_executor = ThreadPoolExecutor(max_workers=1, thread_name_prefix="tts")
        self.web_executor = ThreadPoolExecutor(max_workers=1, thread_name_prefix="web")

        self.last_activity = time.time()
        # Reloading a model is a spike; keeping one loaded costs only memory.
        self.idle_timeout = self.config.get("worker", {}).get("idle_timeout", 1800)
        # The work model is only for heavier jobs: unloaded sooner after one.
        self.work_idle_timeout = self.config.get("worker.work_idle_timeout", 90)
        self.work_last_used = 0.0
        # The user's name is said in the first reply of a run at most.
        self.replied_once = False
        # The system message the last reply used: what warm-up has ready.
        self.system_prompt = ""
        # Every action offered so far, in the order first seen, and the
        # apps: the system message lists them all, so it stays the same
        # whether or not a question is open (confirm and cancel).
        self.actions: dict[str, str] = {}
        self.tools: tuple[list[str], list[str]] | None = None
        # The language last heard (with [stt] language = "auto").
        self.spoken: str | None = None
        # Raised by "stop": requests from before it are dropped.
        self.epoch = 0
        # Replies waiting for the model: a summary gives way to them.
        self.chats_waiting = 0
        # Requests being worked on. The idle monitor never unloads a model
        # while this is above zero, so an inference can't lose its model
        # halfway through.
        self.in_flight = 0
        self.running = True
        self._stop = asyncio.Event()

    async def handle_client(self, reader: asyncio.StreamReader, writer: asyncio.StreamWriter):
        try:
            while self.running:
                try:
                    raw_len = await reader.readexactly(4)
                except (asyncio.IncompleteReadError, BrokenPipeError, ConnectionResetError):
                    # Client closed connection normally (e.g., after reading response,
                    # or fire-and-forget warmup that now reads the response).
                    break

                length = struct.unpack("<I", raw_len)[0]
                if length > 10_000_000:
                    break

                data = await reader.readexactly(length)

                request = json.loads(data.decode("utf-8"))
                req_type, _ = self._extract_request(request)
                response = await self.process_request(request)

                # Only bump activity for actual work, not health pings
                if req_type not in ("health",):
                    self.last_activity = time.time()

                resp_bytes = json.dumps(response).encode("utf-8")
                try:
                    writer.write(struct.pack("<I", len(resp_bytes)) + resp_bytes)
                    await writer.drain()
                except (BrokenPipeError, ConnectionResetError, ConnectionAbortedError):
                    # Client closed connection before reading response
                    break
        except asyncio.CancelledError:
            raise
        except Exception:  # noqa: BLE001
            import traceback

            traceback.print_exc()
        finally:
            try:
                writer.close()
                await writer.wait_closed()
            except (BrokenPipeError, ConnectionResetError, ConnectionAbortedError):
                pass

    def _extract_request(self, request: dict) -> tuple[str, dict]:
        event_type = request.get("type", "")
        payload = request.get("payload", {}) or {}

        if event_type == "WorkerRequest":
            inner_type = payload.get("request_type") or payload.get("type", "unknown")
            return inner_type, payload
        else:
            return event_type, payload

    async def process_request(self, request: dict) -> dict:
        self.in_flight += 1
        try:
            return await self._dispatch(request)
        except Exception as e:  # noqa: BLE001
            # Answered, not dropped: a closed connection reads to the core
            # as the worker having crashed.
            import traceback

            traceback.print_exc()
            return _make_event({"type": "error", "error": f"{type(e).__name__}: {e}"})
        finally:
            self.in_flight -= 1

    async def _dispatch(self, request: dict) -> dict:
        req_type, payload = self._extract_request(request)

        if req_type == "health":
            return await self._health()
        elif req_type in ("chat", "summarise", "generate", "stt", "tts"):
            # Each logs how much of the processor it took.
            with Usage(req_type):
                return await getattr(self, f"_{req_type}")(payload)
        elif req_type == "web":
            return await self._web(payload)
        elif req_type == "warmup":
            return await self._warmup()
        elif req_type == "cancel":
            return self._cancel()
        elif req_type == "unload":
            return await self._unload()
        elif req_type == "memory":
            return await self._memory()
        else:
            return _make_event(
                {
                    "type": "error",
                    "error": f"Unknown request type: {req_type}",
                }
            )

    async def _health(self) -> dict:
        return _make_event(
            {
                "type": "health",
                "status": "ok",
                "model_loaded": self.engine.is_loaded,
                "stt_loaded": self.stt_engine.is_loaded(),
                "tts_loaded": self.tts_engine.is_loaded,
                "uptime": time.time() - getattr(self, "_start_time", time.time()),
            }
        )

    async def _web(self, payload: dict) -> dict:
        """Look something up online for the model to answer from."""
        query = str(payload.get("query", "")).strip()
        loop = asyncio.get_event_loop()
        found = await loop.run_in_executor(self.web_executor, look_up, query)
        return _make_event({"type": "web_result", "query": query, **found})

    async def _chat(self, payload: dict) -> dict:
        messages = payload.get("messages", [])
        max_tokens = payload.get("max_tokens", 256)
        temperature = payload.get("temperature", 0.7)
        working_memory = payload.get("working_memory", []) or []
        # Where they are, once a look-up has found it; nothing is fetched here.
        where = describe(known_location())
        if where:
            working_memory = [*working_memory, {"source": "location", "content": where}]
        if spoken := language_note(self.spoken):
            working_memory = [*working_memory, {"source": "language", "content": spoken}]
        actions = payload.get("actions") or []

        if not messages:
            return _make_event(
                {
                    "type": "error",
                    "error": "Empty message/prompt",
                }
            )

        # With actions, a reply or one tool call; without, a reply only. The
        # system message lists every action offered so far, so it stays the
        # same from call to call and its saved state is reused.
        answering = ""
        if actions:
            targets = payload.get("targets") or []
            for entry in [*actions, ANSWER_ACTION]:
                self.actions.setdefault(parse_action(entry)[0], entry)
            self.tools = (list(self.actions.values()), payload.get("apps") or [])
            grammar = tool_grammar(actions, targets)
            # A yes-or-no question is open while confirm is on offer; an
            # outcome to tell (a note, not the user) is never the answer.
            note = str(messages[-1].get("content", "")).startswith("[Not from the user")
            if not note and any(parse_action(a)[0] == "confirm" for a in actions):
                answering = open_question(working_memory) or " "
        else:
            grammar = REPLY_GRAMMAR
        system_prompt = with_tools(SYSTEM_PROMPT, *self.tools) if self.tools else SYSTEM_PROMPT
        self.system_prompt = steady_system(system_prompt, working_memory)
        chat_messages = report_messages(
            build_chat_messages(
                user_messages=messages,
                working_memory=working_memory,
                system_prompt=system_prompt,
            )
        )

        # Dropped if "stop" comes before it's done.
        epoch = self.epoch

        def halt() -> bool:
            return self.epoch != epoch

        self.chats_waiting += 1
        try:
            loop = asyncio.get_event_loop()
            result = await loop.run_in_executor(
                self.llm_executor,
                lambda: self._answer(
                    chat_messages,
                    grammar,
                    actions,
                    answering,
                    max_tokens,
                    temperature,
                    task=bool(payload.get("task")),
                    model=payload.get("model", ""),
                    halt=halt,
                ),
            )
            if result.get("cancelled") or halt():
                return _make_event({"type": "cancelled"})
            if result.get("action"):
                return _make_event(
                    {
                        "type": "command",
                        "command": result["action"],
                        "call": result.get("call", ""),
                        "text": payload.get("text", ""),
                        # Picked by the quick model: the core checks it's a small job.
                        "quick": bool(result.get("quick_command")),
                    }
                )

            content = result.get("choices", [{}])[0].get("message", {}).get("content", "")
            content = tidy(content) or content
            # MAVIS never calls anyone by its own name ("Hello, Mavis!").
            content = drop_name(content, "Mavis") or content
            # The name now and then, as rule 11 lets it: not again so soon.
            name = user_name(working_memory)
            if self.replied_once and name_used_lately(name, working_memory):
                content = drop_name(content, name) or content
            self.replied_once = True
            finish_reason = result.get("choices", [{}])[0].get("finish_reason", "")
            usage = result.get("usage", {})

            return _make_event(
                {
                    "type": "response",
                    "result": {
                        "content": content,
                        "finish_reason": finish_reason,
                        "usage": usage,
                    },
                }
            )
        except (RuntimeError, OSError, ValueError) as e:
            return _make_event(
                {
                    "type": "error",
                    "error": f"Inference failed: {e!s}",
                }
            )
        finally:
            self.chats_waiting -= 1

    def _cancel(self) -> dict:
        """ "Stop": what the model is working on now, and every request
        waiting for it, ends at once."""
        self.epoch += 1
        print("[worker] Stopped: requests under way are dropped", flush=True)
        return _make_event({"type": "cancelled"})

    def _hear(self, audio: bytes, active_listen: bool, hints: str) -> tuple[str, float]:
        """What was said, and the language it was said in, kept for the
        answer and its voice."""
        heard, engine = self._transcribe(audio, active_listen, hints)
        if heard[0]:
            self.spoken = engine.last_language
            # A voice Kokoro doesn't have is fetched while the answer is thought of.
            if self.spoken and (
                self.spoken not in KOKORO or voice_engine(self.tts_engine.engine) == "piper"
            ):
                voices.prepare(self.spoken)
        return heard

    def _transcribe(self, audio: bytes, active_listen: bool, hints: str):
        """Transcribe on the graphics card when its copy is there, else on
        the processor. Says which engine heard."""
        with self.stt_gpu_lock:
            if self.stt_gpu is not None and self.stt_gpu.is_loaded():
                try:
                    heard = self.stt_gpu.transcribe(
                        audio, sample_rate=16000, bypass_confidence=active_listen, hints=hints
                    )
                    return heard, self.stt_gpu
                # A missing CUDA library shows only at the first transcription:
                # that utterance is heard on the processor, and so is the rest.
                except Exception as exc:  # noqa: BLE001
                    print(
                        f"[stt] The graphics card couldn't hear ({exc}); the processor hears",
                        flush=True,
                    )
                    self.stt_gpu.unload()
                    self.stt_gpu = None
        heard = self.stt_engine.transcribe(
            audio, sample_rate=16000, bypass_confidence=active_listen, hints=hints
        )
        return heard, self.stt_engine

    def _gpu_hearing(self) -> None:
        """Hearing back on the graphics card, unless the work model has it.
        If the card can't take it, hearing stays on the processor for good."""
        # Without a quick model, the work model is always loaded: no room.
        if (
            self.stt_gpu is None
            or self.builtin is None
            or self.engine.is_loaded
            or self.stt_gpu.is_loaded()
        ):
            return
        started = time.perf_counter()
        with self.stt_gpu_lock:
            try:
                self.stt_gpu._load()
            except Exception as exc:  # noqa: BLE001
                print(
                    f"[stt] Can't hear on the graphics card ({exc}); the processor hears",
                    flush=True,
                )
                self.stt_gpu = None
                return
        print(
            f"[stt] Hearing on the graphics card ({time.perf_counter() - started:.1f}s to load)",
            flush=True,
        )

    def _parakeet(self, share: int) -> ParakeetEngine | None:
        """Parakeet when it's chosen ([stt] engine) and its files are there;
        else None, and Whisper hears."""
        if self.config.get("stt.engine", "whisper") != "parakeet":
            return None
        folder = str(self.config.get("stt.parakeet_path", "") or "")
        gone = parakeet_missing(folder) if folder else ["the folder"]
        if gone:
            print(
                f"[stt] Parakeet isn't at {folder or '(none set)'}; Whisper hears instead. "
                "Choose models with: python -m mavis.choose",
                flush=True,
            )
            return None
        try:
            import sherpa_onnx  # noqa: F401
        except ImportError:
            print("[stt] sherpa-onnx isn't installed; Whisper hears instead.", flush=True)
            return None
        print("[stt] Hearing with Parakeet, on the processor", flush=True)
        return ParakeetEngine(folder, threads=share)

    def _quick_model_back(self) -> None:
        """The built-in model loaded and primed once the work model is gone.
        Best effort: the next request loads it anyway."""
        if self.builtin is None or self.engine.is_loaded:
            return
        try:
            self.builtin.warm_up(self.system_prompt)
        except (RuntimeError, OSError, ValueError) as exc:
            print(f"[worker] Built-in model not loaded early: {exc}", flush=True)

    def _room_for_work(self) -> None:
        """The work model takes the card alone: the quick model and the
        card's copy of hearing make way (the processor hears meanwhile)."""
        if self.builtin is not None:
            self.builtin.unload()
        if self.stt_gpu is not None and self.stt_gpu.is_loaded():
            with self.stt_gpu_lock:
                self.stt_gpu.unload()
            print("[stt] Hearing on the processor while the work model is loaded", flush=True)

    def _everyday(self) -> LlamaEngine:
        """The model for everyday things: the built-in one, unless the work
        model is loaded. One language model on the graphics card at a time:
        with both and the voice, most of the work model ended up on the
        processor, at about a token a second."""
        if self.builtin is None or self.engine.is_loaded:
            return self.engine
        return self.builtin

    def _answer(
        self,
        messages,
        grammar,
        actions,
        answering,
        max_tokens,
        temperature,
        task=False,
        model="",
        halt=None,
    ) -> dict:
        """The built-in model answers; what it hands over goes to the work model.
        A task's next step is thought over by the model the core names
        (`model`): the quick one for small jobs, else the work model. A
        request the core sends back with "work" goes straight to the work
        model. `halt` ends it early ("stop")."""
        quick = self.builtin is not None and not self.engine.is_loaded
        if task and actions and grammar and model == "quick" and quick:
            with Usage("quick model"):
                result = self.builtin.work(
                    messages, grammar, "step", max_tokens, temperature, halt=halt
                )
            return self._kept(result, messages, grammar, actions, max_tokens, temperature, halt)
        if not task and actions and grammar and model == "work":
            print("[worker] More than a small job — the work model picks", flush=True)
            self._room_for_work()
            self.work_last_used = time.time()
            with Usage("work model"):
                result = self.engine.work(
                    messages, grammar, "function", max_tokens, temperature, halt=halt
                )
            return self._kept(result, messages, grammar, actions, max_tokens, temperature, halt)
        if task and actions and grammar:
            self._room_for_work()
            self.work_last_used = time.time()
            with Usage("work model"):
                result = self.engine.work(
                    messages, grammar, "step", max_tokens, temperature, halt=halt
                )
            return self._kept(result, messages, grammar, actions, max_tokens, temperature, halt)
        # Everyday use of the work model doesn't keep it loaded: only what's
        # handed to it does, so simple things soon go back to the quick model.
        everyday = self._everyday()
        result = everyday.chat(
            messages=messages,
            max_tokens=max_tokens,
            temperature=temperature,
            grammar=grammar,
            decide=bool(actions),
            answering=answering,
            hand_over=everyday is self.builtin,
            halt=halt,
        )
        if result.get("cancelled"):
            return result
        kind = result.get("hand_over")
        if not kind:
            said = result.get("choices", [{}])[0].get("message", {}).get("content", "")
            if spoken(said) and claims_done(said, messages) and not result.get("action"):
                # Said it did or tried something it never did.
                print("[worker] Claimed to have done something — worded again", flush=True)
                return everyday.chat(
                    messages=unbacked_messages(messages, said),
                    max_tokens=max_tokens,
                    temperature=temperature,
                    halt=halt,
                )
            if (
                everyday is not self.builtin
                or result.get("action")
                or spoken(said, _heard(messages), _before(messages))
            ):
                return self._kept(result, messages, grammar, actions, max_tokens, temperature, halt)
            # Not fit to say (its notes named, their words or its last reply
            # said back, a label): the same model answers again, told so.
            # Only if that's still unfit does the work model word it.
            why = unfit(said, _heard(messages), _before(messages))
            print(f"[worker] Reply not fit to say ({why}) — worded again", flush=True)
            again = everyday.chat(
                messages=reword_messages(messages, said),
                max_tokens=max_tokens,
                temperature=temperature,
                halt=halt,
            )
            if again.get("cancelled"):
                return again
            worded = again.get("choices", [{}])[0].get("message", {}).get("content", "")
            if spoken(worded, _heard(messages), _before(messages)):
                return again
            why = unfit(worded, _heard(messages), _before(messages))
            print(f"[worker] Still not fit to say ({why}) — the work model words it", flush=True)
            self._room_for_work()
            self.work_last_used = time.time()
            with Usage("work model"):
                return self.engine.chat(
                    messages=messages,
                    max_tokens=max_tokens,
                    temperature=temperature,
                    grammar=grammar,
                    decide=bool(actions),
                    answering=answering,
                    halt=halt,
                )
        print(f"[worker] Handed to the work model ({kind})", flush=True)
        # Its room on the graphics card goes to the work model.
        self._room_for_work()
        self.work_last_used = time.time()
        with Usage("work model"):
            # Narrowed by the built-in model: not a yes or no can't confirm.
            narrowed = result.get("grammar") or grammar
            result = self.engine.work(messages, narrowed, kind, max_tokens, temperature, halt=halt)
        return self._kept(result, messages, grammar, actions, max_tokens, temperature, halt)

    def _kept(self, result, messages, grammar, actions, max_tokens, temperature, halt=None) -> dict:
        """A reply that only promises to do something is done instead, and
        one too bare to say ("79%") is said again in a sentence."""
        if result.get("cancelled"):
            return result
        said = result.get("choices", [{}])[0].get("message", {}).get("content", "")
        if result.get("action") or not said:
            return result
        if actions and grammar and promise_only(said):
            print("[worker] Promised to act without acting — the work model acts", flush=True)
            self._room_for_work()
            self.work_last_used = time.time()
            with Usage("work model"):
                # Thought through, so it can still answer in words.
                return self.engine.work(
                    messages, grammar, "think", max_tokens, temperature, halt=halt
                )
        if not spoken(said, _heard(messages), _before(messages)) and self.engine.is_loaded:
            why = unfit(said, _heard(messages), _before(messages))
            print(f"[worker] Reply not fit to say ({why}) — worded again", flush=True)
            with Usage("work model"):
                return self.engine.chat(
                    messages=reword_messages(messages, said),
                    max_tokens=max_tokens,
                    temperature=temperature,
                    halt=halt,
                )
        return result

    async def _summarise(self, payload: dict) -> dict:
        """Fold new lines of the conversation into the running summary."""
        messages = summary_messages(payload.get("summary", ""), payload.get("lines") or [])
        epoch = self.epoch

        # A summary never makes a reply wait: it stops when one comes, and
        # is tried again later.
        def halt() -> bool:
            return self.chats_waiting > 0 or self.epoch != epoch

        try:
            loop = asyncio.get_event_loop()
            result = await loop.run_in_executor(
                self.llm_executor,
                lambda: (
                    None
                    if halt()
                    else self._everyday().chat(
                        messages=messages, max_tokens=200, temperature=0.2, raw=True, halt=halt
                    )
                ),
            )
            if result is None or result.get("cancelled"):
                return _make_event({"type": "summary_failed", "error": "a reply came first"})
            text = result.get("choices", [{}])[0].get("message", {}).get("content", "")
            return _make_event({"type": "summary", "text": text})
        except (RuntimeError, OSError, ValueError) as e:
            # Quietly: a summary that didn't happen is tried again later.
            return _make_event({"type": "summary_failed", "error": str(e)})

    async def _generate(self, payload: dict) -> dict:
        prompt = payload.get("prompt", "")
        max_tokens = payload.get("max_tokens", 256)
        temperature = payload.get("temperature", 0.7)

        if not prompt:
            return _make_event(
                {
                    "type": "error",
                    "error": "Empty message/prompt",
                }
            )

        try:
            loop = asyncio.get_event_loop()
            result = await loop.run_in_executor(
                self.llm_executor,
                lambda: self._everyday().generate(
                    prompt=prompt,
                    max_tokens=max_tokens,
                    temperature=temperature,
                ),
            )

            content = result.get("choices", [{}])[0].get("text", "")
            finish_reason = result.get("choices", [{}])[0].get("finish_reason", "")
            usage = result.get("usage", {})

            return _make_event(
                {
                    "type": "response",
                    "result": {
                        "content": content,
                        "finish_reason": finish_reason,
                        "usage": usage,
                    },
                }
            )
        except (RuntimeError, OSError, ValueError) as e:
            return _make_event(
                {
                    "type": "error",
                    "error": f"Inference failed: {e!s}",
                }
            )

    async def _stt(self, payload: dict) -> dict:
        audio_b64 = payload.get("audio", "")
        if not audio_b64:
            return _make_event(
                {
                    "type": "error",
                    "error": "Missing audio field",
                }
            )

        # While the model downloads, a request would wait minutes in the
        # queue behind it, and MAVIS would sit there saying nothing.
        if self.stt_engine.loading and not self.stt_engine.is_loaded():
            return _make_event({"type": "error", "error": "speech model is still loading"})

        try:
            audio_bytes = base64.b64decode(audio_b64)
            print(f"[worker] STT request: {len(audio_bytes)} bytes", flush=True)

            # Push to talk: the user asked to be heard, so the confidence
            # gate doesn't throw this utterance away. Sent per request.
            active_listen = payload.get("active_listen") is True
            if active_listen:
                print("[worker] Active listen override enabled for this utterance", flush=True)

            loop = asyncio.get_event_loop()
            text, confidence = await loop.run_in_executor(
                self.stt_executor,
                lambda: self._hear(audio_bytes, active_listen, str(payload.get("hints") or "")),
            )
            # No words: the core logs what was said to MAVIS, and only that.
            print(f"[worker] STT result ({confidence:.2f}): {len(text.split())} words", flush=True)
            return _make_event(
                {
                    "type": "response",
                    # Confidence travels with the text so the Rust side can
                    # say "I didn't catch that" instead of answering a
                    # fluent-but-wrong transcript.
                    "result": {"text": text, "confidence": confidence},
                }
            )
        except (RuntimeError, OSError, ValueError) as e:
            return _make_event(
                {
                    "type": "error",
                    "error": f"STT failed: {e!s}",
                }
            )

    async def _tts(self, payload: dict) -> dict:
        text = payload.get("text", "")
        voice = payload.get("voice")
        speed = payload.get("speed", 1.0)

        if not text:
            return _make_event(
                {
                    "type": "error",
                    "error": "Missing text field",
                }
            )

        try:
            print(f"[worker] TTS request: '{text[:60]}...'", flush=True)
            loop = asyncio.get_event_loop()
            audio_b64 = await loop.run_in_executor(
                self.tts_executor,
                lambda: self.tts_engine.synthesize(
                    text, voice=voice, speed=speed, language=voice_language(text, self.spoken)
                ),
            )
            return _make_event(
                {
                    "type": "response",
                    "result": {"audio": audio_b64, "format": "wav"},
                }
            )
        except (RuntimeError, OSError, ValueError) as e:
            return _make_event(
                {
                    "type": "error",
                    "error": f"TTS failed: {e!s}",
                }
            )

    async def _warmup(self) -> dict:
        """Eagerly load the LLM so the next chat request doesn't block."""
        print("[worker] LLM warm-up requested", flush=True)
        loop = asyncio.get_event_loop()
        await loop.run_in_executor(
            self.llm_executor,
            lambda: self._everyday().warm_up(self.system_prompt),
        )
        print("[worker] LLM warm-up complete", flush=True)
        return _make_event(
            {
                "type": "response",
                "result": {"status": "warmed_up"},
            }
        )

    async def _unload(self) -> dict:
        self.engine.unload()
        if self.builtin:
            self.builtin.unload()
        self.stt_engine.unload()
        if self.stt_gpu is not None:
            with self.stt_gpu_lock:
                self.stt_gpu.unload()
        self.tts_engine.unload()
        return _make_event(
            {
                "type": "response",
                "result": {"status": "unloaded"},
            }
        )

    async def _memory(self) -> dict:
        mem = self.engine.get_memory_usage()
        return _make_event(
            {
                "type": "response",
                "result": mem,
            }
        )

    async def idle_monitor(self):
        print(f"[worker] Idle monitor started (timeout={self.idle_timeout}s)", flush=True)
        loop = asyncio.get_event_loop()
        while self.running:
            await asyncio.sleep(IDLE_CHECK)
            if self.in_flight:
                continue
            now = time.time()
            # The work model goes soon after its job; with no built-in
            # model, it's the everyday model and stays as long as the rest.
            if (
                self.builtin
                and self.engine.is_loaded
                and now - self.work_last_used > self.work_idle_timeout
            ):
                print("[worker] Work model unused; unloading it.", flush=True)
                await loop.run_in_executor(self.llm_executor, self.engine.unload)
                loop.run_in_executor(self.stt_executor, self._gpu_hearing)
                # The quick model back now, not at the next request: that
                # one waited a second or two for it to load.
                loop.run_in_executor(self.llm_executor, self._quick_model_back)
                continue
            loaded = [e for e in (self.builtin, self.engine) if e is not None and e.is_loaded]
            if not loaded:
                continue
            # Off the graphics card when nobody's talking to MAVIS, or when
            # another program needs it: the file stays in memory, so the
            # next time someone speaks it's back in about a second.
            if self.card.lets_go:
                quiet = now - self.last_activity > self.card.release_after
                crowded = (
                    not quiet
                    and any(e.on_card for e in loaded)
                    and await loop.run_in_executor(None, self.card.crowded)
                )
                if quiet or crowded:
                    why = "nobody is talking to me" if quiet else "another program needs the card"
                    print(f"[worker] Language model unloaded: {why}", flush=True)
                    for e in loaded:
                        await loop.run_in_executor(self.llm_executor, e.unload)
                    continue
            llm_idle = now - self.last_activity > self.idle_timeout
            tts_idle = now - self.tts_engine.last_activity > self.idle_timeout
            if llm_idle and tts_idle:
                print(
                    "[worker] Idle timeout reached. Unloading models (STT stays resident).",
                    flush=True,
                )
                for e in loaded:
                    await loop.run_in_executor(self.llm_executor, e.unload)
                # Intentionally do NOT unload STT
                self.tts_engine.unload()

    async def run(self):
        self._start_time = time.time()
        Path(self.socket_path).parent.mkdir(mode=0o700, parents=True, exist_ok=True)
        if os.path.exists(self.socket_path):
            os.remove(self.socket_path)

        # Owner only. Anyone who can connect can use the models and read
        # the replies, so the socket is never open to other local users.
        old_umask = os.umask(0o177)
        try:
            server = await asyncio.start_unix_server(self.handle_client, path=self.socket_path)
        finally:
            os.umask(old_umask)
        os.chmod(self.socket_path, 0o600)

        print(f"[worker] Listening on {self.socket_path}", flush=True)

        idle_task = asyncio.create_task(self.idle_monitor())

        # Warm up AI subsystems in the background so first requests are fast.
        # STT model download (~500MB) can take 2-5 minutes on first run.
        loop = asyncio.get_event_loop()
        loop.run_in_executor(self.tts_executor, self.tts_engine.warm_up)
        loop.run_in_executor(self.stt_executor, self.stt_engine.warm_up)
        loop.run_in_executor(self.stt_executor, self._gpu_hearing)

        for sig in (signal.SIGTERM, signal.SIGINT):
            loop.add_signal_handler(sig, lambda: asyncio.create_task(self.shutdown()))

        # Serve until shutdown() is called, rather than serve_forever(),
        # which doesn't return on Ctrl+C.
        async with server:
            await self._stop.wait()

        idle_task.cancel()
        try:
            await idle_task
        except asyncio.CancelledError:
            pass

    async def shutdown(self):
        """Out at once. Unloading first, or waiting for a reply being worked
        out, kept MAVIS running long after Ctrl+C; ending the process frees
        every model anyway."""
        print("[worker] Shutting down", flush=True)
        self.running = False
        try:
            os.remove(self.socket_path)
        except OSError:
            pass
        os._exit(0)


def main():
    # Without this, every logger.info in the worker goes nowhere: the root
    # logger's default level is WARNING and nothing configures a handler.
    # Only print() would reach the Rust log, and the STT diagnostics — how
    # much speech was found, which segments were dropped, each transcript's
    # confidence — would be invisible.
    setup_logging(load_config().get("logging.level", "INFO"))
    server = WorkerServer()
    asyncio.run(server.run())


if __name__ == "__main__":
    main()