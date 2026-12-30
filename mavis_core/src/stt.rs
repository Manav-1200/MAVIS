// mavis_core/src/stt.rs
//! MAVIS STT Manager — Rust runtime side

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Device, SampleFormat, SampleRate, SupportedStreamConfig};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use log::{error, info, warn};

use crate::event_bus::EventBus;
use crate::models::event::{Event, EventType};

// ---------------------------------------------------------------------------
// Config
// ---------------------------------------------------------------------------

/// An utterance, when speech in it was first heard, when it ended, and
/// whether any of it was heard while MAVIS's voice (or its echo) was in
/// the room, so it may be MAVIS heard back.
pub type Utterance = (Vec<f32>, std::time::Instant, std::time::Instant, bool);

/// Speech starting, and an utterance ending and being shipped.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Speech {
    Started,
    Ended,
}

#[derive(Clone, Debug)]
pub struct SttConfig {
    pub sample_rate: u32,
    pub silence_duration_ms: u64,
    pub min_speech_duration_ms: u64,
    pub frame_duration_ms: u64,
    pub soft_max_duration_ms: u64,
    pub grace_silence_ms: u64,
    pub hard_max_duration_ms: u64,
    pub min_max_energy: f32,
}

impl Default for SttConfig {
    fn default() -> Self {
        Self {
            sample_rate: 16000,
            // 600ms → 500ms. This is dead time on every exchange: the user
            // has stopped talking and MAVIS is still waiting to be sure.
            // Floor is set by measurement, not preference — the longest
            // sub-threshold dip observed *inside* real speech was 450ms at
            // the current 0.06 end threshold, so anything at or below that
            // splits sentences mid-thought. 500ms keeps a 50ms margin.
            // Going lower means raising SPEECH_END_THRESHOLD first.
            silence_duration_ms: 500,
            min_speech_duration_ms: 250,
            frame_duration_ms: 30,
            // Past this much actual speech, switch to a short grace-period
            // pause detector instead of waiting for a full 600ms pause —
            // ends at the next natural gap instead of chopping mid-word.
            soft_max_duration_ms: 20000,
            grace_silence_ms: 150,
            // Absolute ceiling regardless of pauses. Measured in buffered
            // wall-clock time (not speech-frame count) since that's what
            // actually bounds memory — a rare last resort, not the normal path.
            // 45 s → 30 s: nobody gives a desktop assistant a 30-second
            // command, and when this fires it's always been noise.
            hard_max_duration_ms: 30000,
            // Measured speech median is 0.104, silence median 0.033. This
            // gate rejects whole utterances that never got loud enough to
            // be real speech.
            // 0.10 dropped whole sentences from a quieter microphone.
            min_max_energy: 0.07,
        }
    }
}

// Thresholds: absolute minimums plus a part relative to the room's noise.
// The minimums decide in a quiet room (silence about 0.03, speech onset
// about 0.15, quiet syllables down to 0.04); in a louder one the ratios
// take over, so steady noise never reads as speech and the end of speech
// is still heard. Higher ratios went deaf to speech a little louder than
// the room. Confirmation frames and the worker's own speech check keep
// noise out.
const SPEECH_START_MIN: f32 = 0.05;
const SPEECH_END_MIN: f32 = 0.04;
const START_RATIO: f32 = 1.8;
const END_RATIO: f32 = 1.5;

/// A too-quiet mic: this many bursts of sound in this many seconds, each
/// above the room but under the speech threshold, and none heard as speech.
const QUIET_BURSTS: usize = 4;
const QUIET_WINDOW_SECS: u64 = 30;
const QUIET_MIN: f32 = 0.008;

/// Below this the whole time, the input gives digital silence: any working
/// microphone hears more than that in a quiet room.
const SILENT: f32 = 0.002;

/// Where the floor starts before calibration: the measured silence median.
const INITIAL_NOISE_FLOOR: f32 = 0.035;
/// Upper bound on the floor. At 0.25 the start threshold is already 0.45;
/// beyond that the microphone is clipping and no threshold helps.
const MAX_NOISE_FLOOR: f32 = 0.25;

/// Frames (30 ms) spent measuring the room after the stream settles,
/// before any detection. Starting from a guessed floor is what let the
/// very first frames of a noisy room read as speech.
const CALIBRATION_FRAMES: usize = 30;

/// Floor tracking between utterances: follows quiet quickly and noise
/// slowly, so a word's onset can't drag the floor up under itself, while a
/// fan that spins up is still learned in a second or two.
const FLOOR_FALL_RATE: f32 = 0.2;
const FLOOR_RISE_RATE: f32 = 0.02;

/// Energy smoothing (EMA weight of the newest frame). Raw 30 ms frames of
/// steady noise flicker above and below any threshold, and one loud frame
/// would reset the silence count; smoothing turns fan noise into a flat
/// line and fills the brief dips inside words. ~70 ms time constant, so an
/// utterance end is noticed at most a frame or two later.
const SMOOTHING: f32 = 0.4;

/// While speaking: if the quietest moment in this many frames is still
/// above the end threshold, it isn't speech that's holding the utterance
/// open — real speech always dips between words and breaths. It's the room.
/// Re-measure the floor from that quietest moment and let the utterance end.
/// ~2.7 s: this is what turns a 45 s stuck recording into ~3 s.
const REBASELINE_FRAMES: usize = 90;

/// Audio kept after the last loud frame when trimming an utterance's tail.
const TAIL_PADDING_MS: usize = 300;

// Barge-in — hearing the user while MAVIS is talking.
//
// The microphone stays open during playback, so MAVIS can be stopped
// mid-reply. The audio is analysed against a threshold raised above its
// own voice:
// `echo_level` tracks how loud playback sounds in the microphone, and it
// takes twice that to count as someone speaking. When it triggers, the
// caller kills playback, and the utterance continues as a normal one.
//
// The ratio is the trade-off: lower and MAVIS interrupts itself, higher
// and the user has to shout. Simulated against MAVIS's own voice at four
// levels: at 2.0 even a voice twice as loud as the echo failed to break
// through, because smoothing never lets a syllable reach its full height
// between gaps. 1.4, with a shorter confirmation while playback is on,
// breaks through at 1.5x and never triggered on MAVIS's own speech.
// `MAVIS_BARGE_IN=0` restores the old mute-while-speaking behaviour.
const BARGE_IN_RATIO: f32 = 1.3;
/// Loud frames over MAVIS's voice before its playback is paused: 360 ms.
/// At 150 ms nearly every pause was noise, each a stutter. Shorter speech
/// is still heard: a lone "stop" is transcribed
/// and acted on, it just doesn't pause playback on its own.
const BARGE_IN_CONFIRM_FRAMES: usize = 12;
/// The echo estimate is the loudest MAVIS has been heard recently, not an
/// average: an average sits below the syllable peaks, and every peak then
/// looks like someone talking. Decays by this much per 30 ms frame — about
/// a 4-second memory — so it follows a quiet passage down without chasing
/// every gap between words.
const ECHO_DECAY: f32 = 0.995;
/// But never below this share of the loudest MAVIS has been in this reply:
/// after a quieter passage, its next loud word paused its own reply.
const ECHO_FLOOR: f32 = 0.8;
/// Frames of *audible* playback spent measuring MAVIS's own voice before
/// barge-in can trigger. Counted from when sound actually arrives, not
/// from when playback was requested: synthesis takes about a second, and
/// spending the grace period on that silence lets the first word out of
/// the speakers trip the barge-in, so MAVIS cuts itself off.
/// 25 frames is 750 ms of real sound.
const PLAYBACK_GRACE_FRAMES: usize = 25;

/// How long MAVIS's echo is still allowed for after it stops speaking:
/// a Bluetooth speaker is still playing the last word a few hundred
/// milliseconds after playback has ended here.
const POST_TTS_ECHO: Duration = Duration::from_millis(600);

/// Pre-roll kept while MAVIS is speaking. The full second used the rest of
/// the time would hand Whisper a second of MAVIS's own voice.
const PLAYBACK_PREROLL_MS: usize = 250;

