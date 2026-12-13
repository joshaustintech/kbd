#![forbid(unsafe_code)]
//! Pure piano theory and DSP model: pitch, key mapping, voice state,
//! acoustic parameters, and the deterministic offline renderer.
//! No Iced, no web-sys, no platform dependencies.

pub mod acoustic;
pub mod error;
pub mod mapping;
pub mod pitch;
pub mod render;
pub mod voice;

pub use acoustic::{
    AcousticParams, LN_1000, MAX_PARTIAL_FREQ_HZ, MAX_PARTIALS, NYQUIST_FRACTION, Partial,
    damper_tau_secs, fundamental_tau_secs, inharmonicity_b, normalization_gain, string_count,
    string_detunes,
};
pub use error::{Error, Result};
pub use mapping::{DEFAULT_BASE, KeyMapping, LEGAL_BASES, PhysicalKey, validate_base};
pub use pitch::{A4_MIDI, MIDI_MAX, MIDI_MIN, MidiNote};
pub use render::{
    MAX_RENDER_SAMPLES, SplitMix64, render_note, render_note_with_params, render_note_with_release,
};
pub use voice::{DEFAULT_POLYPHONY, Voice, VoiceManager, VoiceState, select_steal_victim};
