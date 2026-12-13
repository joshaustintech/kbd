//! Acoustic parameters: stiff-string inharmonicity `B(midi)`, the
//! per-partial spectrum/decay model, unison strings, optional tuning
//! stretch, damper taus, and per-register loudness normalization.
//!
//! Constants live in the versioned anchor tables below so Milestone 3
//! measurement can retune them in one place.

use crate::error::{Error, Result};
use crate::pitch::MidiNote;

/// Hard cap on partials per note (oscillator-graph node budget, Phase A).
pub const MAX_PARTIALS: usize = 32;
/// Partials above this frequency are dropped.
pub const MAX_PARTIAL_FREQ_HZ: f64 = 16_000.0;
/// Partials above this fraction of the sample rate are dropped.
pub const NYQUIST_FRACTION: f64 = 0.45;
/// Smallest sample rate the model accepts.
pub const MIN_SAMPLE_RATE: u32 = 8_000;
/// Largest sample rate the model accepts.
pub const MAX_SAMPLE_RATE: u32 = 768_000;

/// ln(1000): number of tau time constants in a −60 dB decay.
pub const LN_1000: f64 = 6.907_755_278_982_137;

/// One additive partial of a piano tone.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Partial {
    /// Partial number, starting at 1 (the fundamental).
    pub number: u32,
    /// Inharmonic partial frequency in Hz:
    /// `n * f0 * sqrt((1 + B*n^2) / (1 + B))`.
    pub frequency_hz: f64,
    /// Relative amplitude before velocity/normalization gain (1/n^p rolloff
    /// times the hammer-strike suppression factor).
    pub amplitude: f64,
    /// Fast "prompt sound" decay time constant, seconds.
    pub prompt_tau_secs: f64,
    /// Slow "aftersound" decay time constant, seconds.
    pub aftersound_tau_secs: f64,
    /// Weight of the prompt exponential (the weights sum to 1).
    pub prompt_weight: f64,
    /// Weight of the aftersound exponential.
    pub aftersound_weight: f64,
    /// Number of strings per unison for this note.
    pub string_count: u8,
    /// Per-string detune offsets in cents (symmetric beating).
    pub string_detune_cents: &'static [f32],
}

/// Validated acoustic model parameters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AcousticParams {
    /// Railsback-style stretch in cents per octave away from A4.
    /// `0.0` (the default) is pure A440 equal temperament; A4 stays
    /// anchored at 440 Hz for any value.
    pub stretch_cents_per_octave: f64,
}

impl Default for AcousticParams {
    fn default() -> Self {
        Self {
            stretch_cents_per_octave: 0.0,
        }
    }
}

