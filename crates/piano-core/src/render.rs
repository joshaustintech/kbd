//! Deterministic offline renderer: the DSP model of Milestone 2 turned
//! into sample buffers. This is the reference implementation later reused
//! by the Phase B worklet block renderer; Milestone 3's analysis tests
//! measure it (pitch, inharmonicity, double decay, click-free damper).
//!
//! Signal model per partial/string: rotating oscillator recurrence with
//! periodic renormalization, double-exponential envelope tracked as two
//! decaying states (prompt + aftersound). At `release_at` the envelope
//! states are rescaled to the same total level (continuity — no click)
//! and switched to compressed damper taus. Hammer noise bursts at the
//! attack; damper noise at release. All randomness comes from a seeded
//! [`SplitMix64`] so renders are bit-reproducible.

use crate::acoustic::{AcousticParams, Partial, validate_sample_rate, validate_velocity};
use crate::error::{Error, Result};
use crate::pitch::MidiNote;

/// Maximum render length in samples (checked allocation cap).
pub const MAX_RENDER_SAMPLES: usize = 4_800_000;
/// Master gain before velocity/register normalization.
const MASTER_GAIN: f64 = 0.6;
/// Hammer-noise burst level at the attack (times velocity).
const HAMMER_NOISE_LEVEL: f64 = 0.20;
/// Damper-noise burst level at release (times velocity).
const DAMPER_NOISE_LEVEL: f64 = 0.10;

/// Deterministic PRNG (SplitMix64): in `piano-core` so no `rand`
/// dependency is needed anywhere in the project.
#[derive(Debug, Clone, Copy)]
pub struct SplitMix64 {
    state: u64,
}

impl SplitMix64 {
    /// Seed a generator.
    #[must_use]
    pub const fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    /// Next 64 random bits.
    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Next float in [0, 1) from the top 32 bits.
    pub fn next_f64(&mut self) -> f64 {
        let hi = u32::try_from(self.next_u64() >> 32).unwrap_or(u32::MAX);
        f64::from(hi) / 4_294_967_296.0
    }

    /// Next float in [-1, 1).
    pub fn next_signed(&mut self) -> f64 {
        self.next_f64().mul_add(2.0, -1.0)
    }
}

/// Convert a non-negative finite duration * sample rate to a checked
/// sample count, by chunked counting (no float-to-int casts).
fn checked_sample_count(secs: f64, sample_rate: u32, name: &'static str) -> Result<usize> {
    if !secs.is_finite() {
        return Err(Error::NonFinite {
            parameter: name,
            value: secs,
        });
    }
    if secs < 0.0 {
        return Err(Error::InvalidDurationSeconds { value: secs });
    }
    let product = secs * f64::from(sample_rate);
    if product > f64::from(now_u32(MAX_RENDER_SAMPLES)) {
        return Err(Error::AllocationTooLarge {
            requested_samples: MAX_RENDER_SAMPLES.saturating_add(1),
            max_samples: MAX_RENDER_SAMPLES,
        });
    }
    let mut remaining = product.round();
    let mut count: usize = 0;
    while remaining >= 65_536.0 {
        count = count.saturating_add(65_536);
        remaining -= 65_536.0;
    }
    let mut tail: u32 = 0;
    while f64::from(tail) < remaining {
        tail = tail.saturating_add(1);
    }
    match usize::try_from(tail) {
        Ok(t) => Ok(count.saturating_add(t)),
        Err(_) => Err(Error::AllocationTooLarge {
            requested_samples: usize::MAX,
            max_samples: MAX_RENDER_SAMPLES,
        }),
    }
}

fn now_u32(value: usize) -> u32 {
    u32::try_from(value).unwrap_or(u32::MAX)
}

fn f64_to_f32(value: f64) -> f32 {
    // The one narrowing cast in the renderer: samples are bounded by
    // construction (master gain * summed partials + noise bursts) and
    // f64->f32 is the required output format of `render_note`.
    #[allow(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        reason = "bounded renderer output narrowed to f32 samples"
    )]
    let narrowed = value as f32;
    narrowed
}

