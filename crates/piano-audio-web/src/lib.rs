#![forbid(unsafe_code)]
//! Web-audio adapter over the `web-sys` `AudioContext` API (wasm only).
//! Oscillator-graph voices (Phase A): per-partial oscillator gains with
//! double-decay envelopes scheduled from `AcousticParams`, a generated-IR
//! convolver reverberation send (which doubles as the sympathetic-
//! resonance approximation for Phase A), shared hammer/damper noise, and
//! a compressor limiter on the master bus. On non-wasm targets the engine
//! tracks the same `VoiceManager` state machine but produces no sound, so
//! the workspace stays host-testable.
//!
//! The `AudioContext` is created lazily on the first `unlock`/`note_on`
//! call (first keypress/click gesture, per browser autoplay rules).
//! A failed context is reported as `AudioError::ContextUnavailable` and
//! stored for the UI banner — never a panic.

use std::cell::Cell;
use std::rc::Rc;

use piano_core::{AcousticParams, MidiNote, Partial, VoiceManager, VoiceState};

#[cfg(target_arch = "wasm32")]
use piano_core::{LN_1000, SplitMix64};

#[cfg(target_arch = "wasm32")]
use wasm_bindgen::JsCast;

/// Errors reported by the web audio engine.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum AudioError {
    /// The `AudioContext` could not be created or resumed.
    ContextUnavailable {
        /// Human-readable reason from the platform.
        reason: String,
    },
    /// This build has no audio backend (non-wasm target).
    NoBackendOnThisTarget,
    /// A `piano-core` parameter/state error.
    Core(piano_core::Error),
    /// Invalid engine parameter (e.g. velocity/master gain out of range).
    InvalidParameter {
        /// Human-readable reason.
        reason: String,
    },
}

impl core::fmt::Display for AudioError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            AudioError::ContextUnavailable { reason } => {
                write!(f, "audio unavailable: {reason}")
            }
            AudioError::NoBackendOnThisTarget => {
                write!(f, "audio unavailable: no backend on this target")
            }
            AudioError::Core(err) => write!(f, "audio/core error: {err}"),
            AudioError::InvalidParameter { reason } => {
                write!(f, "invalid audio parameter: {reason}")
            }
        }
    }
}

impl std::error::Error for AudioError {}

impl From<piano_core::Error> for AudioError {
    fn from(err: piano_core::Error) -> Self {
        AudioError::Core(err)
    }
}

/// Convenience result alias for audio operations.
pub type AudioResult<T> = Result<T, AudioError>;

/// Fixed note velocity used until velocity settings land (Milestone 7);
/// computer keyboards send no velocity.
pub const DEFAULT_VELOCITY: f64 = 0.8;
/// Partials at or above this relative amplitude get full unison-string
/// detuned oscillators; weaker partials get a single center oscillator
/// (Phase A node budget).
const STRONG_PARTIAL_AMPLITUDE: f64 = 0.07;
/// Reverb send level per voice.
#[cfg(target_arch = "wasm32")]
const REVERB_SEND: f32 = 0.32;
/// Hard ceiling while rendering the convolver IR (seconds).
#[cfg(target_arch = "wasm32")]
const IR_SECONDS: u32 = 2;

/// Double-decay envelope value of a partial at time `t` (0..=1 weights).
#[cfg(any(target_arch = "wasm32", test))]
fn envelope_at(partial: &Partial, t: f64) -> f64 {
    let t = t.max(0.0);
    partial.prompt_weight * (-t / partial.prompt_tau_secs).exp()
        + partial.aftersound_weight * (-t / partial.aftersound_tau_secs).exp()
}

fn validate_unit(value: f64, name: &'static str) -> AudioResult<f64> {
    if !value.is_finite() {
        return Err(AudioError::InvalidParameter {
            reason: format!("{name} must be finite"),
        });
    }
    if !(0.0..=1.0).contains(&value) {
        return Err(AudioError::InvalidParameter {
            reason: format!("{name}={value} is outside 0..=1"),
        });
    }
    Ok(value)
}

/// Detune set actually rendered for a partial in Phase A: full unison
/// strings on strong partials, a single center oscillator on weak ones.
fn detunes_for(partial: &Partial) -> &[f32] {
    if partial.amplitude >= STRONG_PARTIAL_AMPLITUDE {
        partial.string_detune_cents
    } else {
        &[0.0]
    }
}

/// Oscillators one voice of `note` will create at `sample_rate`.
pub fn oscillator_count_for(
    params: AcousticParams,
    note: MidiNote,
    velocity: f64,
    sample_rate: u32,
) -> AudioResult<usize> {
    let partials = params.partials_for(note, velocity, sample_rate)?;
    let mut total: usize = 0;
    for partial in &partials {
        total = total.saturating_add(detunes_for(partial).len());
    }
    Ok(total)
}

