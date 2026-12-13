//! Physical keyboard mapping: physical key positions (layout-independent)
//! to piano notes for the single home-row/QWERTY-row manual (18 notes,
//! C–F of the base octave), plus the press-binding store that makes
//! octave shifts mid-hold stick-free.
//!
//! ```text
//!  Q W E R T Y U I O P [ ]
//!   A S D F G H J K L ; '
//! ```
//!
//! Whites are the home row (`A`..=`'` = C D E F G A B C D E F); blacks are
//! the QWERTY-row keys that fall on a white-key boundary where a real
//! piano has a black key (`W E` · `T Y U` · `O P`). `Q`, `R`, `I` fall on
//! boundaries with no black key (and before the first white key) and are
//! deliberately unmapped; `[` / `]` shift the base octave instead.

use crate::error::{Error, Result};
use crate::pitch::MidiNote;

/// A physical keyboard position, named by US-QWERTY position (the key
/// cap in the top-left legend position), never by the character a layout
/// produces. Mirrors the `code` strings in `KeyboardEvent.code` and
/// Iced's `physical_key`. Layouts only change glyphs, not this mapping.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum PhysicalKey {
    /// Row above home row, first key shown in the diagram (unmapped note).
    KeyQ,
    KeyW,
    KeyE,
    KeyR,
    KeyT,
    KeyY,
    KeyU,
    KeyI,
    KeyO,
    KeyP,
    KeyA,
    KeyS,
    KeyD,
    KeyF,
    KeyG,
    KeyH,
    KeyJ,
    KeyK,
    KeyL,
    Semicolon,
    Quote,
    BracketLeft,
    BracketRight,
    Comma,
    Period,
    Slash,
    Backslash,
    Minus,
    Equal,
    Space,
    Enter,
}

impl PhysicalKey {
    /// Every modelled physical position.
    pub const ALL: &'static [Self] = &[
        Self::KeyQ,
        Self::KeyW,
        Self::KeyE,
        Self::KeyR,
        Self::KeyT,
        Self::KeyY,
        Self::KeyU,
        Self::KeyI,
        Self::KeyO,
        Self::KeyP,
        Self::KeyA,
        Self::KeyS,
        Self::KeyD,
        Self::KeyF,
        Self::KeyG,
        Self::KeyH,
        Self::KeyJ,
        Self::KeyK,
        Self::KeyL,
        Self::Semicolon,
        Self::Quote,
        Self::BracketLeft,
        Self::BracketRight,
        Self::Comma,
        Self::Period,
        Self::Slash,
        Self::Backslash,
        Self::Minus,
        Self::Equal,
        Self::Space,
        Self::Enter,
    ];

    /// US-position glyph for overlay labels (`"A"`, `"W"`, `";"`, …).
    /// `None` for keys the overlay never labels.
    #[must_use]
    pub const fn glyph(self) -> Option<&'static str> {
        match self {
            Self::KeyQ => Some("Q"),
            Self::KeyW => Some("W"),
            Self::KeyE => Some("E"),
            Self::KeyR => Some("R"),
            Self::KeyT => Some("T"),
            Self::KeyY => Some("Y"),
            Self::KeyU => Some("U"),
            Self::KeyI => Some("I"),
            Self::KeyO => Some("O"),
            Self::KeyP => Some("P"),
            Self::KeyA => Some("A"),
            Self::KeyS => Some("S"),
            Self::KeyD => Some("D"),
            Self::KeyF => Some("F"),
            Self::KeyG => Some("G"),
            Self::KeyH => Some("H"),
            Self::KeyJ => Some("J"),
            Self::KeyK => Some("K"),
            Self::KeyL => Some("L"),
            Self::Semicolon => Some(";"),
            Self::Quote => Some("'"),
            Self::BracketLeft => Some("["),
            Self::BracketRight => Some("]"),
            Self::Comma => Some(","),
            Self::Period => Some("."),
            Self::Slash => Some("/"),
            Self::Backslash => Some("\\"),
            Self::Minus => Some("-"),
            Self::Equal => Some("="),
            Self::Space => Some("Space"),
            Self::Enter => Some("Enter"),
        }
    }

    /// Semitone offset from the base-octave C for mapped note keys.
    #[must_use]
    pub const fn note_offset(self) -> Option<u8> {
        match self {
            // Whites — home row: C D E F G A B · C D E F
            Self::KeyA => Some(0),
            Self::KeyS => Some(2),
            Self::KeyD => Some(4),
            Self::KeyF => Some(5),
            Self::KeyG => Some(7),
            Self::KeyH => Some(9),
            Self::KeyJ => Some(11),
            Self::KeyK => Some(12),
            Self::KeyL => Some(14),
            Self::Semicolon => Some(16),
            Self::Quote => Some(17),
            // Blacks — QWERTY row on real black-key boundaries:
            // C# D# · F# G# A# · C# D#
            Self::KeyW => Some(1),
            Self::KeyE => Some(3),
            Self::KeyT => Some(6),
            Self::KeyY => Some(8),
            Self::KeyU => Some(10),
            Self::KeyO => Some(13),
            Self::KeyP => Some(15),
            // Everything else is unmapped as a note (Q precedes the first
            // white key; R, I, [ fall on E–F / B–C boundaries).
            _ => None,
        }
    }

    /// Octave shift requested by this key, in octaves: `[` down, `]` up.
    #[must_use]
    pub const fn octave_shift(self) -> Option<i32> {
        match self {
            Self::BracketLeft => Some(-1),
            Self::BracketRight => Some(1),
            _ => None,
        }
    }
}