/// Ignore audio for this long after the input stream opens. The device
/// emits a full-scale click on startup (measured max_energy=1.000), which
/// the VAD would otherwise ship as a 1.3s "utterance" for Whisper to
/// hallucinate words from.
const STREAM_SETTLE_TIME: Duration = Duration::from_millis(1500);

/// Shortest utterance worth transcribing. The worker checks for real
/// speech before transcribing, so this only drops clicks: a lone "stop"
/// or "no" is 0.3–0.7 s, and 0.8 s threw it away before it was heard.
const MIN_UTTERANCE_SAMPLES: usize = 4800; // 0.3 s at 16 kHz

/// Long enough to send to the transcriber.
fn long_enough(samples: usize) -> bool {
    samples >= MIN_UTTERANCE_SAMPLES
}

// ---------------------------------------------------------------------------
// VAD — smoothed energy with a noise floor that follows the room
// ---------------------------------------------------------------------------

struct EnergyVad {
    frame_size: usize,
    silence_threshold_frames: usize,
    min_speech_threshold_frames: usize,
    soft_max_frames: usize,
    grace_silence_frames: usize,
    hard_max_samples: usize,
    tail_padding_samples: usize,
    past_soft_ceiling: bool,
    noise_floor: f32,
    /// True while MAVIS is speaking through the speakers.
    playback: bool,
    /// The loudest MAVIS has recently been heard at, decaying.
    echo_level: f32,
    /// The loudest MAVIS's voice has arrived during this reply.
    echo_peak: f32,
    /// What the user had said when MAVIS started speaking, to be sent on.
    cut_short: Option<Vec<f32>>,
    playback_grace: usize,
    playback_preroll: usize,
    /// Frames still to measure before detection starts.
    calibration_left: usize,
    calibration: Vec<f32>,
    smoothed: f32,
    /// Samples from the last callback that didn't fill a whole frame, kept
    /// for the next one so every frame is analysed and frames stay aligned.
    pending: Vec<f32>,
    buffer: VecDeque<f32>,
    /// Per frame since speech started: (buffer length after it, smoothed
    /// energy). Used to trim the tail once the utterance ends.
    trace: Vec<(usize, f32)>,
    /// Smoothed energies of the most recent frames while speaking.
    recent: VecDeque<f32>,
    speech_frames: usize,
    silence_frames: usize,
    pub is_speaking: bool,
    max_energy_seen: f32,
    pub last_max_energy: f32,
    sample_rate: usize,
    /// MAVIS_VAD_DEBUG=1 reports what the microphone is actually producing.
    /// Off by default (it logs every ~3 s), but the one diagnostic that
    /// distinguishes "MAVIS is broken" from "the mic is muted" — which
    /// cost a whole debugging session when it wasn't available.
    debug_energy: bool,
    debug_frames: u64,
    debug_window_max: f32,
    /// Sound clearly above the room but under the speech threshold, again
    /// and again with no speech: the mic is too quiet.
    frames_seen: u64,
    quiet_run: usize,
    quiet_bursts: VecDeque<u64>,
    warned_quiet: bool,
    pub too_quiet: bool,
    /// Nothing at all while measuring the room: no microphone is behind
    /// this input (a headset's that isn't on, or one muted).
    pub silent: bool,
}

impl EnergyVad {
    fn new(cfg: &SttConfig) -> Self {
        let frame_size = (cfg.sample_rate as usize * cfg.frame_duration_ms as usize) / 1000;
        Self {
            frame_size,
            silence_threshold_frames: ((cfg.silence_duration_ms / cfg.frame_duration_ms).max(1))
                as usize,
            min_speech_threshold_frames: ((cfg.min_speech_duration_ms / cfg.frame_duration_ms)
                .max(1)) as usize,
            soft_max_frames: ((cfg.soft_max_duration_ms / cfg.frame_duration_ms).max(1))
                as usize,
            grace_silence_frames: ((cfg.grace_silence_ms / cfg.frame_duration_ms).max(1))
                as usize,
            hard_max_samples: (cfg.sample_rate as usize) * (cfg.hard_max_duration_ms as usize)
                / 1000,
            tail_padding_samples: cfg.sample_rate as usize * TAIL_PADDING_MS / 1000,
            past_soft_ceiling: false,
            noise_floor: INITIAL_NOISE_FLOOR,
            playback: false,
            echo_level: 0.0,
            cut_short: None,
            echo_peak: 0.0,
            playback_grace: 0,
            playback_preroll: cfg.sample_rate as usize * PLAYBACK_PREROLL_MS / 1000,
            calibration_left: CALIBRATION_FRAMES,
            calibration: Vec::with_capacity(CALIBRATION_FRAMES),
            smoothed: 0.0,
            pending: Vec::new(),
            buffer: VecDeque::new(),
            trace: Vec::new(),
            recent: VecDeque::with_capacity(REBASELINE_FRAMES + 1),
            speech_frames: 0,
            silence_frames: 0,
            is_speaking: false,
            max_energy_seen: 0.0,
            last_max_energy: 0.0,
            sample_rate: cfg.sample_rate as usize,
            debug_energy: matches!(
                std::env::var("MAVIS_VAD_DEBUG").as_deref(),
                Ok("1") | Ok("true")
            ),
            debug_frames: 0,
            debug_window_max: 0.0,
            frames_seen: 0,
            quiet_run: 0,
            quiet_bursts: VecDeque::new(),
            warned_quiet: false,
            too_quiet: false,
            silent: false,
        }
    }

    /// Track bursts of sound that never reach the speech threshold.
    fn note_quiet(&mut self, level: f32) {
        let frames_per_sec = (self.sample_rate / self.frame_size.max(1)) as u64;
        if level > self.noise_floor * START_RATIO && level > QUIET_MIN {
            self.quiet_run += 1;
            return;
        }
        if self.quiet_run >= self.min_speech_threshold_frames {
            self.quiet_bursts.push_back(self.frames_seen);
        }
        self.quiet_run = 0;
        while self.quiet_bursts.front().is_some_and(|&f| self.frames_seen - f > QUIET_WINDOW_SECS * frames_per_sec) {
            self.quiet_bursts.pop_front();
        }
        if self.quiet_bursts.len() >= QUIET_BURSTS && !self.warned_quiet {
            self.warned_quiet = true;
            self.too_quiet = true;
        }
    }

    fn start_threshold(&self) -> f32 {
        let base = SPEECH_START_MIN.max(self.noise_floor * START_RATIO);
        if self.playback {
            base.max(self.echo_level * BARGE_IN_RATIO)
        } else {
            base
        }
    }

    fn end_threshold(&self) -> f32 {
        let base = SPEECH_END_MIN.max(self.noise_floor * END_RATIO);
        if self.playback {
            base.max(self.echo_level * BARGE_IN_RATIO * 0.8)
        } else {
            base
        }
    }

    /// Track the loudest recent playback, with a slow decay.
    fn note_echo(&mut self, level: f32) {
        self.echo_peak = self.echo_peak.max(level);
        self.echo_level = (self.echo_level * ECHO_DECAY).max(level).max(self.echo_peak * ECHO_FLOOR);
    }

    /// Tell the VAD whether MAVIS is speaking. Entering playback starts
    /// measuring the echo afresh, unless the user is already talking, whose
    /// utterance is kept; leaving it keeps whatever the user is in the
    /// middle of saying, because that is exactly what stopped the playback.
    fn set_playback(&mut self, on: bool) {
        if on == self.playback {
            return;
        }
        self.playback = on;
        if on && self.is_speaking {
            // The user was already talking when MAVIS started: what they
            // said so far goes on as it is, and anything after is heard
            // against MAVIS's voice. Carrying on as if MAVIS were silent
            // took its voice for theirs and paused it at once; starting
            // over lost what they'd said.
            self.cut_short = self.finish("SPEECH END (MAVIS started speaking)");
        }
        if on {
            self.echo_level = 0.0;
            self.echo_peak = 0.0;
            self.playback_grace = PLAYBACK_GRACE_FRAMES;
            self.reset();
        }
    }