/// Estimated WebAudio nodes per voice: oscillators + their string gains
/// + per-partial gains + voice/send gains + transient noise nodes.
#[must_use]
pub fn voice_node_estimate(oscillators: usize, partials: usize) -> usize {
    oscillators
        .saturating_mul(2)
        .saturating_add(partials)
        .saturating_add(5)
}

/// Engine state shared across targets. The wasm backend lives behind
/// `backend` and is built lazily.
pub struct AudioEngine {
    manager: VoiceManager,
    #[allow(dead_code, reason = "read by the wasm backend")]
    params: AcousticParams,
    // Host clock origin. `Instant::now()` panics on wasm32, so this is
    // `None` there (the wasm clock is the AudioContext's).
    #[allow(dead_code, reason = "read only by the host clock")]
    started_at: Option<std::time::Instant>,
    unavailable_reason: Option<String>,
    master_gain: f64,
    velocity: f64,
    reverb_mix: f64,
    oscillators_started: usize,
    oscillators_ended: Rc<Cell<usize>>,
    #[cfg(target_arch = "wasm32")]
    backend: Option<Box<Inner>>,
    #[cfg(not(target_arch = "wasm32"))]
    backend: Option<()>,
}

impl Default for AudioEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl core::fmt::Debug for AudioEngine {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("AudioEngine")
            .field("unlocked", &self.is_unlocked())
            .field("active_voices", &self.manager.active_count())
            .field("oscillators_started", &self.oscillators_started)
            .field("oscillators_ended", &self.oscillators_ended.get())
            .finish_non_exhaustive()
    }
}

impl AudioEngine {
    /// Create an engine whose audio context is not yet unlocked.
    #[must_use]
    pub fn new() -> Self {
        #[allow(unused_mut, reason = "mutated only on host targets")]
        let mut engine = Self {
            manager: VoiceManager::default(),
            params: AcousticParams::default(),
            started_at: None,
            unavailable_reason: None,
            master_gain: 0.9,
            velocity: DEFAULT_VELOCITY,
            reverb_mix: 0.55,
            oscillators_started: 0,
            oscillators_ended: Rc::new(Cell::new(0)),
            backend: None,
        };
        #[cfg(not(target_arch = "wasm32"))]
        {
            engine.started_at = Some(std::time::Instant::now());
        }
        engine
    }

    /// Whether the audio context exists (wasm) — on other targets always false.
    #[must_use]
    pub fn is_unlocked(&self) -> bool {
        self.backend.is_some()
    }