impl AcousticParams {
    /// The default parameters: pure A440, no stretch.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            stretch_cents_per_octave: 0.0,
        }
    }

    /// Validate a stretch value and build parameters from it.
    pub fn try_new(stretch_cents_per_octave: f64) -> Result<Self> {
        validate_stretch(stretch_cents_per_octave)?;
        Ok(Self {
            stretch_cents_per_octave,
        })
    }

    /// Reject non-finite or implausible stretch values.
    pub fn validate(&self) -> Result<()> {
        validate_stretch(self.stretch_cents_per_octave)
    }

    /// Stretched fundamental frequency: pure A440 pitch moved by
    /// `stretch_cents_per_octave` cents per octave of distance from A4.
    #[must_use]
    pub fn stretched_f0(self, note: MidiNote) -> f64 {
        let octaves = f64::from(note.semitones_from_a4()) / 12.0;
        let cents = self.stretch_cents_per_octave * octaves;
        note.frequency_hz() * 2f64.powf(cents / 1200.0)
    }

    /// Inharmonicity coefficient B for this note.
    #[must_use]
    pub fn inharmonicity_b(self, note: MidiNote) -> f64 {
        inharmonicity_b(note)
    }

    /// Build the partial list for a note.
    ///
    /// `velocity` is in 0..=1 (0 = silent model amplitudes scaled by the
    /// renderer; the spectral rolloff still applies). Partials above
    /// `min(16 kHz, 0.45 * sample_rate)` and beyond [`MAX_PARTIALS`] are
    /// dropped.
    pub fn partials_for(
        self,
        note: MidiNote,
        velocity: f64,
        sample_rate: u32,
    ) -> Result<Vec<Partial>> {
        self.validate()?;
        validate_velocity(velocity)?;
        validate_sample_rate(sample_rate)?;

        let f0 = self.stretched_f0(note);
        let b = inharmonicity_b(note);
        let sr = f64::from(sample_rate);
        let cap_hz = MAX_PARTIAL_FREQ_HZ.min(NYQUIST_FRACTION * sr);
        let tau0 = fundamental_tau_secs(note);
        // Spectral rolloff exponent: brighter (lower p) in the bass and
        // at high velocity, mellower (higher p) in the treble / soft.
        let register_p = 0.95 + 1.25 * (f64::from(note.value().saturating_sub(21)) / 87.0);
        let p = register_p + (1.0 - velocity) * 0.7;

        let mut partials = Vec::new();
        for index in 0..MAX_PARTIALS {
            let n = index.saturating_add(1);
            let nf = f64::from(saturating_u32(n));
            let freq = nf * f0 * ((1.0 + b * nf * nf) / (1.0 + b)).sqrt();
            if !freq.is_finite() || freq > cap_hz {
                break;
            }
            let nm1 = nf - 1.0;
            let amplitude = nf.powf(-p) * hammer_factor(nf);
            let partial = Partial {
                number: saturating_u32(n),
                frequency_hz: freq,
                amplitude,
                prompt_tau_secs: tau0 / (1.6 + 0.38 * nm1),
                aftersound_tau_secs: tau0 / (1.0 + 0.14 * nm1),
                prompt_weight: 0.75,
                aftersound_weight: 0.25,
                string_count: string_count(note),
                string_detune_cents: string_detunes(note),
            };
            partials.push(partial);
        }
        Ok(partials)
    }

    /// Damper (key-release) time constant for this note, seconds.
    #[must_use]
    pub fn damper_tau_secs(self, note: MidiNote) -> f64 {
        damper_tau_secs(note)
    }

    /// Time for a damped note to fall to −60 dB, seconds.
    #[must_use]
    pub fn damping_tail_secs(self, note: MidiNote) -> f64 {
        damper_tau_secs(note) * LN_1000
    }

    /// Per-register loudness normalization gain (bass fundamentals carry
    /// less perceived loudness per unit amplitude than the midrange).
    #[must_use]
    pub fn normalization_gain(self, note: MidiNote) -> f64 {
        normalization_gain(note)
    }
}

fn saturating_u32(value: usize) -> u32 {
    // MAX_PARTIALS is tiny; saturating conversion keeps this free of
    // lossy casts.
    u32::try_from(value).unwrap_or(u32::MAX)
}

/// Validate the stretch parameter: finite, −50..=50 cents per octave.
pub fn validate_stretch(value: f64) -> Result<()> {
    if !value.is_finite() {
        return Err(Error::NonFinite {
            parameter: "stretch_cents_per_octave",
            value,
        });
    }
    if value < -50.0 || value > 50.0 {
        return Err(Error::ParameterOutOfRange {
            parameter: "stretch_cents_per_octave",
            value,
            min: -50.0,
            max: 50.0,
        });
    }
    Ok(())
}

/// Validate a velocity in 0..=1.
pub fn validate_velocity(value: f64) -> Result<f64> {
    if !value.is_finite() {
        return Err(Error::NonFinite {
            parameter: "velocity",
            value,
        });
    }
    if value < 0.0 || value > 1.0 {
        return Err(Error::ParameterOutOfRange {
            parameter: "velocity",
            value,
            min: 0.0,
            max: 1.0,
        });
    }
    Ok(value)
}

/// Validate a sample rate.
pub fn validate_sample_rate(value: u32) -> Result<u32> {
    if (MIN_SAMPLE_RATE..=MAX_SAMPLE_RATE).contains(&value) {
        Ok(value)
    } else {
        Err(Error::InvalidSampleRate { value })
    }
}

