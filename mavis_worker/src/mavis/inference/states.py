# mavis_worker/src/mavis/inference/states.py
"""Saved model states, for models that can't keep part of a prompt.

A request asks the model two or three times (what they want, where the
answer is, the pick), and each prompt starts the same way: the system
prompt, then the conversation. A transformer keeps the evaluated start and
only reads what's new. A hybrid model (Qwen3.5) can't cut its memory back
to a shared start, so llama.cpp read the whole prompt again every time.
Here its state is saved at the end of the system prompt and at the end of
the conversation so far, and put back before each prompt that begins the
same way.
"""

import ctypes
import os

# The system prompt's state, plus the last few conversations'.
KEPT = 4
SYSTEM_END = "<|im_end|>\n"


class Saved:
    def __init__(self, tokens: list[int], data: bytes):
        self.tokens = tokens
        self.data = data


class PromptStates:
    def __init__(self) -> None:
        self.saved: list[Saved] = []
        # MAVIS_KEEP_STATES=0 turns this off, to rule it out.
        self.enabled = os.environ.get("MAVIS_KEEP_STATES", "1").lower() not in ("0", "off")

    @staticmethod
    def needed(llm) -> bool:
        """Only hybrid and recurrent models need it."""
        return bool(getattr(llm, "_is_hybrid", False) or getattr(llm, "_is_recurrent", False))

    def clear(self) -> None:
        self.saved.clear()

    def prime(self, llm, prompt: str, shared: str = "") -> None:
        """Put the model in a state the prompt continues: its own if that
        fits, else the longest saved one; save the system prompt and
        `shared` (the conversation so far) on the way. Best effort: on any
        failure llama.cpp just reads the whole prompt."""
        if not self.enabled or not self.needed(llm):
            return
        try:
            self._prime(llm, prompt, shared)
        except (RuntimeError, ValueError, OSError, AttributeError) as exc:
            print(f"[engine] Saved states off for this model: {exc}", flush=True)
            self.saved.clear()
            self.enabled = False
            llm.reset()

    def _prime(self, llm, prompt: str, shared: str) -> None:
        def tokenize(text: str) -> list[int]:
            return list(llm.tokenize(text.encode("utf-8"), add_bos=False, special=True))

        tokens = tokenize(prompt)

        def mark(start: str) -> int:
            head = tokenize(start) if start else []
            # A boundary the tokenizer split differently is no start of it.
            return len(head) if 0 < len(head) <= len(tokens) and tokens[: len(head)] == head else 0

        cut = prompt.find(SYSTEM_END)
        system = mark(prompt[: cut + len(SYSTEM_END)]) if cut >= 0 else 0
        marks = {m for m in (system, mark(shared) if prompt.startswith(shared) else 0) if m}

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
            self._save(llm, tokens[:end], system=end == system)

    def _save(self, llm, tokens: list[int], system: bool) -> None:
        import llama_cpp

        ctx = llm._ctx.ctx
        size = llama_cpp.llama_state_get_size(ctx)
        buffer = (ctypes.c_uint8 * int(size))()
        written = llama_cpp.llama_state_get_data(ctx, buffer, size)
        if int(written) > int(size):
            raise RuntimeError("the model's state didn't fit its buffer")
        entry = Saved(tokens, bytes(buffer)[: int(written)])
        self.saved = [s for s in self.saved if s.tokens != tokens]
        # The system prompt's is kept first; the oldest conversation goes.
        if system:
            self.saved.insert(0, entry)
        else:
            self.saved.append(entry)
        while len(self.saved) > KEPT:
            del self.saved[1]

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