    /// Name of the audio context state (wasm), e.g. `"running"`.
    #[must_use]
    #[cfg(target_arch = "wasm32")]
    pub fn context_state_name(&self) -> Option<&'static str> {
        self.backend.as_ref().map(|inner| inner.state_name())
    }

    /// Name of the audio context state (host stub: always `None`).
    #[must_use]
    #[cfg(not(target_arch = "wasm32"))]
    pub fn context_state_name(&self) -> Option<&'static str> {
        None
    }

    /// Sample rate of the audio context, if one has been created.
    #[must_use]
    #[cfg(target_arch = "wasm32")]
    pub fn sample_rate(&self) -> Option<u32> {
        self.backend.as_ref().map(|inner| inner.sample_rate)
    }

    /// Sample rate of the audio context (host stub: always `None`).
    #[must_use]
    #[cfg(not(target_arch = "wasm32"))]
    pub fn sample_rate(&self) -> Option<u32> {
        None
    }

    /// Why audio is unavailable, if a previous unlock failed.
    #[must_use]
    pub fn unavailable_reason(&self) -> Option<&str> {
        self.unavailable_reason.as_deref()
    }

    /// Number of sounding voices per the core state machine.
    #[must_use]
    pub fn active_voice_count(&self) -> usize {
        self.manager.active_count()
    }

    /// Oscillators started so far (diagnostics / leak accounting).
    #[must_use]
    pub const fn oscillators_started(&self) -> usize {
        self.oscillators_started
    }

    /// Oscillators that have fired `onended` so far.
    #[must_use]
    pub fn oscillators_ended(&self) -> usize {
        self.oscillators_ended.get()
    }

    /// Set the fixed note velocity (0..=1) for subsequent notes.
    pub fn set_velocity(&mut self, velocity: f64) -> AudioResult<()> {
        self.velocity = validate_unit(velocity, "velocity")?;
        Ok(())
    }

    /// Set the master gain (0..=1).
    pub fn set_master_gain(&mut self, gain: f64) -> AudioResult<()> {
        self.master_gain = validate_unit(gain, "master_gain")?;
        #[cfg(target_arch = "wasm32")]
        if let Some(inner) = self.backend.as_deref_mut() {
            let _ = inner
                .master
                .gain()
                .set_value_at_time(f32_of(self.master_gain), inner.ctx.current_time());
        }
        Ok(())
    }

    /// Current master gain.
    #[must_use]
    pub const fn master_gain(&self) -> f64 {
        self.master_gain
    }

    /// Set the convolver return level (0..=1).
    pub fn set_reverb_mix(&mut self, mix: f64) -> AudioResult<()> {
        self.reverb_mix = validate_unit(mix, "reverb_mix")?;
        #[cfg(target_arch = "wasm32")]
        if let Some(inner) = self.backend.as_deref_mut() {
            let _ = inner
                .verb_out
                .gain()
                .set_value_at_time(f32_of(self.reverb_mix), inner.ctx.current_time());
        }
        Ok(())
    }

    /// Current reverb mix.
    #[must_use]
    pub const fn reverb_mix(&self) -> f64 {
        self.reverb_mix
    }

    /// Set the tuning stretch in cents per octave (validated by core;
    /// applies to subsequently started voices).
    pub fn set_stretch(&mut self, stretch_cents_per_octave: f64) -> AudioResult<()> {
        self.params = AcousticParams::try_new(stretch_cents_per_octave)?;
        Ok(())
    }

    /// Current stretch in cents per octave.
    #[must_use]
    pub const fn stretch_cents_per_octave(&self) -> f64 {
        self.params.stretch_cents_per_octave
    }

    /// Clock for the core state machine in seconds. Wasm uses the audio
    /// context clock once unlocked; host uses a monotonic start instant.
    #[cfg(target_arch = "wasm32")]
    fn now(&self) -> f64 {
        if let Some(inner) = self.backend.as_ref() {
            let t = inner.ctx.current_time();
            if t.is_finite() && t >= 0.0 {
                return t;
            }
        }
        0.0
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn now(&self) -> f64 {
        match self.started_at {
            Some(start) => start.elapsed().as_secs_f64(),
            None => 0.0,
        }
    }

    /// Lazily create/resume the audio context. Call from a user gesture.
    pub fn unlock(&mut self) -> AudioResult<()> {
        #[cfg(target_arch = "wasm32")]
        {
            if self.backend.is_none() {
                match Inner::new(
                    self.master_gain,
                    self.reverb_mix,
                    Rc::clone(&self.oscillators_ended),
                ) {
                    Ok(inner) => {
                        self.backend = Some(Box::new(inner));
                        self.unavailable_reason = None;
                    }
                    Err(err) => {
                        self.unavailable_reason = Some(err.to_string());
                        return Err(err);
                    }
                }
            }
            if let Some(inner) = self.backend.as_ref() {
                let _ = inner.ctx.resume();
            }
            Ok(())
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.unavailable_reason = Some(AudioError::NoBackendOnThisTarget.to_string());
            Err(AudioError::NoBackendOnThisTarget)
        }
    }

    /// Note-on: mirrors the core voice state machine, including the
    /// polyphony steal (the stolen note is faded out over ~20 ms and
    /// returned). Unlocks the context lazily on first call.
    pub fn note_on(&mut self, note: MidiNote) -> AudioResult<Option<MidiNote>> {
        let velocity = self.velocity;
        validate_unit(velocity, "velocity")?;
        #[cfg(target_arch = "wasm32")]
        {
            self.unlock()?;
        }
        let now = self.now();
        #[cfg(target_arch = "wasm32")]
        if let Some(inner) = self.backend.as_deref_mut() {
            inner.sweep(now);
        }
        let stolen = self.manager.note_on(note, now)?;
        #[cfg(target_arch = "wasm32")]
        if let Some(inner) = self.backend.as_deref_mut() {
            if let Some(victim) = stolen {
                inner.stop_voice(victim, now, 0.02);
            }
            // Re-press of a damping voice: fade the old voice out first.
            inner.stop_voice(note, now, 0.02);
            inner.start_voice(
                note,
                velocity,
                self.params,
                now,
                &mut self.oscillators_started,
            )?;
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let _ = velocity;
            if self.backend.is_none() {
                self.unavailable_reason = Some(AudioError::NoBackendOnThisTarget.to_string());
                return Err(AudioError::NoBackendOnThisTarget);
            }
        }
        Ok(stolen)
    }

    /// Note-off: engages the damper (scheduled tau compression plus
    /// damper noise), never a hard stop, unless the pedal defers it.
    pub fn note_off(&mut self, note: MidiNote) -> AudioResult<()> {
        let now = self.now();
        self.manager.note_off(note, now)?;
        #[cfg(target_arch = "wasm32")]
        if self.manager.voice_state(note) == Some(VoiceState::Damping)
            && let Some(inner) = self.backend.as_deref_mut()
        {
            inner.damp_voice(note, self.params, now);
        }
        Ok(())
    }

    /// Release every held note (blur): dampers engage on all voices.
    /// Returns the notes that entered `Damping`.
    pub fn release_all(&mut self) -> AudioResult<Vec<MidiNote>> {
        let now = self.now();
        let released = self.manager.release_all(now)?;
        #[cfg(target_arch = "wasm32")]
        if let Some(inner) = self.backend.as_deref_mut() {
            for released_note in &released {
                inner.damp_voice(*released_note, self.params, now);
            }
        }
        Ok(released)
    }

    /// Sustain pedal press/release (forwarded to the core manager;
    /// lifting it damps pedal-deferred voices, scheduled in the backend).
    pub fn set_pedal(&mut self, down: bool) -> AudioResult<Vec<MidiNote>> {
        let now = self.now();
        let released = self.manager.set_pedal(down, now)?;
        #[cfg(target_arch = "wasm32")]
        if !down && let Some(inner) = self.backend.as_deref_mut() {
            for released_note in &released {
                inner.damp_voice(*released_note, self.params, now);
            }
        }
        Ok(released)
    }

    /// Periodic housekeeping for the UI animation tick: advance the core
    /// state machine and disconnect voices whose tails have ended.
    pub fn tick(&mut self) -> AudioResult<()> {
        let now = self.now();
        self.manager.tick(now)?;
        #[cfg(target_arch = "wasm32")]
        if let Some(inner) = self.backend.as_deref_mut() {
            inner.sweep(now);
        }
        Ok(())
    }

    /// Core state of a note's voice, if tracked.
    #[must_use]
    pub fn voice_state(&self, note: MidiNote) -> Option<VoiceState> {
        self.manager.voice_state(note)
    }
}

