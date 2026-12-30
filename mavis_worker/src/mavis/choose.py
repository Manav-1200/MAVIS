# mavis_worker/src/mavis/choose.py
"""Choose how MAVIS thinks, hears and speaks: `python -m mavis.choose`.

First, where it thinks: with a model on this computer (suggested), or an
online service with the user's API key. A model on this computer is either
downloaded, the one that fits this hardware suggested, or one already here
(MAVIS's own folder, Ollama, LM Studio, the Hugging Face cache, or any
GGUF file). Then what hears and which voice. Missing files are downloaded,
and the choice is saved for this computer only, in ~/.config/mavis/config/
chosen.toml. The models on offer are in config/models.toml, so none are
written into the code.

For an installer, everything can be given at once:
    python -m mavis.choose --one qwen3.5-4b --speech parakeet-en --yes
    python -m mavis.choose --quick qwen3.5-2b --work qwen3.5-4b --speech parakeet-en --yes
    python -m mavis.choose --model-file ~/models/alpha.gguf --yes
"""

import argparse
import getpass
import json
import os
import platform
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import time
import tomllib
import urllib.error
import urllib.request
from pathlib import Path
from urllib.parse import urlparse

from mavis.core.config import CHOSEN, REPO_CONFIG

CATALOGUE = REPO_CONFIG.parent / "models.toml"
# A download that sends nothing for this long is retried from where it was.
STALL_SECONDS = 30
ATTEMPTS = 20


def nvidia() -> tuple[float, float]:
    """(memory in GB, compute capability) of the biggest NVIDIA card; the
    capability is 0 where the driver is too old to say."""
    for query in ("memory.total,compute_cap", "memory.total"):
        try:
            out = subprocess.run(
                ["nvidia-smi", f"--query-gpu={query}", "--format=csv,noheader,nounits"],
                capture_output=True,
                text=True,
                timeout=10,
                check=True,
            ).stdout
            cards = [[float(v) for v in line.split(",")] for line in out.strip().splitlines()]
            memory, *cap = max(cards)
            return memory / 1024, cap[0] if cap else 0.0
        except (OSError, subprocess.SubprocessError, ValueError):
            continue
    return 0.0, 0.0


# PCI vendor ids, as /sys gives them.
VENDORS = {"0x1002": "amd", "0x8086": "intel", "0x10de": "nvidia"}


def sysfs_card() -> tuple[str, float]:
    """(maker, memory in GB) of a card that reports its own memory under /sys."""
    found = []
    for f in Path("/sys/class/drm").glob("card*/device/mem_info_vram_total"):
        try:
            vendor = (f.parent / "vendor").read_text().strip()
            found.append((int(f.read_text()) / 1024**3, VENDORS.get(vendor, "other")))
        except (OSError, ValueError):
            continue
    size, kind = max(found, default=(0.0, ""))
    return kind, size


def ram_gb() -> float:
    try:
        for line in Path("/proc/meminfo").read_text().splitlines():
            if line.startswith("MemTotal:"):
                return int(line.split()[1]) / 1024**2
    except (OSError, ValueError):
        pass
    try:
        out = subprocess.run(
            ["sysctl", "-n", "hw.memsize"], capture_output=True, text=True, check=False
        )
        return int(out.stdout) / 1024**3
    except (OSError, ValueError):
        return 0.0


def processor() -> tuple[str, int]:
    """(the processor's name, how many threads it runs)."""
    name = platform.processor() or "processor"
    try:
        for line in Path("/proc/cpuinfo").read_text().splitlines():
            if line.startswith("model name"):
                name = line.split(":", 1)[1].strip()
                break
    except OSError:
        pass
    return name, os.cpu_count() or 1


# Current CUDA builds only for cards from 2018 on (compute 7.5, Turing);
# older NVIDIA cards use Vulkan instead.
NEWEST_CUDA_FLOOR = 7.5


def hardware() -> tuple[str, float, float, str]:
    """(the graphics card's kind, its memory in GB, the computer's RAM in GB,
    how llama-cpp-python is built for it). Apple's chips share RAM with the
    graphics; about two thirds is usable."""
    ram = ram_gb()
    if platform.system() == "Darwin" and platform.machine() == "arm64":
        return "apple", ram * 2 / 3, ram, BUILDS["metal"]
    card, cap = nvidia()
    if card > 0:
        old = 0 < cap < NEWEST_CUDA_FLOOR
        return "nvidia", card, ram, BUILDS["vulkan" if old else "cuda"]
    kind, card = sysfs_card()
    if card > 0:
        return kind, card, ram, BUILDS["vulkan"]
    return "", 0.0, ram, ""