// --- Versioned anchor tables (v1; retuned by Milestone 3 measurement) ---

/// Inharmonicity B(midi): ~1e-4 in the tenor, up to ~1e-3 for the short
/// wound bass strings, ~1e-2 at the top octave. Log-interpolated.
const B_ANCHORS: &[(u8, f64)] = &[
    (21, 6.0e-4),
    (36, 4.0e-4),
    (48, 2.0e-4),
    (60, 1.2e-4),
    (72, 1.5e-4),
    (84, 6.0e-4),
    (96, 3.0e-3),
    (108, 1.0e-2),
];

/// Fundamental decay tau (seconds): bass rings for seconds, the top
/// octave decays in well under a second.
const TAU_ANCHORS: &[(u8, f64)] = &[
    (21, 5.0),
    (33, 3.5),
    (45, 2.4),
    (57, 1.7),
    (69, 1.25),
    (81, 0.85),
    (93, 0.50),
    (108, 0.22),
];

/// Damper tau on key release (seconds): compressed to ~70–250 ms.
const DAMPER_ANCHORS: &[(u8, f64)] = &[
    (21, 0.250),
    (48, 0.170),
    (72, 0.118),
    (96, 0.085),
    (108, 0.070),
];

/// Per-register normalization gain.
const GAIN_ANCHORS: &[(u8, f64)] = &[(21, 0.65), (45, 0.85), (69, 1.0), (93, 1.10), (108, 1.25)];

/// Log-interpolate a (midi, positive value) anchor table at `midi`.
fn interp_log(table: &[(u8, f64)], midi: u8) -> f64 {
    // Find the bracketing pair; clamp outside the table ends.
    let mut prev: Option<(u8, f64)> = None;
    for pair in table.iter() {
        let (m, v) = *pair;
        if midi <= m {
            return match prev {
                None => v,
                Some((pm, pv)) => {
                    let span = f64::from(m.saturating_sub(pm));
                    if span <= 0.0 {
                        return v;
                    }
                    let t = f64::from(midi.saturating_sub(pm)) / span;
                    (pv.ln() + t * (v.ln() - pv.ln())).exp()
                }
            };
        }
        prev = Some((m, v));
    }
    match prev {
        Some((_, v)) => v,
        None => 0.0,
    }
}

/// Linear-interpolate a (midi, value) anchor table at `midi`.
fn interp_linear(table: &[(u8, f64)], midi: u8) -> f64 {
    let mut prev: Option<(u8, f64)> = None;
    for pair in table.iter() {
        let (m, v) = *pair;
        if midi <= m {
            return match prev {
                None => v,
                Some((pm, pv)) => {
                    let span = f64::from(m.saturating_sub(pm));
                    if span <= 0.0 {
                        return v;
                    }
                    let t = f64::from(midi.saturating_sub(pm)) / span;
                    pv + t * (v - pv)
                }
            };
        }
        prev = Some((m, v));
    }
    match prev {
        Some((_, v)) => v,
        None => 0.0,
    }
}

/// Inharmonicity coefficient B for a note (see [`B_ANCHORS`]).
#[must_use]
pub fn inharmonicity_b(note: MidiNote) -> f64 {
    interp_log(B_ANCHORS, note.value())
}

/// Fundamental (n = 1) decay time constant in seconds.
#[must_use]
pub fn fundamental_tau_secs(note: MidiNote) -> f64 {
    interp_log(TAU_ANCHORS, note.value())
}

/// Damper time constant on key release, in seconds (70–250 ms).
#[must_use]
pub fn damper_tau_secs(note: MidiNote) -> f64 {
    interp_log(DAMPER_ANCHORS, note.value())
}

/// Per-register loudness normalization gain.
#[must_use]
pub fn normalization_gain(note: MidiNote) -> f64 {
    interp_linear(GAIN_ANCHORS, note.value())
}

/// Number of strings per unison: 1 in the lowest bass, then 2, then 3.
#[must_use]
pub const fn string_count(note: MidiNote) -> u8 {
    match note.value() {
        21..=28 => 1,
        29..=47 => 2,
        _ => 3,
    }
}