// ---------------------------------------------------------------------------
// wasm backend
// ---------------------------------------------------------------------------

#[cfg(target_arch = "wasm32")]
fn f32_of(value: f64) -> f32 {
    #[allow(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        reason = "WebAudio params are f32; values are validated finite first"
    )]
    let narrowed = value as f32;
    narrowed
}

#[cfg(target_arch = "wasm32")]
fn js_err(error: wasm_bindgen::JsValue) -> AudioError {
    let reason = error
        .as_string()
        .unwrap_or_else(|| "unknown platform error".to_string());
    AudioError::ContextUnavailable { reason }
}

#[cfg(target_arch = "wasm32")]
struct VoiceNodes {
    note: MidiNote,
    oscs: Vec<web_sys::OscillatorNode>,
    string_gains: Vec<web_sys::GainNode>,
    partial_gains: Vec<(web_sys::GainNode, Partial)>,
    voice_gain: web_sys::GainNode,
    send_gain: web_sys::GainNode,
    started_at: f64,
    stop_at: f64,
}

#[cfg(target_arch = "wasm32")]
impl VoiceNodes {
    fn disconnect(&self) {
        for osc in &self.oscs {
            let _ = osc.disconnect();
        }
        for gain in &self.string_gains {
            let _ = gain.disconnect();
        }
        for (gain, _) in &self.partial_gains {
            let _ = gain.disconnect();
        }
        let _ = self.voice_gain.disconnect();
        let _ = self.send_gain.disconnect();
    }
}

#[cfg(target_arch = "wasm32")]
struct Inner {
    ctx: web_sys::AudioContext,
    master: web_sys::GainNode,
    dry_sum: web_sys::GainNode,
    verb_in: web_sys::GainNode,
    verb_out: web_sys::GainNode,
    noise: web_sys::AudioBuffer,
    voices: Vec<VoiceNodes>,
    sample_rate: u32,
    ended: Rc<Cell<usize>>,
}

#[cfg(target_arch = "wasm32")]
impl Inner {
    fn new(master_gain: f64, reverb_mix: f64, ended: Rc<Cell<usize>>) -> AudioResult<Self> {
        let ctx = web_sys::AudioContext::new().map_err(js_err)?;
        let _ = ctx.resume();
        if !master_gain.is_finite() || master_gain < 0.0 || master_gain > 1.0 {
            return Err(AudioError::InvalidParameter {
                reason: format!("master_gain={master_gain} outside 0..=1"),
            });
        }
        let sample_rate = count_sample_rate(ctx.sample_rate());
        let master = ctx.create_gain().map_err(js_err)?;
        let _ = master.gain().set_value_at_time(f32_of(master_gain), 0.0);
        let comp = ctx.create_dynamics_compressor().map_err(js_err)?;
        let _ = comp.threshold().set_value_at_time(-12.0, 0.0);
        let _ = comp.knee().set_value_at_time(18.0, 0.0);
        let _ = comp.ratio().set_value_at_time(12.0, 0.0);
        let _ = comp.attack().set_value_at_time(0.003, 0.0);
        let _ = comp.release().set_value_at_time(0.25, 0.0);
        let _ = master.connect_with_audio_node(&comp);
        let _ = comp.connect_with_audio_node(&ctx.destination());
        let dry_sum = ctx.create_gain().map_err(js_err)?;
        let _ = dry_sum.connect_with_audio_node(&master);
        // Convolver send (generated IR): voice sends feed `verb_in`; the
        // wet return feeds the master bus. This send is also Phase A's
        // sympathetic-resonance approximation.
        let verb_in = ctx.create_gain().map_err(js_err)?;
        let verb = ctx.create_convolver().map_err(js_err)?;
        let ir = make_impulse_response(&ctx, sample_rate).map_err(js_err)?;
        verb.set_buffer(Some(&ir));
        let verb_out = ctx.create_gain().map_err(js_err)?;
        let _ = verb_out
            .gain()
            .set_value_at_time(f32_of(reverb_mix.clamp(0.0, 1.0)), 0.0);
        let _ = verb_in.connect_with_audio_node(&verb);
        let _ = verb.connect_with_audio_node(&verb_out);
        let _ = verb_out.connect_with_audio_node(&master);
        let noise = make_noise_buffer(&ctx, sample_rate).map_err(js_err)?;
        Ok(Self {
            ctx,
            master,
            dry_sum,
            verb_in,
            verb_out,
            noise,
            voices: Vec::new(),
            sample_rate,
            ended,
        })
    }