    /// Loud frames in the utterance being heard.
    fn loud_frames(&self) -> usize {
        if self.is_speaking {
            self.speech_frames
        } else {
            0
        }
    }

    fn process(&mut self, samples: &[f32]) -> Option<Vec<f32>> {
        self.pending.extend_from_slice(samples);
        let mut offset = 0;
        let mut result = None;
        while self.pending.len() - offset >= self.frame_size {
            let end = offset + self.frame_size;
            // Copy out so process_frame can borrow self mutably. 480 floats.
            let frame: Vec<f32> = self.pending[offset..end].to_vec();
            offset = end;
            if let Some(u) = self.process_frame(&frame) {
                result = Some(u);
                // Whatever follows belongs to the next utterance; keep it
                // pending rather than processing it against a fresh state
                // in this same call — simpler, and at most one callback late.
                break;
            }
        }
        self.pending.drain(..offset);
        result
    }

    fn process_frame(&mut self, frame: &[f32]) -> Option<Vec<f32>> {
        self.frames_seen += 1;
        let energy = (frame.iter().map(|s| s * s).sum::<f32>() / frame.len() as f32).sqrt();
        self.smoothed = if self.smoothed == 0.0 {
            energy
        } else {
            self.smoothed + SMOOTHING * (energy - self.smoothed)
        };
        let level = self.smoothed;

        // Measure the room before listening for speech.
        if self.calibration_left > 0 {
            self.calibration.push(level);
            self.calibration_left -= 1;
            if self.calibration_left == 0 {
                let mut sorted = self.calibration.clone();
                sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
                // The quieter part of the second, so someone talking as
                // MAVIS starts doesn't set the floor at their voice.
                let quiet = sorted[sorted.len() / 5];
                self.noise_floor = quiet.clamp(0.001, MAX_NOISE_FLOOR);
                self.silent = sorted.last().is_some_and(|&loudest| loudest < SILENT);
                self.calibration = Vec::new();
                info!(
                    "VAD: calibrated — noise_floor={:.4}, start={:.4}, end={:.4}",
                    self.noise_floor,
                    self.start_threshold(),
                    self.end_threshold()
                );
            }
            return None;
        }

        self.max_energy_seen = self.max_energy_seen.max(energy);

        if self.debug_energy {
            self.debug_frames += 1;
            self.debug_window_max = self.debug_window_max.max(energy);
            // `%`, not is_multiple_of(): that needs Rust 1.87, MSRV is 1.85.
            #[allow(clippy::manual_is_multiple_of)]
            let report = self.debug_frames % 100 == 0;
            if report {
                info!(
                    "VAD-DEBUG: peak={:.4} level={:.4} start={:.4} end={:.4} \
                     noise_floor={:.4} speaking={}",
                    self.debug_window_max,
                    level,
                    self.start_threshold(),
                    self.end_threshold(),
                    self.noise_floor,
                    self.is_speaking
                );
                self.debug_window_max = 0.0;
            }
        }

        self.buffer.extend(frame);

        // Hysteresis: once speaking, a frame only counts as silence if it
        // drops below the LOWER end threshold. Before speaking, it takes
        // the HIGHER start threshold to begin.
        let threshold = if self.is_speaking {
            self.end_threshold()
        } else {
            self.start_threshold()
        };
        // Over MAVIS's voice, start listening quickly: the bar (above its
        // own echo) is already high. Pausing it waits longer, in Capture.
        let confirm = if self.playback {
            self.min_speech_threshold_frames.min(5)
        } else {
            self.min_speech_threshold_frames
        };

        if self.is_speaking {
            self.trace.push((self.buffer.len(), level));
            self.recent.push_back(level);
            if self.recent.len() > REBASELINE_FRAMES {
                self.recent.pop_front();
            }
            if self.recent.len() == REBASELINE_FRAMES {
                let quietest = self.recent.iter().copied().fold(f32::INFINITY, f32::min);
                if quietest > self.end_threshold() {
                    self.noise_floor = quietest.min(MAX_NOISE_FLOOR);
                    self.recent.clear();
                    info!(
                        "VAD: room got louder mid-utterance — noise_floor now {:.4} (end={:.4})",
                        self.noise_floor,
                        self.end_threshold()
                    );
                }
            }
        }

        // Measuring MAVIS's own voice before deciding anything. The
        // countdown only runs while sound is actually coming out of the
        // speakers — silence teaches nothing about the echo.
        if self.playback && self.playback_grace > 0 {
            let audible = level > SPEECH_START_MIN.max(self.noise_floor * START_RATIO);
            if audible {
                self.playback_grace -= 1;
            }
            self.note_echo(level);
            while self.buffer.len() > self.playback_preroll {
                self.buffer.pop_front();
            }
            return None;
        }

        if level > threshold {
            self.speech_frames += 1;
            self.silence_frames = 0;
            if self.speech_frames >= confirm && !self.is_speaking {
                self.quiet_bursts.clear();
                info!(
                    "VAD: SPEECH START (level={:.4}, threshold={:.4}, noise_floor={:.4})",
                    level, threshold, self.noise_floor
                );
                self.is_speaking = true;
            }
            if self.speech_frames >= self.soft_max_frames && !self.past_soft_ceiling {
                self.past_soft_ceiling = true;
                info!("VAD: past soft ceiling, switching to grace-period pause detection");
            }
        } else if self.is_speaking {
            self.silence_frames += 1;
            // Once past the soft ceiling, end at the next brief gap
            // instead of waiting for a full natural pause.
            let required_silence = if self.past_soft_ceiling {
                self.grace_silence_frames
            } else {
                self.silence_threshold_frames
            };
            if self.silence_frames >= required_silence {
                let reason = if self.past_soft_ceiling { "SPEECH END (grace)" } else { "SPEECH END" };
                return self.finish(reason);
            }
        } else if self.playback {
            // MAVIS's own voice: learn how loud it arrives, and leave the
            // room's noise floor alone — it isn't the room we're hearing.
            self.note_echo(level);
            while self.buffer.len() > self.playback_preroll {
                self.buffer.pop_front();
            }
            self.speech_frames = self.speech_frames.saturating_sub(1);
        } else {
            self.note_quiet(level);
            // Only frames clearly below the speech threshold teach the
            // floor. Counting louder ones let a word's onset, or echo just
            // after MAVIS spoke, inflate the floor until real speech was
            // dropped.
            if level < self.start_threshold() {
                let rate = if level < self.noise_floor { FLOOR_FALL_RATE } else { FLOOR_RISE_RATE };
                self.noise_floor = (self.noise_floor + rate * (level - self.noise_floor))
                    .clamp(0.001, MAX_NOISE_FLOOR);
            }
            while self.buffer.len() > self.sample_rate {
                self.buffer.pop_front();
            }
            self.speech_frames = self.speech_frames.saturating_sub(1);
        }

        // Absolute last resort — fires regardless of pauses.
        if self.is_speaking && self.buffer.len() >= self.hard_max_samples {
            return self.finish("FORCED END — hard ceiling");
        }
        None
    }

    /// End the utterance: trim trailing room noise, then hand it over —
    /// or drop it if nothing in it was ever loud enough to be speech
    /// against the room as it's now understood.
    fn finish(&mut self, reason: &str) -> Option<Vec<f32>> {
        let end = self.end_threshold();
        let start = self.start_threshold();
        let last_loud = self.trace.iter().rev().find(|(_, e)| *e > end).map(|(pos, _)| *pos);
        let loudest = self.trace.iter().map(|(_, e)| *e).fold(0.0f32, f32::max);

        let mut utterance: Vec<f32> = self.buffer.drain(..).collect();
        let before = utterance.len();
        if let Some(pos) = last_loud {
            let cut = (pos + self.tail_padding_samples).min(utterance.len());
            utterance.truncate(cut);
        }
        self.last_max_energy = self.max_energy_seen;
        info!(
            "VAD: {} ({} samples, trimmed from {}, max_energy={:.3}, noise_floor={:.4})",
            reason,
            utterance.len(),
            before,
            self.max_energy_seen,
            self.noise_floor
        );
        // Drop only what never even reached the end threshold — audio
        // that is, by its own measure, nothing but room. Anything above
        // that is sent on: the worker checks it for actual speech, and
        // that check is better at this than an energy comparison. The
        // stricter version of this test (loudest ≤ start threshold) threw
        // away real utterances.
        let is_noise = loudest <= end;
        let _ = start;
        self.reset();
        if is_noise {
            info!(
                "VAD: dropping — never rose above the end threshold ({:.4} ≤ {:.4}); it was the room",
                loudest, end
            );
            return None;
        }
        Some(utterance)
    }

