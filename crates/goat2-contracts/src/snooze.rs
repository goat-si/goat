//! Snooze presets and usage-limit snooze settings (C5-32, P5-U; v1 `packages/contracts/src/snoozePresets.ts`
//! and `settings.ts:1265-1266` @ 916b5ccc1b2), kept in [crate::HostSettings].

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::limits::{MAX_SNOOZE_PRESET_MINUTES, MAX_SNOOZE_PRESETS};

crate::open_enum! {
    /// The day of an `at` preset (v1 `SnoozePresetDay`): `today`, `tomorrow`, or a weekday, its next
    /// occurrence after today. Open in stored settings (a value from a newer build reads back);
    /// `update_settings` takes only [SnoozePresetDayKnown].
    pub enum SnoozePresetDay => SnoozePresetDayKnown {
    Today => "today",
    Tomorrow => "tomorrow",
    Monday => "monday",
    Tuesday => "tuesday",
    Wednesday => "wednesday",
    Thursday => "thursday",
    Friday => "friday",
    Saturday => "saturday",
    Sunday => "sunday",
    }
}

/// One snooze menu entry (v1 `SnoozePresetSetting`, snoozePresets.ts:19-30): `after` wakes a fixed
/// time from now (1..=[MAX_SNOOZE_PRESET_MINUTES] minutes); `at` wakes at a local `HH:MM` time on a
/// day. Checked on read and on write.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SnoozePreset {
    After {
        #[serde(with = "minutes")]
        #[ts(as = "u32")]
        #[schemars(with = "u32", range(min = 1, max = 43200))]
        minutes: u32,
    },
    At {
        day: SnoozePresetDay,
        #[serde(with = "clock")]
        #[ts(as = "String")]
        #[schemars(with = "String", regex(pattern = r"^([01]\d|2[0-3]):[0-5]\d$"))]
        time: String,
    },
}

/// A preset as `update_settings` takes it: like [SnoozePreset] with a known day only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum SnoozePresetInput {
    After {
        #[serde(with = "minutes")]
        #[ts(as = "u32")]
        #[schemars(with = "u32", range(min = 1, max = 43200))]
        minutes: u32,
    },
    At {
        day: SnoozePresetDayKnown,
        #[serde(with = "clock")]
        #[ts(as = "String")]
        #[schemars(with = "String", regex(pattern = r"^([01]\d|2[0-3]):[0-5]\d$"))]
        time: String,
    },
}

impl From<SnoozePresetInput> for SnoozePreset {
    fn from(v: SnoozePresetInput) -> Self {
        match v {
            SnoozePresetInput::After { minutes } => Self::After { minutes },
            SnoozePresetInput::At { day, time } => Self::At {
                day: day.into(),
                time,
            },
        }
    }
}

/// v1 `DEFAULT_SNOOZE_PRESETS` (snoozePresets.ts:35-41): the menu every snooze offered before presets
/// were configurable.
pub fn default_snooze_presets() -> Vec<SnoozePreset> {
    let at = |day, time: &str| SnoozePreset::At {
        day,
        time: time.into(),
    };
    vec![
        SnoozePreset::After { minutes: 60 },
        SnoozePreset::After { minutes: 180 },
        at(SnoozePresetDay::Today, "18:00"),
        at(SnoozePresetDay::Tomorrow, "09:00"),
        at(SnoozePresetDay::Monday, "09:00"),
    ]
}

fn valid_clock(t: &str) -> bool {
    let b = t.as_bytes();
    b.len() == 5
        && b[2] == b':'
        && b[0].is_ascii_digit()
        && b[1].is_ascii_digit()
        && b[3].is_ascii_digit()
        && b[4].is_ascii_digit()
        && (b[0] - b'0') * 10 + (b[1] - b'0') < 24
        && b[3] < b'6'
}

mod minutes {
    use serde::{Deserialize, Deserializer, Serializer, de, ser};
    fn ok(m: u32) -> bool {
        (1..=super::MAX_SNOOZE_PRESET_MINUTES).contains(&m)
    }
    pub fn serialize<S: Serializer>(m: &u32, s: S) -> Result<S::Ok, S::Error> {
        if !ok(*m) {
            return Err(ser::Error::custom("invalid snooze preset"));
        }
        s.serialize_u32(*m)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<u32, D::Error> {
        let m = u32::deserialize(d).map_err(|_| de::Error::custom("invalid snooze preset"))?;
        if !ok(m) {
            return Err(de::Error::custom("invalid snooze preset"));
        }
        Ok(m)
    }
}

mod clock {
    use serde::{Deserialize, Deserializer, Serializer, de, ser};
    pub fn serialize<S: Serializer>(t: &str, s: S) -> Result<S::Ok, S::Error> {
        if !super::valid_clock(t) {
            return Err(ser::Error::custom("invalid snooze preset"));
        }
        s.serialize_str(t)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
        let t = String::deserialize(d).map_err(|_| de::Error::custom("invalid snooze preset"))?;
        if !super::valid_clock(&t) {
            return Err(de::Error::custom("invalid snooze preset"));
        }
        Ok(t)
    }
}

/// Serde for a preset list: at most [MAX_SNOOZE_PRESETS], on read and on write.
pub(crate) mod list {
    use serde::{Deserialize, Deserializer, Serialize, Serializer, de, ser};
    pub fn serialize<S: Serializer>(v: &[super::SnoozePreset], s: S) -> Result<S::Ok, S::Error> {
        if v.len() > super::MAX_SNOOZE_PRESETS {
            return Err(ser::Error::custom("too many snooze presets"));
        }
        v.serialize(s)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<Vec<super::SnoozePreset>, D::Error> {
        let v = Vec::<super::SnoozePreset>::deserialize(d)?;
        if v.len() > super::MAX_SNOOZE_PRESETS {
            return Err(de::Error::custom("too many snooze presets"));
        }
        Ok(v)
    }
    /// For `update_settings`: absent stays absent, null is refused, at most the cap, known days only.
    pub fn deserialize_input<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<Option<Vec<super::SnoozePresetInput>>, D::Error> {
        let v = Vec::<super::SnoozePresetInput>::deserialize(d)?;
        if v.len() > super::MAX_SNOOZE_PRESETS {
            return Err(de::Error::custom("too many snooze presets"));
        }
        Ok(Some(v))
    }
}
