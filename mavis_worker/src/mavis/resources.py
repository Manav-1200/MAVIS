# mavis_worker/src/mavis/resources.py
"""How much of the processor MAVIS may use, and how much it did use.

MAVIS is always on, so everyday work uses a share of the processor rather
than all of it: an answer shouldn't make the whole machine spike."""

import os
import time

# [worker] cpu_share: everyday work (hearing, the voice on the processor,
# a model on the processor) uses at most this share of the cores.
DEFAULT_SHARE = 0.5


def cores() -> int:
    """The cores this process may run on."""
    try:
        return len(os.sched_getaffinity(0))
    except AttributeError:
        return os.cpu_count() or 2


def threads(share: float = DEFAULT_SHARE) -> int:
    """How many threads a share of the cores comes to; at least one."""
    count = cores()
    return max(1, min(count, round(count * share)))


class Usage:
    """Times a piece of work and logs how much of the processor it took:
    `with Usage("stt"): ...`. Process-wide, so work running alongside counts."""

    def __init__(self, name: str):
        self.name = name

    def __enter__(self):
        self._cpu = time.process_time()
        self._wall = time.perf_counter()
        return self

    def __exit__(self, *_):
        wall = time.perf_counter() - self._wall
        busy = (time.process_time() - self._cpu) / wall if wall > 0 else 0.0
        print(
            f"[worker] {self.name}: {wall:.2f}s, {busy:.1f} cores on average"
            f" ({100 * busy / cores():.0f}% of the processor)",
            flush=True,
        )
        return False