# How llama-cpp-python is built to use a card.
BUILDS = {
    "cuda": 'CMAKE_ARGS="-DGGML_CUDA=on"',
    "vulkan": 'CMAKE_ARGS="-DGGML_VULKAN=on"',
    "metal": 'CMAKE_ARGS="-DGGML_METAL=on"',
}


def build_kind() -> str:
    """Which graphics build of the model runtime suits this computer."""
    build = hardware()[3]
    return next((kind for kind, flags in BUILDS.items() if flags == build), "")


# What the desktop, a browser, hearing and the voice need beside a model.
RAM_BESIDE_GB = 4.0


def fits_ram(m: dict, ram: float) -> bool:
    """Whether a model fits in memory beside everything else."""
    return not ram or m["size_gb"] + 1.0 <= ram - RAM_BESIDE_GB


def card_usable() -> bool:
    """Whether the installed llama-cpp-python can use a graphics card."""
    try:
        import llama_cpp

        return bool(llama_cpp.llama_supports_gpu_offload())
    except (ImportError, AttributeError, OSError):
        return False


def suggest(
    models: list[dict], card: float, ram: float = 0.0, threads: int = 0
) -> tuple[str, str, str]:
    """(how many, quick id, work id): the most capable of each that fits
    this card and the computer's memory. Where no work model fits the card
    but memory and processor allow, the work model runs on the processor,
    loaded only for jobs. Otherwise one small model. Earlier models (rank
    0) are offered, never suggested."""
    models = [m for m in models if m.get("rank", 0) > 0] or models
    fits = [m for m in models if m["vram_gb"] <= card and fits_ram(m, ram)]

    def best(kind: str, among: list[dict]) -> dict | None:
        return max((m for m in among if m[kind]), key=lambda m: m.get("rank", 0), default=None)

    work, quick = best("work", fits), best("quick", fits)
    if work and quick:
        return "two", quick["id"], work["id"]
    if threads >= 8 and ram:
        quick = quick or min((m for m in models if m["quick"]), key=lambda m: m["size_gb"])
        # Both kept in memory: the quick one always, the work one for jobs.
        room = ram - RAM_BESIDE_GB - quick["size_gb"] - 1.0
        slow = [m for m in models if m["work"] and m["size_gb"] + 1.0 <= room]
        if (work := min(slow, key=lambda m: m["size_gb"], default=None)) is not None:
            return "two", quick["id"], work["id"]
    only = (
        work
        or quick
        or min((m for m in models if m["quick"]), key=lambda m: m["vram_gb"], default=None)
    )
    return "one", "", only["id"] if only else ""


def ask(question: str, options: list[tuple[str, str]], default: str) -> str:
    """A numbered choice; Enter takes the default."""
    print(f"\n{question}")
    for i, (key, label) in enumerate(options, 1):
        print(f"  {i}. {label}{'  (suggested)' if key == default else ''}")
    while True:
        try:
            answer = input("Choose a number, or press Enter for the suggested one: ").strip()
        except EOFError:
            # Nobody to answer (run from a script): the suggestion.
            print()
            return default
        if not answer:
            return default
        if answer.isdigit() and 1 <= int(answer) <= len(options):
            return options[int(answer) - 1][0]
        print("That isn't one of the numbers.")


def label(m: dict, card: float, ram: float = 0.0) -> str:
    if not fits_ram(m, ram):
        warn = "  [too big for this computer's memory]"
    elif m["vram_gb"] > card:
        warn = "  [too big for this card: slow, on the processor]"
    else:
        warn = ""
    return f"{m['name']}, {m['size_gb']} GB download. {m['about']}{warn}"


def progress(done: int, have: int, total: int, started: float) -> None:
    """How far, how fast and how long to go, so a slow download doesn't
    look stuck."""
    speed = (done - have) / max(time.monotonic() - started, 0.1)
    left = f", about {(total - done) / speed / 60:.0f} min left" if total and speed else ""
    share = f"{done * 100 // total}% of {total / 1e9:.1f} GB" if total else f"{done / 1e9:.2f} GB"
    print(f"\r  {share} at {speed / 1e6:.1f} MB/s{left}    ", end="", flush=True)


