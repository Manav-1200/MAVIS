# mavis_worker/src/mavis/inference/states.py
"""Saved model states, for models that can't keep part of a prompt.

A hybrid model (Qwen3.5) can't cut its memory back to a shared start, so
llama.cpp read the whole prompt again every time. Here its state is saved
at the end of what never changes (the system message, each check's worked
examples) and at the end of the conversation so far, and put back before
each prompt that begins the same way. Only what's new is read. Other
models keep one prompt's start by themselves, but the checks and the reply
start differently, so they're helped the same way, within a memory limit.
"""

import ctypes
import os

# What never changes (the system message, the checks), kept for the session.
KEPT_STEADY = 8
# The conversation so far: the last few, newest kept.
KEPT_RECENT = 3
SYSTEM_END = "<|im_end|>\n"
# Most memory all saved states may take: a transformer's state is its whole
# context memory, far bigger than a hybrid model's.
STATE_BYTES = 1024**3


class Saved:
    def __init__(self, tokens: list[int], data: bytes):
        self.tokens = tokens
        self.data = data


class PromptStates:
    def __init__(self) -> None:
        self.steady: list[Saved] = []
        self.recent: list[Saved] = []
        # MAVIS_KEEP_STATES=0 turns this off, to rule it out.
        self.enabled = os.environ.get("MAVIS_KEEP_STATES", "1").lower() not in ("0", "off")

    @property
    def saved(self) -> list[Saved]:
        return self.steady + self.recent

    @staticmethod
    def needed(llm) -> bool:
        """Any model: a hybrid one can't keep part of a prompt at all, and
        others keep only the last prompt's start."""
        return llm is not None

    def clear(self) -> None:
        self.steady.clear()
        self.recent.clear()

    def has(self, llm, start: str) -> bool:
        """Whether a state for this start is saved already."""
        tokens = list(llm.tokenize(start.encode("utf-8"), add_bos=False, special=True))
        return any(s.tokens == tokens for s in self.saved)

    def prime(self, llm, prompt: str, shared: str = "", steady: tuple[str, ...] = ()) -> None:
        """Put the model in a state the prompt continues: its own if that
        fits, else the longest saved one. On the way, save the system
        message's end and each `steady` start (kept), and `shared`, the
        conversation so far. Best effort: on any failure llama.cpp just
        reads the whole prompt."""
        if not self.enabled or not self.needed(llm):
            return
        try:
            self._prime(llm, prompt, shared, steady)
        except (RuntimeError, ValueError, OSError, AttributeError) as exc:
            print(f"[engine] Saved states off for this model: {exc}", flush=True)
            self.clear()
            self.enabled = False
            llm.reset()

    def _prime(self, llm, prompt: str, shared: str, steady: tuple[str, ...]) -> None:
        def tokenize(text: str) -> list[int]:
            return list(llm.tokenize(text.encode("utf-8"), add_bos=False, special=True))

        tokens = tokenize(prompt)

        def mark(start: str) -> int:
            if not start or not prompt.startswith(start):
                return 0
            head = tokenize(start)
            # A boundary the tokenizer split differently is no start of it.
            return len(head) if 0 < len(head) <= len(tokens) and tokens[: len(head)] == head else 0

        cut = prompt.find(SYSTEM_END)
        # Where to save, and whether what ends there never changes.
        marks: dict[int, bool] = {}
        for start in (prompt[: cut + len(SYSTEM_END)] if cut >= 0 else "", *steady):
            at = mark(start)
            if at:
                marks[at] = True
        at = mark(shared)
        if at and at not in marks:
            marks[at] = False

        have = llm.n_tokens
        own = 0 < have <= len(tokens) and list(llm.input_ids[:have]) == tokens[:have]
        best = max(
            (
                s
                for s in self.saved
                if len(s.tokens) <= len(tokens) and tokens[: len(s.tokens)] == s.tokens
            ),
            key=lambda s: len(s.tokens),
            default=None,
        )
        if own and (best is None or have >= len(best.tokens)):
            at = have
        elif best is not None:
            self._restore(llm, best)
            at = len(best.tokens)
        else:
            llm.reset()
            at = 0
        for end in sorted(marks):
            if end <= at:
                continue
            llm.eval(tokens[at:end])
            at = end
            self._save(llm, tokens[:end], keep=marks[end])

    def _save(self, llm, tokens: list[int], keep: bool) -> None:
        import llama_cpp

        if any(s.tokens == tokens for s in self.saved):
            return
        ctx = llm._ctx.ctx
        size = llama_cpp.llama_state_get_size(ctx)
        buffer = (ctypes.c_uint8 * int(size))()
        written = llama_cpp.llama_state_get_data(ctx, buffer, size)
        if int(written) > int(size):
            raise RuntimeError("the model's state didn't fit its buffer")
        entry = Saved(tokens, bytes(buffer)[: int(written)])
        kept, most = (self.steady, KEPT_STEADY) if keep else (self.recent, KEPT_RECENT)
        kept.append(entry)
        while len(kept) > most:
            del kept[0]
        # Over the limit, the oldest conversation goes first, then the rest.
        while sum(len(s.data) for s in self.saved) > STATE_BYTES and (self.recent or self.steady):
            del (self.recent or self.steady)[0]

    @staticmethod
    def _restore(llm, saved: Saved) -> None:
        import llama_cpp

        buffer = (ctypes.c_uint8 * len(saved.data)).from_buffer_copy(saved.data)
        if llama_cpp.llama_state_set_data(llm._ctx.ctx, buffer, len(saved.data)) != len(saved.data):
            raise RuntimeError("the model's saved state couldn't be put back")
        n = len(saved.tokens)
        llm.input_ids[:n] = saved.tokens
        llm.n_tokens = n
        # What's sampled next must come from a fresh evaluation.
        llm._requires_eval = True