/// Per-string oscillator + double-decay envelope state.
struct Osc {
    prompt_state: f64,
    after_state: f64,
    prompt_factor: f64,
    after_factor: f64,
    damper_prompt_factor: f64,
    damper_after_factor: f64,
    prompt_weight: f64,
    after_weight: f64,
    amp: f64,
    sin_phase: f64,
    cos_phase: f64,
    step_sin: f64,
    step_cos: f64,
}

fn decay_factor(tau_secs: f64, sample_rate: u32) -> f64 {
    let samples = tau_secs * f64::from(sample_rate);
    (-1.0 / samples.max(1.0)).exp()
}

fn build_oscillators(
    partials: &[Partial],
    params: AcousticParams,
    note: MidiNote,
    sample_rate: u32,
    seed: u64,
) -> Vec<Osc> {
    let damper_tau = params.damper_tau_secs(note);
    let mut rng = SplitMix64::new(seed);
    let mut oscs = Vec::new();
    for partial in partials {
        let nm1 = f64::from(partial.number.saturating_sub(1));
        let damper_prompt_tau = damper_tau / (1.6 + 0.38 * nm1);
        let damper_after_tau = damper_tau / (1.0 + 0.14 * nm1);
        let count = partial.string_count.max(1);
        let per_string = partial.amplitude / f64::from(u32::from(count));
        for detune in partial.string_detune_cents.iter() {
            let freq = partial.frequency_hz * 2f64.powf(f64::from(*detune) / 1200.0);
            let phase = rng.next_f64() * std::f64::consts::TAU;
            let step = std::f64::consts::TAU * freq / f64::from(sample_rate);
            oscs.push(Osc {
                prompt_state: partial.prompt_weight,
                after_state: partial.aftersound_weight,
                prompt_factor: decay_factor(partial.prompt_tau_secs, sample_rate),
                after_factor: decay_factor(partial.aftersound_tau_secs, sample_rate),
                damper_prompt_factor: decay_factor(damper_prompt_tau, sample_rate),
                damper_after_factor: decay_factor(damper_after_tau, sample_rate),
                prompt_weight: partial.prompt_weight,
                after_weight: partial.aftersound_weight,
                amp: per_string,
                sin_phase: phase.sin(),
                cos_phase: phase.cos(),
                step_sin: step.sin(),
                step_cos: step.cos(),
            });
        }
    }
    oscs
}

