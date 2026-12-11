# mavis_worker/src/mavis/choose.py
"""Choose MAVIS's models: `python -m mavis.choose`.

Asks how many language models to use (one for everything, or a quick one
plus a work one), which ones, and what hears; downloads what's missing and
writes the choice into config.toml. The models on offer are in
config/models.toml, so none are written into the code.

For an installer, everything can be given at once:
    python -m mavis.choose --one qwen3.5-4b --speech parakeet-en --yes
    python -m mavis.choose --quick qwen3.5-2b --work qwen3.5-4b --speech parakeet-en --yes
"""

import argparse
import platform
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import time
import urllib.error
import urllib.request
from pathlib import Path

import tomllib

from mavis.core.config import REPO_CONFIG, AppConfig

CATALOGUE = REPO_CONFIG.parent / "models.toml"
# A download that sends nothing for this long is retried from where it was.
STALL_SECONDS = 30
ATTEMPTS = 20


def nvidia_gb() -> float:
    try:
        out = subprocess.run(
            ["nvidia-smi", "--query-gpu=memory.total", "--format=csv,noheader,nounits"],
            capture_output=True,
            text=True,
            timeout=10,
            check=True,
        ).stdout
        return max(float(line) for line in out.split()) / 1024
    except (OSError, subprocess.SubprocessError, ValueError):
        return 0.0


def sysfs_gb() -> float:
    """AMD and Intel cards report their own memory under /sys."""
    sizes = []
    for f in Path("/sys/class/drm").glob("card*/device/mem_info_vram_total"):
        try:
            sizes.append(int(f.read_text()) / 1024**3)
        except (OSError, ValueError):
            continue
    return max(sizes, default=0.0)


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


def hardware() -> tuple[str, float, float]:
    """(the graphics card's kind, its memory in GB, the computer's RAM in GB).
    Apple's chips share RAM with the graphics; about two thirds is usable."""
    ram = ram_gb()
    if platform.system() == "Darwin" and platform.machine() == "arm64":
        return "apple", ram * 2 / 3, ram
    if (card := nvidia_gb()) > 0:
        return "nvidia", card, ram
    if (card := sysfs_gb()) > 0:
        return "amd", card, ram
    return "", 0.0, ram


# How llama-cpp-python is built to use each kind of card.
BUILDS = {
    "nvidia": 'CMAKE_ARGS="-DGGML_CUDA=on"',
    "amd": 'CMAKE_ARGS="-DGGML_VULKAN=on"',
    "apple": 'CMAKE_ARGS="-DGGML_METAL=on"',
}


def card_usable() -> bool:
    """Whether the installed llama-cpp-python can use a graphics card."""
    try:
        import llama_cpp

        return bool(llama_cpp.llama_supports_gpu_offload())
    except (ImportError, AttributeError, OSError):
        return False


def suggest(models: list[dict], card: float) -> tuple[str, str, str]:
    """(how many, quick id, work id): the most capable of each that fits
    this card. Without a card, one small model: on the processor, size
    costs too much time."""
    fits = [m for m in models if m["vram_gb"] <= card]

    def best(kind: str) -> dict | None:
        return max((m for m in fits if m[kind]), key=lambda m: m.get("rank", 0), default=None)

    work, quick = best("work"), best("quick")
    if work and quick:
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
        answer = input("Choose a number, or press Enter for the suggested one: ").strip()
        if not answer:
            return default
        if answer.isdigit() and 1 <= int(answer) <= len(options):
            return options[int(answer) - 1][0]
        print("That isn't one of the numbers.")


def label(m: dict, card: float) -> str:
    warn = "" if m["vram_gb"] <= card else "  [too big for this card: slow, on the processor]"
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
            if exc.code == 416:  # already whole
                part.replace(target)
                return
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


def short(path: Path) -> str:
    """With ~ for the home folder, so config.toml holds no one's username."""
    try:
        return "~/" + str(path.relative_to(Path.home()))
    except ValueError:
        return str(path)


