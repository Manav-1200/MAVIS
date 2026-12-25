# mavis_worker/src/mavis/tts/engine.py
# TTS engine facade — delegates to Kokoro. Falls back to Piper if Kokoro fails.

import os
import sys
import time
from pathlib import Path


def voice_engine(configured: str = "kokoro") -> str:
    """MAVIS_TTS_ENGINE, else the configured one ([voice_out] engine)."""
    return (os.environ.get("MAVIS_TTS_ENGINE") or configured or "kokoro").strip().lower()


class TTSEngine:
    def __init__(self, device: str = "auto", threads: int | None = None, engine: str = "kokoro"):
        self._engine = engine
        self._device = device
        self._threads = threads
        self.is_loaded = False
        self.last_activity = 0.0
        self._kokoro = None
        self._piper = None

    def _init_kokoro(self):
        if self._kokoro is None:
            from mavis.tts.kokoro import KokoroEngine

            self._kokoro = KokoroEngine(device=self._device, threads=self._threads)
        return self._kokoro

    def synthesize(self, text: str, voice=None, speed=1.0) -> str:
        """
        Returns base64-encoded WAV audio.
        Kokoro, unless Piper is chosen; Piper also when Kokoro fails.
        """
        use_kokoro = voice_engine(self._engine) != "piper"

        if use_kokoro:
            try:
                engine = self._init_kokoro()
                b64 = engine.synthesize(text, voice=voice, speed=speed)
                self.is_loaded = engine.is_loaded
                self.last_activity = time.time()
                return b64
            except (RuntimeError, OSError, ImportError, ValueError) as e:
                print(f"[tts] Kokoro failed ({e}), falling back to Piper")

        result = self._synthesize_piper(text)
        self.last_activity = time.time()
        return result

    def _synthesize_piper(self, text: str) -> str:
        """Use piper-tts as a fallback; returns WAV base64."""
        import base64
        import subprocess
        import tempfile

        model = os.environ.get(
            "MAVIS_VOICE_MODEL",
            os.path.expanduser("~/.local/share/piper-voices/en_US-lessac-medium.onnx"),
        )
        config_path = model + ".json"
        if not os.path.exists(model) or not os.path.exists(config_path):
            raise RuntimeError(f"Piper model or config missing: {model}")

        with tempfile.NamedTemporaryFile(suffix=".wav", delete=False) as tmp:
            out_path = tmp.name

        # Piper comes with the worker: beside its Python, even off PATH.
        beside = Path(sys.executable).with_name("piper")
        try:
            subprocess.run(
                [
                    str(beside) if beside.exists() else "piper",
                    "--model",
                    model,
                    "--output_file",
                    out_path,
                    "--config",
                    config_path,
                ],
                input=text.encode(),
                capture_output=True,
                check=True,
                # A Piper that hangs would silence MAVIS for the rest of the run.
                timeout=60,
            )
            with open(out_path, "rb") as f:
                wav_bytes = f.read()
            return base64.b64encode(wav_bytes).decode("utf-8")
        finally:
            if os.path.exists(out_path):
                os.remove(out_path)

    def unload(self) -> None:
        if self._kokoro:
            self._kokoro.unload()
        self.is_loaded = False
        self.last_activity = 0.0

    def warm_up(self) -> None:
        # With Piper chosen, Kokoro would only take a gigabyte for nothing.
        if voice_engine(self._engine) == "piper":
            return
        try:
            self._init_kokoro().warm_up()
            self.last_activity = time.time()
        except (RuntimeError, OSError, ImportError, ValueError) as e:
            print(f"[tts] Warm-up failed: {e}")