/// Render one note with explicit parameters.
///
/// - `velocity`: 0..=1 (0 renders silence).
/// - `total_secs`: total render length in seconds.
/// - `release_at_secs`: damper-engagement time within the render;
///   pass `total_secs` for a note held for the whole render.
pub fn render_note_with_params(
    params: AcousticParams,
    midi: MidiNote,
    velocity: f64,
    total_secs: f64,
    sample_rate: u32,
    release_at_secs: f64,
) -> Result<Vec<f32>> {
    params.validate()?;
    validate_velocity(velocity)?;
    validate_sample_rate(sample_rate)?;
    let total_samples = checked_sample_count(total_secs, sample_rate, "total_secs")?;
    let release_samples = checked_sample_count(release_at_secs, sample_rate, "release_at_secs")?;
    if release_samples > total_samples {
        return Err(Error::ParameterOutOfRange {
            parameter: "release_at_secs",
            value: release_at_secs,
            min: 0.0,
            max: total_secs,
        });
    }
    let partials = params.partials_for(midi, velocity, sample_rate)?;
    // Notes whose fundamental lies above the model's frequency cap
    // (e.g. C8 at an 8 kHz rate) render as silence, never aliasing:
    // partials_for already dropped every partial above the cap.
    let seed = 0x4B42_4441_0000u64
        .wrapping_add(u64::from(midi.value()))
        .wrapping_mul(0x9E37_79B9_7F4A_7C15);
    let mut oscs = build_oscillators(&partials, params, midi, sample_rate, seed);
    let master = MASTER_GAIN * velocity * params.normalization_gain(midi);
    let mut rng = SplitMix64::new(seed ^ 0xDEAD_BEEF_CAFE_F00D);
    let hammer_alpha = 1.0 - (-std::f64::consts::TAU * 2_500.0 / f64::from(sample_rate)).exp();
    let damper_alpha = 1.0 - (-std::f64::consts::TAU * 900.0 / f64::from(sample_rate)).exp();
    let mut hammer_lp = 0.0f64;
    let mut damper_lp = 0.0f64;
    let mut hammer_env = HAMMER_NOISE_LEVEL * velocity;
    let mut damper_env = 0.0f64;
    let hammer_factor = decay_factor(0.008, sample_rate);
    let damper_factor = decay_factor(0.030, sample_rate);

    let mut out: Vec<f32> = Vec::with_capacity(total_samples);
    for index in 0..total_samples {
        if index == release_samples && release_samples < total_samples {
            damper_env = DAMPER_NOISE_LEVEL * velocity;
            for osc in &mut oscs {
                // Continuity: rescale components to the same total level,
                // then decay with the compressed damper taus.
                let level = osc.prompt_state + osc.after_state;
                osc.prompt_state = level * osc.prompt_weight;
                osc.after_state = level * osc.after_weight;
                osc.prompt_factor = osc.damper_prompt_factor;
                osc.after_factor = osc.damper_after_factor;
            }
        }
        let mut sum = 0.0f64;
        for osc in &mut oscs {
            let env = osc.prompt_state + osc.after_state;
            sum += osc.amp * env * osc.sin_phase;
            let next_sin = osc.sin_phase * osc.step_cos + osc.cos_phase * osc.step_sin;
            let next_cos = osc.cos_phase * osc.step_cos - osc.sin_phase * osc.step_sin;
            osc.sin_phase = next_sin;
            osc.cos_phase = next_cos;
            osc.prompt_state *= osc.prompt_factor;
            osc.after_state *= osc.after_factor;
        }
        if index.rem_euclid(1024) == 0 {
            for osc in &mut oscs {
                let len = (osc.sin_phase * osc.sin_phase + osc.cos_phase * osc.cos_phase).sqrt();
                if len > 0.0 && len.is_finite() {
                    osc.sin_phase /= len;
                    osc.cos_phase /= len;
                }
            }
        }
        let noise = rng.next_signed();
        hammer_lp += hammer_alpha * (noise - hammer_lp);
        damper_lp += damper_alpha * (noise - damper_lp);
        let burst = hammer_env * hammer_lp + damper_env * damper_lp;
        hammer_env *= hammer_factor;
        damper_env *= damper_factor;
        let sample = master * sum + burst * params.normalization_gain(midi);
        out.push(f64_to_f32(sample));
    }
    Ok(out)
}

/// Render one note with the default (pure A440) parameters.
/// `hold_secs` is the total render length; the damper engages at
/// `release_at_secs` (use `hold_secs` for a fully held render).
pub fn render_note(
    midi: MidiNote,
    velocity: f64,
    hold_secs: f64,
    sample_rate: u32,
    release_at: f64,
) -> Result<Vec<f32>> {
    render_note_with_params(
        AcousticParams::default(),
        midi,
        velocity,
        hold_secs,
        sample_rate,
        release_at,
    )
}

/// Convenience: hold the note for `hold_secs`, then render the full
/// damper tail to −60 dB after release.
pub fn render_note_with_release(
    midi: MidiNote,
    velocity: f64,
    hold_secs: f64,
    sample_rate: u32,
) -> Result<Vec<f32>> {
    let params = AcousticParams::default();
    if !hold_secs.is_finite() || hold_secs < 0.0 {
        return Err(Error::InvalidDurationSeconds { value: hold_secs });
    }
    let tail = params.damping_tail_secs(midi);
    let spare = tail * 0.05 + 0.05;
    render_note_with_params(
        params,
        midi,
        velocity,
        hold_secs + tail + spare,
        sample_rate,
        hold_secs,
    )
}