    fn state_name(&self) -> &'static str {
        match self.ctx.state() {
            web_sys::AudioContextState::Running => "running",
            web_sys::AudioContextState::Suspended => "suspended",
            web_sys::AudioContextState::Closed => "closed",
            _ => "other",
        }
    }

    fn sweep(&mut self, now: f64) {
        let mut finished: Vec<MidiNote> = Vec::new();
        for voice in &self.voices {
            if now >= voice.stop_at {
                finished.push(voice.note);
            }
        }
        for note in finished {
            self.remove_voice(note);
        }
    }

    fn remove_voice(&mut self, note: MidiNote) {
        let mut kept: Vec<VoiceNodes> = Vec::new();
        for voice in core::mem::take(&mut self.voices) {
            if voice.note == note {
                voice.disconnect();
            } else {
                kept.push(voice);
            }
        }
        self.voices = kept;
    }

    fn stop_voice(&mut self, note: MidiNote, now: f64, fade_secs: f64) {
        if let Some(voice) = self.voices.iter().find(|v| v.note == note) {
            let _ = voice.voice_gain.gain().cancel_scheduled_values(now);
            let _ =
                voice
                    .voice_gain
                    .gain()
                    .set_target_at_time(0.0, now, (fade_secs / 3.0).max(0.001));
            for osc in &voice.oscs {
                let _ = osc.stop_with_when(now + fade_secs + 0.05);
            }
        }
        self.remove_voice(note);
    }

    fn damp_voice(&mut self, note: MidiNote, params: AcousticParams, now: f64) {
        let tail = params.damping_tail_secs(note);
        let Some(index) = self.voices.iter().position(|v| v.note == note) else {
            return;
        };
        let voice = match self.voices.get_mut(index) {
            Some(v) => v,
            None => return,
        };
        let started_at = voice.started_at;
        for (gain_node, partial) in &voice.partial_gains {
            let level = partial.amplitude * envelope_at(partial, now - started_at);
            let param = gain_node.gain();
            let _ = param.cancel_scheduled_values(now);
            let _ = param.set_value_at_time(f32_of(level.max(1e-5)), now);
            let nm1 = f64::from(partial.number.saturating_sub(1));
            let damper_tau = params.damper_tau_secs(note) / (1.0 + 0.14 * nm1);
            let end_level = (level * 0.001).max(1e-5);
            let _ = param
                .exponential_ramp_to_value_at_time(f32_of(end_level), now + damper_tau * LN_1000);
        }
        let stop_at = now + tail + 0.05;
        for osc in &voice.oscs {
            let _ = osc.stop_with_when(stop_at);
        }
        voice.stop_at = stop_at;
        self.schedule_noise(note, now, NoiseKind::Damper);
    }

    #[allow(clippy::too_many_arguments)]
    fn start_voice(
        &mut self,
        note: MidiNote,
        velocity: f64,
        #[allow(dead_code, reason = "read by the wasm backend")] params: AcousticParams,
        now: f64,
        started_counter: &mut usize,
    ) -> AudioResult<()> {
        let partials = params.partials_for(note, velocity, self.sample_rate)?;
        let voice_gain = self.ctx.create_gain().map_err(js_err)?;
        let level = velocity * params.normalization_gain(note) * 0.9;
        let _ = voice_gain.gain().set_value_at_time(f32_of(level), now);
        let _ = voice_gain.connect_with_audio_node(&self.dry_sum);
        let send_gain = self.ctx.create_gain().map_err(js_err)?;
        let _ = send_gain.gain().set_value_at_time(REVERB_SEND, now);
        let _ = voice_gain.connect_with_audio_node(&send_gain);
        let _ = send_gain.connect_with_audio_node(&self.verb_in);

        let mut oscs: Vec<web_sys::OscillatorNode> = Vec::new();
        let mut string_gains: Vec<web_sys::GainNode> = Vec::new();
        let mut partial_gains: Vec<(web_sys::GainNode, Partial)> = Vec::new();
        for partial in &partials {
            let pg = self.ctx.create_gain().map_err(js_err)?;
            schedule_held_envelope(&pg.gain(), *partial, now);
            let _ = pg.connect_with_audio_node(&voice_gain);
            let detunes: &[f32] = detunes_for(partial);
            let count = detunes.len().max(1);
            let per_string = 1.0 / f64::from(now_u32(count));
            for detune in detunes {
                let sg = self.ctx.create_gain().map_err(js_err)?;
                let _ = sg.gain().set_value_at_time(f32_of(per_string), now);
                let _ = sg.connect_with_audio_node(&pg);
                let osc = self.ctx.create_oscillator().map_err(js_err)?;
                osc.set_type(web_sys::OscillatorType::Sine);
                let _ = osc
                    .frequency()
                    .set_value_at_time(f32_of(partial.frequency_hz), now);
                let _ = osc.detune().set_value_at_time(*detune, now);
                let _ = osc.connect_with_audio_node(&sg);
                let ended = Rc::clone(&self.ended);
                let closure = wasm_bindgen::closure::Closure::wrap(Box::new(
                    move |_ev: wasm_bindgen::JsValue| {
                        ended.set(ended.get().saturating_add(1));
                    },
                )
                    as Box<dyn FnMut(wasm_bindgen::JsValue)>);
                osc.set_onended(Some(closure.as_ref().unchecked_ref()));
                closure.forget();
                let _ = osc.start_with_when(now);
                *started_counter = started_counter.saturating_add(1);
                oscs.push(osc);
                string_gains.push(sg);
            }
            partial_gains.push((pg, *partial));
        }
        // Hammer attack noise.
        self.schedule_noise(note, now, NoiseKind::Hammer);
        self.voices.push(VoiceNodes {
            note,
            oscs,
            string_gains,
            partial_gains,
            voice_gain,
            send_gain,
            started_at: now,
            stop_at: f64::INFINITY,
        });
        Ok(())
    }

    #[allow(
        deprecated,
        reason = "web-sys 0.3.107 marks AudioBufferSourceNode::stop_with_when deprecated; it remains the scheduled-stop API"
    )]
    fn schedule_noise(&self, note: MidiNote, now: f64, kind: NoiseKind) {
        let (freq, level, dur) = match kind {
            NoiseKind::Hammer => {
                let f0 = note.frequency_hz();
                ((f0 * 8.0).clamp(800.0, 6_000.0), 0.22, 0.06)
            }
            NoiseKind::Damper => (900.0, 0.10, 0.14),
        };
        let Ok(source) = self.ctx.create_buffer_source() else {
            return;
        };
        source.set_buffer(Some(&self.noise));
        let filter = match self.ctx.create_biquad_filter() {
            Ok(f) => f,
            Err(_) => return,
        };
        filter.set_type(match kind {
            NoiseKind::Hammer => web_sys::BiquadFilterType::Bandpass,
            NoiseKind::Damper => web_sys::BiquadFilterType::Lowpass,
        });
        let _ = filter.frequency().set_value_at_time(f32_of(freq), now);
        let gain = match self.ctx.create_gain() {
            Ok(g) => g,
            Err(_) => return,
        };
        let _ = gain.gain().set_value_at_time(f32_of(level), now);
        let _ = gain
            .gain()
            .exponential_ramp_to_value_at_time(0.001, now + dur);
        let _ = source.connect_with_audio_node(&filter);
        let _ = filter.connect_with_audio_node(&gain);
        let _ = gain.connect_with_audio_node(&self.dry_sum);
        let _ = source.start_with_when(now);
        let _ = source.stop_with_when(now + dur + 0.02);
    }
}

