# mavis_worker/src/mavis/core/config.py
"""
MAVIS Configuration Manager

Loads, validates, and provides access to the MAVIS configuration.
"""

from __future__ import annotations

import tomllib
from pathlib import Path
from typing import Any

from mavis.core.constants import DEFAULT_CONFIG_FILE
from mavis.core.paths import CONFIG_DIR

# The repository's config/config.toml, which the core reads too. The worker
# only looked in ~/.config/mavis, so [stt] in the repo never applied.
REPO_CONFIG = Path(__file__).resolve().parents[4] / "config" / DEFAULT_CONFIG_FILE


# This computer's models, written by `python -m mavis.choose`. Kept out of
# the repository, so one person's choice isn't everyone's default.
CHOSEN = CONFIG_DIR / "chosen.toml"


def _default_path() -> Path:
    user = CONFIG_DIR / DEFAULT_CONFIG_FILE
    if user.exists() or not REPO_CONFIG.exists():
        return user
    return REPO_CONFIG


class ConfigurationError(Exception):
    """Raised when the configuration is invalid."""


class AppConfig:
    """Loads and manages the MAVIS configuration."""

    def __init__(self, config_path: Path | None = None) -> None:
        self._config_path = config_path or _default_path()
        self._data: dict[str, Any] = {}

    @property
    def path(self) -> Path:
        return self._config_path

    @property
    def data(self) -> dict[str, Any]:
        return self._data

    def load(self) -> None:
        try:
            if self._config_path.exists():
                with self._config_path.open("rb") as file:
                    self._data = tomllib.load(file)
            else:
                self._data = self._default_config()
            # This computer's chosen models, with or without the settings file.
            if CHOSEN.exists():
                with CHOSEN.open("rb") as file:
                    for section, values in tomllib.load(file).items():
                        if isinstance(values, dict):
                            self._data.setdefault(section, {}).update(values)
        except Exception as exc:
            raise ConfigurationError(f"Failed to load configuration: {exc}") from exc

        self._validate()

    def reload(self) -> None:
        self.load()

    def get(self, key: str, default: Any = None) -> Any:
        value: Any = self._data
        for part in key.split("."):
            if not isinstance(value, dict):
                return default
            value = value.get(part)
            if value is None:
                return default
        return value

    @staticmethod
    def _default_config() -> dict[str, Any]:
        return {
            "logging": {"level": "INFO"},
            # The same settings as config/config.toml, for when that file is
            # missing; the models are chosen with `python -m mavis.choose`.
            "builtin": {
                "path": "",
                "n_ctx": 8192,
                "n_gpu_layers": -1,
            },
            "model": {
                "path": "",
                "n_ctx": 8192,
                "n_gpu_layers": -1,
                "think": True,
            },
            "worker": {
                "idle_timeout": 1800,
                "work_idle_timeout": 90,
            },
            "stt": {"engine": "parakeet", "model": "small.en", "device": "auto"},
            "voice_out": {
                "device": "cpu",
                "engine": "kokoro",
                "voice": "af_heart",
                "piper_voice": "en_US-lessac-medium",
                "accent": "",
            },
            "card": {"mode": "free", "budget_mb": 0, "reserve_mb": 1024, "release_after": 60},
        }

    def _validate(self) -> None:
        # A mistyped level is told and set to INFO: it never stops the worker.
        valid_levels = {"DEBUG", "INFO", "WARNING", "ERROR", "CRITICAL"}
        level = str(self.get("logging.level", "INFO")).upper()
        if level not in valid_levels:
            print(
                f"[worker] [logging] level {level!r} isn't one of {sorted(valid_levels)}; using INFO",
                flush=True,
            )
            level = "INFO"
        self._data.setdefault("logging", {})["level"] = level


def load_config() -> AppConfig:
    """Load and return the MAVIS configuration."""
    cfg = AppConfig()
    cfg.load()
    return cfg


# Global instance for convenience
config = AppConfig()
config.load()