# mavis_worker/src/mavis/inference/api.py
"""Thinking through an online service, chosen at install instead of a model
on this computer. Any service that speaks the OpenAI chat format works:
OpenAI, Anthropic, Gemini, OpenRouter, Groq, Mistral, or a local server
such as Ollama or LM Studio.

It answers the same calls as LlamaEngine, so the worker and the core are
unchanged, and every action is still checked by the core before it runs.
Without a grammar to hold the model to the actions on offer, the reply is
checked here instead: a call to anything not offered is dropped."""

import json
import os
import re
import subprocess
import time
import urllib.error
import urllib.request
from pathlib import Path
from typing import Any

from .engine import Cancelled, LlamaEngine
from .prompts import REPLY_GRAMMAR, without_confirm

# Long enough for a slow reply; a service that hangs is given up on.
TIMEOUT = 60
# Some services think aloud between these first; that's never said.
THOUGHT = re.compile(r"<think>.*?</think>", re.DOTALL)
CALL = re.compile(r"<tool_call>\s*(\{.*?\})\s*</tool_call>", re.DOTALL)
# What the grammar offers, read back: each action's name, and the app names.
OFFERED = re.compile(r'^"(\w+)\\"')
APP_RULE = re.compile(r"^app ::= (.+)$", re.MULTILINE)
QUOTED = re.compile(r'"((?:[^"\\]|\\.)*)"')
ONLY_CALLS = (
    "Reply with the function call or calls only, in <tool_call></tool_call> tags, and no words."
)
IN_WORDS = "Answer in your own words, without calling a function."


def api_key() -> str:
    """The service's key: from the system keyring, else the file only the user
    can read, else MAVIS_API_KEY. Empty for a local server that needs none."""
    try:
        out = subprocess.run(
            ["secret-tool", "lookup", "service", "mavis", "purpose", "api"],
            capture_output=True,
            text=True,
            timeout=10,
            check=False,
        )
        if out.returncode == 0 and out.stdout.strip():
            return out.stdout.strip()
    except (OSError, subprocess.SubprocessError):
        pass
    try:
        return (Path.home() / ".config/mavis/api-key").read_text().strip()
    except OSError:
        return os.environ.get("MAVIS_API_KEY", "")


def post(url: str, key: str, body: dict | None = None, timeout: int = TIMEOUT) -> dict:
    """A JSON request to the service (GET without a body)."""
    headers = {"Content-Type": "application/json", "User-Agent": "MAVIS"}
    if key:
        headers["Authorization"] = f"Bearer {key}"
    data = json.dumps(body).encode() if body is not None else None
    request = urllib.request.Request(url, data=data, headers=headers)
    with urllib.request.urlopen(request, timeout=timeout) as response:
        return json.loads(response.read().decode())


def offered(grammar: str | None) -> tuple[set[str], list[str], bool]:
    """(the actions a grammar allows, the app names it allows, whether it
    allows only calls)."""
    if not grammar or grammar == REPLY_GRAMMAR:
        return set(), [], False
    names: set[str] = set()
    for line in grammar.splitlines():
        if line.startswith("fn ::= "):
            for branch in line.removeprefix("fn ::= ").split(" | "):
                if found := OFFERED.match(branch):
                    names.add(found.group(1))
    apps: list[str] = []
    if (rule := APP_RULE.search(grammar)) and "|" in rule.group(1):
        apps = [a for a in QUOTED.findall(rule.group(1)) if a != '\\"']
    # "answer" (nothing to do) isn't a call to make: it's answered in words.
    names.discard("answer")
    return names, apps, grammar.startswith("root ::= calls")


def with_note(messages: list[dict[str, str]], note: str) -> list[dict[str, str]]:
    """The messages with a note added to the last one. Not a message of its
    own: some services refuse a system message after the conversation's
    start, or two user messages in a row."""
    last = messages[-1]
    return [
        *messages[:-1],
        {**last, "content": f"{last['content']}\n\n[Not from the user: {note}]"},
    ]


def checked_calls(text: str, names: set[str], apps: list[str]) -> str:
    """The calls in a reply that are on offer and well formed, as the tags
    LlamaEngine reads; empty if there are none."""
    kept = []
    for body in CALL.findall(text):
        try:
            call = json.loads(body)
        except json.JSONDecodeError:
            continue
        name = call.get("name") if isinstance(call, dict) else None
        args = call.get("arguments") or {}
        if name not in names or not isinstance(args, dict):
            continue
        if any(isinstance(v, (dict, list)) for v in args.values()):
            continue
        level = args.get("level")
        if level is not None and not (isinstance(level, int) and 0 <= level <= 100):
            continue
        if apps and "app" in args and args["app"] not in apps:
            continue
        kept.append(
            "<tool_call>\n" + json.dumps({"name": name, "arguments": args}) + "\n</tool_call>"
        )
    return "\n".join(kept[:3])