    /// Forget the current utterance. The noise floor is deliberately kept:
    /// resetting it to a constant after every utterance is what made MAVIS
    /// "hear" speech the instant it finished talking in a noisy room.
    fn reset(&mut self) {
        // `pending` is left alone: it's under one frame of audio that
        // belongs to whatever comes next, and process() is mid-way through
        // it when an utterance ends.
        self.buffer.clear();
        self.trace.clear();
        self.recent.clear();
        self.speech_frames = 0;
        self.silence_frames = 0;
        self.is_speaking = false;
        self.max_energy_seen = 0.0;
        self.past_soft_ceiling = false;
    }
}

// ---------------------------------------------------------------------------
// Handle
// ---------------------------------------------------------------------------

pub struct SttHandle {
    running: Arc<AtomicBool>,
    _stream: cpal::Stream,
}

impl SttHandle {
    pub fn stop(&self) {
        self.running.store(false, Ordering::SeqCst);
    }
}

// ---------------------------------------------------------------------------
// Device selection
// ---------------------------------------------------------------------------

fn select_input_device(host: &cpal::Host) -> Option<Device> {
    // If MAVIS_AUDIO_DEVICE is set, try exact name match first
    if let Ok(env_device) = std::env::var("MAVIS_AUDIO_DEVICE") {
        if let Ok(devs) = host.input_devices() {
            for d in devs {
                if let Ok(name) = d.name() {
                    if name == env_device {
                        info!("STT: using MAVIS_AUDIO_DEVICE exact match: {}", name);
                        return Some(d);
                    }
                }
            }
        }
        warn!(
            "MAVIS_AUDIO_DEVICE='{}' not found among input devices, falling back to scoring",
            env_device
        );
    }

    let devices: Vec<(Device, String)> = match host.input_devices() {
        Ok(devs) => devs.filter_map(|d| d.name().ok().map(|n| (d, n))).collect(),
        Err(e) => {
            warn!("Failed to enumerate input devices: {}", e);
            return host.default_input_device();
        }
    };

    info!("=== CPAL Input Devices ===");
    for (idx, (_, name)) in devices.iter().enumerate() {
        info!("  [{}] {}", idx, name);
    }
    info!("==========================");

    // Prefer the system's own audio server over the raw sound card.
    //
    // Going straight to the card bypasses everything PipeWire does,
    // including the source the user actually chose and any echo
    // cancellation they've set up, which is what barge-in needs to work
    // with speakers. `MAVIS_AUDIO_DEVICE` still
    // overrides by exact name if the card really is the better route here.
    let score = |name: &str| {
        let lower = name.to_lowercase();
        if lower.contains("echo") && lower.contains("cancel") { return 120; }
        if lower == "pipewire" { return 110; }
        if lower == "pulse" { return 100; }
        if lower == "default" { return 95; }
        if lower.contains("front") && lower.contains("generic") { return 90; }
        if lower.contains("sysdefault") && lower.contains("generic") { return 85; }
        if lower.contains("analog") && !lower.contains("hdmi") { return 80; }
        if !lower.contains("bluez") && !lower.contains("hdmi") && !lower.contains("monitor") { return 70; }
        0
    };

    let mut best: Option<(Device, String)> = None;
    let mut best_score = -1;
    for (device, name) in devices {
        let s = score(&name);
        if s > best_score {
            best_score = s;
            best = Some((device, name));
        }
    }

    if let Some((_, ref name)) = best {
        info!("STT selected device: {} (score={})", name, best_score);
    }

    best.map(|(d, _)| d).or_else(|| host.default_input_device())
}

// ---------------------------------------------------------------------------
// Manager
// ---------------------------------------------------------------------------

pub struct SttManager {
    config: SttConfig,
}

impl SttManager {
    pub fn new(config: SttConfig) -> Self {
        Self { config }
    }

    /// Start listening.
    ///
    /// Returns Err rather than panicking when audio is unavailable: a
    /// missing or busy microphone should cost MAVIS its ears, not its life,
    /// so memory, context and the orb keep running.
    pub fn start(
        self,
        bus: Arc<EventBus>,
        speech_start_tx: Option<mpsc::Sender<Speech>>,
        tts_active: Arc<AtomicBool>,
        listen: Arc<crate::listen::ListenGate>,
    ) -> anyhow::Result<(SttHandle, mpsc::Receiver<Utterance>, mpsc::Receiver<f32>)> {
        let running = Arc::new(AtomicBool::new(true));
        let running_stream = running.clone();
        let tts_active_stream = tts_active;

        let (tx, rx) = mpsc::channel::<Utterance>(4);
        let (energy_tx, energy_rx) = mpsc::channel::<f32>(64);
        let vad = Arc::new(Mutex::new(EnergyVad::new(&self.config)));
        let config = self.config.clone();

        let host = cpal::default_host();

        let device = select_input_device(&host)
            .ok_or_else(|| anyhow::anyhow!("no audio input device available"))?;

        let configs: Vec<cpal::SupportedStreamConfigRange> = device
            .supported_input_configs()
            .map_err(|e| anyhow::anyhow!("could not query input configs: {}", e))?
            .collect();

        // Prefer f32, then the integer formats the callback converts. Prefer
        // 16 kHz (no resampling), then common rates that divide or nearly
        // divide cleanly, and only then the device maximum, which can be
        // 192 kHz: twelve times the audio to resample for nothing.
        let format_rank = |f: SampleFormat| match f {
            SampleFormat::F32 => 0,
            SampleFormat::I16 => 1,
            SampleFormat::I32 => 2,
            SampleFormat::U16 => 3,
            _ => 9,
        };
        let pick_rate = |c: &cpal::SupportedStreamConfigRange| {
            for r in [16000u32, 48000, 32000, 44100] {
                if c.min_sample_rate().0 <= r && r <= c.max_sample_rate().0 {
                    return SampleRate(r);
                }
            }
            c.max_sample_rate()
        };
        let stream_config: SupportedStreamConfig = configs
            .iter()
            .filter(|c| format_rank(c.sample_format()) < 9)
            .min_by_key(|c| {
                let rate = pick_rate(c).0;
                (format_rank(c.sample_format()), rate != 16000, rate, c.channels())
            })
            .map(|c| (*c).with_sample_rate(pick_rate(c)))
            .ok_or_else(|| anyhow::anyhow!("no supported input configuration"))?;

        info!("STT stream config: {:?}", stream_config);

        let sample_rate = stream_config.sample_rate().0;
        let channels = stream_config.channels() as usize;
        let sample_format = stream_config.sample_format();

        let err_fn = |err| error!("STT stream error: {}", err);

        let mut capture = Capture {
            running: running_stream,
            tts_active: tts_active_stream,
            stream_opened_at: Instant::now(),
            was_tts_active: false,
            post_tts_cooldown: None,
            speech_started: None,
            over_voice: false,
            channels,
            device_rate: sample_rate,
            target_rate: config.sample_rate,
            min_max_energy: config.min_max_energy,
            barge_in: !matches!(
                std::env::var("MAVIS_BARGE_IN").as_deref(),
                Ok("0") | Ok("false") | Ok("off")
            ),
            vad,
            tx,
            energy_tx,
            bus,
            speech_start: speech_start_tx,
            listen,
            was_hearing: true,
            cut_off: false,
        };

        // Most devices offer f32, but some USB microphones and plain ALSA
        // devices only offer integer formats. Those are converted to f32 at
        // the edge and share one pipeline.
        let cfg: cpal::StreamConfig = stream_config.into();
        let stream = match sample_format {
            SampleFormat::F32 => device.build_input_stream(
                &cfg,
                move |data: &[f32], _: &cpal::InputCallbackInfo| capture.on_samples(data),
                err_fn,
                None,
            ),
            SampleFormat::I16 => device.build_input_stream(
                &cfg,
                move |data: &[i16], _: &cpal::InputCallbackInfo| {
                    let f: Vec<f32> = data.iter().map(|&s| s as f32 / 32768.0).collect();
                    capture.on_samples(&f)
                },
                err_fn,
                None,
            ),
            SampleFormat::U16 => device.build_input_stream(
                &cfg,
                move |data: &[u16], _: &cpal::InputCallbackInfo| {
                    let f: Vec<f32> =
                        data.iter().map(|&s| (s as f32 - 32768.0) / 32768.0).collect();
                    capture.on_samples(&f)
                },
                err_fn,
                None,
            ),
            SampleFormat::I32 => device.build_input_stream(
                &cfg,
                move |data: &[i32], _: &cpal::InputCallbackInfo| {
                    let f: Vec<f32> =
                        data.iter().map(|&s| s as f32 / 2_147_483_648.0).collect();
                    capture.on_samples(&f)
                },
                err_fn,
                None,
            ),
            other => {
                return Err(anyhow::anyhow!("unsupported sample format: {:?}", other));
            }
        }
        .map_err(|e| anyhow::anyhow!("could not build input stream: {}", e))?;

        stream
            .play()
            .map_err(|e| anyhow::anyhow!("could not start audio stream: {}", e))?;
        info!("STT listening active — measuring the room for the first second.");

        let handle = SttHandle { running, _stream: stream };
        Ok((handle, rx, energy_rx))
    }
}

