# mavis_worker/src/mavis/card.py
"""How much of the graphics card MAVIS may use ([card] in config.toml).

The model files stay in memory (Linux keeps a file it read), so putting a
model on the card takes about a second. MAVIS does that while someone is
talking to it, and only with room to spare; otherwise the model runs from
memory on the processor, slower, and the card is left to games and other
programs. A full card starved the desktop of memory to draw with.
"""

import subprocess
from pathlib import Path

# Beyond the file itself: the context, the working space, the driver's own.
OVERHEAD_MB = 700
# Fewer layers than this on the card isn't worth the card.
MIN_LAYERS = 4


def free_mb() -> int | None:
    """Free memory on the graphics card, or None if it can't be told."""
    try:
        out = subprocess.run(
            ["nvidia-smi", "--query-gpu=memory.free", "--format=csv,noheader,nounits"],
            capture_output=True,
            text=True,
            timeout=3,
            check=True,
        )
        return int(out.stdout.split()[0])
    except (OSError, subprocess.SubprocessError, ValueError, IndexError):
        pass
    # AMD reports its card's memory in sysfs.
    for device in sorted(Path("/sys/class/drm").glob("card*/device")):
        try:
            total = int((device / "mem_info_vram_total").read_text())
            used = int((device / "mem_info_vram_used").read_text())
        except (OSError, ValueError):
            continue
        return (total - used) // 2**20
    return None


class Card:
    """
    mode "free": on the card while there's room, leaving `reserve_mb` for
    everything else and using at most `budget_mb` (0: no limit); off it after
    `release_after` seconds without being spoken to. "always": as many layers
    as configured, kept there. "never": the processor only.
    """

    def __init__(
        self,
        mode: str = "free",
        budget_mb: int = 0,
        reserve_mb: int = 1024,
        release_after: int = 60,
    ):
        self.mode = mode if mode in ("free", "always", "never") else "free"
        self.budget_mb = max(0, int(budget_mb))
        self.reserve_mb = max(0, int(reserve_mb))
        self.release_after = max(5, int(release_after))

    @classmethod
    def configured(cls, config) -> "Card":
        return cls(
            mode=str(config.get("card.mode", "free")),
            budget_mb=config.get("card.budget_mb", 0),
            reserve_mb=config.get("card.reserve_mb", 1024),
            release_after=config.get("card.release_after", 60),
        )

    @property
    def lets_go(self) -> bool:
        """Whether the model leaves the card when it isn't needed."""
        return self.mode == "free"

    def layers(self, path: str, n_layers: int | None, wanted: int) -> int:
        """How many layers go on the card: `wanted` (-1 is all) if they fit
        the room, fewer if only some do, else none."""
        if self.mode == "never" or wanted == 0:
            return 0
        if self.mode == "always":
            return wanted
        free = free_mb()
        if free is None:
            # No card that can be asked: as configured.
            return wanted
        room = free - self.reserve_mb
        if self.budget_mb:
            room = min(room, self.budget_mb)
        size = Path(path).stat().st_size / 2**20
        if room >= size + OVERHEAD_MB:
            return wanted
        if not n_layers:
            return 0
        fit = int((room - OVERHEAD_MB) / (size / n_layers))
        if wanted > 0:
            fit = min(fit, wanted)
        return fit if fit >= MIN_LAYERS else 0

    def crowded(self) -> bool:
        """Something else needs the card: under half the reserve is left."""
        if not self.lets_go:
            return False
        free = free_mb()
        return free is not None and free < self.reserve_mb // 2