def download(url: str, target: Path) -> None:
    """To `target`, through a .part file so a cut download isn't taken for
    whole. A stopped or stalled download carries on where it left off."""
    part = target.with_name(target.name + ".part")
    print(f"Downloading {url}")
    for attempt in range(1, ATTEMPTS + 1):
        have = part.stat().st_size if part.exists() else 0
        request = urllib.request.Request(url, headers={"Range": f"bytes={have}-"} if have else {})
        try:
            # The timeout ends a read that stalls, instead of waiting forever.
            with urllib.request.urlopen(request, timeout=STALL_SECONDS) as response:
                if have and response.status != 206:
                    have = 0  # the server sent it all again
                total = have + int(response.headers.get("Content-Length") or 0)
                with part.open("ab" if have else "wb") as out:
                    done, started = have, time.monotonic()
                    while chunk := response.read(1 << 18):
                        out.write(chunk)
                        done += len(chunk)
                        progress(done, have, total, started)
            print()
            # A connection the server closes early ends like a whole file.
            if total and done < total:
                raise ConnectionError(f"cut off at {done * 100 // total}%")
            part.replace(target)
            return
        except urllib.error.HTTPError as exc:
            # 416: nothing past what's here. Whole only if it's exactly the
            # file's size ("bytes */<size>"); otherwise it isn't this file,
            # so it starts again.
            if exc.code == 416:
                whole = exc.headers.get("Content-Range", "").rpartition("/")[2]
                if whole.isdigit() and int(whole) == have:
                    part.replace(target)
                    return
                part.unlink(missing_ok=True)
                continue
            raise
        except (OSError, TimeoutError) as exc:
            print(f"\n  Stalled or cut off ({exc}); carrying on (try {attempt} of {ATTEMPTS})")
            time.sleep(3)
    raise RuntimeError(f"{url} couldn't be downloaded; run this again to carry on")


def fetch_language(m: dict, folder: Path) -> Path:
    target = folder / m["file"]
    # Too small for what it should be: cut off, so carried on from there.
    if target.exists() and target.stat().st_size < m["size_gb"] * 1e9 * 0.95:
        print(f"{target.name} is incomplete; finishing it.")
        target.replace(target.with_name(target.name + ".part"))
    if not target.exists():
        download(m["url"], target)
    return target


def fetch_speech(s: dict, folder: Path) -> Path:
    target = folder / s["folder"]
    if not target.exists():
        with tempfile.TemporaryDirectory(dir=folder) as tmp:
            archive = Path(tmp) / "speech.tar.bz2"
            download(s["url"], archive)
            with tarfile.open(archive) as tar:
                tar.extractall(tmp, filter="data")
            shutil.move(str(Path(tmp) / s["folder"]), target)
    return target


def fetch_whisper(model: str) -> None:
    """A Whisper model, downloaded now rather than when MAVIS first hears."""
    from huggingface_hub import snapshot_download

    from mavis.stt.engine import STTEngine

    print(f"Downloading Whisper {model}...")
    snapshot_download(STTEngine.repo_for(model))


def fetch_language_voices(voice: str, spoken: str) -> None:
    """For any language: Kokoro's voices for its languages, and a Piper
    voice for this computer's own language if Kokoro doesn't speak it.
    Others are fetched the first time they're heard."""
    from mavis.languages import KOKORO
    from mavis.tts import voices

    if voice == "kokoro":
        from huggingface_hub import hf_hub_download

        for _, name in KOKORO.values():
            hf_hub_download("hexgrad/Kokoro-82M", f"voices/{name}.pt")
    if spoken != "en" and (voice == "piper" or spoken not in KOKORO):
        try:
            if voices.fetch(spoken) is None:
                print(f"Piper has no voice for {spoken}; MAVIS will answer it in an English voice.")
        except OSError as exc:
            print(
                f"The voice for {spoken} couldn't be fetched now ({exc}); it's tried when it's heard."
            )


def system_language() -> str:
    """This computer's language (ne in ne_NP.UTF-8), English if unset."""
    for name in ("LC_ALL", "LC_MESSAGES", "LANG"):
        found = os.environ.get(name, "")
        if found and found not in ("C", "POSIX") and not found.startswith("C."):
            return found.split("_")[0].split(".")[0].lower()
    return "en"