// ---------------------------------------------------------------------------
// Capture — everything the audio callback does, independent of sample type
// ---------------------------------------------------------------------------

struct Capture {
    running: Arc<AtomicBool>,
    tts_active: Arc<AtomicBool>,
    /// Opening the audio stream produces a full-scale click/pop on some
    /// hardware (observed max_energy=1.000 one second after startup).
    /// Audio is ignored until the device settles.
    stream_opened_at: Instant,
    was_tts_active: bool,
    post_tts_cooldown: Option<Instant>,
    /// When the utterance being heard started (its pre-roll aside).
    speech_started: Option<Instant>,
    /// Some of the utterance being heard was over MAVIS's voice or echo.
    over_voice: bool,
    channels: usize,
    device_rate: u32,
    target_rate: u32,
    min_max_energy: f32,
    /// Off means the old behaviour: deaf while MAVIS speaks.
    barge_in: bool,
    vad: Arc<Mutex<EnergyVad>>,
    tx: mpsc::Sender<Utterance>,
    energy_tx: mpsc::Sender<f32>,
    bus: Arc<EventBus>,
    speech_start: Option<mpsc::Sender<Speech>>,
    /// Push to talk: whether the microphone is being heard at all.
    listen: Arc<crate::listen::ListenGate>,
    was_hearing: bool,
    /// This utterance has already paused MAVIS's playback.
    cut_off: bool,
}

impl Capture {
    fn publish_state(&self, state: &str) {
        self.bus.publish(Event {
            id: uuid::Uuid::new_v4(),
            timestamp: chrono::Utc::now(),
            source: "stt".to_string(),
            event_type: EventType::UiStateChange,
            payload: serde_json::json!({ "state": state }),
        });
    }

    /// A notice about the microphone: said only outside a conversation.
    fn publish_notice(&self, fact: &str) {
        self.bus.publish(Event {
            id: uuid::Uuid::new_v4(),
            timestamp: chrono::Utc::now(),
            source: "stt".to_string(),
            event_type: EventType::Tell,
            payload: serde_json::json!({ "fact": fact, "notice": "mic" }),
        });
    }

    /// Nothing came of an interruption — let MAVIS carry on.
    fn publish_resume(&self) {
        self.bus.publish(Event {
            id: uuid::Uuid::new_v4(),
            timestamp: chrono::Utc::now(),
            source: "stt".to_string(),
            event_type: EventType::TtsResume,
            payload: serde_json::json!({}),
        });
    }

    fn publish_interrupt(&self) {
        self.bus.publish(Event {
            id: uuid::Uuid::new_v4(),
            timestamp: chrono::Utc::now(),
            source: "stt".to_string(),
            event_type: EventType::TtsInterrupt,
            // A pause, not a kill: if the transcript turns out to be
            // MAVIS's own voice or nothing at all, the reply carries on
            // from where it stopped instead of being lost.
            payload: serde_json::json!({ "reason": "user_spoke", "pause": true }),
        });
    }

    fn set_playback(&self, on: bool) {
        match self.vad.lock() {
            Ok(mut g) => g.set_playback(on),
            Err(p) => p.into_inner().set_playback(on),
        }
    }

    /// Is the user mid-utterance right now?
    fn speaking(&self) -> bool {
        match self.vad.lock() {
            Ok(g) => g.is_speaking,
            Err(p) => p.into_inner().is_speaking,
        }
    }

    /// A poisoned lock must not kill the audio thread — recover the guard.
    ///
    /// This MUST be a `match`, not `if let Ok(..) {} else if let Err(..) {}`.
    /// On edition 2021 the scrutinee temporary of an `if let` lives until
    /// the end of the whole if/else chain, so in the Err arm the first
    /// `lock()`'s PoisonError — which owns the guard — was still alive when
    /// the second `lock()` ran. std::sync::Mutex is not reentrant: that
    /// deadlocked the audio callback thread outright.
    fn reset_vad(&self) {
        match self.vad.lock() {
            Ok(mut g) => g.reset(),
            Err(p) => p.into_inner().reset(),
        }
    }