#[cfg(target_arch = "wasm32")]
#[derive(Clone, Copy)]
enum NoiseKind {
    Hammer,
    Damper,
}

/// Schedule a partial's held double-decay envelope as exponential-ramp
/// segments sampling the exact double-exponential curve.
#[cfg(target_arch = "wasm32")]
fn schedule_held_envelope(param: &web_sys::AudioParam, partial: Partial, now: f64) {
    let amp = partial.amplitude;
    let _ = param.set_value_at_time(f32_of(amp), now);
    let marks = [
        partial.prompt_tau_secs * 0.5,
        partial.prompt_tau_secs,
        partial.prompt_tau_secs * 2.0,
        partial.aftersound_tau_secs,
        partial.aftersound_tau_secs * 2.0,
        partial.aftersound_tau_secs * 3.5,
        partial.aftersound_tau_secs * 6.0,
    ];
    for mark in marks {
        let frac = envelope_at(&partial, mark).max(1e-4);
        let _ = param.exponential_ramp_to_value_at_time(f32_of(amp * frac), now + mark);
    }
}

#[cfg(target_arch = "wasm32")]
fn now_u32(value: usize) -> u32 {
    u32::try_from(value).unwrap_or(u32::MAX)
}

/// Convert the context's f32 sample rate to a u32 count (chunked, no cast).
#[cfg(target_arch = "wasm32")]
fn count_sample_rate(rate: f32) -> u32 {
    let mut remaining = f64::from(rate).round();
    let mut count: u32 = 0;
    while remaining >= 1024.0 {
        count = count.saturating_add(1024);
        remaining -= 1024.0;
    }
    while remaining >= 1.0 {
        count = count.saturating_add(1);
        remaining -= 1.0;
    }
    count
}