# Piper's voices, where the core and the worker look for them.
PIPER_FOLDER = Path("~/.local/share/piper-voices").expanduser()
PIPER_BASE = "https://huggingface.co/rhasspy/piper-voices/resolve/main/"

# The accents on offer: Kokoro's voice and Piper's for each, a woman's
# voice in both, as MAVIS is. Kokoro's British voice also reads words the
# British way; Piper's is English, not Scottish (alba) or northern.
ACCENTS = {
    "american": ("af_heart", "en_US-lessac-medium", "American"),
    # Mostly Isabella, with a quarter of Heart's warmth: Heart alone can't
    # say British sounds, and "here" came out as "hewe".
    "british": ("af_heart*0.25+bf_isabella*0.75", "en_GB-cori-medium", "British"),
}


def fetch_piper_voice(name: str = "en_US-lessac-medium") -> None:
    """A Piper voice by its name (en_GB-cori-medium), from where Piper keeps
    it: language, region, speaker, quality."""
    language_region, speaker, quality = name.split("-", 2)
    folder = f"{language_region.split('_')[0]}/{language_region}/{speaker}/{quality}/"
    PIPER_FOLDER.mkdir(parents=True, exist_ok=True)
    for suffix in (".onnx", ".onnx.json"):
        target = PIPER_FOLDER / f"{name}{suffix}"
        if not target.exists():
            print(f"Downloading {target.name}")
            download(PIPER_BASE + folder + name + suffix, target)


def fetch_kokoro_voice(voice: str) -> None:
    """Kokoro's voices (each of a mix), downloaded now: once MAVIS has its
    models it stops going online for them."""
    from huggingface_hub import hf_hub_download

    from mavis.languages import voice_parts

    for name, _ in voice_parts(voice):
        hf_hub_download("hexgrad/Kokoro-82M", f"voices/{name}.pt")


def system_region() -> str:
    """This computer's region (GB in en_GB.UTF-8), if set."""
    for name in ("LC_ALL", "LC_MESSAGES", "LANG"):
        found = os.environ.get(name, "")
        if "_" in found:
            return found.split("_")[1].split(".")[0].upper()
    return ""


def is_gguf(path: Path) -> bool:
    """Whether a file is a GGUF model, by its first bytes, not its name."""
    try:
        with path.open("rb") as f:
            return f.read(4) == b"GGUF"
    except OSError:
        return False


# Files beside models that aren't models to talk to: vision add-ons, and
# the later parts of a model split over several files (llama.cpp loads
# those from the first).
NOT_A_MODEL = re.compile(r"mmproj|-0000[2-9]-of-|-000[1-9][0-9]-of-", re.IGNORECASE)


def ollama_models() -> list[tuple[str, Path]]:
    """Ollama's models: each tag's manifest names its GGUF file among the blobs."""
    found = []
    for root in (
        Path.home() / ".ollama/models",
        Path("/usr/share/ollama/.ollama/models"),
        Path("/var/lib/ollama/.ollama/models"),
    ):
        library = root / "manifests/registry.ollama.ai/library"
        for manifest in sorted(library.glob("*/*")) if library.is_dir() else []:
            try:
                layers = json.loads(manifest.read_text()).get("layers", [])
            except (OSError, ValueError):
                continue
            for layer in layers:
                if layer.get("mediaType") == "application/vnd.ollama.image.model":
                    blob = root / "blobs" / layer.get("digest", "").replace(":", "-")
                    if is_gguf(blob):
                        found.append((f"{manifest.parent.name}:{manifest.name} (Ollama)", blob))
    return found


def models_here(folder: Path) -> list[tuple[str, Path]]:
    """GGUF models already on this computer, with where they're from."""
    places = [
        (folder, "MAVIS"),
        (Path.home() / ".lmstudio/models", "LM Studio"),
        (Path.home() / ".cache/lm-studio/models", "LM Studio"),
        (Path.home() / ".cache/huggingface/hub", "Hugging Face"),
        (Path.home() / "models", "models"),
        (Path.home() / "Downloads", "Downloads"),
    ]
    found, seen = [], set()
    for place, origin in places:
        for path in sorted(place.rglob("*.gguf")) if place.is_dir() else []:
            real = path.resolve()
            if real in seen or NOT_A_MODEL.search(path.name) or not is_gguf(real):
                continue
            seen.add(real)
            found.append((f"{path.name} ({origin})", path))
    for label_, blob in ollama_models():
        if blob.resolve() not in seen:
            seen.add(blob.resolve())
            found.append((label_, blob))
    return found