    fn on_samples(&mut self, data: &[f32]) {
        if !self.running.load(Ordering::Relaxed) {
            return;
        }
        if self.stream_opened_at.elapsed() < STREAM_SETTLE_TIME {
            return;
        }

        // Push to talk: deaf unless a window is open — or the user is
        // already mid-sentence, so a window lapsing can't cut them off.
        let hearing = self.listen.hearing();
        if !hearing && !self.speaking() {
            if self.was_hearing {
                self.publish_state("idle"); // the window lapsed unused
            }
            self.was_hearing = false;
            self.reset_vad();
            return;
        }
        if hearing && !self.was_hearing {
            self.publish_state("listening");
        }
        self.was_hearing = hearing;

        let playing = self.tts_active.load(Ordering::Relaxed);

        if playing && !self.barge_in {
            // Old behaviour: deaf while MAVIS speaks.
            self.was_tts_active = true;
            self.reset_vad();
            return;
        }

        if playing != self.was_tts_active {
            if playing {
                self.post_tts_cooldown = None;
                self.set_playback(true);
            } else if self.speaking() {
                // The barge-in that ended it: keep listening to them.
                self.set_playback(false);
            } else {
                // The room's echo of MAVIS fades for a moment: still heard
                // against it, not ignored, so speech started straight
                // after MAVIS keeps its first words.
                self.post_tts_cooldown = Some(Instant::now());
            }
            self.was_tts_active = playing;
        }
        if let Some(start) = self.post_tts_cooldown {
            if start.elapsed() >= POST_TTS_ECHO || self.speaking() {
                self.set_playback(false);
                self.post_tts_cooldown = None;
            }
        }

        let mono: Vec<f32> = if self.channels <= 1 {
            data.to_vec()
        } else {
            data.chunks(self.channels)
                .map(|c| c.iter().sum::<f32>() / self.channels as f32)
                .collect()
        };
        let resampled = if self.device_rate == self.target_rate {
            mono
        } else {
            resample_linear(&mono, self.device_rate, self.target_rate)
        };

        if !resampled.is_empty() {
            let frame_energy = (resampled.iter().map(|s| s * s).sum::<f32>()
                / resampled.len() as f32)
                .sqrt();
            let _ = self.energy_tx.try_send(frame_energy);
        }

        let (was_speaking, result, max_energy, now_speaking, loud, too_quiet, cut, silent) = {
            let mut g = match self.vad.lock() {
                Ok(g) => g,
                Err(p) => p.into_inner(),
            };
            let was = g.is_speaking;
            let r = g.process(&resampled);
            let quiet = std::mem::take(&mut g.too_quiet);
            let silent = std::mem::take(&mut g.silent);
            // Cut short as MAVIS started: sent on first.
            let cut = g.cut_short.take();
            let is_cut = cut.is_some();
            (was, cut.or(r), g.last_max_energy, g.is_speaking, g.loud_frames(), quiet, is_cut, silent)
        };
        if silent {
            warn!("VAD: the microphone gives no sound at all — check which input is chosen (wpctl status, then wpctl set-default <id>)");
            self.publish_notice("You can't hear anything at all: the microphone chosen gives no sound, so it's probably the wrong one, or muted.");
        }
        if too_quiet {
            warn!(
                "VAD: sound keeps arriving below the speech threshold — the mic is probably too quiet \
                 (wpctl set-volume @DEFAULT_AUDIO_SOURCE@ 5%+)"
            );
            self.publish_notice("You can hear sound, but it's too quiet to make out words: their microphone level is probably too low.");
        }

        // Someone has talked over MAVIS long enough to be the user, not a
        // cough or a beat of music: pause it now rather than waiting for
        // the transcript. Shorter speech still goes to the transcriber.
        if playing && now_speaking && !self.cut_off && loud >= BARGE_IN_CONFIRM_FRAMES {
            info!("VAD: user spoke during playback — interrupting MAVIS");
            self.publish_interrupt();
            self.cut_off = true;
        }

        if (now_speaking || (result.is_some() && !cut)) && (playing || self.post_tts_cooldown.is_some()) {
            self.over_voice = true;
        }

        // Anything that ends without reaching the worker has to undo the
        // pause itself, or a reply stays suspended forever.
        let abandon = |c: &mut Self| {
            c.over_voice = false;
            if playing {
                if c.cut_off {
                    c.publish_resume();
                }
            } else {
                c.publish_state("idle");
            }
            c.cut_off = false;
        };

        if let Some(utterance) = result {
            if !long_enough(utterance.len()) {
                info!(
                    "STT: dropping short utterance ({} samples < {})",
                    utterance.len(),
                    MIN_UTTERANCE_SAMPLES
                );
                abandon(self);
                return;
            }
            if max_energy < self.min_max_energy {
                info!(
                    "STT: dropping noise utterance (max_energy={:.3} < {:.3})",
                    max_energy, self.min_max_energy
                );
                abandon(self);
                return;
            }
            info!("STT: shipping utterance ({} samples)", utterance.len());
            let ended = std::time::Instant::now();
            let started = self.speech_started.take().unwrap_or(ended);
            let over_voice = std::mem::take(&mut self.over_voice);
            if let Err(e) = self.tx.try_send((utterance, started, ended, over_voice)) {
                // The transcriber is behind; say so rather than lose it silently.
                warn!("STT: dropped an utterance — transcription is still busy ({})", e);
                abandon(self);
                return;
            }
            if let Some(ref sstx) = self.speech_start {
                let _ = sstx.try_send(Speech::Ended);
            }
            self.listen.shipped();
            // Still hearing (always on): no fresh "listening" over the
            // "thinking" just shown. Push to talk's window closes here.
            self.was_hearing = self.listen.hearing();
            self.cut_off = false;
            if !playing {
                self.publish_state("thinking");
            }
        } else if was_speaking && !now_speaking {
            // The VAD ended an utterance and dropped it as room noise.
            abandon(self);
        } else if !was_speaking && now_speaking {
            self.speech_started = Some(Instant::now());
            if let Some(ref sstx) = self.speech_start {
                let _ = sstx.try_send(Speech::Started);
            }
            self.publish_state("listening");
        }
    }
}

fn resample_linear(input: &[f32], from_rate: u32, to_rate: u32) -> Vec<f32> {
    if from_rate == to_rate {
        return input.to_vec();
    }
    let ratio = from_rate as f32 / to_rate as f32;
    let out_len = (input.len() as f32 / ratio) as usize;
    (0..out_len)
        .map(|i| {
            let src_idx = i as f32 * ratio;
            let src_floor = src_idx.floor() as usize;
            let frac = src_idx - src_idx.floor();
            let a = input.get(src_floor).copied().unwrap_or(0.0);
            let b = input.get(src_floor + 1).copied().unwrap_or(a);
            a + frac * (b - a)
        })
        .collect()
}

#[cfg(test)]
mod vad_tests {
    use super::*;

    /// A lone "stop" (about half a second) reaches the transcriber, with
    /// MAVIS talking or not; a click doesn't.
    #[test]
    fn a_lone_stop_is_long_enough() {
        assert!(long_enough(8_000), "0.5 s");
        assert!(long_enough(12_000), "0.75 s was dropped before");
        assert!(!long_enough(1_600), "0.1 s click");
    }

    const FRAME: usize = 480; // 30 ms at 16 kHz

    /// Deterministic noise with RMS close to `rms` (uniform ±rms*√3).
    fn noise(rms: f32, frames: usize, seed: &mut u32) -> Vec<f32> {
        let amp = rms * 3f32.sqrt();
        (0..frames * FRAME)
            .map(|_| {
                *seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let u = (*seed >> 8) as f32 / (1u32 << 24) as f32; // [0,1)
                (u * 2.0 - 1.0) * amp
            })
            .collect()
    }

    /// Speech-like: syllables at `loud` separated by brief dips to the
    /// room level, over `ms` milliseconds.
    fn speech(loud: f32, room: f32, ms: usize, seed: &mut u32) -> Vec<f32> {
        let mut out = Vec::new();
        let frames = ms / 30;
        let mut i = 0;
        while i < frames {
            out.extend(noise(loud, 6.min(frames - i), seed)); // 180 ms syllable
            i += 6;
            if i < frames {
                out.extend(noise(room, 2.min(frames - i), seed)); // 60 ms gap
                i += 2;
            }
        }
        out
    }

    fn vad() -> EnergyVad {
        let mut v = EnergyVad::new(&SttConfig::default());
        v.debug_energy = false;
        v
    }

    /// Feed audio in uneven callback-sized chunks, like a real device.
    /// Returns (utterances, frames fed when each ended).
    fn feed(v: &mut EnergyVad, audio: &[f32]) -> Vec<(Vec<f32>, usize)> {
        let mut out = Vec::new();
        let mut fed = 0;
        for chunk in audio.chunks(1024) {
            fed += chunk.len();
            if let Some(u) = v.process(chunk) {
                out.push((u, fed));
            }
        }
        // Flush anything left pending by a mid-callback end.
        if let Some(u) = v.process(&[]) {
            out.push((u, fed));
        }
        out
    }

    /// A Capture fed straight from a buffer — the same path a microphone
    /// callback takes, minus the device.
    fn capture(
        mode: crate::listen::ListenMode,
    ) -> (Capture, mpsc::Receiver<Utterance>, Arc<crate::listen::ListenGate>) {
        let (tx, rx) = mpsc::channel(4);
        let (energy_tx, _energy_rx) = mpsc::channel(10_000);
        let listen = Arc::new(crate::listen::ListenGate::new(mode));
        let config = SttConfig::default();
        let c = Capture {
            running: Arc::new(AtomicBool::new(true)),
            tts_active: Arc::new(AtomicBool::new(false)),
            stream_opened_at: Instant::now() - STREAM_SETTLE_TIME * 2,
            was_tts_active: false,
            post_tts_cooldown: None,
            speech_started: None,
            over_voice: false,
            channels: 1,
            device_rate: 16_000,
            target_rate: 16_000,
            min_max_energy: config.min_max_energy,
            barge_in: true,
            vad: Arc::new(Mutex::new(vad())),
            tx,
            energy_tx,
            bus: Arc::new(EventBus::new()),
            speech_start: None,
            listen: Arc::clone(&listen),
            was_hearing: true,
            cut_off: false,
        };
        (c, rx, listen)
    }

