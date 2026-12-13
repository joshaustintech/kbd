//! Voice state machine: one voice per sounding note.
//!
//! ```text
//! Idle --note_on--> Held --note_off (no pedal)--> Damping --(-60 dB)--> Finished
//!                     ^                                |
//!                     +--- note_on (re-press) ---------+
//! ```
//!
//! Key release never hard-stops a voice: it enters `Damping` with the
//! register-dependent damper tau and only reaches `Finished` after the
//! computed tail (`damper_tau * ln(1000)`, i.e. −60 dB). With the sustain
//! pedal down, `note_off` is deferred (`release_pending`) until the pedal
//! lifts. Voice stealing prefers the quietest/oldest `Damping` voice,
//! then the oldest `Held` voice. All times are caller-supplied seconds
//! (deterministic; the audio/UI layers pass their own clocks).

use crate::acoustic::{AcousticParams, LN_1000, fundamental_tau_secs};
use crate::error::{Error, Result};
use crate::pitch::MidiNote;

/// Default provisional polyphony cap (measured properly in Milestone 6).
pub const DEFAULT_POLYPHONY: usize = 32;

/// State of a single voice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VoiceState {
    /// Never started (or freshly constructed).
    Idle,
    /// Key held (or pedal sustaining); the note sounds at natural decay.
    Held,
    /// Key released; the damper is engaged and the tail is ringing out.
    Damping,
    /// The −60 dB tail has elapsed; the voice can be freed/stolen.
    Finished,
}

/// Validate a caller-supplied time in seconds.
fn validate_time(now: f64) -> Result<f64> {
    if !now.is_finite() {
        return Err(Error::NonFinite {
            parameter: "time_secs",
            value: now,
        });
    }
    if now < 0.0 {
        return Err(Error::ParameterOutOfRange {
            parameter: "time_secs",
            value: now,
            min: 0.0,
            max: f64::MAX,
        });
    }
    Ok(now)
}

/// A single note's voice.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Voice {
    note: MidiNote,
    state: VoiceState,
    started_at_secs: f64,
    damping_started_at_secs: Option<f64>,
    release_pending: bool,
    fundamental_tau_secs: f64,
    damper_tau_secs: f64,
    damping_tail_secs: f64,
}

impl Voice {
    /// A fresh idle voice bound to `note` with the given parameters.
    #[must_use]
    pub fn new(note: MidiNote, params: AcousticParams) -> Self {
        Self {
            note,
            state: VoiceState::Idle,
            started_at_secs: 0.0,
            damping_started_at_secs: None,
            release_pending: false,
            fundamental_tau_secs: fundamental_tau_secs(note),
            damper_tau_secs: params.damper_tau_secs(note),
            damping_tail_secs: params.damper_tau_secs(note) * LN_1000,
        }
    }

    /// The note this voice sounds.
    #[must_use]
    pub const fn note(self) -> MidiNote {
        self.note
    }

    /// Current state.
    #[must_use]
    pub const fn state(self) -> VoiceState {
        self.state
    }

    /// Whether a pedal-deferred release is waiting for the pedal to lift.
    #[must_use]
    pub const fn release_pending(self) -> bool {
        self.release_pending
    }

    /// When this voice last started (note-on time), seconds.
    #[must_use]
    pub const fn started_at_secs(self) -> f64 {
        self.started_at_secs
    }

    /// Seconds from damper engagement to −60 dB for this note.
    #[must_use]
    pub const fn damping_tail_secs(self) -> f64 {
        self.damping_tail_secs
    }

    /// Start (or re-start) this voice at `now`.
    pub fn note_on(&mut self, now: f64) -> Result<()> {
        validate_time(now)?;
        self.state = VoiceState::Held;
        self.started_at_secs = now;
        self.damping_started_at_secs = None;
        self.release_pending = false;
        Ok(())
    }

    /// Key release. Without the pedal the voice enters `Damping` (never
    /// straight to `Finished`); with the pedal it stays `Held` with a
    /// pending release.
    pub fn note_off(&mut self, now: f64, pedal_down: bool) -> Result<()> {
        validate_time(now)?;
        if self.state != VoiceState::Held {
            return Ok(());
        }
        if pedal_down {
            self.release_pending = true;
        } else {
            self.enter_damping(now);
        }
        Ok(())
    }

    /// Pedal lifted: release every pedal-deferred voice into `Damping`.
    pub fn pedal_released(&mut self, now: f64) -> Result<()> {
        validate_time(now)?;
        if self.state == VoiceState::Held && self.release_pending {
            self.enter_damping(now);
        }
        Ok(())
    }

