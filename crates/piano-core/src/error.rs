//! Typed errors for `piano-core`. Every fallible core operation returns
//! one of these instead of panicking; no `anyhow` in the core crate.

use core::fmt;

/// Error type for all fallible `piano-core` operations.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Error {
    /// MIDI note number outside the piano range 21..=108.
    InvalidMidiNote {
        /// The offending MIDI note number.
        value: u8,
    },
    /// A pitch/frequency parameter was negative, zero where a positive
    /// value is required, or otherwise unusable.
    InvalidFrequency {
        /// The offending frequency in Hz.
        value: f64,
    },
    /// A floating-point parameter was NaN or infinite.
    NonFinite {
        /// Name of the offending parameter.
        parameter: &'static str,
        /// The offending value.
        value: f64,
    },
    /// A floating-point parameter was finite but outside its named range.
    ParameterOutOfRange {
        /// Name of the offending parameter.
        parameter: &'static str,
        /// The offending value.
        value: f64,
        /// Inclusive lower bound.
        min: f64,
        /// Inclusive upper bound.
        max: f64,
    },
    /// Sample rate was zero or implausibly small.
    InvalidSampleRate {
        /// The offending sample rate in Hz.
        value: u32,
    },
    /// Duration was negative or non-finite was reported via `NonFinite`.
    InvalidDurationSeconds {
        /// The offending duration in seconds.
        value: f64,
    },
    /// Requested render length exceeds the checked allocation cap.
    AllocationTooLarge {
        /// Requested number of samples.
        requested_samples: usize,
        /// Maximum permitted number of samples.
        max_samples: usize,
    },
    /// Base octave would place the mapped span outside MIDI 21..=108.
    InvalidBaseOctave {
        /// The offending base MIDI note (the C of the base octave).
        value: u8,
    },
}

/// Convenience result alias for `piano-core` operations.
pub type Result<T> = core::result::Result<T, Error>;

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::InvalidMidiNote { value } => {
                write!(f, "MIDI note {value} is outside the piano range 21..=108")
            }
            Error::InvalidFrequency { value } => {
                write!(f, "invalid frequency {value} Hz")
            }
            Error::NonFinite { parameter, value } => {
                write!(f, "parameter {parameter} must be finite, got {value}")
            }
            Error::ParameterOutOfRange {
                parameter,
                value,
                min,
                max,
            } => write!(
                f,
                "parameter {parameter}={value} is outside the range {min}..={max}"
            ),
            Error::InvalidSampleRate { value } => {
                write!(f, "invalid sample rate {value} Hz")
            }
            Error::InvalidDurationSeconds { value } => {
                write!(f, "invalid duration {value} seconds")
            }
            Error::AllocationTooLarge {
                requested_samples,
                max_samples,
            } => write!(
                f,
                "render of {requested_samples} samples exceeds the cap of {max_samples}"
            ),
            Error::InvalidBaseOctave { value } => write!(
                f,
                "base octave starting at MIDI {value} places the mapped span outside 21..=108"
            ),
        }
    }
}

impl std::error::Error for Error {}

#[cfg(test)]
mod tests {
    use super::Error;

    #[test]
    fn display_names_the_offending_value() {
        let err = Error::InvalidMidiNote { value: 9 };
        let text = err.to_string();
        assert!(text.contains("MIDI note 9"));
        assert!(text.contains("21..=108"));
    }

    #[test]
    fn errors_are_comparable() {
        let a = Error::InvalidSampleRate { value: 0 };
        let b = Error::InvalidSampleRate { value: 0 };
        assert_eq!(a, b);
    }
}
