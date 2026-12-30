# mavis_worker/src/mavis/tts/kokoro.py
# Kokoro TTS engine — returns base64-encoded WAV bytes.
# Requires: kokoro>=0.9.4, soundfile>=0.12.1, numpy

import base64
import io
import time
import warnings

import numpy as np
import soundfile as sf

# Free graphics memory needed to put the voice there: about 1 GB for Kokoro
# itself, and the rest left for the language model's working space.
GPU_ROOM_BYTES = 2 * 1024**3


def pick_device(wanted: str) -> str:
    """ "cuda" or "cpu". "auto" takes the graphics card only with room to spare."""
    if wanted in ("cuda", "cpu"):
        return wanted
    try:
        import torch

        if not torch.cuda.is_available():
            return "cpu"
        free, _total = torch.cuda.mem_get_info()
        return "cuda" if free >= GPU_ROOM_BYTES else "cpu"
    except (ImportError, RuntimeError):
        return "cpu"


def out_of_memory(error: Exception) -> bool:
    return "out of memory" in str(error).lower()


class KokoroEngine:
    def __init__(self, device: str = "auto", threads: int | None = None):
        self._threads = threads
        self.is_loaded = False
        self.last_activity = 0.0
        self._pipeline = None
        # Other languages' pipelines, sharing the one model.
        self._others: dict[str, object] = {}
        # Mixed voices, made once.
        self._mixed: dict[str, object] = {}
        self._lang_code = "a"  # American English
        self._wanted = device
        self._device = None

    def _load(self) -> None:
        if self._pipeline is not None:
            return
        self._device = self._device or pick_device(self._wanted)
        if self._threads:
            # On the processor, a share of the cores, not all of them.
            import torch

            torch.set_num_threads(self._threads)
        try:
            # Loading kokoro prints spaCy download chatter, and building the
            # pipeline trips two harmless torch warnings (LSTM dropout with
            # one layer; weight_norm deprecation) inside kokoro's own model
            # code. None are actionable here, so they're kept out of the log
            # for the import and construction only.
            with warnings.catch_warnings():
                warnings.simplefilter("ignore")
                from kokoro import KPipeline

                try:
                    self._pipeline = self._build(KPipeline)
                except Exception as e:
                    if self._device != "cuda" or not out_of_memory(e):
                        raise
                    # No room on the graphics card to load: the processor.
                    print("[kokoro] Graphics card is full; loading on the processor.")
                    self._device = "cpu"
                    self._pipeline = self._build(KPipeline)
            self.is_loaded = True
            print(f"[kokoro] Pipeline loaded ({self._device}).")
        except Exception as e:
            print(f"[kokoro] Failed to load pipeline: {e}")
            raise RuntimeError(f"Kokoro init failed: {e}") from e

    def synthesize(
        self, text: str, voice: str | None = None, speed: float = 1.0, lang_code: str = "a"
    ) -> str:
        """
        Synthesize text to speech, in Kokoro's language `lang_code`.
        Returns: base64-encoded WAV bytes (RIFF header, 24 kHz, mono, PCM_16).
        """
        self._load()
        self.last_activity = time.time()

        voice = voice or "af_heart"
        # Clamp speed to Kokoro's supported range
        speed = max(0.5, min(speed, 2.0))

        try:
            segments = self._speak(text, voice, speed, lang_code)
        except Exception as e:
            if self._device != "cuda" or not out_of_memory(e):
                raise RuntimeError(f"Kokoro synthesis failed: {e}") from e
            # The graphics card filled up: same voice, from the processor.
            print("[kokoro] Graphics card is full; speaking from the processor from now on.")
            self._move_to_cpu()
            try:
                segments = self._speak(text, voice, speed, lang_code)
            except Exception as e2:
                raise RuntimeError(f"Kokoro synthesis failed: {e2}") from e2

        if not segments:
            raise RuntimeError("Kokoro produced no audio segments")

        full_audio = np.concatenate(segments)

        # Kokoro outputs float32 [-1, 1]. soundfile writes this as standard WAV.
        buffer = io.BytesIO()
        sf.write(buffer, full_audio, 24000, format="WAV", subtype="PCM_16")
        buffer.seek(0)
        wav_bytes = buffer.read()

        if len(wav_bytes) < 44:
            raise RuntimeError(f"Kokoro produced truncated WAV ({len(wav_bytes)} bytes)")

        # Validate RIFF header
        if wav_bytes[:4] != b"RIFF" or wav_bytes[8:12] != b"WAVE":
            raise RuntimeError("Kokoro audio missing valid WAV header")

        return base64.b64encode(wav_bytes).decode("utf-8")

    def _build(self, pipeline_class):
        try:
            # Naming the repo explicitly silences "Defaulting repo_id to
            # hexgrad/Kokoro-82M" on every load.
            return pipeline_class(
                lang_code=self._lang_code, repo_id="hexgrad/Kokoro-82M", device=self._device
            )
        except TypeError:
            # kokoro releases before repo_id and device existed.
            return pipeline_class(lang_code=self._lang_code)

    def _pipeline_for(self, lang_code: str):
        """The pipeline for a language; another language's reads its words its
        own way, with the same model."""
        if lang_code == self._lang_code:
            return self._pipeline
        if lang_code not in self._others:
            from kokoro import KPipeline

            with warnings.catch_warnings():
                warnings.simplefilter("ignore")
                self._others[lang_code] = KPipeline(
                    lang_code=lang_code,
                    repo_id="hexgrad/Kokoro-82M",
                    model=self._pipeline.model,
                    device=self._device,
                )
        return self._others[lang_code]

    def _voice(self, voice: str, pipeline):
        """A voice by name, or a mix of voices by their shares."""
        from mavis.languages import voice_parts

        parts = voice_parts(voice)
        if len(parts) == 1 and parts[0][1] == 1.0:
            return parts[0][0]
        if voice not in self._mixed:
            total = sum(share for _, share in parts)
            self._mixed[voice] = sum(
                pipeline.load_voice(name) * (share / total) for name, share in parts
            )
        return self._mixed[voice]

    def _speak(self, text: str, voice: str, speed: float, lang_code: str = "a") -> list[np.ndarray]:
        segments: list[np.ndarray] = []
        pipeline = self._pipeline_for(lang_code)
        for _gs, _ps, audio in pipeline(text, voice=self._voice(voice, pipeline), speed=speed):
            if audio is not None and len(audio) > 0:
                segments.append(audio)
        return segments

    def _move_to_cpu(self) -> None:
        self._pipeline = None
        self._others.clear()
        self._mixed.clear()
        self._device = "cpu"
        try:
            import torch

            torch.cuda.empty_cache()
        except (ImportError, RuntimeError):
            pass
        self._load()

    def unload(self) -> None:
        self._pipeline = None
        self._others.clear()
        self._mixed.clear()
        self.is_loaded = False
        print("[kokoro] Unloaded.")

    def warm_up(self, voice: str = "af_heart", lang_code: str = "a") -> None:
        """Pre-load spaCy model and warm the torch cache, with the voice and
        accent that will speak."""
        self._load()
        # Synthesize one silent token to force lazy init
        self.synthesize("hello", voice=voice, lang_code=lang_code)
        print("[kokoro] Warm-up complete.")