#[cfg(target_arch = "wasm32")]
fn make_noise_buffer(
    ctx: &web_sys::AudioContext,
    sample_rate: u32,
) -> Result<web_sys::AudioBuffer, wasm_bindgen::JsValue> {
    let length = sample_rate.max(1);
    let buffer = ctx.create_buffer(1, length, f32_of(f64::from(sample_rate)))?;
    let mut rng = SplitMix64::new(0xC0FF_EE12_3456_789A);
    let mut samples: Vec<f32> = Vec::with_capacity(now_usize(length));
    for _ in 0..length {
        samples.push(f32_of(rng.next_signed()));
    }
    let array = js_sys::Float32Array::from(samples.as_slice());
    buffer.copy_to_channel_with_f32_array(&array, 0)?;
    Ok(buffer)
}

#[cfg(target_arch = "wasm32")]
fn make_impulse_response(
    ctx: &web_sys::AudioContext,
    sample_rate: u32,
) -> Result<web_sys::AudioBuffer, wasm_bindgen::JsValue> {
    let length = sample_rate.saturating_mul(IR_SECONDS).max(1);
    let buffer = ctx.create_buffer(2, length, f32_of(f64::from(sample_rate)))?;
    let sr = f64::from(sample_rate);
    for channel in [0i32, 1] {
        let seed_part = u64::try_from(channel).unwrap_or(0);
        let mut rng = SplitMix64::new(0x1ACE_5EED_0000u64.wrapping_add(seed_part));
        let mut lp = 0.0f64;
        let alpha = 1.0 - (-std::f64::consts::TAU * 3_500.0 / sr).exp();
        let mut samples: Vec<f32> = Vec::with_capacity(now_usize(length));
        for index in 0..length {
            let t = f64::from(index) / sr;
            let noise = rng.next_signed();
            lp += alpha * (noise - lp);
            let decay = (-t / 0.45).exp();
            samples.push(f32_of(lp * decay * 0.5));
        }
        let array = js_sys::Float32Array::from(samples.as_slice());
        buffer.copy_to_channel_with_f32_array(&array, channel)?;
    }
    Ok(buffer)
}

#[cfg(target_arch = "wasm32")]
fn now_usize(value: u32) -> usize {
    usize::try_from(value).unwrap_or(usize::MAX)
}

#[cfg(test)]
mod tests {
    use super::{AudioEngine, AudioError, DEFAULT_VELOCITY, envelope_at};
    use piano_core::{AcousticParams, MidiNote, VoiceState};

    fn note(value: u8) -> MidiNote {
        match MidiNote::new(value) {
            Ok(n) => n,
            Err(_) => MidiNote::A4,
        }
    }

    #[test]
    fn envelope_starts_at_one_and_decays() {
        let params = AcousticParams::default();
        let partials = params
            .partials_for(note(60), 0.8, 48_000)
            .unwrap_or_default();
        let first = partials.first();
        assert!(first.is_some());
        if let Some(partial) = first {
            let e0 = envelope_at(partial, 0.0);
            assert!((e0 - 1.0).abs() < 1e-12, "envelope(0) = {e0}");
            assert!(envelope_at(partial, 1.0) < envelope_at(partial, 0.1));
            assert!(envelope_at(partial, 5.0) < 0.05);
        }
    }

    #[test]
    fn fresh_engine_is_locked_and_validates_parameters() {
        let mut engine = AudioEngine::new();
        assert!(!engine.is_unlocked());
        assert_eq!(engine.sample_rate(), None);
        assert_eq!(engine.active_voice_count(), 0);
        assert_eq!(engine.oscillators_started(), 0);
        assert!((engine.master_gain() - 0.9).abs() < 1e-12);
        assert!(engine.set_velocity(1.5).is_err());
        assert!(engine.set_velocity(f64::NAN).is_err());
        assert!(engine.set_master_gain(-0.1).is_err());
        assert!(engine.set_reverb_mix(1.5).is_err());
        assert!(engine.set_reverb_mix(0.25).is_ok());
        assert!((engine.reverb_mix() - 0.25).abs() < 1e-12);
        assert!(engine.set_stretch(2.0).is_ok());
        assert!((engine.stretch_cents_per_octave() - 2.0).abs() < 1e-12);
        assert!(engine.set_stretch(f64::NAN).is_err());
        assert!(engine.set_master_gain(0.5).is_ok());
        assert!((engine.master_gain() - 0.5).abs() < 1e-12);
        assert_eq!(DEFAULT_VELOCITY, 0.8);
    }