    fn enter_damping(&mut self, now: f64) {
        self.state = VoiceState::Damping;
        self.damping_started_at_secs = Some(now);
        self.release_pending = false;
    }

    /// Advance the state machine to `now`; returns the current state.
    /// A `Damping` voice becomes `Finished` only once its full computed
    /// tail has elapsed.
    pub fn tick(&mut self, now: f64) -> Result<VoiceState> {
        validate_time(now)?;
        if self.state == VoiceState::Damping
            && let Some(start) = self.damping_started_at_secs
            && now - start >= self.damping_tail_secs
        {
            self.state = VoiceState::Finished;
        }
        Ok(self.state)
    }

    /// Estimated current level (0..=1) under the single-exponential
    /// approximation; used only for steal ordering.
    #[must_use]
    pub fn level_estimate(self, now: f64) -> f64 {
        if !now.is_finite() || now < self.started_at_secs {
            return 0.0;
        }
        match self.state {
            VoiceState::Idle | VoiceState::Finished => 0.0,
            VoiceState::Held => {
                let held_for = now - self.started_at_secs;
                (-held_for / self.fundamental_tau_secs).exp()
            }
            VoiceState::Damping => match self.damping_started_at_secs {
                None => 0.0,
                Some(start) => {
                    let at_damper =
                        (-(start - self.started_at_secs) / self.fundamental_tau_secs).exp();
                    let since = (now - start).max(0.0);
                    at_damper * (-since / self.damper_tau_secs).exp()
                }
            },
        }
    }
}

/// Steal priority key: preferences as a comparable tuple —
/// `Damping` before `Held`, then quieter, then older.
fn steal_key(voice: &Voice, now: f64) -> Option<(u8, f64, f64)> {
    let rank = match voice.state {
        VoiceState::Damping => 0u8,
        VoiceState::Held => 1u8,
        VoiceState::Idle | VoiceState::Finished => return None,
    };
    Some((rank, voice.level_estimate(now), voice.started_at_secs))
}

/// Index of the voice to steal first, per [`steal_key`] ordering.
pub fn select_steal_victim(voices: &[Voice], now: f64) -> Option<usize> {
    let mut best: Option<(usize, (u8, f64, f64))> = None;
    for (index, voice) in voices.iter().enumerate() {
        let Some(key) = steal_key(voice, now) else {
            continue;
        };
        let better = match best {
            None => true,
            Some((_, best_key)) => key_precedes(key, best_key),
        };
        if better {
            best = Some((index, key));
        }
    }
    best.map(|(index, _)| index)
}

fn key_precedes(a: (u8, f64, f64), b: (u8, f64, f64)) -> bool {
    if a.0 != b.0 {
        return a.0 < b.0;
    }
    if a.1 != b.1 {
        return a.1 < b.1;
    }
    a.2 < b.2
}

/// A set of voices with a polyphony cap, pedal state, and the
/// blur = release-all operation.
#[derive(Debug, Clone)]
pub struct VoiceManager {
    voices: Vec<Voice>,
    params: AcousticParams,
    pedal_down: bool,
    max_polyphony: usize,
}

impl Default for VoiceManager {
    fn default() -> Self {
        Self::new(AcousticParams::default())
    }
}

impl VoiceManager {
    /// An empty manager with the default polyphony cap.
    #[must_use]
    pub fn new(params: AcousticParams) -> Self {
        Self {
            voices: Vec::new(),
            params,
            pedal_down: false,
            max_polyphony: DEFAULT_POLYPHONY,
        }
    }

    /// Set the polyphony cap (clamped to at least 1).
    pub fn set_max_polyphony(&mut self, cap: usize) {
        self.max_polyphony = cap.max(1);
    }

    /// Current polyphony cap.
    #[must_use]
    pub const fn max_polyphony(&self) -> usize {
        self.max_polyphony
    }

    /// Whether the sustain pedal is down.
    #[must_use]
    pub const fn pedal_down(&self) -> bool {
        self.pedal_down
    }

    /// All voices (including `Damping` tails), in creation order.
    #[must_use]
    pub fn voices(&self) -> &[Voice] {
        &self.voices
    }

    /// Number of sounding voices (`Held` + `Damping`).
    #[must_use]
    pub fn active_count(&self) -> usize {
        self.voices
            .iter()
            .filter(|v| matches!(v.state, VoiceState::Held | VoiceState::Damping))
            .count()
    }