def fit_note(path: Path, card: float, ram: float) -> str:
    """How a model of this size fits here: a file needs about its own size
    on the card, plus room for the conversation."""
    size = path.stat().st_size / 1e9
    if ram and size + 1.0 > ram - RAM_BESIDE_GB:
        return f"{size:.1f} GB: too big for this computer's memory"
    if not card:
        return f"{size:.1f} GB, on the processor (no graphics card in use)"
    if size * 1.2 + 0.8 > card:
        return (
            f"{size:.1f} GB: more than the graphics card holds, so slower, partly on the processor"
        )
    return f"{size:.1f} GB: fits the graphics card"


def own_model(folder: Path, card: float, ram: float) -> Path | None:
    """A model already on this computer, picked from those found or typed in."""
    found = models_here(folder)
    options = [(str(path), f"{name}, {fit_note(path, card, ram)}") for name, path in found]
    options.append(("other", "Another file: type its path"))
    print(
        "\nMAVIS is tuned for Qwen3.5. Other models usually work, but some pick the"
        "\nright action less often."
    )
    picked = ask("Which model?", options, options[0][0])
    while True:
        if picked == "other":
            try:
                typed = input("The model file (.gguf), or Enter to go back: ").strip()
            except EOFError:
                return None
            if not typed:
                return None
            path = Path(typed).expanduser()
        else:
            path = Path(picked)
        if path.is_file() and is_gguf(path):
            print(f"Using {path}: {fit_note(path, card, ram)}.")
            return path
        print(f"{path} isn't a GGUF model file.")
        picked = "other"


# Online services that speak the OpenAI chat format, and where. Any other
# such service (or a local server, like Ollama or LM Studio) is typed in.
SERVICES = [
    ("OpenAI", "https://api.openai.com/v1"),
    ("Anthropic (Claude)", "https://api.anthropic.com/v1"),
    ("Google (Gemini)", "https://generativelanguage.googleapis.com/v1beta/openai"),
    ("OpenRouter", "https://openrouter.ai/api/v1"),
    ("Groq", "https://api.groq.com/openai/v1"),
    ("Mistral", "https://api.mistral.ai/v1"),
]


def local_address(url: str) -> bool:
    return urlparse(url).hostname in ("localhost", "127.0.0.1", "::1")


def pick_model(ids: list[str]) -> str:
    """One of the service's models, narrowed by typing part of its name when
    there are many; or a name typed in."""
    while True:
        shown = ids if len(ids) <= 15 else []
        if shown:
            picked = ask("Which model?", [(i, i) for i in shown], shown[0])
            if picked:
                return picked
        try:
            typed = input(
                f"{len(ids)} models. Type part of a name to narrow them, or a whole name: "
                if ids
                else "The model's name, as the service writes it: "
            ).strip()
        except EOFError:
            return ""
        if not typed:
            continue
        if typed in ids or not ids:
            return typed
        narrowed = [i for i in ids if typed.lower() in i.lower()]
        if len(narrowed) == 1:
            return narrowed[0]
        if narrowed:
            ids = narrowed
        else:
            print("None match; showing them all again.")


def store_key(key: str) -> str:
    """The key, kept in the system keyring, or else in a file only the user
    can read. Says where."""
    try:
        stored = subprocess.run(
            ["secret-tool", "store", "--label=MAVIS online service", "service", "mavis"]
            + ["purpose", "api"],
            input=key,
            text=True,
            capture_output=True,
            timeout=30,
            check=False,
        )
        if stored.returncode == 0:
            (Path.home() / ".config/mavis/api-key").unlink(missing_ok=True)
            return "the system keyring"
    except (OSError, subprocess.SubprocessError):
        pass
    file = Path.home() / ".config/mavis/api-key"
    file.parent.mkdir(parents=True, exist_ok=True)
    file.touch(mode=0o600)
    file.chmod(0o600)
    file.write_text(key + "\n")
    return str(file)


