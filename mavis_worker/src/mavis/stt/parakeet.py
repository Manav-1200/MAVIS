# mavis_worker/src/mavis/stt/parakeet.py
"""Hearing with NVIDIA's Parakeet TDT 0.6B, through sherpa-onnx.

More accurate than Whisper large-v3 at a quarter of its size, and it reads
the audio in one pass instead of writing text word by word, so it doesn't
invent sentences over silence. Fast enough on the processor (about 0.3 s
for a request), which keeps the graphics card for the language models.
Which Parakeet, and where it is, is chosen with `python -m mavis.choose`.
"""

import logging
import time
from pathlib import Path

import numpy as np

from .engine import prepare_audio

logger = logging.getLogger(__name__)

FILES = ("encoder.int8.onnx", "decoder.int8.onnx", "joiner.int8.onnx", "tokens.txt")


def missing(model_dir: str) -> list[str]:
    """The model's files not in `model_dir`."""
    folder = Path(model_dir).expanduser()
    return [f for f in FILES if not (folder / f).exists()]


class ParakeetEngine:
    """The same calls as the Whisper engine: transcribe, warm_up, unload."""

    def __init__(
        self, model_dir: str, threads: int = 0, confidence_threshold: float = 0.45
    ) -> None:
        self.model_dir = Path(model_dir).expanduser()
        self.threads = threads or 4
        self.confidence_threshold = confidence_threshold
        self._model = None
        # True while warm-up loads the model.
        self.loading = False
        # Parakeet doesn't say which language it heard.
        self.last_language: str | None = None

    def is_loaded(self) -> bool:
        return self._model is not None

    def _load(self):
        """The recogniser, loaded on first use."""
        if self._model is not None:
            return self._model
        try:
            import sherpa_onnx
        except ImportError as exc:
            raise RuntimeError("sherpa-onnx is not installed: pip install sherpa-onnx") from exc
        gone = missing(str(self.model_dir))
        if gone:
            raise RuntimeError(f"Parakeet's files aren't in {self.model_dir}: {', '.join(gone)}")
        started = time.perf_counter()
        d = self.model_dir
        self._model = sherpa_onnx.OfflineRecognizer.from_transducer(
            encoder=str(d / "encoder.int8.onnx"),
            decoder=str(d / "decoder.int8.onnx"),
            joiner=str(d / "joiner.int8.onnx"),
            tokens=str(d / "tokens.txt"),
            model_type="nemo_transducer",
            num_threads=self.threads,
        )
        logger.info("Parakeet loaded in %.1fs", time.perf_counter() - started)
        return self._model

    def warm_up(self) -> None:
        print("[stt] Warming up Parakeet...", flush=True)
        self.loading = True
        try:
            self._load()
        except RuntimeError as exc:
            print(f"[stt] Warm-up failed: {exc}", flush=True)
            return
        finally:
            self.loading = False
        print("[stt] Parakeet warm-up complete.", flush=True)

    def unload(self) -> None:
        self._model = None

    def transcribe(
        self,
        audio_bytes: bytes,
        sample_rate: int = 16000,
        bypass_confidence: bool = False,
        hints: str = "",
    ) -> tuple[str, float]:
        """(text, confidence 0–1), as the Whisper engine returns them.
        `hints` is taken for the same call but not used: Parakeet's word
        boosting made no difference in checks."""
        del hints
        model = self._load()
        audio = np.frombuffer(audio_bytes, dtype=np.float32)
        if audio.size == 0:
            return "", 0.0
        audio = prepare_audio(audio, sample_rate)
        if audio is None:
            return "", 0.0
        started = time.perf_counter()
        stream = model.create_stream()
        stream.accept_waveform(sample_rate, audio)
        model.decode_stream(stream)
        result = stream.result
        text = result.text.strip()
        if not text:
            return "", 0.0
        # Each piece's own probability, averaged: about 0.95 for clear
        # speech, 0.7 where a word was a guess.
        probs = np.asarray(result.ys_log_probs, dtype=np.float32)
        confidence = float(np.exp(probs.mean())) if probs.size else 1.0
        if not bypass_confidence and confidence < self.confidence_threshold:
            logger.info(
                "STT: low confidence, dropping (%.3f < %.3f)", confidence, self.confidence_threshold
            )
            return "", 0.0
        # No words in the log: only the core knows who it was said to.
        logger.info(
            "Transcribed (parakeet, %.2fs, conf=%.2f): %d words",
            time.perf_counter() - started,
            confidence,
            len(text.split()),
        )
        return text, confidence