#[cfg(test)]
mod tests {
    use super::{AcousticParams, checked_sample_count, render_note, render_note_with_release};
    use crate::error::Error;
    use crate::pitch::MidiNote;

    fn note(value: u8) -> MidiNote {
        match MidiNote::new(value) {
            Ok(n) => n,
            Err(_) => MidiNote::A4,
        }
    }

    fn render_ok(midi: MidiNote, velocity: f64, total: f64, sr: u32, release: f64) -> Vec<f32> {
        let built = render_note(midi, velocity, total, sr, release);
        assert!(built.is_ok(), "render_note({midi}) failed: {built:?}");
        built.unwrap_or_default()
    }

    fn window(samples: &[f32], start: f64, end: f64, sr: u32) -> &[f32] {
        let s = checked_sample_count(start, sr, "window_start").unwrap_or(0);
        let e = checked_sample_count(end, sr, "window_end").unwrap_or(0);
        samples.get(s..e).unwrap_or(&[])
    }

    /// Goertzel power at `freq` over `samples`.
    fn goertzel_power(samples: &[f32], freq: f64, sr: u32) -> f64 {
        let w = std::f64::consts::TAU * freq / f64::from(sr);
        let coeff = 2.0 * w.cos();
        let (mut s1, mut s2) = (0.0f64, 0.0f64);
        for sample in samples {
            let s0 = f64::from(*sample) + coeff * s1 - s2;
            s2 = s1;
            s1 = s0;
        }
        s1 * s1 + s2 * s2 - coeff * s1 * s2
    }

    fn peak_freq(samples: &[f32], sr: u32, lo: f64, hi: f64, step: f64) -> f64 {
        let mut best_freq = lo;
        let mut best_power = -1.0f64;
        let mut f = lo;
        while f <= hi {
            let power = goertzel_power(samples, f, sr);
            if power > best_power {
                best_power = power;
                best_freq = f;
            }
            f += step;
        }
        best_freq
    }

    fn rms(samples: &[f32]) -> f64 {
        if samples.is_empty() {
            return 0.0;
        }
        let sum: f64 = samples.iter().map(|s| f64::from(*s) * f64::from(*s)).sum();
        (sum / f64::from(now_usize(samples.len()))).sqrt()
    }

    fn now_usize(value: usize) -> u32 {
        u32::try_from(value).unwrap_or(u32::MAX)
    }

    fn max_delta(samples: &[f32]) -> f64 {
        let mut max: f64 = 0.0;
        for pair in samples.windows(2) {
            if let [a, b] = pair {
                let d = (f64::from(*b) - f64::from(*a)).abs();
                if d > max {
                    max = d;
                }
            }
        }
        max
    }

    fn peak_abs(samples: &[f32]) -> f64 {
        samples
            .iter()
            .map(|s| f64::from(*s).abs())
            .fold(0.0f64, f64::max)
    }

    #[test]
    fn renders_are_deterministic() {
        let a = render_ok(note(60), 0.8, 0.5, 22_050, 0.5);
        let b = render_ok(note(60), 0.8, 0.5, 22_050, 0.5);
        assert_eq!(a, b);
        assert!(!a.is_empty());
    }

    #[test]
    fn fundamental_peaks_match_a440_pitch() {
        let params = AcousticParams::default();
        for value in [21u8, 45, 60, 69, 96, 108] {
            let n = note(value);
            let sr = 48_000u32;
            let samples = render_ok(n, 0.8, 1.0, sr, 1.0);
            let seg = window(&samples, 0.05, 0.55, sr);
            let expected = params.stretched_f0(n);
            let step = (expected * 0.001).max(0.25);
            let peak = peak_freq(seg, sr, expected * 0.98, expected * 1.02, step);
            let rel = (peak - expected).abs() / expected;
            assert!(
                rel < 0.007,
                "note {value} ({n}): peak {peak} Hz vs expected {expected} Hz (rel {rel})"
            );
        }
    }

