# mavis_worker/src/mavis/inference/engine.py
import gc
import json
import os
import re
import subprocess
import sys
import time
from pathlib import Path
from typing import Any

from .prompts import (
    AGREED_GRAMMAR,
    COMMANDS,
    REFUSED_GRAMMAR,
    REPLY_GRAMMAR,
    SOURCE_GRAMMAR,
    THINK_FIRST,
    WANTS_GRAMMAR,
    agreed_messages,
    calls_only,
    decide_prompt,
    is_notes,
    only_calls,
    source_messages,
    wants_messages,
    with_answer,
    without_confirm,
)
from .states import PromptStates
from .sums import worked_out

try:
    from llama_cpp import Llama
except ImportError:
    # Thinking through an online service needs no model runtime.
    Llama = None

MISSING_RUNTIME = (
    "llama-cpp-python not installed. Run:\n"
    " CMAKE_ARGS='-DGGML_CUDA=on' pip install llama-cpp-python --force-reinstall --no-cache-dir"
)


# How much of a reply is kept. Two sentences clipped replies; speech starts
# with the first sentence, so a third costs no waiting.
MAX_SENTENCES = 3
# Sentence ends in other scripts: the danda, the Arabic question mark, and
# Chinese and Japanese full-width marks (no space follows those).
OTHER_ENDS = "।॥؟。！？"
# What ends a plain reply, in place of a grammar.
REPLY_STOPS = ["<tool_call>", "<think>", "</think>"]
MAX_CHARS = 320
# A list asked for is said whole, as one sentence ("a, b and c"); each item
# on its own counted as a sentence, so nine updates were cut to one.
LIST_ITEM = re.compile(r"^\s*(?:[-*•]|\d+[.)])\s+")
LIST_CHARS = 2 * MAX_CHARS


def joined_list(text: str) -> str:
    """Runs of list lines become one spoken list after the line before."""
    out: list[str] = []
    items: list[str] = []

    def flush() -> None:
        if not items:
            return
        said = items[0] if len(items) == 1 else ", ".join(items[:-1]) + " and " + items[-1]
        lead = out.pop().rstrip(" :") + ": " if out else ""
        out.append(lead + said + ".")
        items.clear()

    for line in text.split("\n"):
        if LIST_ITEM.match(line):
            items.append(LIST_ITEM.sub("", line).strip().rstrip(".;,"))
        elif line.strip():
            flush()
            out.append(line.strip())
    flush()
    return "\n".join(out)


# The most context each model was trained for; more than that only confuses it.
TRAINED_CONTEXT = {"phi3": 4096, "tinyllama": 2048}

# Prompt formats by the architecture a GGUF file records.
ARCHITECTURES = [("qwen3", "qwen3"), ("qwen2", "chatml"), ("phi3", "phi3")]

# Layers on the graphics card when the whole model doesn't fit there.
FALLBACK_GPU_LAYERS = 20

# Room kept free in the context beyond the reply.
CONTEXT_MARGIN = 64

# Tokens looked back over for repeats, and how much a repeat is held back:
# enough to reach its own last reply, so it says something new.
REPEAT_WINDOW = 256
REPEAT_PENALTY = 1.1

# llama.cpp's 8-bit quantised type, for the context cache.
GGML_TYPE_Q8_0 = 8

# Qwen3 thinks between these tags. An empty pair means "answer straight away".
THINK_OPEN = "<think>\n"
THINK_CLOSE = "</think>\n\n"
NO_THOUGHT = THINK_OPEN + "\n" + THINK_CLOSE

# Most tokens spent thinking: for a sum or a plan, and before calling a
# function, which needs less. About 50 tokens a second on a mid graphics card.
THINK_TOKENS = 384
ACT_THINK_TOKENS = 192
THINK_TEMPERATURE = 0.6

# Closes a thought that ran out of room, so the model answers from what it
# has worked out instead of trailing off (the wording is the Qwen3 technical
# report's, for its thinking budget).
WRAP_UP = (
    "\n\nConsidering the limited time by the user, I have to give the solution"
    " based on the thinking directly now.\n"
)

# Picked for something to do, used as picked: code checks each (a fact to
# keep must be what they said, a name one they said). Thought through, a
# look-up or "remember this" loaded the work model for seconds.
TOLD = {"remember", "user_name"}
# Look-ups that only read, named actions: used as picked.
READS = {"pending_updates", "check_system", "list_snapshots", "read_news"}
QUICK_DO = {"look_up_online", *TOLD, *READS}

# Qwen3's recommended sampling: top_p by mode, top_k 20.
QWEN3_SAMPLING = {"answer": {"top_p": 0.8, "top_k": 20}, "think": {"top_p": 0.95, "top_k": 20}}


def note(messages: list[dict[str, str]]) -> bool:
    """Whether the last message is a note from MAVIS, not the user."""
    return str(messages[-1].get("content", "")).startswith("[Not from the user")


def with_sum(messages: list[dict[str, str]]) -> list[dict[str, str]]:
    """A sum they asked, worked out in code and noted after what they said,
    so it's answered from the notes and right."""
    if not messages or messages[-1].get("role") != "user" or note(messages):
        return messages
    said = str(messages[-1].get("content", ""))
    answer = worked_out(said)
    if answer is None:
        return messages
    return [*messages[:-1], {**messages[-1], "content": f"{said} [Worked out exactly: {answer}]"}]