/// Per-string detune offsets in cents for the unison strings.
#[must_use]
pub const fn string_detunes(note: MidiNote) -> &'static [f32] {
    match string_count(note) {
        1 => &[0.0],
        2 => &[-4.0, 4.0],
        _ => &[-4.0, 0.0, 4.0],
    }
}

/// Hammer-strike suppression: the strike point near 1/7–1/8 of the
/// string length suppresses partials 7–8.
fn hammer_factor(n: f64) -> f64 {
    let d = (n - 7.5) / 1.3;
    1.0 - 0.65 * (-(d * d)).exp()
}

#[cfg(test)]
mod tests {
    use super::{
        AcousticParams, damper_tau_secs, fundamental_tau_secs, inharmonicity_b, normalization_gain,
        string_count, string_detunes,
    };
    use crate::error::Error;
    use crate::pitch::MidiNote;

    fn note(value: u8) -> MidiNote {
        match MidiNote::new(value) {
            Ok(n) => n,
            Err(_) => MidiNote::A4,
        }
    }

    #[test]
    fn b_curve_dips_in_tenor_and_rises_at_extremes() {
        let tenor = inharmonicity_b(note(60));
        assert!(tenor > 0.0 && tenor < 3.0e-4, "tenor B {tenor}");
        assert!(inharmonicity_b(note(108)) > 5.0e-3);
        assert!(inharmonicity_b(note(108)) > inharmonicity_b(note(60)));
        assert!(inharmonicity_b(note(21)) > inharmonicity_b(note(60)));
        for value in 21..=108u8 {
            let b = inharmonicity_b(note(value));
            assert!(b > 0.0 && b < 0.05, "B({value}) = {b}");
        }
    }

    #[test]
    fn taus_shrink_with_pitch() {
        assert!(fundamental_tau_secs(note(21)) > 4.0);
        assert!(fundamental_tau_secs(note(108)) < 0.3);
        assert!(fundamental_tau_secs(note(108)) < fundamental_tau_secs(note(60)));
        let d_lo = damper_tau_secs(note(21));
        let d_hi = damper_tau_secs(note(108));
        assert!((0.070..=0.251).contains(&d_lo), "damper lo {d_lo}");
        assert!((0.069..=0.080).contains(&d_hi), "damper hi {d_hi}");
        assert!(normalization_gain(note(108)) > normalization_gain(note(21)));
    }

    #[test]
    fn string_counts_and_detunes() {
        assert_eq!(string_count(note(21)), 1);
        assert_eq!(string_count(note(28)), 1);
        assert_eq!(string_count(note(29)), 2);
        assert_eq!(string_count(note(47)), 2);
        assert_eq!(string_count(note(48)), 3);
        assert_eq!(string_count(note(108)), 3);
        assert_eq!(string_detunes(note(21)).len(), 1);
        assert_eq!(string_detunes(note(40)).len(), 2);
        assert_eq!(string_detunes(note(69)).len(), 3);
    }

    #[test]
    fn partials_are_sharp_monotonic_and_capped() {
        let params = AcousticParams::default();
        for value in [21u8, 36, 48, 60, 69, 84, 96, 108] {
            let n = note(value);
            let built = params.partials_for(n, 0.8, 48_000);
            assert!(built.is_ok(), "partials_for({value}) failed: {built:?}");
            let partials = built.unwrap_or_default();
            assert!(!partials.is_empty(), "no partials for {value}");
            let f0 = params.stretched_f0(n);
            // Fundamental is exactly f0; every later partial sits above
            // its harmonic position (sharp) and above the previous one.
            let mut prev_freq = 0.0f64;
            let mut prev_tau = f64::INFINITY;
            for (i, part) in partials.iter().enumerate() {
                assert_eq!(part.number, u32::try_from(i.saturating_add(1)).unwrap_or(0));
                assert!(
                    part.frequency_hz > prev_freq,
                    "{value} partial {} not increasing",
                    part.number
                );
                assert!(part.frequency_hz <= 16_000.0);
                assert!(part.amplitude > 0.0 && part.amplitude.is_finite());
                assert!(
                    part.prompt_tau_secs < prev_tau,
                    "{value} partial {} tau not shrinking",
                    part.number
                );
                assert!(part.aftersound_tau_secs > part.prompt_tau_secs);
                assert!((part.prompt_weight + part.aftersound_weight - 1.0).abs() < 1e-12);
                prev_freq = part.frequency_hz;
                prev_tau = part.prompt_tau_secs;
            }
            if let Some(first) = partials.first() {
                assert!((first.frequency_hz - f0).abs() < 1e-6);
            }
            if let Some(second) = partials.get(1) {
                assert!(
                    second.frequency_hz > 2.0 * f0,
                    "{value}: 2nd partial {} not sharp vs {}",
                    second.frequency_hz,
                    2.0 * f0
                );
            }
        }
    }

