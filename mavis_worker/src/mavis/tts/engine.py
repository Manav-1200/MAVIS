# mavis_worker/src/mavis/tts/engine.py
# TTS engine facade — delegates to Kokoro. Falls back to Piper if Kokoro fails.
# Another language is spoken by Kokoro if it has it, else by a Piper voice
# for it (tts/voices.py).

import os
import sys
import time
from pathlib import Path

from mavis.languages import KOKORO, kokoro_language
from mavis.tts import voices

# How long a reply waits for its language's voice to finish downloading;
# the core gives up on a reply after 20 seconds.
VOICE_WAIT = 12


def voice_engine(configured: str = "kokoro") -> str:
    """MAVIS_TTS_ENGINE, else the configured one ([voice_out] engine)."""
    return (os.environ.get("MAVIS_TTS_ENGINE") or configured or "kokoro").strip().lower()


class TTSEngine:
    def __init__(
        self,
        device: str = "auto",
        threads: int | None = None,
        engine: str = "kokoro",
        voice: str = "af_heart",
        piper_voice: str = "en_US-lessac-medium",
        accent: str = "",
    ):
        self._engine = engine
        self.engine = engine
        # The English voices ([voice_out] voice, piper_voice) and how words
        # are read ([voice_out] accent; else the voice's own).
        self.voice = voice or "af_heart"
        self.accent = accent
        self.piper_voice = piper_voice or "en_US-lessac-medium"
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

    def synthesize(self, text: str, voice=None, speed=1.0, language: str = "en") -> str:
        """
        Returns base64-encoded WAV audio, in `language`.
        Kokoro, unless Piper is chosen or Kokoro doesn't speak the language;
        Piper also when Kokoro fails.
        """
        use_kokoro = voice_engine(self._engine) != "piper" and language in KOKORO

        if use_kokoro:
            try:
                engine = self._init_kokoro()
                lang_code, own_voice = KOKORO[language]
                # The voice asked for is an English one; another language has its own.
                chosen = (voice or self.voice) if language == "en" else own_voice
                if language == "en":
                    lang_code = kokoro_language(chosen, self.accent)
                b64 = engine.synthesize(text, voice=chosen, speed=speed, lang_code=lang_code)
                self.is_loaded = engine.is_loaded
                self.last_activity = time.time()
                return b64
            except (RuntimeError, OSError, ImportError, ValueError) as e:
                print(f"[tts] Kokoro failed ({e}), falling back to Piper")

        result = self._synthesize_piper(text, language)
        self.last_activity = time.time()
        return result

    def _piper_voice(self, language: str) -> str:
        """The Piper voice for a language: the chosen one for English, else
        that language's, fetched if it isn't here yet."""
        english = os.environ.get(
            "MAVIS_VOICE_MODEL", str(voices.FOLDER / f"{self.piper_voice}.onnx")
        )
        if language == "en":
            return english
        voices.prepare(language)
        found = voices.wait_for(language, VOICE_WAIT)
        if found is None:
            raise RuntimeError(f"no voice for {language} yet")
        return str(found)

    def _synthesize_piper(self, text: str, language: str = "en") -> str:
        """Use piper-tts as a fallback; returns WAV base64."""
        import base64
        import subprocess
        import tempfile

        model = self._piper_voice(language)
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
            self._init_kokoro().warm_up(self.voice, kokoro_language(self.voice, self.accent))
            self.last_activity = time.time()
        except (RuntimeError, OSError, ImportError, ValueError) as e:
            print(f"[tts] Warm-up failed: {e}")