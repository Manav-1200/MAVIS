# mavis_worker/src/mavis/stt/engine.py
"""
MAVIS STT Engine — wraps faster-whisper for local speech-to-text.
Lazy-loads the model and supports idle unload to reclaim VRAM.
"""

from __future__ import annotations

import gc
import logging
import os
import re
import time

import numpy as np

logger = logging.getLogger("mavis.stt")

# Tried, from disk only, when the configured model can't be loaded.
FALLBACK_MODELS = ("small.en", "small", "base.en", "base")

# Speech detection — which parts of the audio are someone talking.
#
# Whisper always produces fluent text, even from a fan: that's where
# "Thank you for watching, please subscribe..." came from. The earlier fix
# was a list of phrases to delete, and every new hallucination would have
# meant another entry, forever. Instead, Silero VAD — a small neural model
# trained to tell speech from everything else — marks the speech, and
# Whisper is given only that. No speech, no Whisper call, nothing to invent.
#
# Silero ships inside faster-whisper (with onnxruntime), so this adds no
# dependency. Against white, pink, brown and fan-like noise at three levels
# it reports no speech, while a phrase mixed into the same noise is found
# with correct boundaries wherever it is audible.
#
# min_silence 500 ms matches the Rust side's end-of-utterance pause, so a
# pause inside a sentence doesn't split it; speech_pad 300 ms keeps word
# onsets and endings Silero is conservative about.
SPEECH_GATE_OPTIONS = {
    "threshold": 0.5,
    "min_speech_duration_ms": 250,
    "min_silence_duration_ms": 500,
    "speech_pad_ms": 300,
}


def _speech_gate_enabled() -> bool:
    """MAVIS_SPEECH_GATE=0 turns the gate off — for diagnosing dropped speech only."""
    return os.environ.get("MAVIS_SPEECH_GATE", "1").lower() not in ("0", "false", "off")


# Beam width for decoding.
BEAM_SIZE = 2


def _preload_cuda_libraries() -> None:
    """Load the CUDA maths and cuDNN libraries that came with PyTorch (the
    nvidia-* pip packages), so speech recognition on the graphics card finds
    them. It looks only on the system's library path, where Arch has no
    libcublas.so.12, so it failed and the processor heard instead."""
    import ctypes
    import importlib.util
    from pathlib import Path

    spec = importlib.util.find_spec("nvidia")
    if spec is None or not spec.submodule_search_locations:
        return
    libraries: list[Path] = []
    for root in spec.submodule_search_locations:
        for package in ("cublas", "cudnn"):
            libraries += sorted((Path(root) / package / "lib").glob("lib*.so.*"))
    # Some need others loaded first: keep going while anything new loads.
    waiting = libraries
    while waiting:
        failed = []
        for library in waiting:
            try:
                ctypes.CDLL(str(library), mode=ctypes.RTLD_GLOBAL)
            except OSError:
                failed.append(library)
        if len(failed) == len(waiting):
            break
        waiting = failed


def prepare_audio(audio: np.ndarray, sample_rate: int) -> np.ndarray | None:
    """The level brought inside full scale, and None when the speech check
    finds no speech in it. Both speech engines hear only what passes."""
    duration = audio.size / sample_rate

    # Bring the level back inside range before anything looks at it.
    #
    # Audio has been arriving at peak 2.2–2.3 — more than twice full
    # scale — because the capture gain is set above 100%. Whisper and
    # the speech detector both expect samples in [-1, 1]; feeding them
    # double that distorts everything downstream of it. Scaling can't
    # restore a waveform the microphone itself squared off, but where
    # the overshoot came from gain applied after capture, which a peak
    # well above 1.0 suggests, this recovers it exactly.
    peak_in = float(np.abs(audio).max())
    if peak_in > 1.0:
        audio = (audio / peak_in) * 0.95
        print(
            f"[stt] Input at {peak_in:.2f}× full scale — scaled down. "
            "Lower the capture gain a step: wpctl set-volume @DEFAULT_AUDIO_SOURCE@ 10%-",
            flush=True,
        )

    gate = _speech_gate_enabled()
    if gate:
        from faster_whisper.vad import VadOptions, get_speech_timestamps

        speech = get_speech_timestamps(audio, VadOptions(**SPEECH_GATE_OPTIONS))
        speech_s = sum(t["end"] - t["start"] for t in speech) / sample_rate
        peak = float(np.abs(audio).max())
        logger.info(
            "STT input: %.2fs audio, %.2fs speech in %d region(s), peak=%.3f",
            duration,
            speech_s,
            len(speech),
            peak,
        )
        if peak >= 0.99 and peak_in <= 1.0:
            # A peak at exactly 1.000 means the signal is hitting the
            # ceiling and the waveform is being squared off. Whisper degrades badly on that, and
            # no threshold or model change compensates — the input has
            # to be quieter.
            print(
                f"[stt] Microphone is CLIPPING (peak {peak:.2f}, should stay under 1.0). "
                "Lower the input gain a step: wpctl set-volume @DEFAULT_AUDIO_SOURCE@ 10%-",
                flush=True,
            )
        if not speech:
            print(
                f"[stt] No speech in {duration:.2f}s of audio — not transcribing",
                flush=True,
            )
            return None
    else:
        logger.info("STT input: %.2fs audio, speech gate OFF", duration)
    return audio