    fn sentence(seed: u32) -> Vec<f32> {
        let mut s = seed;
        let mut audio = noise(0.033, 60, &mut s);
        audio.extend(speech(0.2, 0.033, 1500, &mut s));
        audio.extend(noise(0.033, 60, &mut s));
        audio
    }

    fn shipped(c: &mut Capture, rx: &mut mpsc::Receiver<Utterance>, audio: &[f32]) -> usize {
        for chunk in audio.chunks(1024) {
            c.on_samples(chunk);
        }
        std::iter::from_fn(|| rx.try_recv().ok()).count()
    }

    #[test]
    fn speech_in_a_quiet_room_is_not_taken_for_mavis() {
        let (mut c, mut rx, _) = capture(crate::listen::ListenMode::Always);
        for chunk in sentence(1).chunks(1024) {
            c.on_samples(chunk);
        }
        let got: Vec<Utterance> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
        assert_eq!(got.len(), 1);
        assert!(!got[0].3, "never over MAVIS's voice");
    }

    #[test]
    fn always_mode_hears_without_being_asked() {
        let (mut c, mut rx, _) = capture(crate::listen::ListenMode::Always);
        assert_eq!(shipped(&mut c, &mut rx, &sentence(1)), 1);
        assert_eq!(shipped(&mut c, &mut rx, &sentence(2)), 1);
    }

    #[test]
    fn push_mode_hears_only_after_a_press_and_only_once() {
        let (mut c, mut rx, listen) = capture(crate::listen::ListenMode::Push);
        assert_eq!(shipped(&mut c, &mut rx, &sentence(1)), 0, "deaf until asked");

        listen.toggle();
        assert_eq!(shipped(&mut c, &mut rx, &sentence(2)), 1);
        assert!(listen.take_explicit(), "marked as asked for");

        assert_eq!(shipped(&mut c, &mut rx, &sentence(3)), 0, "the window closed after one");
    }

    #[test]
    fn quiet_room_behaves_as_before() {
        let mut s = 1;
        let mut v = vad();
        let mut audio = noise(0.033, 60, &mut s);
        audio.extend(speech(0.2, 0.033, 1500, &mut s));
        audio.extend(noise(0.033, 60, &mut s));
        let got = feed(&mut v, &audio);
        assert_eq!(got.len(), 1, "exactly one utterance");
        // Set by the room here, above the minimums.
        assert!(v.start_threshold() >= SPEECH_START_MIN && v.end_threshold() >= SPEECH_END_MIN);
    }

    /// A quieter microphone: speech well above the room but under the old
    /// 0.075 minimum is still heard, and the room alone isn't.
    #[test]
    fn a_quiet_microphone_is_still_heard() {
        let mut s = 21;
        let mut v = vad();
        let mut audio = noise(0.01, 80, &mut s);
        assert!(feed(&mut v, &audio).is_empty(), "the room alone");
        audio = speech(0.065, 0.01, 1500, &mut s);
        audio.extend(noise(0.01, 60, &mut s));
        assert_eq!(feed(&mut v, &audio).len(), 1, "speech at 0.065 wasn't heard");
    }

    #[test]
    fn noisy_room_still_ends_promptly() {
        // Ambient at 0.09 — above the old fixed 0.075 start and 0.06 end.
        let mut s = 2;
        let mut v = vad();
        let mut audio = noise(0.09, 60, &mut s);
        let speech_start = audio.len();
        audio.extend(speech(0.4, 0.09, 1500, &mut s));
        let speech_end = audio.len();
        audio.extend(noise(0.09, 300, &mut s)); // 9 s of room
        let got = feed(&mut v, &audio);
        assert_eq!(got.len(), 1, "one utterance, no false starts: {:?}", got.len());
        let ended_at = got[0].1;
        assert!(ended_at > speech_start);
        // Ends within ~1 s of the user stopping (500 ms pause + smoothing
        // + callback granularity), not at a ceiling.
        assert!(
            ended_at - speech_end < 16000,
            "ended {} samples after speech",
            ended_at - speech_end
        );
    }

    #[test]
    fn room_getting_louder_mid_utterance_does_not_hold_it_open() {
        // Quiet room, user speaks, then fans spin up to 0.1 — above the
        // end threshold learned while it was quiet.
        let mut s = 3;
        let mut v = vad();
        let mut audio = noise(0.03, 60, &mut s);
        audio.extend(speech(0.3, 0.03, 1500, &mut s));
        let speech_end = audio.len();
        audio.extend(noise(0.10, 1500, &mut s)); // 45 s of fan
        let got = feed(&mut v, &audio);
        assert!(!got.is_empty(), "utterance must end");
        let (utt, ended_at) = &got[0];
        assert!(
            ended_at - speech_end < 16000 * 5,
            "took {:.1}s after speech to end",
            (ended_at - speech_end) as f32 / 16000.0
        );
        // And the fan noise tail was trimmed off: roughly the 1.5 s of
        // speech plus pre-roll and padding, not 5 s of it.
        assert!(utt.len() < 16000 * 3, "utterance {} samples", utt.len());
        // No further utterances manufactured from the fan.
        assert_eq!(got.len(), 1, "fan noise produced {} extra utterances", got.len() - 1);
    }

    #[test]
    fn mavis_does_not_interrupt_itself_but_the_user_can() {
        let mut sd = 7;
        let mut v = vad();
        feed(&mut v, &noise(0.03, 60, &mut sd)); // quiet room

        // MAVIS starts talking; its own voice arrives at 0.25.
        v.set_playback(true);
        let got = feed(&mut v, &speech(0.25, 0.03, 4000, &mut sd));
        assert!(got.is_empty(), "MAVIS interrupted itself");
        assert!(!v.is_speaking);
        assert!(v.echo_level > 0.1, "echo not learned: {}", v.echo_level);

        // The user talks over it, twice as loud.
        let over = speech(0.6, 0.25, 1500, &mut sd);
        let got = feed(&mut v, &over);
        assert!(v.is_speaking || !got.is_empty(), "barge-in not detected");

        // Playback stops; the user's sentence continues and completes.
        v.set_playback(false);
        let mut rest = speech(0.6, 0.03, 800, &mut sd);
        rest.extend(noise(0.03, 40, &mut sd));
        let got2 = feed(&mut v, &rest);
        assert!(!got.is_empty() || !got2.is_empty(), "utterance never shipped");
    }

    /// A quieter passage, then louder words again: still MAVIS, not the
    /// user, so it doesn't pause itself mid-sentence.
    #[test]
    fn mavis_getting_louder_again_is_still_mavis() {
        let mut sd = 15;
        let mut v = vad();
        feed(&mut v, &noise(0.03, 60, &mut sd));
        v.set_playback(true);
        let mut voice = speech(0.25, 0.03, 2000, &mut sd);
        voice.extend(speech(0.12, 0.03, 6000, &mut sd));
        voice.extend(speech(0.25, 0.03, 2000, &mut sd));
        let got = feed(&mut v, &voice);
        assert!(got.is_empty() && !v.is_speaking, "MAVIS took its own louder words for the user");
    }

    /// Already talking when MAVIS starts: what was said so far is kept and
    /// the sentence ships whole.
    #[test]
    fn talking_when_mavis_starts_is_kept() {
        let mut sd = 12;
        let mut v = vad();
        feed(&mut v, &noise(0.03, 60, &mut sd));
        feed(&mut v, &speech(0.4, 0.03, 600, &mut sd));
        assert!(v.is_speaking);
        v.set_playback(true);
        let cut = v.cut_short.take().expect("the sentence was thrown away");
        assert!(cut.len() > 16000 / 2, "only part of it: {} samples", cut.len());
        assert!(!v.is_speaking, "MAVIS's voice would be heard as theirs");
        assert!(v.playback_grace > 0, "MAVIS's voice is measured before anything pauses it");
    }