def online_service() -> dict[str, str] | None:
    """Where, which model and the key, checked with one short request before
    anything is kept. None if they give up."""
    from mavis.inference.api import post

    print(
        "\nWith an online service, what you say to MAVIS goes to that service, and so"
        "\ndoes what MAVIS knows that helps it answer: what's open and playing, your"
        "\nproject, and things it remembers about you. The safety rules stay in MAVIS"
        "\nitself, so the service can't get past them. The service may charge for use."
    )
    options = [(url, name) for name, url in SERVICES] + [
        ("other", "Another, or a server on this computer (Ollama, LM Studio)")
    ]
    url = ask("Which service?", options, SERVICES[0][1])
    name = next((n for n, u in SERVICES if u == url), "")
    if url == "other":
        try:
            url = (
                input("Its address, e.g. http://localhost:11434/v1 for Ollama: ")
                .strip()
                .rstrip("/")
            )
        except EOFError:
            return None
        name = urlparse(url).hostname or "the service"
    parts = urlparse(url)
    if parts.scheme not in ("http", "https") or not parts.hostname:
        print(f"{url} isn't an address.")
        return None
    if parts.scheme == "http" and not local_address(url):
        # A key sent in the clear could be read on the way.
        print("Only https is used for a service on another computer.")
        return None
    while True:
        prompt = "Your API key (not shown)" + (", or Enter for none" if local_address(url) else "")
        try:
            key = getpass.getpass(prompt + ": ").strip()
        except EOFError:
            return None
        if not key and not local_address(url):
            print("A key is needed.")
            continue
        try:
            listed = post(f"{url}/models", key, timeout=20).get("data", [])
            ids = sorted(m["id"].removeprefix("models/") for m in listed if m.get("id"))
        except (urllib.error.URLError, OSError, ValueError, KeyError, TypeError):
            ids = []
        model = pick_model(ids)
        if not model:
            return None
        print(f"Checking {name} with {model}...")
        try:
            body = {"model": model, "messages": [{"role": "user", "content": "Say OK."}]}
            post(f"{url}/chat/completions", key, {**body, "max_tokens": 16}, timeout=30)
        except urllib.error.HTTPError as exc:
            said = exc.read().decode(errors="replace")[:200]
            print(f"It answered {exc.code}: {said}")
            if input("Try again with another key or model? [Y/n] ").strip().lower() == "n":
                return None
            continue
        except (urllib.error.URLError, OSError, ValueError) as exc:
            print(f"It couldn't be reached: {exc}")
            if input("Try again? [Y/n] ").strip().lower() == "n":
                return None
            continue
        if key:
            print(f"It works. The key is kept in {store_key(key)}.")
        else:
            print("It works.")
        return {"url": url, "model": model, "name": name}


def toml_text(value: str) -> str:
    """A TOML string: quotes and backslashes kept as they are."""
    return '"' + value.replace("\\", "\\\\").replace('"', '\\"') + '"'


