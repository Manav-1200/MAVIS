# mavis_worker/src/mavis/tts/voices.py
"""Piper voices for languages Kokoro doesn't speak, fetched the first time
a language is heard (tens of MB each) and kept in ~/.local/share/
piper-voices. Which voices exist comes from Piper's own list, so none are
named in the code."""

import hashlib
import json
import locale
import threading
import time
import urllib.request
from pathlib import Path

FOLDER = Path("~/.local/share/piper-voices").expanduser()
BASE = "https://huggingface.co/rhasspy/piper-voices/resolve/main/"
# Piper's list of voices, read again when older than this.
LIST_AGE = 30 * 24 * 3600
QUALITY = ("medium", "high", "low", "x_low")

_lock = threading.Lock()
_fetching: dict[str, threading.Event] = {}


def _fetch(url: str, to: Path, md5: str = "") -> None:
    """A file, written beside its name and moved into place once whole."""
    partial = to.with_name(to.name + ".partial")
    request = urllib.request.Request(url, headers={"User-Agent": "MAVIS"})
    with urllib.request.urlopen(request, timeout=60) as response, partial.open("wb") as out:
        while chunk := response.read(1 << 16):
            out.write(chunk)
    if md5 and hashlib.md5(partial.read_bytes()).hexdigest() != md5:
        partial.unlink(missing_ok=True)
        raise OSError(f"{to.name} didn't download whole")
    partial.replace(to)


def _list() -> dict:
    listed = FOLDER / "voices.json"
    if not listed.exists() or time.time() - listed.stat().st_mtime > LIST_AGE:
        FOLDER.mkdir(parents=True, exist_ok=True)
        _fetch(BASE + "voices.json", listed)
    return json.loads(listed.read_text())


def _region() -> str:
    """This computer's region (NP in ne_NP), to prefer its voice."""
    found = locale.getlocale()[0] or ""
    return found.split("_")[1] if "_" in found else ""


def pick(voices: dict, language: str, region: str = "") -> str:
    """The best voice for a language: this region's first, then by quality."""
    fits = [key for key, v in voices.items() if v.get("language", {}).get("family") == language]

    def rank(key: str) -> tuple[int, int, str]:
        v = voices[key]
        here = v.get("language", {}).get("region") == region
        quality = v.get("quality", "")
        return (0 if here else 1, QUALITY.index(quality) if quality in QUALITY else 9, key)

    return min(fits, key=rank) if fits else ""


def on_hand(language: str) -> Path | None:
    """A voice for the language already here, without going online."""
    found = sorted(FOLDER.glob(f"{language}_*.onnx"))
    return next((f for f in found if f.with_name(f.name + ".json").exists()), None)


def fetch(language: str) -> Path | None:
    """The language's voice: here already, or downloaded now. None when
    Piper has none, or it couldn't be fetched."""
    if found := on_hand(language):
        return found
    voices = _list()
    key = pick(voices, language, _region())
    if not key:
        print(f"[voices] Piper has no voice for {language}", flush=True)
        return None
    files = voices[key].get("files", {})
    started = time.perf_counter()
    for path, about in files.items():
        if path.endswith((".onnx", ".onnx.json")):
            _fetch(BASE + path, FOLDER / Path(path).name, about.get("md5_digest", ""))
    print(f"[voices] Fetched {key} in {time.perf_counter() - started:.0f}s", flush=True)
    return on_hand(language)


def prepare(language: str) -> None:
    """Fetch a language's voice in the background, as soon as it's heard,
    so it's ready by the time the answer is."""
    with _lock:
        if language in _fetching or on_hand(language):
            return
        _fetching[language] = threading.Event()

    def run() -> None:
        try:
            fetch(language)
        except (OSError, ValueError) as e:
            print(f"[voices] No voice for {language}: {e}", flush=True)
        finally:
            with _lock:
                _fetching.pop(language).set()

    threading.Thread(target=run, name=f"voice-{language}", daemon=True).start()


def wait_for(language: str, seconds: float) -> Path | None:
    """The language's voice, waiting a little for one being fetched."""
    with _lock:
        pending = _fetching.get(language)
    if pending is not None:
        pending.wait(seconds)
    return on_hand(language)