    #[test]
    fn partial_peaks_are_inharmonic() {
        let params = AcousticParams::default();
        let n = note(45); // A2
        let sr = 48_000u32;
        let partials = params.partials_for(n, 0.8, sr).unwrap_or_default();
        let f0 = params.stretched_f0(n);
        let samples = render_ok(n, 0.8, 1.0, sr, 1.0);
        let seg = window(&samples, 0.05, 0.8, sr);
        for number in [2u32, 3] {
            let expected = partials
                .iter()
                .find(|p| p.number == number)
                .map_or(0.0, |p| p.frequency_hz);
            assert!(expected > 0.0);
            let step = (expected * 0.001).max(0.25);
            let peak = peak_freq(seg, sr, expected * 0.99, expected * 1.01, step);
            let rel = (peak - expected).abs() / expected;
            assert!(
                rel < 0.007,
                "partial {number}: peak {peak} vs model {expected} (rel {rel})"
            );
            if number == 2 {
                assert!(
                    expected > 2.0 * f0,
                    "2nd partial not sharp: {expected} vs {f0}"
                );
            }
        }
    }

    #[test]
    fn high_partials_decay_faster_than_fundamental() {
        let params = AcousticParams::default();
        // A single-string bass note (E1) isolates per-partial taus from
        // unison beating, which would otherwise dominate window probes.
        let n = note(28);
        assert_eq!(
            params
                .partials_for(n, 0.8, 48_000)
                .unwrap_or_default()
                .first()
                .map_or(0, |p| p.string_count),
            1
        );
        let sr = 22_050u32;
        let partials = params.partials_for(n, 0.8, sr).unwrap_or_default();
        let f1 = partials.first().map_or(0.0, |p| p.frequency_hz);
        let f5 = partials
            .iter()
            .find(|p| p.number == 5)
            .map_or(0.0, |p| p.frequency_hz);
        assert!(f1 > 0.0 && f5 > 0.0);
        let samples = render_ok(n, 0.8, 3.0, sr, 3.0);
        let early = window(&samples, 0.10, 0.50, sr);
        let late = window(&samples, 1.80, 2.20, sr);
        let ratio1 = goertzel_power(late, f1, sr) / goertzel_power(early, f1, sr).max(1e-300);
        let ratio5 = goertzel_power(late, f5, sr) / goertzel_power(early, f5, sr).max(1e-300);
        assert!(ratio1 < 1.0, "fundamental did not decay: {ratio1}");
        assert!(
            ratio5 < ratio1 * 0.7,
            "5th partial ratio {ratio5} not well below fundamental ratio {ratio1}"
        );
    }

    #[test]
    fn double_decay_slows_over_time() {
        // Prompt (fast) + aftersound (slow): the fundamental's log-decay
        // rate must decrease between the early and late windows.
        let n = note(57);
        let sr = 22_050u32;
        let params = AcousticParams::default();
        let samples = render_ok(n, 0.8, 2.0, sr, 2.0);
        let f1 = params.stretched_f0(n);
        let mag = |start: f64, end: f64| -> f64 {
            goertzel_power(window(&samples, start, end, sr), f1, sr).sqrt()
        };
        let m0 = mag(0.10, 0.30);
        let m1 = mag(0.60, 0.80);
        let m2 = mag(1.40, 1.60);
        assert!(
            m0 > m1 && m1 > m2,
            "fundamental not decaying: {m0} {m1} {m2}"
        );
        let early_rate = ((m0 / m1).ln()) / 0.5;
        let late_rate = ((m1 / m2).ln()) / 0.8;
        assert!(
            late_rate < early_rate,
            "decay did not slow (double decay): early {early_rate} late {late_rate}"
        );
    }