/// Legal base-octave C notes: the full 18-note span C..F must stay
/// within MIDI 21..=108.
pub const LEGAL_BASES: [u8; 6] = [24, 36, 48, 60, 72, 84];
/// Default base-octave C (C4).
pub const DEFAULT_BASE: u8 = 60;
/// Highest mapped offset (F above the base octave C).
pub const SPAN_TOP_OFFSET: u8 = 17;

/// Validate a base-octave C MIDI note number.
pub fn validate_base(base: u8) -> Result<()> {
    if LEGAL_BASES.contains(&base) {
        Ok(())
    } else {
        Err(Error::InvalidBaseOctave { value: base })
    }
}

/// The press-binding store: which physical key currently holds which
/// piano note. The binding captured at press time is what release turns
/// off, so shifting the octave mid-hold can never stick a note.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyMapping {
    base_midi: u8,
    held: Vec<(PhysicalKey, MidiNote)>,
}

impl Default for KeyMapping {
    fn default() -> Self {
        Self::new()
    }
}

impl KeyMapping {
    /// A mapping at the default base octave C4, nothing held.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            base_midi: DEFAULT_BASE,
            held: Vec::new(),
        }
    }

    /// A mapping at a validated base octave.
    pub fn with_base(base_midi: u8) -> Result<Self> {
        validate_base(base_midi)?;
        Ok(Self {
            base_midi,
            held: Vec::new(),
        })
    }

    /// The base-octave C as a MIDI note number.
    #[must_use]
    pub const fn base_midi(&self) -> u8 {
        self.base_midi
    }

    /// The (lowest, highest) notes of the mapped span at this base.
    pub fn span(&self) -> Result<(MidiNote, MidiNote)> {
        let lo = MidiNote::new(self.base_midi)?;
        let hi_value = match self.base_midi.checked_add(SPAN_TOP_OFFSET) {
            Some(v) => v,
            None => {
                return Err(Error::InvalidBaseOctave {
                    value: self.base_midi,
                });
            }
        };
        let hi = MidiNote::new(hi_value)?;
        Ok((lo, hi))
    }

    /// The note this key would trigger right now (ignoring held state).
    #[must_use]
    pub fn note_for(&self, code: PhysicalKey) -> Option<MidiNote> {
        let offset = code.note_offset()?;
        let value = self.base_midi.checked_add(offset)?;
        MidiNote::new(value).ok()
    }

    /// Press a key: bind it to its current note and return that note.
    /// Returns `None` for unmapped keys and for keys already held
    /// (auto-repeat never retriggers).
    pub fn press(&mut self, code: PhysicalKey) -> Option<MidiNote> {
        if self.is_held(code) {
            return None;
        }
        let note = self.note_for(code)?;
        self.held.push((code, note));
        Some(note)
    }

    /// Release a key: drop its press-time binding and return the note to
    /// turn off. Returns `None` if the key was not held.
    pub fn release(&mut self, code: PhysicalKey) -> Option<MidiNote> {
        let mut found: Option<(usize, MidiNote)> = None;
        for (index, entry) in self.held.iter().enumerate() {
            if entry.0 == code {
                found = Some((index, entry.1));
            }
        }
        match found {
            None => None,
            Some((index, note)) => {
                self.held.remove(index);
                Some(note)
            }
        }
    }

    /// Release every held key (window blur / tab hidden), returning the
    /// notes to damp, in press order.
    pub fn release_all(&mut self) -> Vec<MidiNote> {
        let held = core::mem::take(&mut self.held);
        held.into_iter().map(|(_, note)| note).collect()
    }

    /// Whether this physical key is currently held.
    #[must_use]
    pub fn is_held(&self, code: PhysicalKey) -> bool {
        self.held.iter().any(|entry| entry.0 == code)
    }

    /// Number of currently held keys.
    #[must_use]
    pub fn held_count(&self) -> usize {
        self.held.len()
    }

    /// Notes currently held, in press order.
    #[must_use]
    pub fn held_notes(&self) -> Vec<MidiNote> {
        self.held.iter().map(|entry| entry.1).collect()
    }

    /// The note a held key is bound to, if held.
    #[must_use]
    pub fn bound_note(&self, code: PhysicalKey) -> Option<MidiNote> {
        self.held
            .iter()
            .find(|entry| entry.0 == code)
            .map(|entry| entry.1)
    }

    /// Shift the base octave by `delta` octaves, clamped to the legal
    /// bases. Held bindings are untouched: a key held across the shift
    /// still releases the note it pressed. Returns whether the base moved.
    pub fn shift_octave(&mut self, delta: i32) -> bool {
        let position = LEGAL_BASES
            .iter()
            .position(|b| *b == self.base_midi)
            .unwrap_or(0);
        let pos_i32 = i32::try_from(position).unwrap_or(0);
        let max_i32 = match i32::try_from(LEGAL_BASES.len()) {
            Ok(len) => len.saturating_sub(1),
            Err(_) => 0,
        };
        let target_i32 = pos_i32.saturating_add(delta).clamp(0, max_i32);
        let target = usize::try_from(target_i32).unwrap_or(position);
        let new_base = LEGAL_BASES.get(target).copied();
        match new_base {
            Some(base) if base != self.base_midi => {
                self.base_midi = base;
                true
            }
            _ => false,
        }
    }

    /// Shift the base octave up one (clamped). Returns whether it moved.
    pub fn shift_octave_up(&mut self) -> bool {
        self.shift_octave(1)
    }

    /// Shift the base octave down one (clamped). Returns whether it moved.
    pub fn shift_octave_down(&mut self) -> bool {
        self.shift_octave(-1)
    }
}