    /// MAVIS starting to speak while the user is mid-sentence: what they
    /// said is sent on, and MAVIS's own voice doesn't pause it.
    #[test]
    fn mavis_starting_over_the_user_doesnt_pause_itself() {
        use std::sync::atomic::Ordering;
        let (mut c, mut rx, _) = capture(crate::listen::ListenMode::Always);
        let mut sd = 14;
        shipped(&mut c, &mut rx, &noise(0.03, 60, &mut sd));
        for chunk in speech(0.4, 0.03, 900, &mut sd).chunks(1024) {
            c.on_samples(chunk);
        }
        c.tts_active.store(true, Ordering::SeqCst);
        for chunk in speech(0.3, 0.03, 2500, &mut sd).chunks(1024) {
            c.on_samples(chunk); // MAVIS's own voice
        }
        let got: Vec<Utterance> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
        assert_eq!(got.len(), 1, "what they said before MAVIS spoke");
        assert!(!got[0].3, "said before MAVIS's voice was in the room");
        assert!(!c.cut_off, "MAVIS paused itself on its own voice");
    }

    /// Speaking the moment MAVIS stops: heard from the first word, not
    /// ignored while its echo fades.
    #[test]
    fn talking_straight_after_mavis_is_heard() {
        use std::sync::atomic::Ordering;
        let (mut c, mut rx, _) = capture(crate::listen::ListenMode::Always);
        let mut sd = 13;
        shipped(&mut c, &mut rx, &noise(0.03, 60, &mut sd));
        c.tts_active.store(true, Ordering::SeqCst);
        shipped(&mut c, &mut rx, &speech(0.25, 0.03, 3000, &mut sd)); // MAVIS's own voice
        c.tts_active.store(false, Ordering::SeqCst);
        let mut reply = speech(0.6, 0.03, 1200, &mut sd);
        reply.extend(noise(0.03, 40, &mut sd));
        for chunk in reply.chunks(1024) {
            c.on_samples(chunk);
        }
        let got: Vec<Utterance> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
        assert_eq!(got.len(), 1, "what they said straight after was lost");
        assert!(got[0].0.len() >= 16000, "the start was cut: {} samples", got[0].0.len());
        assert!(got[0].3, "heard while MAVIS's echo faded, so checked against what it said");
        assert!(got[0].1 <= got[0].2);
    }

    /// Over MAVIS's voice: a cough doesn't pause it, a lone "stop" still
    /// reaches the transcriber, and talking at length pauses it.
    #[test]
    fn talking_over_mavis() {
        use std::sync::atomic::Ordering;
        let (mut c, mut rx, _) = capture(crate::listen::ListenMode::Always);
        let mut events = c.bus.subscribe();
        let mut pauses = move || {
            std::iter::from_fn(|| events.try_recv().ok())
                .filter(|e| e.event_type == EventType::TtsInterrupt)
                .count()
        };
        let mut sd = 9;
        shipped(&mut c, &mut rx, &noise(0.03, 60, &mut sd));
        c.tts_active.store(true, Ordering::SeqCst);
        shipped(&mut c, &mut rx, &speech(0.25, 0.03, 4000, &mut sd)); // MAVIS's own voice
        assert_eq!(pauses(), 0, "MAVIS paused itself");

        let mut cough = noise(0.6, 9, &mut sd); // 270 ms, twice MAVIS's level
        cough.extend(noise(0.03, 40, &mut sd));
        shipped(&mut c, &mut rx, &cough);
        assert_eq!(pauses(), 0, "a cough paused MAVIS");

        let mut stop = speech(0.6, 0.25, 300, &mut sd);
        stop.extend(noise(0.03, 40, &mut sd));
        assert_eq!(shipped(&mut c, &mut rx, &stop), 1, "a lone \"stop\" never reached the transcriber");
        assert_eq!(pauses(), 0);

        shipped(&mut c, &mut rx, &speech(0.6, 0.25, 1500, &mut sd));
        assert_eq!(pauses(), 1, "talking over MAVIS didn't pause it");
    }

    /// Playback is announced about a second before any sound comes out
    /// (synthesis); the measuring window must not be spent on that silence.
    #[test]
    fn silence_before_playback_does_not_burn_the_measuring_window() {
        let mut sd = 11;
        let mut v = vad();
        feed(&mut v, &noise(0.03, 60, &mut sd));
        v.set_playback(true);
        feed(&mut v, &noise(0.03, 50, &mut sd)); // 1.5 s of synthesis
        let got = feed(&mut v, &speech(0.45, 0.03, 9000, &mut sd));
        assert!(got.is_empty() && !v.is_speaking, "MAVIS interrupted itself");
    }

    #[test]
    fn a_word_onset_does_not_inflate_the_noise_floor() {
        let mut sd = 8;
        let mut v = vad();
        feed(&mut v, &noise(0.03, 60, &mut sd));
        let quiet = v.noise_floor;
        for _ in 0..6 {
            feed(&mut v, &speech(0.4, 0.03, 900, &mut sd));
            feed(&mut v, &noise(0.03, 40, &mut sd));
        }
        assert!(
            v.noise_floor < quiet * 2.0,
            "floor drifted from {:.4} to {:.4}",
            quiet,
            v.noise_floor
        );
    }

    #[test]
    fn noise_floor_survives_reset() {
        let mut s = 4;
        let mut v = vad();
        feed(&mut v, &noise(0.09, 80, &mut s));
        let learned = v.noise_floor;
        assert!(learned > 0.07, "learned {}", learned);
        v.reset();
        assert_eq!(v.noise_floor, learned);
        // Resuming in the same room (as after MAVIS speaks) must not
        // trigger on the room itself.
        let got = feed(&mut v, &noise(0.09, 200, &mut s));
        assert!(got.is_empty());
        assert!(!v.is_speaking);
    }

    /// Someone talking while the room is measured doesn't set the floor at
    /// their voice; an input giving nothing at all is told.
    #[test]
    fn the_room_is_measured_from_its_quiet_part() {
        let mut s = 9;
        let mut v = vad();
        let mut audio = noise(0.02, 10, &mut s);
        audio.extend(noise(0.3, 20, &mut s));
        feed(&mut v, &audio);
        assert!(v.noise_floor < 0.05, "floor at the voice: {}", v.noise_floor);
        assert!(!v.silent);

        let mut v = vad();
        feed(&mut v, &noise(0.0005, 40, &mut s));
        assert!(v.silent);
    }

    #[test]
    fn partial_frames_are_carried_not_lost() {
        let mut s = 5;
        let mut v = vad();
        let audio = noise(0.03, 40, &mut s);
        // 7-sample callbacks: none is a whole frame.
        for c in audio.chunks(7) {
            v.process(c);
        }
        assert_eq!(v.calibration_left, 0, "every frame was analysed");
        assert!(v.pending.len() < FRAME);
    }

    /// A mic so quiet that speech never crosses the threshold is reported,
    /// once; a normal room with speech is not.
    #[test]
    fn a_mic_too_quiet_for_speech_is_reported_once() {
        let mut seed = 7;
        let mut v = vad();
        let mut audio = noise(0.005, 40, &mut seed);
        for _ in 0..6 {
            audio.extend(speech(0.04, 0.005, 600, &mut seed));
            audio.extend(noise(0.005, 60, &mut seed));
        }
        assert!(feed(&mut v, &audio).is_empty(), "nothing loud enough to be speech");
        assert!(v.too_quiet && v.warned_quiet);
        v.too_quiet = false;
        feed(&mut v, &audio);
        assert!(!v.too_quiet, "said once");

        let mut v = vad();
        let mut audio = noise(0.005, 40, &mut seed);
        audio.extend(speech(0.3, 0.005, 800, &mut seed));
        audio.extend(noise(0.005, 60, &mut seed));
        feed(&mut v, &audio);
        assert!(!v.too_quiet);
    }

}