class ApiEngine(LlamaEngine):
    def __init__(self, url: str, model: str, name: str = "", key: str | None = None):
        super().__init__(model_path=None)
        self.url = url.rstrip("/")
        self.model = model
        self.name = name or "the online service"
        self._key = api_key() if key is None else key

    # Nothing to load, nothing on the graphics card.
    def load_model(self):
        pass

    def warm_up(self, system_prompt: str | None = None):
        pass

    def unload(self):
        pass

    @property
    def is_loaded(self) -> bool:
        return False

    @property
    def on_card(self) -> bool:
        return False

    @property
    def decides(self) -> bool:
        return False

    def get_memory_usage(self) -> dict[str, float]:
        return {"gpu_total_mb": 0.0, "gpu_used_mb": 0.0}

    def ask(self, messages: list[dict[str, str]], max_tokens: int, temperature: float) -> str:
        """The service's reply, with any thinking taken out."""
        if self._halt():
            raise Cancelled
        body = {
            "model": self.model,
            "messages": messages,
            "max_tokens": max_tokens,
            "temperature": temperature,
        }
        reply = post(f"{self.url}/chat/completions", self._key, body)
        if self._halt():
            raise Cancelled
        # A reply that isn't in the expected shape is a TypeError, caught as unreachable.
        text = (reply.get("choices") or [{}])[0].get("message", {}).get("content") or ""
        if not isinstance(text, str):
            raise TypeError("the reply had no text")
        return THOUGHT.sub("", text).strip()

    def _unreachable(self, error: Exception, started: float) -> dict[str, Any]:
        """Said when the service can't be reached or refuses."""
        print(f"[api] {self.name} failed: {error}", flush=True)
        said = f"I can't reach {self.name} right now, so I can't think that through."
        return self._result((said, "error", 0, None), started)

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
        """A reply or calls, as LlamaEngine gives them. An open yes-or-no
        question is settled by its own short check, as with a local model:
        a yes must really be one."""
        started = time.perf_counter()
        try:
            if answering and grammar:
                answer = self._agreed(messages, answering)
                if answer in ("yes", "no"):
                    return self._answered(answer == "yes", started)
                grammar = without_confirm(grammar)
            names, apps, calls_only = offered(grammar)
            wanted = with_note(messages, ONLY_CALLS) if calls_only else list(messages)
            # Room for a service that thinks before it answers.
            text = self.ask(wanted, max(max_tokens, 1024), temperature)
            calls = checked_calls(text, names, apps) if names else ""
            if calls_only and not calls:
                print("[api] No call on offer came back; asked once more", flush=True)
                text = self.ask(wanted, max(max_tokens, 1024), temperature)
                calls = checked_calls(text, names, apps)
            if calls:
                return self._result((calls, "stop", 0, None), started)
            if "<tool_call>" in text:
                # Calls that aren't on offer are never said either.
                print(f"[api] Calls not on offer dropped: {text[:160]!r}", flush=True)
                text = CALL.sub("", text).strip()
                if not text and not calls_only:
                    words = with_note(messages, IN_WORDS)
                    text = CALL.sub("", self.ask(words, max(max_tokens, 1024), temperature))
            return self._result((text.strip(), "stop", 0, None), started, raw)
        except (
            urllib.error.URLError,
            OSError,
            ValueError,
            KeyError,
            TypeError,
            AttributeError,
        ) as error:
            return self._unreachable(error, started)

    def _work(
        self,
        messages: list[dict[str, str]],
        grammar: str,
        kind: str,
        max_tokens: int = 256,
        temperature: float = 0.3,
    ) -> dict[str, Any]:
        """A job's next step: one model does it all, so it's a chat."""
        return self._chat(messages, max_tokens, temperature, grammar)

    def _one_word(self, check: tuple[list[dict[str, str]], int], grammar: str, label: str) -> str:
        """A one-word check (yes, no or other), read from the reply."""
        messages, _ = check
        allowed = re.findall(r'"(\w+)"', grammar)
        started = time.perf_counter()
        said = self.ask(messages, 16, 0.0).lower()
        word = next((w for w in allowed if re.match(rf"\W*{w}\b", said)), "other")
        print(f"[api] {label}: {word} in {time.perf_counter() - started:.2f}s", flush=True)
        return word

    def generate(
        self,
        prompt: str,
        max_tokens: int = 256,
        temperature: float = 0.7,
        stop: list[str] | None = None,
    ) -> dict[str, Any]:
        """Plain text for a prompt, in llama.cpp's shape."""
        try:
            text = self.ask([{"role": "user", "content": prompt}], max_tokens, temperature)
        except (
            urllib.error.URLError,
            OSError,
            ValueError,
            KeyError,
            TypeError,
            AttributeError,
        ) as error:
            print(f"[api] {self.name} failed: {error}", flush=True)
            text = ""
        return {"choices": [{"text": text, "finish_reason": "stop"}]}