#[cfg(test)]
mod tests {
    use super::{KeyMapping, LEGAL_BASES, PhysicalKey, SPAN_TOP_OFFSET, validate_base};
    use crate::error::Error;
    use crate::pitch::MidiNote;
    use std::collections::BTreeSet;

    fn note(value: u8) -> MidiNote {
        match MidiNote::new(value) {
            Ok(n) => n,
            Err(_) => MidiNote::A4,
        }
    }

    #[test]
    fn default_base_is_c4_and_span_is_chromatic() {
        let mapping = KeyMapping::new();
        assert_eq!(mapping.base_midi(), 60);
        let span = mapping.span();
        assert!(span.is_ok(), "span failed: {span:?}");
        if let Ok((lo, hi)) = span {
            assert_eq!(lo.value(), 60);
            assert_eq!(hi.value(), 77);
        }
        // Every semitone of the span is reachable exactly once.
        let mut offsets: Vec<u8> = PhysicalKey::ALL
            .iter()
            .filter_map(|k| k.note_offset())
            .collect();
        offsets.sort_unstable();
        let expected: Vec<u8> = (0..=SPAN_TOP_OFFSET).collect();
        assert_eq!(offsets, expected);
    }

    #[test]
    fn mapping_is_injective_for_every_legal_base() {
        for base in LEGAL_BASES {
            assert!(validate_base(base).is_ok());
            let built = KeyMapping::with_base(base);
            assert!(built.is_ok(), "base {base}: {built:?}");
            let mapping = built.unwrap_or_default();
            let mut notes: BTreeSet<u8> = BTreeSet::new();
            let mut count = 0usize;
            for key in PhysicalKey::ALL.iter() {
                if let Some(n) = mapping.note_for(*key) {
                    notes.insert(n.value());
                    count = count.saturating_add(1);
                }
            }
            assert_eq!(count, 18, "base {base} mapped count");
            assert_eq!(notes.len(), 18, "base {base} not injective");
            let lo = notes.first().copied().unwrap_or(0);
            let hi = notes.last().copied().unwrap_or(0);
            assert_eq!(lo, base);
            assert_eq!(hi, base.saturating_add(SPAN_TOP_OFFSET));
        }
    }