    /// State of the voice for a note, if one exists.
    #[must_use]
    pub fn voice_state(&self, note: MidiNote) -> Option<VoiceState> {
        self.voices.iter().find(|v| v.note == note).map(|v| v.state)
    }

    /// Note-on. Re-pressing a `Damping` (or even `Held`) voice restarts
    /// it in place. When the polyphony cap is reached the steal victim
    /// is finished and its note returned (the audio layer fades it out
    /// over ~20 ms); otherwise returns `None`.
    pub fn note_on(&mut self, note: MidiNote, now: f64) -> Result<Option<MidiNote>> {
        validate_time(now)?;
        if let Some(existing) = self.voices.iter_mut().find(|v| v.note == note) {
            existing.note_on(now)?;
            return Ok(None);
        }
        let mut stolen: Option<MidiNote> = None;
        if self.active_count() >= self.max_polyphony
            && let Some(index) = select_steal_victim(&self.voices, now)
            && let Some(victim_note) = self.voices.get(index).map(|victim| victim.note)
        {
            stolen = Some(victim_note);
            self.voices.retain(|v| v.note != victim_note);
        }
        let mut voice = Voice::new(note, self.params);
        voice.note_on(now)?;
        self.voices.push(voice);
        Ok(stolen)
    }

    /// Key release for a note. Returns whether a voice was acted on.
    pub fn note_off(&mut self, note: MidiNote, now: f64) -> Result<bool> {
        validate_time(now)?;
        match self.voices.iter_mut().find(|v| v.note == note) {
            None => Ok(false),
            Some(voice) => {
                voice.note_off(now, self.pedal_down)?;
                Ok(true)
            }
        }
    }

    /// Pedal press/release. Lifting the pedal damps every
    /// pedal-deferred voice and returns their notes.
    pub fn set_pedal(&mut self, down: bool, now: f64) -> Result<Vec<MidiNote>> {
        validate_time(now)?;
        self.pedal_down = down;
        let mut released = Vec::new();
        if !down {
            for voice in &mut self.voices {
                if voice.state == VoiceState::Held && voice.release_pending {
                    released.push(voice.note);
                    voice.pedal_released(now)?;
                }
            }
        }
        Ok(released)
    }

    /// Window blur / tab hidden: damp every held voice (pedal-deferred
    /// ones included) and return the notes that entered `Damping`.
    pub fn release_all(&mut self, now: f64) -> Result<Vec<MidiNote>> {
        validate_time(now)?;
        let mut released = Vec::new();
        for voice in &mut self.voices {
            if voice.state == VoiceState::Held {
                released.push(voice.note);
                voice.note_off(now, false)?;
            }
        }
        Ok(released)
    }

    /// The note that would be stolen next, if any voice is active.
    #[must_use]
    pub fn steal_candidate(&self, now: f64) -> Option<MidiNote> {
        select_steal_victim(&self.voices, now).and_then(|i| self.voices.get(i).map(|v| v.note))
    }