def short(path: Path) -> str:
    """With ~ for the home folder: the file stays right if the username changes."""
    try:
        return "~/" + str(path.relative_to(Path.home()))
    except ValueError:
        return str(path)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Choose how MAVIS thinks, hears and speaks.")
    parser.add_argument("--local", action="store_true", help="think with a model on this computer")
    parser.add_argument("--api", action="store_true", help="think through an online service")
    parser.add_argument(
        "--model-file", metavar="FILE", help="a GGUF model already on this computer"
    )
    parser.add_argument("--one", metavar="ID", help="one language model for everything")
    parser.add_argument("--quick", metavar="ID", help="the quick, everyday model")
    parser.add_argument("--work", metavar="ID", help="the work model")
    parser.add_argument("--language", choices=["en", "auto"], help="English, or any language")
    parser.add_argument("--speech", metavar="ID", help="what hears")
    parser.add_argument("--accent", choices=list(ACCENTS), help="MAVIS's English accent")
    parser.add_argument("--voice", choices=["kokoro", "piper"], help="which voice speaks")
    parser.add_argument(
        "--yes", action="store_true", help="take the suggestion for anything not given"
    )
    parser.add_argument("--no-download", action="store_true", help="only write the choice")
    parser.add_argument(
        "--build", action="store_true", help="print how to build the model runtime here, and stop"
    )
    args = parser.parse_args(argv)
    if args.build:
        # For the installer, before anything is installed: "cuda", "vulkan",
        # "metal" or nothing (the processor).
        print(build_kind())
        return 0

    catalogue = tomllib.loads(CATALOGUE.read_text())
    models = {m["id"]: m for m in catalogue["language"]}
    speech = {s["id"]: s for s in catalogue["speech"]}
    folder = Path(catalogue.get("folder", "~/.local/share/mavis/models")).expanduser()
    folder.mkdir(parents=True, exist_ok=True)
    kind, card, ram, build = hardware()
    cpu, threads = processor()
    print(f"Processor: {cpu}, {threads} threads (MAVIS uses half).")
    print(f"Memory: {ram:.0f} GB. Graphics: {f'{kind}, {card:.1f} GB' if card else 'none found'}.")
    if card and not card_usable():
        # Models would run on the processor anyway: suggest for that.
        print(
            "llama-cpp-python here can't use the graphics card, so models would run on the\n"
            f"processor. To use it, reinstall it built for the card:\n  {build} pip install "
            '"llama-cpp-python>=0.3.38" --force-reinstall --no-deps --no-cache-dir'
        )
        card = 0.0
    if ram and ram < RAM_BESIDE_GB + 3:
        print(
            "Memory is tight for MAVIS beside a browser: close big programs while you use it,\n"
            "and choose the lighter voice below."
        )
    if not card and threads <= 8:
        print("On this processor alone, expect everyday replies in a few seconds.")

    # Where it thinks: here (suggested), or an online service.
    given = args.one or args.quick or args.work or args.model_file or args.yes
    where = "api" if args.api else "local"
    if not (args.api or args.local or given):
        where = ask(
            "How should MAVIS think?",
            [
                ("local", "With a model on this computer: private, nothing you say leaves it"),
                ("api", "Through an online service, with your API key"),
            ],
            "local",
        )
    service: dict[str, str] | None = None
    own: Path | None = Path(args.model_file).expanduser() if args.model_file else None
    if own is not None and not is_gguf(own):
        print(f"{own} isn't a GGUF model file.")
        return 1
    if where == "api":
        service = online_service()
        if service is None:
            print("Nothing was changed. Run this again to choose.")
            return 1
    elif own is None and not given:
        source = ask(
            "Where does the model come from?",
            [
                ("download", "Download the one that suits this computer"),
                ("own", "Use a model already on this computer"),
            ],
            "download",
        )
        if source == "own":
            own = own_model(folder, card, ram)
            if own is None:
                print("Nothing was changed. Run this again to choose.")
                return 1

    how, quick_id, work_id = suggest(list(models.values()), card, ram, threads)
    if service or own:
        # One model does everything: the service, or the file they have.
        how, quick_id, work_id = "one", "", ""
    elif args.one:
        how, quick_id, work_id = "one", "", args.one
    elif args.quick or args.work:
        how, quick_id, work_id = "two", args.quick or quick_id, args.work or work_id
    elif not args.yes:
        print(
            f"\nSuggested for this computer: {', '.join(models[i]['name'] for i in (quick_id, work_id) if i)}."
        )
        how = ask(
            "How many language models should MAVIS use?",
            [
                ("one", "One model for everything: simpler, one download"),
                ("two", "Two: a quick one for everyday requests, a bigger one for work"),
            ],
            how,
        )
        everyone = list(models.values())
        if how == "two":
            quick_id = ask(
                "The quick model, for everyday requests:",
                [(m["id"], label(m, card, ram)) for m in everyone if m["quick"]],
                quick_id or next(m["id"] for m in everyone if m["quick"]),
            )
            work_id = ask(
                "The work model, for thinking, commands and look-ups:",
                [(m["id"], label(m, card, ram)) for m in everyone if m["work"]],
                work_id or next(m["id"] for m in everyone if m["work"]),
            )
        else:
            quick_id = ""
            work_id = ask(
                "The model for everything:",
                [(m["id"], label(m, card, ram)) for m in everyone],
                work_id,
            )
    # English, or any language, heard and answered in.
    here = system_language()
    language = args.language or ("en" if here == "en" else "auto")
    if not args.language and not args.yes:
        language = ask(
            "Which language will you speak to MAVIS?",
            [
                ("en", "English: the most accurate hearing"),
                ("auto", "Any language: MAVIS hears which one you speak, and answers in it"),
            ],
            language,
        )
    hearing = [s for s in speech.values() if (s.get("languages") == "any") == (language == "auto")]
    speech_id = args.speech or hearing[0]["id"]
    if language == "auto" and not args.speech and card >= 8:
        speech_id = next((s["id"] for s in hearing if "turbo" in s["id"]), speech_id)
    if not args.speech and not args.yes:
        speech_id = ask(
            "What hears you?",
            [(s["id"], f"{s['name']}. {s['about']}") for s in hearing],
            speech_id,
        )

    # Kokoro sounds natural but wants about a gigabyte and a quick processor
    # beside the model; Piper is light.
    light = (ram and ram < 7) or threads <= 4
    voice = args.voice or ("piper" if light else "kokoro")
    if not args.voice and not args.yes:
        voice = ask(
            "Which voice?",
            [
                ("kokoro", "Kokoro: natural. Needs about 1 GB of memory and a quick processor"),
                ("piper", "Piper: lighter and quicker, a little flatter. Best on older computers"),
            ],
            voice,
        )

    # The accent: British where English is British (Britain, Ireland,
    # Australia, New Zealand), else American.
    british = system_region() in ("GB", "IE", "AU", "NZ")
    accent = args.accent or ("british" if british else "american")
    if not args.accent and not args.yes:
        accent = ask(
            "Which accent should MAVIS speak English with?",
            [(key, label) for key, (_, _, label) in ACCENTS.items()],
            accent,
        )
    kokoro_voice, piper_voice, _ = ACCENTS[accent]

    for chosen in (quick_id, work_id):
        if chosen and chosen not in models:
            print(f"There's no language model called {chosen!r} in {CATALOGUE}.")
            return 1
    if speech_id not in speech:
        print(f"There's no speech model called {speech_id!r} in {CATALOGUE}.")
        return 1

    heard = speech[speech_id]
    paths: dict[str, str] = {"model": short(own)} if own else {}
    for role, chosen in (("builtin", quick_id), ("model", work_id)):
        if chosen:
            m = models[chosen]
            target = folder / m["file"]
            if not args.no_download:
                target = fetch_language(m, folder)
            paths[role] = short(target)
    if heard["engine"] == "parakeet" and not args.no_download:
        fetch_speech(heard, folder)
    if voice == "piper" and not args.no_download:
        fetch_piper_voice(piper_voice)
    if voice == "kokoro" and not args.no_download:
        fetch_kokoro_voice(kokoro_voice)
    if heard["engine"] == "whisper" and not args.no_download:
        fetch_whisper(heard["model"])
    if language == "auto" and not args.no_download:
        fetch_language_voices(voice, here)

    # This computer's choice goes beside config.toml, never into it: the
    # repository's copy is everyone's.
    chosen = {
        "builtin": {"path": paths.get("builtin", "")},  # empty: one model
        "model": {"path": paths.get("model", "")},
        "stt": {"engine": heard["engine"], "language": language},
        "voice_out": {
            "engine": voice,
            "voice": kokoro_voice,
            "piper_voice": piper_voice,
            "accent": accent,
        },
    }
    if service:
        chosen["api"] = service
    if heard["engine"] == "parakeet":
        chosen["stt"]["parakeet_path"] = short(folder / heard["folder"])
    else:
        chosen["stt"]["model"] = heard["model"]
    lines = ["# This computer's models, written by `python -m mavis.choose`."]
    for section, values in chosen.items():
        lines.append(f"\n[{section}]")
        lines += [f"{key} = {toml_text(value)}" for key, value in values.items()]
    CHOSEN.parent.mkdir(parents=True, exist_ok=True)
    CHOSEN.write_text("\n".join(lines) + "\n")
    config = CHOSEN

    names = [models[i]["name"] for i in (quick_id, work_id) if i]
    if service:
        names = [f"{service['model']} through {service['name']}"]
    elif own:
        names = [own.name]
    print(
        f"\nMAVIS will think with {' and '.join(names)}, hear with {heard['name']}, and speak with"
        f" {voice} ({ACCENTS[accent][2]})."
    )
    if language == "auto":
        print(
            "It answers in the language you speak, and fetches a voice for a new one when it first hears it."
        )
    print(f"Written to {config}.")
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except KeyboardInterrupt:
        print("\nStopped. Run this again to carry on where the download left off.")
        sys.exit(130)