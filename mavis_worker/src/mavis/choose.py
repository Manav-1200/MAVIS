# mavis_worker/src/mavis/choose.py
"""Choose MAVIS's models: `python -m mavis.choose`.

Asks how many language models to use (one for everything, or a quick one
plus a work one), which ones, and what hears; downloads what's missing and
saves the choice for this computer only, in ~/.config/mavis/config/
chosen.toml. The models on offer are in config/models.toml, so none are
written into the code.

For an installer, everything can be given at once:
    python -m mavis.choose --one qwen3.5-4b --speech parakeet-en --yes
    python -m mavis.choose --quick qwen3.5-2b --work qwen3.5-4b --speech parakeet-en --yes
"""

import argparse
import os
import platform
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


# Piper's voice, where the core and the worker look for it.
PIPER_VOICE = Path("~/.local/share/piper-voices/en_US-lessac-medium.onnx").expanduser()
PIPER_URL = (
    "https://huggingface.co/rhasspy/piper-voices/resolve/v1.0.0/en/en_US/lessac/medium/"
    "en_US-lessac-medium.onnx"
)


def fetch_piper_voice() -> None:
    PIPER_VOICE.parent.mkdir(parents=True, exist_ok=True)
    for suffix in ("", ".json"):
        target = Path(f"{PIPER_VOICE}{suffix}")
        if not target.exists():
            print(f"Downloading {target.name}")
            download(PIPER_URL + suffix, target)


def short(path: Path) -> str:
    """With ~ for the home folder: the file stays right if the username changes."""
    try:
        return "~/" + str(path.relative_to(Path.home()))
    except ValueError:
        return str(path)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Choose MAVIS's models.")
    parser.add_argument("--one", metavar="ID", help="one language model for everything")
    parser.add_argument("--quick", metavar="ID", help="the quick, everyday model")
    parser.add_argument("--work", metavar="ID", help="the work model")
    parser.add_argument("--speech", metavar="ID", help="what hears")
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

    how, quick_id, work_id = suggest(list(models.values()), card, ram, threads)
    if args.one:
        how, quick_id, work_id = "one", "", args.one
    elif args.quick or args.work:
        how, quick_id, work_id = "two", args.quick or quick_id, args.work or work_id
    elif not args.yes:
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
    speech_id = args.speech or next(iter(speech))
    if not args.speech and not args.yes:
        speech_id = ask(
            "What hears you?",
            [(s["id"], f"{s['name']}. {s['about']}") for s in speech.values()],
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

    for chosen in (quick_id, work_id):
        if chosen and chosen not in models:
            print(f"There's no language model called {chosen!r} in {CATALOGUE}.")
            return 1
    if speech_id not in speech:
        print(f"There's no speech model called {speech_id!r} in {CATALOGUE}.")
        return 1

    heard = speech[speech_id]
    paths: dict[str, str] = {}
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
        fetch_piper_voice()

    # This computer's choice goes beside config.toml, never into it: the
    # repository's copy is everyone's.
    chosen = {
        "builtin": {"path": paths.get("builtin", "")},  # empty: one model
        "model": {"path": paths["model"]},
        "stt": {"engine": heard["engine"]},
        "voice_out": {"engine": voice},
    }
    if heard["engine"] == "parakeet":
        chosen["stt"]["parakeet_path"] = short(folder / heard["folder"])
    else:
        chosen["stt"]["model"] = heard["model"]
    lines = ["# This computer's models, written by `python -m mavis.choose`."]
    for section, values in chosen.items():
        lines.append(f"\n[{section}]")
        lines += [f'{key} = "{value}"' for key, value in values.items()]
    CHOSEN.parent.mkdir(parents=True, exist_ok=True)
    CHOSEN.write_text("\n".join(lines) + "\n")
    config = CHOSEN

    names = [models[i]["name"] for i in (quick_id, work_id) if i]
    print(f"\nMAVIS will use {' and '.join(names)}, {heard['name']} to hear, and {voice} to speak.")
    print(f"Written to {config}.")
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except KeyboardInterrupt:
        print("\nStopped. Run this again to carry on where the download left off.")
        sys.exit(130)