    #[test]
    fn damper_release_is_click_free_and_tail_falls() {
        let n = note(60);
        let sr = 22_050u32;
        let samples = render_ok(n, 0.8, 3.0, sr, 1.0);
        let steady = window(&samples, 0.30, 0.90, sr);
        let steady_delta = max_delta(steady);
        let around = window(&samples, 0.995, 1.005, sr);
        let release_delta = max_delta(around);
        assert!(steady_delta > 0.0);
        assert!(
            release_delta <= steady_delta * 3.0 + 1e-4,
            "click at damper onset: release delta {release_delta} vs steady {steady_delta}"
        );
        // Tail RMS falls smoothly after release.
        let t0 = rms(window(&samples, 1.00, 1.20, sr));
        let t1 = rms(window(&samples, 1.40, 1.60, sr));
        let t2 = rms(window(&samples, 1.90, 2.10, sr));
        assert!(t0 > t1 && t1 > t2, "tail RMS not falling: {t0} {t1} {t2}");
        assert!(t2 < t0 * 0.1, "tail still loud at +1s: {t0} -> {t2}");
    }

    #[test]
    fn all_notes_render_clean_at_several_rates_and_velocities() {
        for sr in [22_050u32, 48_000] {
            for velocity in [0.25f64, 0.85] {
                for value in 21..=108u8 {
                    let n = note(value);
                    let samples = render_ok(n, velocity, 0.5, sr, 0.25);
                    let expected_len = checked_sample_count(0.5, sr, "total_secs").unwrap_or(0);
                    assert_eq!(samples.len(), expected_len, "note {value} sr {sr}");
                    let peak = peak_abs(&samples);
                    assert!(peak.is_finite() && peak <= 2.0, "note {value} peak {peak}");
                    assert!(
                        peak > 1e-3,
                        "note {value} sr {sr} vel {velocity} rendered silent"
                    );
                    for s in &samples {
                        assert!(s.is_finite(), "note {value} non-finite sample");
                    }
                }
            }
        }
    }

    #[test]
    fn checked_allocation_and_parameter_errors() {
        let n = note(60);
        let huge = render_note(n, 0.8, 10_000.0, 48_000, 10_000.0);
        assert!(
            matches!(huge, Err(Error::AllocationTooLarge { .. })),
            "huge render: {huge:?}"
        );
        let bad_release = render_note(n, 0.8, 1.0, 48_000, 2.0);
        assert!(
            matches!(bad_release, Err(Error::ParameterOutOfRange { .. })),
            "release beyond end: {bad_release:?}"
        );
        assert!(render_note(n, 1.5, 1.0, 48_000, 1.0).is_err());
        assert!(render_note(n, f64::NAN, 1.0, 48_000, 1.0).is_err());
        assert!(render_note(n, 0.8, 1.0, 100, 1.0).is_err());
        assert!(render_note(n, 0.8, -1.0, 48_000, 0.0).is_err());
    }

    #[test]
    fn zero_velocity_is_silence() {
        let samples = render_ok(note(60), 0.0, 0.25, 22_050, 0.25);
        assert_eq!(peak_abs(&samples), 0.0);
    }

    #[test]
    fn release_helper_renders_full_tail() {
        let built = render_note_with_release(note(69), 0.8, 0.5, 22_050);
        assert!(built.is_ok(), "with_release failed: {built:?}");
        let samples = built.unwrap_or_default();
        // 0.5 s hold + ~0.85 s tail (+ spare) at 22.05 kHz.
        let min_len = checked_sample_count(1.2, 22_050, "total_secs").unwrap_or(0);
        assert!(
            samples.len() > min_len,
            "len {} <= {min_len}",
            samples.len()
        );
        let tail_end = window(&samples, 1.30, 1.45, 22_050);
        assert!(rms(tail_end) < rms(window(&samples, 0.05, 0.20, 22_050)) * 0.05);
    }