    /// Advance all voices to `now` and drop `Finished` ones.
    pub fn tick(&mut self, now: f64) -> Result<()> {
        validate_time(now)?;
        for voice in &mut self.voices {
            voice.tick(now)?;
        }
        self.voices
            .retain(|v| v.state != VoiceState::Finished && v.state != VoiceState::Idle);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{Voice, VoiceManager, VoiceState};
    use crate::acoustic::AcousticParams;
    use crate::pitch::MidiNote;

    fn note(value: u8) -> MidiNote {
        match MidiNote::new(value) {
            Ok(n) => n,
            Err(_) => MidiNote::A4,
        }
    }

    #[test]
    fn release_enters_damping_and_finishes_only_after_the_tail() {
        let params = AcousticParams::default();
        let mut voice = Voice::new(note(60), params);
        assert_eq!(voice.state(), VoiceState::Idle);
        assert!(voice.note_on(1.0).is_ok());
        assert_eq!(voice.state(), VoiceState::Held);
        assert!(voice.note_off(2.0, false).is_ok());
        // Damping, not Finished — immediately and mid-tail.
        assert_eq!(voice.state(), VoiceState::Damping);
        let tail = voice.damping_tail_secs();
        assert!(tail > 0.5 && tail < 2.0, "C4 damping tail {tail}");
        let mid = voice.tick(2.0 + tail / 2.0).unwrap_or(VoiceState::Idle);
        assert_eq!(mid, VoiceState::Damping);
        let just_before = voice.tick(2.0 + tail - 1e-6).unwrap_or(VoiceState::Idle);
        assert_eq!(just_before, VoiceState::Damping);
        let done = voice.tick(2.0 + tail + 0.01).unwrap_or(VoiceState::Idle);
        assert_eq!(done, VoiceState::Finished);
    }

    #[test]
    fn repress_during_damping_returns_to_held() {
        let params = AcousticParams::default();
        let mut voice = Voice::new(note(69), params);
        assert!(voice.note_on(0.0).is_ok());
        assert!(voice.note_off(1.0, false).is_ok());
        assert_eq!(voice.state(), VoiceState::Damping);
        assert!(voice.note_on(1.1).is_ok());
        assert_eq!(voice.state(), VoiceState::Held);
        // Far-future ticks cannot finish a held voice.
        let far = voice.tick(10_000.0).unwrap_or(VoiceState::Idle);
        assert_eq!(far, VoiceState::Held);
    }

    #[test]
    fn manager_release_all_damps_everything() {
        let mut manager = VoiceManager::default();
        assert!(manager.note_on(note(60), 0.0).is_ok());
        assert!(manager.note_on(note(64), 0.1).is_ok());
        assert!(manager.note_on(note(67), 0.2).is_ok());
        let released = manager.release_all(1.0).unwrap_or_default();
        assert_eq!(released.len(), 3);
        for value in [60u8, 64, 67] {
            assert_eq!(
                manager.voice_state(note(value)),
                Some(VoiceState::Damping),
                "note {value} not damping after release-all"
            );
        }
        assert_eq!(manager.active_count(), 3);
    }

    #[test]
    fn pedal_defers_release_until_lifted() {
        let mut manager = VoiceManager::default();
        assert!(manager.note_on(note(60), 0.0).is_ok());
        assert!(manager.set_pedal(true, 0.1).is_ok());
        assert!(manager.note_off(note(60), 0.5).is_ok());
        assert_eq!(manager.voice_state(note(60)), Some(VoiceState::Held));
        let released = manager.set_pedal(false, 1.0).unwrap_or_default();
        assert_eq!(released, vec![note(60)]);
        assert_eq!(manager.voice_state(note(60)), Some(VoiceState::Damping));
    }

    #[test]
    fn stealing_prefers_damping_then_oldest_held() {
        let mut manager = VoiceManager::default();
        manager.set_max_polyphony(2);
        assert!(manager.note_on(note(60), 0.0).is_ok());
        assert!(manager.note_on(note(64), 0.5).is_ok());
        // No damping voices: the oldest held (C4) is the victim.
        assert_eq!(manager.steal_candidate(0.6), Some(note(60)));
        // Damp E4: it becomes the preferred victim despite being newer.
        assert!(manager.note_off(note(64), 1.0).is_ok());
        assert_eq!(manager.steal_candidate(1.1), Some(note(64)));
        // Exceeding the cap actually steals it.
        let stolen = manager.note_on(note(67), 1.2).unwrap_or_default();
        assert_eq!(stolen, Some(note(64)));
        assert_eq!(manager.active_count(), 2);
        assert_eq!(manager.voice_state(note(64)), None);
        assert_eq!(manager.voice_state(note(67)), Some(VoiceState::Held));
    }

    #[test]
    fn tick_prunes_finished_voices() {
        let mut manager = VoiceManager::default();
        assert!(manager.note_on(note(108), 0.0).is_ok());
        assert!(manager.note_off(note(108), 0.1).is_ok());
        // C8's tail is short (damper 70 ms * ln1000 ~= 0.48 s).
        assert!(manager.tick(5.0).is_ok());
        assert_eq!(manager.active_count(), 0);
        assert_eq!(manager.voice_state(note(108)), None);
    }

    #[test]
    fn non_finite_and_negative_times_are_errors() {
        let mut voice = Voice::new(note(60), AcousticParams::default());
        assert!(voice.note_on(f64::NAN).is_err());
        assert!(voice.note_on(-1.0).is_err());
        assert!(voice.note_on(f64::INFINITY).is_err());
        assert_eq!(voice.state(), VoiceState::Idle);
    }

    #[test]
    fn bass_tail_is_longer_than_treble_tail() {
        let params = AcousticParams::default();
        let bass = Voice::new(note(21), params);
        let treble = Voice::new(note(108), params);
        assert!(bass.damping_tail_secs() > treble.damping_tail_secs());
        assert!(bass.damping_tail_secs() > 1.5);
        assert!(treble.damping_tail_secs() < 0.6);
    }
}