    #[test]
    fn illegal_bases_are_rejected() {
        // Non-C bases and C bases whose span would leave 21..=108.
        for base in [0u8, 12, 21, 25, 61, 96, 108, 127, 255] {
            let result = validate_base(base);
            assert!(
                matches!(result, Err(Error::InvalidBaseOctave { value }) if value == base),
                "base {base} accepted: {result:?}"
            );
        }
    }

    #[test]
    fn unmapped_keys_press_nothing() {
        let mut mapping = KeyMapping::new();
        for key in [
            PhysicalKey::KeyQ,
            PhysicalKey::KeyR,
            PhysicalKey::KeyI,
            PhysicalKey::Comma,
            PhysicalKey::Period,
            PhysicalKey::Slash,
            PhysicalKey::Space,
            PhysicalKey::Enter,
        ] {
            assert_eq!(mapping.press(key), None, "{key:?} must be unmapped");
            assert_eq!(mapping.note_for(key), None);
        }
    }

    #[test]
    fn press_repeat_release_cycle() {
        let mut mapping = KeyMapping::new();
        assert_eq!(mapping.press(PhysicalKey::KeyA), Some(note(60)));
        // Auto-repeat / double press never retriggers.
        assert_eq!(mapping.press(PhysicalKey::KeyA), None);
        assert_eq!(mapping.bound_note(PhysicalKey::KeyA), Some(note(60)));
        assert_eq!(mapping.release(PhysicalKey::KeyA), Some(note(60)));
        assert_eq!(mapping.release(PhysicalKey::KeyA), None);
        assert_eq!(mapping.held_count(), 0);
    }

    #[test]
    fn held_bindings_survive_octave_shift() {
        let mut mapping = KeyMapping::new();
        assert_eq!(mapping.press(PhysicalKey::KeyA), Some(note(60)));
        assert!(mapping.shift_octave_up());
        assert_eq!(mapping.base_midi(), 72);
        // The still-held key releases the note it actually pressed …
        assert_eq!(mapping.release(PhysicalKey::KeyA), Some(note(60)));
        // … while new presses use the shifted base.
        assert_eq!(mapping.press(PhysicalKey::KeyA), Some(note(72)));
        assert_eq!(mapping.release(PhysicalKey::KeyA), Some(note(72)));
    }

    #[test]
    fn octave_shift_clamps_at_legal_bases() {
        let mut mapping = KeyMapping::with_base(24).unwrap_or_default();
        assert!(!mapping.shift_octave_down());
        assert_eq!(mapping.base_midi(), 24);
        assert!(mapping.shift_octave_up());
        assert_eq!(mapping.base_midi(), 36);
        let mut top = KeyMapping::with_base(84).unwrap_or_default();
        assert!(!top.shift_octave_up());
        assert_eq!(top.base_midi(), 84);
        // Large deltas clamp instead of wrapping.
        assert!(top.shift_octave(-99));
        assert_eq!(top.base_midi(), 24);
        assert!(top.shift_octave(99));
        assert_eq!(top.base_midi(), 84);
    }

    #[test]
    fn bracket_keys_request_octave_shifts() {
        assert_eq!(PhysicalKey::BracketLeft.octave_shift(), Some(-1));
        assert_eq!(PhysicalKey::BracketRight.octave_shift(), Some(1));
        assert_eq!(PhysicalKey::KeyA.octave_shift(), None);
        // Brackets are not notes.
        let mapping = KeyMapping::new();
        assert_eq!(mapping.note_for(PhysicalKey::BracketLeft), None);
        assert_eq!(mapping.note_for(PhysicalKey::BracketRight), None);
    }

    #[test]
    fn release_all_drains_in_press_order() {
        let mut mapping = KeyMapping::new();
        assert_eq!(mapping.press(PhysicalKey::KeyA), Some(note(60)));
        assert_eq!(mapping.press(PhysicalKey::KeyW), Some(note(61)));
        assert_eq!(mapping.press(PhysicalKey::Quote), Some(note(77)));
        let released = mapping.release_all();
        assert_eq!(released, vec![note(60), note(61), note(77)]);
        assert_eq!(mapping.held_count(), 0);
        assert!(mapping.release_all().is_empty());
        // After blur-release the same keys can press again.
        assert_eq!(mapping.press(PhysicalKey::KeyA), Some(note(60)));
    }

    #[test]
    fn glyphs_for_mapped_keys() {
        assert_eq!(PhysicalKey::KeyA.glyph(), Some("A"));
        assert_eq!(PhysicalKey::KeyW.glyph(), Some("W"));
        assert_eq!(PhysicalKey::Semicolon.glyph(), Some(";"));
        assert_eq!(PhysicalKey::Quote.glyph(), Some("'"));
    }
}
