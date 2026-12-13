//! Pitch: the validated `MidiNote` newtype, note names, and the A440
//! equal-temperament frequency function `f0 = 440 * 2^((midi - 69) / 12)`.

use core::fmt;

use crate::error::{Error, Result};

/// Lowest MIDI note on a piano (A0).
pub const MIDI_MIN: u8 = 21;
/// Highest MIDI note on a piano (C8).
pub const MIDI_MAX: u8 = 108;
/// MIDI note number of A4, the tuning anchor.
pub const A4_MIDI: u8 = 69;

/// A MIDI note number validated to the piano range 21..=108.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MidiNote(u8);

impl MidiNote {
    /// Lowest piano key, A0 (27.5 Hz at A440).
    pub const A0: Self = Self(MIDI_MIN);
    /// The tuning anchor, A4 (440 Hz exactly).
    pub const A4: Self = Self(A4_MIDI);
    /// Highest piano key, C8.
    pub const C8: Self = Self(MIDI_MAX);

    /// Validate a raw MIDI note number to the piano range 21..=108.
    pub fn new(value: u8) -> Result<Self> {
        if (MIDI_MIN..=MIDI_MAX).contains(&value) {
            Ok(Self(value))
        } else {
            Err(Error::InvalidMidiNote { value })
        }
    }

    /// The raw MIDI note number.
    #[must_use]
    pub const fn value(self) -> u8 {
        self.0
    }

    /// Semitone offset from A4 (negative below A4).
    #[must_use]
    pub fn semitones_from_a4(self) -> i32 {
        i32::from(self.0).saturating_sub(i32::from(A4_MIDI))
    }

    /// Pitch class: 0 = C, 1 = C#, ..., 11 = B.
    #[must_use]
    pub const fn pitch_class(self) -> u8 {
        self.0.rem_euclid(12)
    }

    /// Yamaha-style octave number: C4 = 60, so A0's octave is 0, C8's is 8.
    #[must_use]
    pub fn octave(self) -> i32 {
        i32::from(self.0.div_euclid(12)).saturating_sub(1)
    }

    /// Whether this is a black key on a piano.
    #[must_use]
    pub const fn is_black_key(self) -> bool {
        matches!(self.pitch_class(), 1 | 3 | 6 | 8 | 10)
    }

    /// Whether this is a white key on a piano.
    #[must_use]
    pub const fn is_white_key(self) -> bool {
        !self.is_black_key()
    }

    /// Note name with octave, e.g. `"C4"`, `"C#4"`, `"A0"`.
    #[must_use]
    pub fn name(self) -> String {
        const NAMES: [&str; 12] = [
            "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
        ];
        let pc = usize::from(self.pitch_class());
        let stem = NAMES.get(pc).copied().unwrap_or("?");
        format!("{stem}{}", self.octave())
    }

    /// Short note name without octave, e.g. `"C"`, `"F#"`.
    #[must_use]
    pub fn pitch_class_name(self) -> &'static str {
        const NAMES: [&str; 12] = [
            "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
        ];
        let pc = usize::from(self.pitch_class());
        NAMES.get(pc).copied().unwrap_or("?")
    }

    /// A440 twelve-tone equal-temperament frequency in Hz:
    /// `440 * 2^((midi - 69) / 12)`. A4 is exactly 440 Hz.
    #[must_use]
    pub fn frequency_hz(self) -> f64 {
        let semis = f64::from(self.semitones_from_a4());
        440.0 * 2f64.powf(semis / 12.0)
    }
}

impl fmt::Display for MidiNote {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.name())
    }
}

#[cfg(test)]
mod tests {
    use super::{A4_MIDI, MIDI_MAX, MIDI_MIN, MidiNote};
    use crate::error::Error;

    fn note(value: u8) -> MidiNote {
        match MidiNote::new(value) {
            Ok(note) => note,
            Err(_) => MidiNote::A4,
        }
    }

    #[test]
    fn a4_is_exactly_440_hz() {
        let f = note(A4_MIDI).frequency_hz();
        assert!((f - 440.0).abs() < 1e-6, "A4 freq {f}");
    }

    #[test]
    fn a0_and_c8_anchors() {
        let a0 = note(MIDI_MIN).frequency_hz();
        let c8 = note(MIDI_MAX).frequency_hz();
        assert!((a0 - 27.5).abs() < 1e-6, "A0 freq {a0}");
        assert!((c8 - 4186.01).abs() < 0.01, "C8 freq {c8}");
    }

    #[test]
    fn notes_outside_the_piano_are_rejected() {
        for value in [0u8, 20, 109, 127, 255] {
            let result = MidiNote::new(value);
            assert!(
                matches!(result, Err(Error::InvalidMidiNote { value: got }) if got == value),
                "value {value} not rejected as InvalidMidiNote: {result:?}"
            );
        }
    }

    #[test]
    fn every_piano_note_is_accepted() {
        for value in MIDI_MIN..=MIDI_MAX {
            assert!(MidiNote::new(value).is_ok(), "rejected {value}");
        }
    }

    #[test]
    fn names_and_octaves() {
        assert_eq!(note(60).name(), "C4");
        assert_eq!(note(61).name(), "C#4");
        assert_eq!(note(69).name(), "A4");
        assert_eq!(note(21).name(), "A0");
        assert_eq!(note(108).name(), "C8");
        assert_eq!(note(59).name(), "B3");
        assert_eq!(note(22).name(), "A#0");
    }

    #[test]
    fn piano_has_52_white_and_36_black_keys() {
        let mut white = 0u32;
        let mut black = 0u32;
        for value in MIDI_MIN..=MIDI_MAX {
            let n = note(value);
            if n.is_white_key() {
                assert!(!n.is_black_key());
                white = white.saturating_add(1);
            } else {
                black = black.saturating_add(1);
            }
        }
        assert_eq!(white, 52);
        assert_eq!(black, 36);
    }

    #[test]
    fn octave_boundaries() {
        assert_eq!(note(60).octave(), 4);
        assert_eq!(note(59).octave(), 3);
        assert_eq!(note(108).octave(), 8);
        assert_eq!(note(21).octave(), 0);
        assert_eq!(note(60).pitch_class(), 0);
        assert_eq!(note(69).pitch_class(), 9);
    }

    #[test]
    fn frequencies_double_per_octave() {
        for value in [33u8, 45, 57, 69, 81, 93] {
            let lo = note(value).frequency_hz();
            let hi_value = value.saturating_add(12);
            let hi = note(hi_value).frequency_hz();
            assert!((hi / lo - 2.0).abs() < 1e-9, "{value}: {lo} -> {hi}");
        }
    }
}