class STTEngine:
    """
    AI-agnostic STT wrapper. Currently backed by faster-whisper.

    Defaults to CPU / int8 to avoid competing with the LLM for VRAM.
    If you have headroom (e.g. Phi-3 unloaded), set device="cuda"
    and compute_type="float16" in worker config.
    """

    def __init__(
        self,
        model_size: str = "base",
        device: str = "cpu",
        compute_type: str = "int8",
        confidence_threshold: float = 0.45,
        threads: int = 0,
        language: str = "en",
    ) -> None:
        self.model_size = model_size
        # "auto": Whisper hears which language it is. An English-only model
        # (".en") can't, so it stays English.
        self.language = language if not model_size.endswith(".en") else "en"
        if language == "auto" and self.language == "en":
            logger.warning("STT: %s hears English only; language stays English", model_size)
        # The language of the last thing heard, with "auto"; else the set one.
        self.last_language: str | None = None if self.language == "auto" else self.language
        # Processor threads for recognition; 0 lets it pick (all cores).
        self.threads = threads
        self.device = device
        self.compute_type = compute_type
        self.confidence_threshold = confidence_threshold
        self._model: object | None = None
        self._last_activity = time.time()
        # True while warm-up loads (or downloads) the model.
        self.loading = False

    @property
    def _hotwords(self) -> dict[str, str]:
        """faster-whisper 1.0.2 and later take hot words; earlier ones don't."""
        import inspect

        takes = "hotwords" in inspect.signature(self._model.transcribe).parameters
        return {"hotwords": "Mavis"} if takes else {}

    # ------------------------------------------------------------------ #
    # Lifecycle
    # ------------------------------------------------------------------ #
    def _load(self) -> None:
        """Lazy-load the faster-whisper model."""
        if self._model is not None:
            return

        try:
            from faster_whisper import WhisperModel
        except ImportError as exc:
            raise RuntimeError(
                "faster-whisper is not installed. Run: pip install faster-whisper"
            ) from exc

        if self.device == "cuda":
            _preload_cuda_libraries()
        logger.info(
            "Loading STT model: size=%s device=%s compute_type=%s",
            self.model_size,
            self.device,
            self.compute_type,
        )
        try:
            self._model = WhisperModel(
                self.model_size,
                device=self.device,
                compute_type=self.compute_type,
                cpu_threads=self.threads,
            )
        # Any failure, not only the offline ones: a download cut off midway
        # raises the HTTP library's own errors.
        except Exception as exc:
            # Not downloaded and no network: a model already on disk hears
            # worse, but hearing worse beats not hearing at all.
            for other in FALLBACK_MODELS:
                if other == self.model_size:
                    continue
                try:
                    self._model = WhisperModel(
                        other,
                        device=self.device,
                        compute_type=self.compute_type,
                        cpu_threads=self.threads,
                        local_files_only=True,
                    )
                except (OSError, ValueError):
                    continue
                logger.warning(
                    "Speech model %s couldn't be loaded (%s); using %s, already downloaded",
                    self.model_size,
                    type(exc).__name__,
                    other,
                )
                break
            else:
                raise RuntimeError(
                    f"speech model {self.model_size} isn't downloaded and couldn't be "
                    "fetched; start MAVIS once with the network on"
                ) from exc
        logger.info("STT model loaded.")

    @staticmethod
    def repo_for(model_size: str) -> str:
        """
        Where faster-whisper downloads a model name from.

        Not looked up in faster_whisper itself: importing it imports
        huggingface_hub, which reads HF_HUB_OFFLINE once at import, before
        the worker has decided it.
        """
        if "/" in model_size:
            return model_size
        if model_size in ("turbo", "large-v3-turbo"):
            return "mobiuslabsgmbh/faster-whisper-large-v3-turbo"
        if model_size.startswith("distil-"):
            return f"Systran/faster-distil-whisper-{model_size.removeprefix('distil-')}"
        return f"Systran/faster-whisper-{model_size}"

    def warm_up(self) -> None:
        """Pre-load the model so first request doesn't block on download."""
        print("[stt] Warming up model...", flush=True)
        self.loading = True
        try:
            self._load()
        except RuntimeError as exc:
            # Ran in a thread nobody waits on: unlogged, it surfaced as a
            # bare "Future exception was never retrieved" traceback.
            print(f"[stt] Warm-up failed: {exc}", flush=True)
            return
        finally:
            self.loading = False
        print("[stt] Model warm-up complete.", flush=True)

    def unload(self) -> None:
        """Aggressively unload the model and free GPU memory."""
        if self._model is None:
            return

        logger.info("Unloading STT model...")
        del self._model
        self._model = None
        gc.collect()

        # Best-effort CUDA cache clear
        try:
            import torch

            torch.cuda.empty_cache()
            logger.info("STT CUDA cache cleared.")
        except Exception:  # noqa: BLE001, S110
            pass

        logger.info("STT model unloaded.")

    # ------------------------------------------------------------------ #
    # Inference
    # ------------------------------------------------------------------ #
    def transcribe(
        self,
        audio_bytes: bytes,
        sample_rate: int = 16000,
        bypass_confidence: bool = False,
        hints: str = "",
    ) -> tuple[str, float]:
        """
        Transcribe raw PCM audio (float32, mono, 16 kHz).

        Args:
            audio_bytes: Raw float32 little-endian PCM.
            sample_rate: Expected sample rate (must match audio data).
            bypass_confidence: If True, skip the confidence gate (active listen).
            hints: Names on this machine (its apps), so Whisper expects them.

        Returns:
            (text, confidence). Text is empty when there was no speech, or
            when what came back was too unreliable to use. Confidence is
            Whisper's own average, mapped to 0–1; the caller decides what
            to do with a borderline one.
        """
        self._load()
        self._last_activity = time.time()

        audio = np.frombuffer(audio_bytes, dtype=np.float32)
        if audio.size == 0:
            return "", 0.0

        audio = prepare_audio(audio, sample_rate)
        if audio is None:
            return "", 0.0
        gate = _speech_gate_enabled()

        segments, info = self._model.transcribe(
            audio,
            # A narrow beam: a wide one costs most of the wait on the
            # processor for little difference in short spoken requests.
            beam_size=BEAM_SIZE,
            best_of=BEAM_SIZE,
            # 2.0 → 1.0 (the standard setting). Patience widens the beam
            # search beyond beam_size; doubling it roughly doubled decode
            # time for no difference observed in the transcripts.
            patience=1.0,
            temperature=0.0,
            language=None if self.language == "auto" else self.language,
            condition_on_previous_text=False,
            # Whisper sees only the speech regions (see SPEECH_GATE_OPTIONS).
            vad_filter=gate,
            vad_parameters=SPEECH_GATE_OPTIONS if gate else None,
            # Which rare words exist: her name and this machine's apps, so a
            # weak signal resolves to them. Not a filter, and kept short:
            # every word of it is read again on each transcription.
            initial_prompt=(f"Apps: {hints}. " if hints else "") + "Talking to Mavis.",
            # Her name, weighed harder than the prompt alone: without it
            # "Mavis" is often heard as "movies".
            **self._hotwords,
        )

        # Consume generator so we can inspect per-segment confidence
        segments = list(segments)

        segment_confidences = []
        raw_parts = []
        for seg in segments:
            # Whisper's own verdict on a segment: likely no speech and not
            # confidently decoded, or suspiciously repetitive. The standard
            # thresholds from openai/whisper's transcribe(). This drops a
            # hallucinated segment on its own instead of relying on the
            # average over the whole utterance.
            no_speech = getattr(seg, "no_speech_prob", 0.0)
            logprob = getattr(seg, "avg_logprob", 0.0)
            compression = getattr(seg, "compression_ratio", 1.0)
            if (no_speech > 0.6 and logprob < -1.0) or compression > 2.4:
                logger.info(
                    "STT: dropping segment (no_speech=%.2f logprob=%.2f compression=%.2f)",
                    no_speech,
                    logprob,
                    compression,
                )
                continue
            raw_parts.append(seg.text)
            # avg_logprob is (-inf, 0]. Map to [0, 1] via exp.
            conf = float(np.exp(seg.avg_logprob)) if hasattr(seg, "avg_logprob") else 1.0
            segment_confidences.append(conf)

        avg_confidence = float(np.mean(segment_confidences)) if segment_confidences else 0.0

        raw_text = " ".join(raw_parts).strip()
        text = self._deduplicate_repetition(raw_text)
        if not text:
            return "", 0.0

        # Confidence gate: drop ambient noise / hallucinations
        if not bypass_confidence and avg_confidence < self.confidence_threshold:
            logger.info(
                "STT: low confidence, dropping (avg=%.3f < %.3f)",
                avg_confidence,
                self.confidence_threshold,
            )
            return "", 0.0

        if self.language == "auto":
            # A guess this unsure isn't worth answering in.
            sure = info.language_probability >= 0.5
            self.last_language = info.language if sure else None

        # No words in the log: what wasn't said to MAVIS isn't kept, and
        # only the core knows who it was said to. It logs what was.
        logger.info(
            "Transcribed (%s, prob=%.2f, conf=%.2f): %d words",
            info.language,
            info.language_probability,
            avg_confidence,
            len(text.split()),
        )
        return text, avg_confidence

    @staticmethod
    def _deduplicate_repetition(text: str) -> str:
        """
        Collapse repeated phrases that faster-whisper hallucinates.
        Handles both sentence-level ('Hi. Hi.') and phrase-level loops
        ('go to the airport... go to the airport...').
        """
        if not text or len(text.split()) < 4:
            return text

        words = text.split()
        cleaned = words[:]
        changed = False

        # --- Pass 1: phrase-level dedup (4+ word windows, 3+ repeats) ---
        for window in range(4, len(words) // 3 + 1):
            i = 0
            pass_cleaned = []
            while i < len(cleaned):
                phrase = cleaned[i : i + window]
                if len(phrase) < window:
                    pass_cleaned.extend(phrase)
                    break

                # Count consecutive repeats
                repeat_count = 1
                j = i + window
                while j + window <= len(cleaned) and cleaned[j : j + window] == phrase:
                    repeat_count += 1
                    j += window

                if repeat_count >= 3:
                    # Strong hallucination — keep one
                    pass_cleaned.extend(phrase)
                    i = j
                    changed = True
                elif repeat_count == 2:
                    # Possible emphasis — keep two
                    pass_cleaned.extend(phrase * 2)
                    i = j
                    changed = True
                else:
                    pass_cleaned.append(cleaned[i])
                    i += 1

            if changed:
                cleaned = pass_cleaned
                break  # One pass is enough; avoids over-aggression

        result = " ".join(cleaned)

        # --- Pass 2: sentence-level dedup (safety net) ---
        parts = re.split(r"([.!?]+(?:\s+|$))", result)
        output = []
        prev_phrase = None

        # Step through (sentence, punctuation) pairs. The range runs to
        # len(parts), not len(parts) - 1: re.split leaves any text after the
        # last punctuation mark as a final unpaired element, and stopping
        # early threw it away — an unpunctuated transcript came back empty,
        # and "Hi. open webby" lost its command.
        for i in range(0, len(parts), 2):
            phrase = parts[i].strip()
            punct = parts[i + 1] if i + 1 < len(parts) else ""
            if not phrase:
                continue
            if phrase.lower() == prev_phrase:
                continue
            output.append((phrase + punct).strip())
            prev_phrase = phrase.lower()

        return " ".join(output)

    # ------------------------------------------------------------------ #
    # Idle monitoring
    # ------------------------------------------------------------------ #
    @property
    def last_activity(self) -> float:
        return self._last_activity

    def is_loaded(self) -> bool:
        return self._model is not None