def after_thinking(grammar: str, messages: list[dict[str, str]]) -> str:
    """What may follow thinking about something to do. Asked to do
    something, a call: a reply could promise it and do nothing. Asked a
    question, or told a result, a reply too: a forced call could act on an
    answer already worked out."""
    said = str(messages[-1].get("content", "")).rstrip()
    if note(messages) or said.endswith("?"):
        return grammar
    return calls_only(grammar)


class Cancelled(Exception):
    """The request was cancelled ("stop") while the model worked on it."""


class LlamaEngine:
    def __init__(
        self,
        model_path: str | None = None,
        n_gpu_layers: int = 20,
        n_ctx: int = 4096,
        think: bool = True,
        threads: int | None = None,
        card=None,
    ):
        self._model_path = model_path
        # How much of the graphics card it may take (mavis.card.Card).
        self._card = card
        # Layers on the card as loaded, and the model's layer count.
        self.layers_on_card = 0
        self._n_layers: int | None = None
        # Processor threads, for any part of the model not on the graphics card.
        self._threads = threads
        self._think = think
        # A task's next step thinks briefly: what happened is in front of it,
        # and each thought token costs time on a laptop card.
        self.think_budget = {
            "function": ACT_THINK_TOKENS,
            "think": THINK_TOKENS,
            "step": ACT_THINK_TOKENS,
        }
        self._n_gpu_layers = n_gpu_layers
        self._n_ctx = n_ctx
        self._llm: Llama | None = None
        self._model_name_hint: str = ""
        # Saved states, for a model that can't keep part of a prompt.
        self._states = PromptStates()
        # The prompt so far that this request's prompts share.
        self._shared = ""
        # Checked while it works: true once its request was cancelled.
        self._halt = lambda: False

    def _resolve_model_path(self) -> str:
        if self._model_path:
            configured = Path(self._model_path).expanduser()
            if configured.exists():
                return str(configured)
        raise FileNotFoundError(
            f"No language model at {self._model_path or '(none set)'}. "
            "Choose one with: python -m mavis.choose"
        )

    def _detect_model_type(self, path: str) -> str:
        p = path.lower()
        if "tinyllama" in p:
            return "tinyllama"
        if "phi-3" in p or "phi3" in p:
            return "phi3"
        if "llama-3" in p or "llama3" in p:
            return "llama3"
        if "qwen3" in p:
            return "qwen3"
        if "qwen" in p:
            return "chatml"
        return "unknown"

    def load_model(self):
        if self._llm is not None:
            return

        if Llama is None:
            raise ImportError(MISSING_RUNTIME)
        path = self._resolve_model_path()
        self._model_name_hint = self._detect_model_type(path)
        self._n_ctx = min(self._n_ctx, TRAINED_CONTEXT.get(self._model_name_hint, self._n_ctx))
        print(
            f"[engine] Loading model: {path} (type={self._model_name_hint}, context={self._n_ctx})"
        )

        # Flash attention and an 8-bit context cache halve the context's
        # memory, leaving room on the graphics card for the voice.
        settings = {
            "model_path": path,
            "n_ctx": self._n_ctx,
            "last_n_tokens_size": REPEAT_WINDOW,
            "flash_attn": True,
            "type_k": GGML_TYPE_Q8_0,
            "type_v": GGML_TYPE_Q8_0,
            "verbose": False,
        }
        if self._threads:
            settings["n_threads"] = settings["n_threads_batch"] = self._threads
        # As much on the graphics card as the room allows ([card]); if
        # loading fails even so, part of it, then none.
        wanted = self._n_gpu_layers
        if self._card is not None and wanted != 0:
            wanted = self._card.layers(path, self._layer_count(path), wanted)
            if wanted != self._n_gpu_layers:
                place = f"{wanted} layers" if wanted > 0 else "none"
                print(f"[engine] Room on the graphics card: {place} of the model there", flush=True)
        ladder = [wanted] + [n for n in (FALLBACK_GPU_LAYERS, 0) if wanted < 0 or n < wanted]
        for i, layers in enumerate(ladder):
            try:
                self._llm = Llama(n_gpu_layers=layers, **settings)
                self.layers_on_card = layers
                break
            except ValueError:
                if i + 1 == len(ladder):
                    raise
                print(f"[engine] Loading failed; retrying with {ladder[i + 1]} layers on the GPU")
        # The file's own record of its architecture beats its name, which
        # anyone can choose.
        arch = str((self._llm.metadata or {}).get("general.architecture", "")).lower()
        kind = next((k for a, k in ARCHITECTURES if arch.startswith(a)), None)
        if kind and kind != self._model_name_hint:
            print(f"[engine] Architecture {arch}: prompts as {kind}", flush=True)
            self._model_name_hint = kind
        print("[engine] Model loaded.")

    def _layer_count(self, path: str) -> int | None:
        """How many layers the model has, read from the file's header."""
        if self._n_layers is None:
            try:
                head = Llama(model_path=path, vocab_only=True, verbose=False)
                meta = head.metadata or {}
                arch = meta.get("general.architecture", "")
                self._n_layers = int(meta.get(f"{arch}.block_count", 0)) or None
                del head
            except (ValueError, OSError, RuntimeError):
                self._n_layers = None
        return self._n_layers

    @property
    def on_card(self) -> bool:
        return self._llm is not None and self.layers_on_card != 0

    def unload(self):
        if self._llm is not None:
            print("[engine] Unloading model...")
            if hasattr(self._llm, "cache"):
                self._llm.cache = None
            if hasattr(self._llm, "_cache"):
                self._llm._cache = None
            del self._llm
            self._llm = None
            self.layers_on_card = 0
            # The saved states stay: the same model loaded again continues
            # from them, so it needn't read its instructions again.
            for _ in range(3):
                gc.collect()
            # Only if PyTorch already uses the card: importing it here and
            # asking set up its own hold on the card, hundreds of MB.
            torch = sys.modules.get("torch")
            if torch is not None and torch.cuda.is_initialized():
                torch.cuda.empty_cache()
                print("[engine] CUDA cache cleared.")
            print("[engine] Model unloaded.")

    @property
    def is_loaded(self) -> bool:
        return self._llm is not None

    @property
    def decides(self) -> bool:
        """Whether the model decides how to handle a request before answering.
        Tried with Qwen3 only; it can also think."""
        return self._model_name_hint == "qwen3"

    def warm_up(self, system_prompt: str | None = None):
        """
        Load the model, and have the steady start of every prompt ready.

        Asked for the moment the user starts speaking, so this runs while
        they talk. With the system message (it never changes during a
        session) and the checks' examples already saved, there's nothing
        to read: loading is all. Best effort: a failure here only means
        the request does the work itself.
        """
        self.load_model()
        if not system_prompt or not PromptStates.needed(self._llm):
            return
        starts = [self._start([{"role": "system", "content": system_prompt}])]
        starts += [self._start(m[:fixed]) for m, fixed in self._checks()]
        todo = [s for s in starts if s and not self._states.has(self._llm, s)]
        if not todo:
            return
        try:
            started = time.perf_counter()
            for start in todo:
                self._states.prime(self._llm, start, steady=(start,))
            print(
                f"[engine] Steady prompts read in {time.perf_counter() - started:.2f}s",
                flush=True,
            )
        except (RuntimeError, ValueError) as e:
            print(f"[engine] Prefill skipped: {e}", flush=True)

    @staticmethod
    def _checks() -> list[tuple[list[dict[str, str]], int]]:
        """The checks, with something in place of what's asked."""
        return [
            wants_messages("."),
            source_messages("."),
            agreed_messages("whether you should do it", "."),
            agreed_messages("whether you should do it", ".", refused=True),
        ]

    def _start(self, messages: list[dict[str, str]]) -> str:
        """The prompt text of these messages, as the start of a longer one."""
        if not messages:
            return ""
        prompt = self._format_chat_prompt([*messages, {"role": "user", "content": "."}])
        if prompt is None:
            return ""
        return prompt.rsplit("<|im_start|>user\n.<|im_end|>", 1)[0]

    def get_memory_usage(self) -> dict[str, float]:
        if not self.is_loaded:
            return {"gpu_total_mb": 0.0, "gpu_used_mb": 0.0}

        try:
            result = subprocess.run(
                [
                    "nvidia-smi",
                    "--query-gpu=memory.total,memory.used",
                    "--format=csv,noheader,nounits",
                ],
                capture_output=True,
                text=True,
                check=True,
                timeout=5,
            )
            total_str, used_str = result.stdout.strip().split(", ")
            return {
                "gpu_total_mb": float(total_str),
                "gpu_used_mb": float(used_str),
            }
        except (subprocess.SubprocessError, OSError, ValueError) as e:
            print(f"[engine] GPU memory query failed: {e}")
            return {"gpu_total_mb": 0.0, "gpu_used_mb": 0.0}

    def _format_chat_prompt(self, messages: list[dict[str, str]]) -> str | None:
        """Manually format chat prompt for models with known templates."""
        if self._model_name_hint == "tinyllama":
            parts: list[str] = []
            for msg in messages:
                role = msg.get("role", "user")
                content = msg.get("content", "")
                if role == "system":
                    parts.append(f"<|system|>\n{content}")
                elif role == "user":
                    parts.append(f"<|user|>\n{content}")
                elif role == "assistant":
                    parts.append(f"<|assistant|>\n{content}")
            parts.append("<|assistant|>\n")
            return "\n".join(parts)

        if self._model_name_hint == "phi3":
            parts: list[str] = []
            for msg in messages:
                role = msg.get("role", "user")
                content = msg.get("content", "")
                if role == "system":
                    parts.append(f"<|system|>\n{content}<|end|>")
                elif role == "user":
                    parts.append(f"<|user|>\n{content}<|end|>")
                elif role == "assistant":
                    parts.append(f"<|assistant|>\n{content}<|end|>")
            parts.append("<|assistant|>\n")
            return "\n".join(parts)

        if self._model_name_hint in ("chatml", "qwen3"):
            parts = [
                f"<|im_start|>{m.get('role', 'user')}\n{m.get('content', '')}<|im_end|>"
                for m in messages
            ]
            # Qwen3 answers straight away unless it has chosen to think.
            opener = "<|im_start|>assistant\n"
            parts.append(opener + (NO_THOUGHT if self._model_name_hint == "qwen3" else ""))
            return "\n".join(parts)

        return None

    @staticmethod
    def _read_call(call: str) -> str | None:
        """'<tool_call>{"name": "volume_set", "arguments": {"level": 40}}</tool_call>'
        -> "volume_set 40". Several calls come back one per line, in order."""
        lines = []
        for block in call.split("</tool_call>"):
            body = block.strip().removeprefix("<tool_call>").strip()
            if not body:
                continue
            try:
                parsed = json.loads(body)
            except json.JSONDecodeError:
                return None
            args = [str(v) for v in (parsed.get("arguments") or {}).values()]
            line = " ".join([str(parsed.get("name", "")), *args]).strip()
            if line:
                lines.append(line)
        return "\n".join(lines) or None

    def _tokens(self, messages: list[dict[str, str]]) -> int:
        prompt = self._format_chat_prompt(messages)
        if prompt is None:
            prompt = "\n".join(m.get("content", "") for m in messages)
        return len(self._llm.tokenize(prompt.encode("utf-8"), add_bos=False, special=True))

    def _fit(self, messages: list[dict[str, str]], max_tokens: int) -> list[dict[str, str]]:
        """Drop the oldest turns of the conversation until the prompt fits the
        context with room for the reply. The system message, the notes and
        the current message always stay."""
        budget = self._n_ctx - max_tokens - CONTEXT_MARGIN
        fitted = list(messages)
        dropped = 0
        # The notes and what was just said always stay.
        while len(fitted) > 2 and not is_notes(fitted[1]) and self._tokens(fitted) > budget:
            del fitted[1]
            dropped += 1
            # The conversation still starts with the user.
            while len(fitted) > 2 and fitted[1].get("role") == "assistant":
                del fitted[1]
                dropped += 1
        if dropped:
            print(f"[engine] Context: {dropped} oldest turn(s) left out to fit", flush=True)
        # Still too long (a long search result under a long tool list): the
        # longest message after the system one loses its middle, keeping
        # how it starts and the instruction it ends with.
        for _ in range(4):
            over = self._tokens(fitted) - budget
            if over <= 0 or len(fitted) < 2:
                break
            longest = max(range(1, len(fitted)), key=lambda i: len(fitted[i].get("content", "")))
            content = fitted[longest].get("content", "")
            keep = max(0, len(content) - over * 4 - 200)
            head, tail = (
                content[: keep * 2 // 3],
                content[len(content) - keep // 3 :] if keep >= 3 else "",
            )
            fitted[longest] = {**fitted[longest], "content": f"{head} … {tail}"}
            print(
                f"[engine] Context: a message cut by {len(content) - keep} characters to fit",
                flush=True,
            )
        return fitted

    def _get_stop_tokens(self) -> list[str]:
        """Return model-specific stop tokens to prevent runaway generation."""
        if self._model_name_hint == "tinyllama":
            return ["<|user|>", "<|system|>", "<|assistant|>", "</s>"]
        if self._model_name_hint == "phi3":
            return [
                "<|end|>",
                "<|user|>",
                "<|system|>",
                "<|assistant|>",
                "<|endoftext|>",
                "</s>",
            ]
        if self._model_name_hint in ("chatml", "qwen3"):
            return ["<|im_end|>", "<|im_start|>", "<|endoftext|>"]
        return []

    def _post_process(self, text: str) -> str:
        """Aggressively clean generation: cut stops, split separators, truncate."""
        if not text:
            return ""

        # 1. Cut at first stop token
        for stop in self._get_stop_tokens():
            if stop in text:
                text = text[: text.index(stop)]

        # A leading newline would make the "first line" below empty.
        text = text.lstrip()

        # 2. Split on structural separators and keep only the first segment
        for sep in ["===", "---", "***", "___"]:
            if sep in text:
                text = text.split(sep, 1)[0]

        # A list is one sentence; other lines become sentences.
        listing = any(LIST_ITEM.match(line) for line in text.split("\n"))
        text = joined_list(text)
        lines = [line.strip() for line in text.split("\n")]
        text = " ".join(
            line if re.search(rf"[.!?:;,{OTHER_ENDS}،、，]$", line) else line + "."
            for line in lines
            if line
        )

        # 3. Strip markdown artifacts (bullets, numbering, headers, links, code)
        text = re.sub(r"^[-*•]\s+", "", text, flags=re.MULTILINE)
        text = re.sub(r"^\d+\.\s+", "", text, flags=re.MULTILINE)
        text = re.sub(r"^#+\s+", "", text, flags=re.MULTILINE)
        text = re.sub(r"\[.*?\]\(.*?\)", "", text)
        # Code marks go, what's in them stays: dropping the whole span left
        # a gap in the sentence where a command was named.
        text = re.sub(r"`([^`]*)`", r"\1", text)

        # 4. Clean whitespace
        text = re.sub(r"\s+", " ", text).strip()

        # 5. Narration about MAVIS keeps only what she says:
        # 'Mavis says: "..."' → '...'
        # Only when the reply opens with her name, so "I'm Mavis, and the
        # song is "Sunbeam"" keeps all of it.
        narrated = re.match(r"mavis\b[^\"“]*[\"“](.+?)[\"”]", text, flags=re.IGNORECASE)
        if narrated:
            text = narrated.group(1).strip()

        # Working-memory labels the model copied: "[mavis] You are looking at…"
        text = re.sub(r"^\[(?:mavis|user|[a-z_]+)\]\s*", "", text, flags=re.IGNORECASE)

        # 6. Truncate to the first few sentences (a list's items aren't
        # sentences: "(46.2-3). 2." cut a list after its first item).
        sentences = [
            s
            for s in re.split(
                r"(?:(?<=[.!?])|(?<=[.!?][\"'”’)\]]))\s+(?=[A-Z\"“])|(?<=[।॥؟])\s+|(?<=[。！？])\s*",
                text,
            )
            if s
        ]

        def joined(kept: list[str]) -> str:
            # Chinese and Japanese put no space between sentences.
            return "".join(
                s if i == 0 or kept[i - 1][-1:] in "。！？" else " " + s for i, s in enumerate(kept)
            )

        text = joined(sentences[:MAX_SENTENCES])

        # 7. Hard cap, ending at a sentence boundary if possible
        limit = LIST_CHARS if listing else MAX_CHARS
        if len(text) > limit:
            match = re.search(rf".{{1,{limit}}}[.!?{OTHER_ENDS}]", text)
            text = match.group(0) if match else text[:limit]

        return text.strip()

    def generate(
        self,
        prompt: str,
        max_tokens: int = 256,
        temperature: float = 0.7,
        stop: list[str] | None = None,
    ) -> dict[str, Any]:
        self.load_model()
        return self._run(
            prompt,
            max_tokens=max_tokens,
            temperature=temperature,
            stop=stop or [],
        )

    def _run(self, prompt: str, steady: tuple[str, ...] = (), **settings):
        """The model on a prompt, from a saved state where that saves work."""
        if self._halt():
            raise Cancelled
        self._states.prime(self._llm, prompt, self._shared, steady)
        return self._llm(prompt=prompt, **settings)

    def _share(self, messages: list[dict[str, str]]) -> None:
        """What this request's prompts start with, and the next request's
        will too: the system message and the conversation, up to the notes
        (which change every time) or, without notes, what was just said."""
        cut = next((i for i, m in enumerate(messages) if is_notes(m)), len(messages) - 1)
        self._shared = self._start(messages[:cut]) if cut > 0 else ""

    @staticmethod
    def _reply_complete(text: str) -> bool:
        """
        True once generation has produced everything _post_process keeps.

        _post_process keeps the first line, at most MAX_SENTENCES sentences
        and at most MAX_CHARS characters. Everything generated past that point was
        thrown away — with max_tokens=256 that could be most of the wait.
        Stopping here gives the same reply,
        sooner. Mirrors _post_process's own rules, so it never stops before
        something that would have been kept.
        """
        t = text.lstrip()
        # A tool call runs to its closing tag, which the grammar ends on.
        if not t or t.startswith("<"):
            return False
        if any(sep in t for sep in ("===", "---", "***", "___")):
            return True
        # A list runs to its end (said whole, up to LIST_CHARS).
        if any(LIST_ITEM.match(line) for line in t.split("\n")[1:]):
            return len(t) > LIST_CHARS + 20
        if len(t) > MAX_CHARS + 20:
            return True
        # A sentence boundary is punctuation followed by whitespace — the
        # same rule _post_process splits on, so "3.5" or a trailing "." at
        # the very end (not yet followed by anything) don't count.
        # A line break ends a sentence too, as _post_process joins lines.
        ends = re.findall(r"[.!?]+[\"'”’)\]]*\s(?=[A-Z\"“])|[^.!?\s](?=[ \t]*\n\s*\S)", t)
        return len(ends) >= MAX_SENTENCES

    def _stream(self, chunks, get_text, early: bool = True) -> tuple[str, str, int, float | None]:
        """Consume a streaming completion, stopping as soon as the reply is
        complete; with `early` off, to the end (notes, not speech)."""
        started = time.perf_counter()
        first_token_at: float | None = None
        text = ""
        finish_reason = ""
        tokens = 0
        for chunk in chunks:
            if self._halt():
                raise Cancelled
            choice = chunk.get("choices", [{}])[0]
            piece = get_text(choice) or ""
            if piece and first_token_at is None:
                first_token_at = time.perf_counter() - started
            text += piece
            tokens += 1
            finish_reason = choice.get("finish_reason") or finish_reason
            if early and self._reply_complete(text):
                finish_reason = "complete"
                break
        return text, finish_reason, tokens, first_token_at

    def _grammar(self, text: str):
        """Compiled once per grammar text; the action lists rarely change.
        A plain reply gets none: a grammar checks every one of Qwen's
        150,000 tokens at each step, which slowed every spoken reply. The
        reply's stops (in _complete) keep calls and thinking out instead."""
        from llama_cpp import LlamaGrammar

        if text == REPLY_GRAMMAR:
            return None
        compiled = getattr(self, "_grammars", None)
        if compiled is None:
            compiled = self._grammars = {}
        if text not in compiled:
            if len(compiled) > 16:
                compiled.clear()
            compiled[text] = LlamaGrammar.from_string(text, verbose=False)
        return compiled[text]

    def _complete(
        self, prompt: str, max_tokens: int, temperature: float, extra: dict, early: bool
    ) -> tuple[str, str, int, float | None]:
        # Words only: a call or a thought starting ends the reply there.
        words_only = extra.get("grammar") is None
        chunks = self._run(
            prompt,
            max_tokens=max_tokens,
            temperature=temperature,
            repeat_penalty=REPEAT_PENALTY,
            stop=[*self._get_stop_tokens(), *(REPLY_STOPS if words_only else [])],
            stream=True,
            **self._sampling("answer"),
            **extra,
        )
        done = self._stream(chunks, lambda c: c.get("text", ""), early=early)
        if words_only and not done[0].strip() and done[2] <= 3:
            # It went straight for a call: words are held to, the slow way.
            from llama_cpp import LlamaGrammar

            grammar = LlamaGrammar.from_string(REPLY_GRAMMAR, verbose=False)
            return self._complete(prompt, max_tokens, temperature, {"grammar": grammar}, early)
        return done

    def _sampling(self, mode: str) -> dict[str, Any]:
        return QWEN3_SAMPLING[mode] if self._model_name_hint == "qwen3" else {}

    def _think_through(self, prompt: str, budget: int = THINK_TOKENS) -> tuple[str, str]:
        """Let the model think before answering. Returns the prompt with the
        thought in place, ready for the answer, and the thought."""
        before = prompt.removesuffix(NO_THOUGHT) + THINK_OPEN
        started = time.perf_counter()
        chunks = self._run(
            before,
            max_tokens=budget,
            temperature=THINK_TEMPERATURE,
            repeat_penalty=REPEAT_PENALTY,
            stop=["</think>", *self._get_stop_tokens()],
            stream=True,
            **self._sampling("think"),
        )
        thought, finish, tokens, _ = self._stream(chunks, lambda c: c.get("text", ""), early=False)
        thought = thought.strip()
        print(
            f"[engine] Thought: {tokens} tokens in {time.perf_counter() - started:.2f}s"
            f"{' (cut short)' if finish == 'length' else ''}: {thought[:400]!r}",
            flush=True,
        )
        if finish == "length":
            thought += WRAP_UP
        return before + thought + "\n" + THINK_CLOSE, thought

    def _one_word(self, check: tuple[list[dict[str, str]], int], grammar: str, label: str) -> str:
        """A one-word answer to a check. Its system message and examples
        never change: saved once, only the question is read."""
        messages, fixed = check
        prompt = self._format_chat_prompt(messages)
        started = time.perf_counter()
        shared, self._shared = self._shared, ""
        try:
            out = self._run(
                prompt,
                steady=(self._start(messages[:fixed]),),
                max_tokens=4,
                temperature=0.0,
                stop=self._get_stop_tokens(),
                grammar=self._grammar(grammar),
            )
        finally:
            self._shared = shared
        word = out["choices"][0]["text"].strip()
        print(f"[engine] {label}: {word} in {time.perf_counter() - started:.2f}s", flush=True)
        return word

    @staticmethod
    def _said_last(messages: list[dict[str, str]]) -> str:
        """MAVIS's last reply before what was just said."""
        return next(
            (str(m["content"]) for m in reversed(messages[:-1]) if m["role"] == "assistant"), ""
        )

    def _agreed(self, messages: list[dict[str, str]], question: str) -> str:
        """yes, no or other: what the last message says to MAVIS's question."""
        if not question.strip():
            asked = self._said_last(messages)
            question = f'"{asked.strip()}"' if asked.strip() else "a yes-or-no question"
        said = messages[-1]["content"].strip()
        answer = self._one_word(agreed_messages(question.strip(), said), AGREED_GRAMMAR, "Answer")
        if answer == "no":
            return "no"
        other = self._one_word(
            agreed_messages(question.strip(), said, refused=True),
            REFUSED_GRAMMAR,
            "Agree or refuse",
        )
        if other == "refuse":
            return "no"
        return "yes" if answer == "yes" and other == "agree" else "other"

    def _wants(self, messages: list[dict[str, str]]) -> str:
        """do, tell or chat: whether they want an action, an answer, or talk."""
        check = wants_messages(messages[-1]["content"].strip(), self._said_last(messages))
        return self._one_word(check, WANTS_GRAMMAR, "Wants")

    def _source(self, messages: list[dict[str, str]]) -> str:
        """facts, computer or online: where a question's answer is."""
        check = source_messages(messages[-1]["content"].strip(), self._said_last(messages))
        return self._one_word(check, SOURCE_GRAMMAR, "Source")

    def _pick_for(self, grammar: str, messages: list[dict[str, str]], asked: bool) -> str | None:
        """The grammar of the quick pick, or None when the facts answer
        the question (then it's answered in words). A question is never
        forced into an action: it may pick "answer" instead."""
        if not asked:
            return calls_only(grammar)
        source = self._source(messages)
        if source == "facts":
            return None
        if source == "online":
            return calls_only(only_calls(grammar, {"look_up_online"}))
        # Storing a fact or a name never answers a question.
        return with_answer(only_calls(grammar, {"look_up_online", *TOLD}, keep=False))

    def _decide(self, messages: list[dict[str, str]], answering: bool) -> str | None:
        """words, function or think: how the model will handle the request."""
        question, grammar = decide_prompt(self._think, answering)
        prompt = self._format_chat_prompt([*messages, {"role": "user", "content": question}])
        started = time.perf_counter()
        out = self._run(
            prompt,
            # The grammar ends it after one word; a word can take several tokens.
            max_tokens=8,
            temperature=0.0,
            stop=self._get_stop_tokens(),
            grammar=self._grammar(grammar),
        )
        decision = out["choices"][0]["text"].strip()
        print(f"[engine] Decided: {decision} in {time.perf_counter() - started:.2f}s", flush=True)
        return decision if decision in ("words", "function", "think") else None

    def chat(self, *args, halt=None, **kwargs) -> dict[str, Any]:
        """As _chat; `halt` is checked as it works, and once it's true the
        work stops and the result says it was cancelled."""
        return self._halting(halt, self._chat, *args, **kwargs)

    def work(self, *args, halt=None, **kwargs) -> dict[str, Any]:
        """As _work, stopped the same way."""
        return self._halting(halt, self._work, *args, **kwargs)

    def _halting(self, halt, run, *args, **kwargs) -> dict[str, Any]:
        self._halt = halt or (lambda: False)
        try:
            return run(*args, **kwargs)
        except Cancelled:
            print("[engine] Cancelled", flush=True)
            return {"cancelled": True, "action": None, "call": "", "choices": [{}]}
        finally:
            self._halt = lambda: False

    def _chat(
        self,
        messages: list[dict[str, str]],
        max_tokens: int = 256,
        temperature: float = 0.7,
        grammar: str | None = None,
        raw: bool = False,
        decide: bool = False,
        answering: str = "",
        hand_over: bool = False,
    ) -> dict[str, Any]:
        """A reply, or a tool call. A call comes back as "action" (the
        action's name and argument, as the core reads them) and "call" (as
        the model wrote it). `raw` keeps the text whole, for notes rather
        than speech. With `decide` (functions on offer), a model that
        decides first replies in words straight away, or thinks it through
        and then replies or calls. `answering`: the yes-or-no question that is
        open ("whether you should close X, since..."), if any.
        With `hand_over` (this is the built-in model), what needs thinking,
        a command or a look-up comes back as {"hand_over": "think" or
        "function", "grammar": what the answer may be} for the work model,
        instead of being thought through."""
        self.load_model()
        started = time.perf_counter()
        deciding = decide and self.decides
        messages = with_sum(messages)
        messages = self._fit(messages, max_tokens + (THINK_TOKENS if deciding else 0))
        self._share(messages)

        manual_prompt = self._format_chat_prompt(messages)
        if manual_prompt is not None:
            # The whole prompt is ~70 lines a turn; only when asked for.
            if os.environ.get("MAVIS_PROMPT_DEBUG") == "1":
                print(f"[engine] Prompt ({self._model_name_hint}):\n{manual_prompt}\n")
            if answering and deciding and grammar:
                answer = self._agreed(messages, answering)
                if answer in ("yes", "no"):
                    return self._answered(answer == "yes", started)
                # Not a yes or no: it mustn't be taken for a yes. The work
                # model thinks it through; the built-in one picked closing
                # something else for "No, leave it."
                grammar = without_confirm(grammar)
                answering = ""
                if hand_over:
                    return {"hand_over": "think", "grammar": grammar}
            # What they want comes first, and settles most of it: talk is
            # answered at once; something to do or a question goes to the
            # quick pick, which tells a named action from a look-up. Deciding
            # first took "open the file manager" for words and thought
            # "thank you" and "what's my battery at?" through, for seconds.
            # Notes (outcomes to tell) still decide.
            wants = ""
            if deciding and grammar and self._think and not answering and not note(messages):
                wants = self._wants(messages)
                decision = "words" if wants == "chat" else "function"
            else:
                decision = self._decide(messages, bool(answering)) if deciding else None
            if decision == "words":
                grammar = REPLY_GRAMMAR
            elif decision == "think" and hand_over:
                return {"hand_over": "think", "grammar": grammar}
            elif decision == "think" and self._think:
                # Sums and plans: thought through, then a reply or a call.
                manual_prompt, _ = self._think_through(manual_prompt, self.think_budget["think"])
            elif decision == "function" and grammar:
                # A named action is picked straight away; a command or a
                # look-up is thought through first. With the system's state
                # in the facts, checks found the quick picks as right as
                # thought-through ones, in under a second instead of 2-5.
                # After thinking, a reply is allowed again: a forced call
                # once acted on an answer it had already worked out.
                if not self._think:
                    grammar = calls_only(grammar)
                else:
                    # Asked whether it wants an action at all, an answer, or
                    # was just talk. Talk is answered here.
                    wants = wants or ("do" if note(messages) else self._wants(messages))
                    if wants == "chat":
                        reply = self._complete(
                            manual_prompt,
                            max_tokens,
                            temperature,
                            {"grammar": self._grammar(REPLY_GRAMMAR)},
                            early=True,
                        )
                        return self._result(reply, started)
                    # Something to do or a question: the calls are picked
                    # straight away, one for each part of the request. A
                    # question may pick "answer" instead, so it's never
                    # forced into an action; left free to reply, the
                    # built-in model made up what it hadn't looked up.
                    asked = wants == "tell"
                    pick = self._pick_for(grammar, messages, asked)
                    if pick is None:
                        reply = self._complete(
                            manual_prompt,
                            max_tokens,
                            temperature,
                            {"grammar": self._grammar(REPLY_GRAMMAR)},
                            early=True,
                        )
                        return self._result(reply, started)
                    quick = self._complete(
                        manual_prompt,
                        max_tokens,
                        temperature,
                        {"grammar": self._grammar(pick)},
                        early=False,
                    )
                    names = re.findall(r'"name": "(\w+)"', quick[0])
                    quick_only = bool(names) and not any(n in THINK_FIRST for n in names)
                    look_ups = bool(names) and all(
                        n in THINK_FIRST and n not in COMMANDS for n in names
                    )
                    if "answer" in names or (asked and quick_only):
                        # Nothing to do, or something that changes things
                        # picked for a question: answered in words.
                        reply = self._complete(
                            manual_prompt,
                            max_tokens,
                            temperature,
                            {"grammar": self._grammar(REPLY_GRAMMAR)},
                            early=True,
                        )
                        return self._result(reply, started)
                    # Named actions are used as picked, and so are look-ups
                    # for a question, and checked ones for something to do;
                    # a command is thought through.
                    checked = bool(names) and all(n in QUICK_DO for n in names)
                    if quick_only or (asked and look_ups) or checked:
                        return self._result(quick, started)
                    # Commands are kept as picked: the core runs small jobs
                    # (logs, look-ups, updates, installs) from the quick
                    # model, and asks the work model for anything bigger.
                    if (
                        hand_over
                        and "run_command" in names
                        and all(n == "run_command" or n not in THINK_FIRST for n in names)
                    ):
                        result = self._result(quick, started)
                        result["quick_command"] = True
                        return result
                    # Wanting words ("tell me a joke") may end in words.
                    kind = "function" if wants == "do" else "think"
                    if hand_over:
                        return {"hand_over": kind, "grammar": grammar}
                    manual_prompt, _ = self._think_through(
                        manual_prompt, self.think_budget["function"]
                    )
                    if kind == "function":
                        grammar = after_thinking(grammar, messages)
            extra = {"grammar": self._grammar(grammar)} if grammar else {}
            raw_text, finish_reason, tokens, ttft = self._complete(
                manual_prompt, max_tokens, temperature, extra, early=not raw
            )
        else:
            extra = {"grammar": self._grammar(grammar)} if grammar else {}
            # Native path — llama.cpp uses the GGUF's own chat template.
            chunks = self._llm.create_chat_completion(
                messages=messages,
                max_tokens=max_tokens,
                temperature=temperature,
                repeat_penalty=REPEAT_PENALTY,
                stream=True,
                **extra,
            )
            raw_text, finish_reason, tokens, ttft = self._stream(
                chunks, lambda c: c.get("delta", {}).get("content", ""), early=not raw
            )

        return self._result((raw_text, finish_reason, tokens, ttft), started, raw)

    def _work(
        self,
        messages: list[dict[str, str]],
        grammar: str,
        kind: str,
        max_tokens: int = 256,
        temperature: float = 0.3,
    ) -> dict[str, Any]:
        """A job the built-in model handed over: thought through, then a reply
        or a call (or, for something to do, a call)."""
        self.load_model()
        started = time.perf_counter()
        messages = self._fit(messages, max_tokens + THINK_TOKENS)
        self._share(messages)
        prompt = self._format_chat_prompt(messages)
        if prompt is None:
            return self._chat(messages, max_tokens, temperature, grammar)
        if self._think:
            prompt, _ = self._think_through(prompt, self.think_budget.get(kind, THINK_TOKENS))
        if kind == "function":
            grammar = after_thinking(grammar, messages)
        completion = self._complete(
            prompt, max_tokens, temperature, {"grammar": self._grammar(grammar)}, early=True
        )
        return self._result(completion, started)

    def _result(
        self, completion: tuple[str, str, int, float | None], started: float, raw: bool = False
    ) -> dict[str, Any]:
        """A finished completion as chat() returns it: a reply, or a call."""
        raw_text, finish_reason, tokens, ttft = completion
        elapsed = time.perf_counter() - started
        # The one number that says where a slow reply went: time to first
        # token is prompt processing, the rest is generation.
        print(
            f"[engine] Reply: {tokens} tokens in {elapsed:.2f}s "
            f"(first token {ttft if ttft is not None else elapsed:.2f}s, finish={finish_reason})",
            flush=True,
        )

        action, call, unreadable = None, "", False
        if raw_text.strip().startswith("<"):
            call = raw_text.strip()
            action = self._read_call(call)
            # A call that can't be read is never spoken.
            if action is None:
                print(f"[engine] Unreadable tool call: {call[:120]!r}", flush=True)
                call, unreadable = "", True
        if raw:
            for stop in self._get_stop_tokens():
                raw_text = raw_text.split(stop, 1)[0]
            text = raw_text.strip()
        else:
            text = "" if action or unreadable else self._post_process(raw_text)

        return {
            "action": action,
            "call": call,
            "choices": [
                {
                    "message": {"content": text, "role": "assistant"},
                    "finish_reason": finish_reason,
                }
            ],
            "usage": {"completion_tokens": tokens, "elapsed_s": round(elapsed, 3)},
        }

    def _answered(self, yes: bool, started: float) -> dict[str, Any]:
        """Yes or no to MAVIS's question, as the call the model would make."""
        name = "confirm" if yes else "cancel"
        call = f'<tool_call>\n{{"name": "{name}", "arguments": {{}}}}\n</tool_call>'
        return self._result((call, "stop", 0, None), started)