    #[test]
    fn partial_cap_follows_sample_rate() {
        let params = AcousticParams::default();
        let hi = params
            .partials_for(note(108), 0.8, 48_000)
            .unwrap_or_default();
        // C8: only partials below 16 kHz survive (n = 1..=3).
        assert_eq!(hi.len(), 3);
        let lo_sr = params
            .partials_for(note(60), 0.8, 22_050)
            .unwrap_or_default();
        for part in &lo_sr {
            assert!(part.frequency_hz <= 0.45 * 22_050.0 + 1e-6);
        }
        // Bass at a high rate hits the MAX_PARTIALS cap, not 16 kHz/27.5.
        let bass = params
            .partials_for(note(21), 0.8, 48_000)
            .unwrap_or_default();
        assert_eq!(bass.len(), 32);
    }

    #[test]
    fn hammer_suppresses_partials_7_and_8() {
        let params = AcousticParams::default();
        let partials = params
            .partials_for(note(45), 0.8, 48_000)
            .unwrap_or_default();
        let amp = |num: u32| -> f64 {
            partials
                .iter()
                .find(|p| p.number == num)
                .map_or(0.0, |p| p.amplitude)
        };
        // After removing the 1/n^p trend the 7th/8th sit in a dip:
        // amp(7)/7^-pstyle < amp(6) trend. Compare successive ratios:
        // a(7)/a(6) is smaller than a(6)/a(5) because of the dip.
        let r65 = amp(6) / amp(5);
        let r76 = amp(7) / amp(6);
        assert!(r76 < r65, "hammer dip missing: {r65} -> {r76}");
    }

    #[test]
    fn stretch_keeps_a4_anchored_and_moves_extremes() {
        let plain = AcousticParams::default();
        let stretched = AcousticParams {
            stretch_cents_per_octave: 2.0,
        };
        assert_eq!(plain.stretch_cents_per_octave, 0.0);
        assert!((stretched.stretched_f0(note(69)) - 440.0).abs() < 1e-9);
        assert!(stretched.stretched_f0(note(108)) > plain.stretched_f0(note(108)));
        assert!(stretched.stretched_f0(note(21)) < plain.stretched_f0(note(21)));
        let nan_result = AcousticParams::try_new(f64::NAN);
        assert!(
            matches!(nan_result, Err(Error::NonFinite { .. })),
            "expected NonFinite, got {nan_result:?}"
        );
        let big_result = AcousticParams::try_new(500.0);
        assert!(
            matches!(big_result, Err(Error::ParameterOutOfRange { .. })),
            "expected range error, got {big_result:?}"
        );
    }

    #[test]
    fn invalid_velocity_and_sample_rate_are_errors() {
        let params = AcousticParams::default();
        for v in [-0.1f64, 1.1, f64::NAN, f64::INFINITY] {
            assert!(
                params.partials_for(note(60), v, 48_000).is_err(),
                "velocity {v} accepted"
            );
        }
        for sr in [0u32, 1_000, 7_999] {
            let result = params.partials_for(note(60), 0.8, sr);
            assert!(
                matches!(result, Err(Error::InvalidSampleRate { value }) if value == sr),
                "sr {sr}: {result:?}"
            );
        }
    }
}