    /// Milestone 6 CPU proxy (manual, not CI): render a 10-note chord
    /// (2 s at 48 kHz, release at 1 s) and mix it; reports wall time.
    /// This bounds what a Phase B worklet renderer would cost; the
    /// Phase A oscillator graph renders in the browser's own engine.
    /// Run: `cargo test -p piano-core benchmark_chord_render -- --ignored --nocapture`
    #[test]
    #[ignore = "manual Milestone 6 benchmark"]
    fn benchmark_chord_render() {
        let sr: u32 = 48_000;
        let notes = [60u8, 62, 64, 65, 67, 69, 71, 72, 74, 76];
        let started = std::time::Instant::now();
        let mut mix: Vec<f32> = Vec::new();
        for value in notes {
            let buf = render_ok(note(value), 0.8, 2.0, sr, 1.0);
            if mix.is_empty() {
                mix = buf;
            } else {
                for (acc, sample) in mix.iter_mut().zip(buf.iter()) {
                    *acc += *sample;
                }
            }
        }
        let elapsed = started.elapsed();
        let peak = peak_abs(&mix);
        println!(
            "chord10_render_2s_48k: {:?} for {} samples (peak {peak:.3})",
            elapsed,
            mix.len()
        );
        assert!(
            elapsed.as_secs_f64() < 5.0,
            "chord render too slow: {elapsed:?}"
        );
    }

    /// Rounded float-to-i16 by chunked counting (no float casts).
    fn scaled_i16(sample: f32) -> i16 {
        let v = (f64::from(sample).clamp(-1.0, 1.0) * 32_767.0).round();
        let negative = v < 0.0;
        let mut remaining = v.abs();
        let mut mag: i32 = 0;
        while remaining >= 1024.0 {
            mag = mag.saturating_add(1024);
            remaining -= 1024.0;
        }
        while remaining >= 1.0 {
            mag = mag.saturating_add(1);
            remaining -= 1.0;
        }
        let signed = if negative {
            0i32.saturating_sub(mag)
        } else {
            mag
        };
        i16::try_from(signed).unwrap_or(if negative { i16::MIN } else { i16::MAX })
    }

    /// Manual dev aid (Milestone 3 tuning): export WAV fixtures for
    /// listening/iteration. Not run by CI; not shipped.
    /// Run: `cargo test -p piano-core export_wav_fixtures -- --ignored --nocapture`
    #[test]
    #[ignore = "manual WAV export for ear tuning"]
    fn export_wav_fixtures() {
        let dir = std::env::temp_dir().join("kbd-wav-fixtures");
        let _ = std::fs::create_dir_all(&dir);
        let sr: u32 = 48_000;
        for value in [21u8, 45, 60, 69, 96, 108] {
            let n = note(value);
            let built = render_note_with_release(n, 0.8, 1.0, sr);
            assert!(built.is_ok());
            let samples = built.unwrap_or_default();
            let mut bytes: Vec<u8> = Vec::new();
            let data_len = now_usize(samples.len()).saturating_mul(2);
            bytes.extend_from_slice(b"RIFF");
            bytes.extend_from_slice(&(36u32.saturating_add(data_len)).to_le_bytes());
            bytes.extend_from_slice(b"WAVEfmt ");
            bytes.extend_from_slice(&16u32.to_le_bytes());
            bytes.extend_from_slice(&1u16.to_le_bytes());
            bytes.extend_from_slice(&1u16.to_le_bytes());
            bytes.extend_from_slice(&sr.to_le_bytes());
            bytes.extend_from_slice(&sr.saturating_mul(2).to_le_bytes());
            bytes.extend_from_slice(&2u16.to_le_bytes());
            bytes.extend_from_slice(&16u16.to_le_bytes());
            bytes.extend_from_slice(b"data");
            bytes.extend_from_slice(&data_len.to_le_bytes());
            for s in &samples {
                bytes.extend_from_slice(&scaled_i16(*s).to_le_bytes());
            }
            let path = dir.join(format!("note-{value}.wav"));
            let written = std::fs::write(&path, &bytes);
            assert!(written.is_ok(), "wav write {path:?}: {written:?}");
            println!("{} ({} samples)", path.display(), samples.len());
        }
    }
}