    #[test]
    fn unlock_reports_unavailable_without_panicking() {
        let mut engine = AudioEngine::new();
        let result = engine.unlock();
        // Host targets have no backend; wasm targets unlock successfully
        // (creating a context outside a gesture still constructs in
        // headless Chrome, suspended). Either way: no panic, and a
        // failure is recorded for the UI banner.
        match result {
            Ok(()) => assert!(engine.is_unlocked()),
            Err(AudioError::NoBackendOnThisTarget) => {
                assert!(engine.unavailable_reason().is_some());
            }
            Err(other) => assert!(
                engine.unavailable_reason().is_some(),
                "unrecorded unlock failure {other}"
            ),
        }
    }

    #[test]
    fn engine_mirrors_core_voice_state_machine() {
        let mut engine = AudioEngine::new();
        // Host: note_on records core state and reports no backend.
        let on = engine.note_on(note(60));
        assert!(on.is_err() || engine.is_unlocked());
        assert_eq!(engine.voice_state(note(60)), Some(VoiceState::Held));
        assert_eq!(engine.active_voice_count(), 1);
        assert!(engine.note_off(note(60)).is_ok());
        assert_eq!(engine.voice_state(note(60)), Some(VoiceState::Damping));
        // Release-all with nothing held is a no-op success.
        assert!(engine.release_all().is_ok());
    }

    #[test]
    fn pedal_defers_damping_until_lifted() {
        let mut engine = AudioEngine::new();
        let _ = engine.note_on(note(64));
        assert!(engine.set_pedal(true).is_ok());
        assert!(engine.note_off(note(64)).is_ok());
        assert_eq!(engine.voice_state(note(64)), Some(VoiceState::Held));
        let released = engine.set_pedal(false).unwrap_or_default();
        assert_eq!(released, vec![note(64)]);
        assert_eq!(engine.voice_state(note(64)), Some(VoiceState::Damping));
    }

    #[test]
    fn oscillator_counts_are_bounded_and_match_browser() {
        let params = AcousticParams::default();
        // Cross-checked against headless Chrome: first C4 note_on
        // reported osc_started=40.
        let c4 = super::oscillator_count_for(params, note(60), 0.8, 48_000).unwrap_or(0);
        assert_eq!(c4, 40);
        let mut max_oscs: usize = 0;
        for value in 21..=108u8 {
            let count = super::oscillator_count_for(params, note(value), 0.8, 48_000).unwrap_or(0);
            assert!(
                (1..=64usize).contains(&count),
                "note {value} oscillators {count}"
            );
            if count > max_oscs {
                max_oscs = count;
            }
        }
        assert!(max_oscs <= 48, "max oscillators per voice {max_oscs}");
    }

    /// Milestone 6 benchmark report (manual, not CI):
    /// `cargo test -p piano-audio-web benchmark_report -- --ignored --nocapture`
    #[test]
    #[ignore = "manual Milestone 6 benchmark report"]
    fn benchmark_report() {
        let params = AcousticParams::default();
        for sr in [48_000u32, 96_000] {
            let mut max_oscs: usize = 0;
            let mut total_oscs: usize = 0;
            for value in 21..=108u8 {
                let count = super::oscillator_count_for(params, note(value), 0.8, sr).unwrap_or(0);
                total_oscs = total_oscs.saturating_add(count);
                if count > max_oscs {
                    max_oscs = count;
                }
            }
            let chord_notes = [60u8, 62, 64, 65, 67, 69, 71, 72, 74, 76];
            let mut chord_oscs: usize = 0;
            let mut chord_nodes: usize = 0;
            for value in chord_notes {
                let n = note(value);
                let count = super::oscillator_count_for(params, n, 0.8, sr).unwrap_or(0);
                let partials = params.partials_for(n, 0.8, sr).unwrap_or_default();
                chord_oscs = chord_oscs.saturating_add(count);
                chord_nodes =
                    chord_nodes.saturating_add(super::voice_node_estimate(count, partials.len()));
            }
            // Cached buffers: 1 s mono noise + 2 s stereo IR, f32.
            let noise_bytes = usize::try_from(sr).unwrap_or(0).saturating_mul(4);
            let ir_bytes = usize::try_from(sr)
                .unwrap_or(0)
                .saturating_mul(2)
                .saturating_mul(2)
                .saturating_mul(4);
            println!(
                "sr={sr} max_osc_per_voice={max_oscs} avg_osc={:.1} \
                 chord10_osc={chord_oscs} chord10_nodes={chord_nodes} \
                 noise_buffer={noise_bytes}B ir_buffer={ir_bytes}B",
                f64::from(now_u32(total_oscs)) / 88.0
            );
        }
        // Polyphony cap worst case at the core default (32 voices).
        let worst = super::voice_node_estimate(48, 32).saturating_mul(32);
        println!("worst_case_nodes_cap32={worst}");
    }

    fn now_u32(value: usize) -> u32 {
        u32::try_from(value).unwrap_or(u32::MAX)
    }
}
