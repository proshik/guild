//! Desktop-owned choice, independent of the mode selected for next launch.
use serde::{Deserialize, Serialize};
use std::{num::NonZeroU32, time::Duration};
use uuid::Uuid;

/// A custom interval retains its original unit in Settings.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Unit {
    /// Sixty seconds.
    Minutes,
    /// Sixty minutes.
    Hours,
    /// Twenty-four hours, not a calendar boundary.
    Days,
}

/// The idle policy of a local session server.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase", deny_unknown_fields)]
pub enum Choice {
    /// Original interactive grace.
    #[default]
    Minute,
    /// One hour.
    Hour,
    /// One day.
    Day,
    /// A positive whole number in the chosen unit.
    Custom(NonZeroU32, Unit),
    /// Only stop explicitly.
    Never,
}

impl Choice {
    /// Parse the entire field; do not silently clamp an invalid interval.
    pub fn custom(text: &str, unit: Unit) -> Option<Self> {
        if !text.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        Some(Self::Custom(text.parse().ok()?, unit))
    }

    /// The maximum count in days fits in u64 seconds.
    pub fn duration(self) -> Option<Duration> {
        Some(Duration::from_secs(match self {
            Self::Minute => 60,
            Self::Hour => 3600,
            Self::Day => 86400,
            Self::Custom(n, unit) => {
                u64::from(n.get())
                    * match unit {
                        Unit::Minutes => 60,
                        Unit::Hours => 3600,
                        Unit::Days => 86400,
                    }
            }
            Self::Never => return None,
        }))
    }
}

/// An exact save, compared on acknowledgement even across equal choices.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Saved {
    /// Nil denotes the original absent record.
    pub revision: Uuid,
    /// The selected value, not a deadline.
    pub choice: Choice,
}