def set_value(text: str, section: str, key: str, value: str) -> str:
    """`key = "value"` in [section], keeping every comment around it."""
    line = f'{key} = "{value}"'
    header = re.search(rf"^\[{re.escape(section)}\][ \t]*$", text, re.MULTILINE)
    if header is None:
        return text.rstrip("\n") + f"\n\n[{section}]\n{line}\n"
    start = header.end()
    after = re.search(r"^\[", text[start:], re.MULTILINE)
    end = start + after.start() if after else len(text)
    body = text[start:end]
    found = re.search(rf"^{re.escape(key)}[ \t]*=.*$", body, re.MULTILINE)
    if found:
        body = body[: found.start()] + line + body[found.end() :]
    else:
        body = "\n" + line + body
    return text[:start] + body + text[end:]


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Choose MAVIS's models.")
    parser.add_argument("--one", metavar="ID", help="one language model for everything")
    parser.add_argument("--quick", metavar="ID", help="the quick, everyday model")
    parser.add_argument("--work", metavar="ID", help="the work model")
    parser.add_argument("--speech", metavar="ID", help="what hears")
    parser.add_argument(
        "--yes", action="store_true", help="take the suggestion for anything not given"
    )
    parser.add_argument("--no-download", action="store_true", help="only write the choice")
    args = parser.parse_args(argv)

    catalogue = tomllib.loads(CATALOGUE.read_text())
    models = {m["id"]: m for m in catalogue["language"]}
    speech = {s["id"]: s for s in catalogue["speech"]}
    folder = Path(catalogue.get("folder", "~/.local/share/mavis/models")).expanduser()
    folder.mkdir(parents=True, exist_ok=True)
    kind, card, ram = hardware()
    print(f"Memory: {ram:.0f} GB. Graphics: {f'{kind}, {card:.1f} GB' if card else 'none found'}.")
    if card and not card_usable():
        # Models would run on the processor anyway: suggest for that.
        print(
            "llama-cpp-python here can't use the graphics card, so models would run on the\n"
            f"processor. To use it, reinstall it built for the card:\n  {BUILDS[kind]} pip install "
            '"llama-cpp-python>=0.3.38" --force-reinstall --no-deps --no-cache-dir'
        )
        card = 0.0

    how, quick_id, work_id = suggest(list(models.values()), card)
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
                [(m["id"], label(m, card)) for m in everyone if m["quick"]],
                quick_id or next(m["id"] for m in everyone if m["quick"]),
            )
            work_id = ask(
                "The work model, for thinking, commands and look-ups:",
                [(m["id"], label(m, card)) for m in everyone if m["work"]],
                work_id or next(m["id"] for m in everyone if m["work"]),
            )
        else:
            quick_id = ""
            work_id = ask(
                "The model for everything:",
                [(m["id"], label(m, card)) for m in everyone],
                work_id,
            )
    speech_id = args.speech or next(iter(speech))
    if not args.speech and not args.yes:
        speech_id = ask(
            "What hears you?",
            [(s["id"], f"{s['name']}. {s['about']}") for s in speech.values()],
            speech_id,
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

    config = AppConfig().path
    if not config.exists():
        config = REPO_CONFIG
    text = config.read_text()
    # One model: the quick slot stays empty, and the work model does it all.
    text = set_value(text, "builtin", "path", paths.get("builtin", ""))
    text = set_value(text, "model", "path", paths["model"])
    text = set_value(text, "stt", "engine", heard["engine"])
    if heard["engine"] == "parakeet":
        text = set_value(text, "stt", "parakeet_path", short(folder / heard["folder"]))
    else:
        text = set_value(text, "stt", "model", heard["model"])
    config.write_text(text)

    names = [models[i]["name"] for i in (quick_id, work_id) if i]
    print(f"\nMAVIS will use {' and '.join(names)}, and {heard['name']} to hear.")
    print(f"Written to {config}.")
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except KeyboardInterrupt:
        print("\nStopped. Run this again to carry on where the download left off.")
        sys.exit(130)
