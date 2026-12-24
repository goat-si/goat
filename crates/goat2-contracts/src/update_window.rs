//! The daily time at which a machine's automatic updates stop waiting for running threads (#7237).

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize};
use ts_rs::TS;

const DAY_MINUTES: u16 = 24 * 60;
/// Automatic rounds run every 10 minutes: a shorter window could pass between two of them.
pub const UPDATE_WINDOW_MIN_MINUTES: u16 = 30;

/// Minutes of the day in the machine's own local time. The end is not part of it, and one before
/// the start is on the next day.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AutomaticUpdateWindow {
    #[schemars(range(max = 1439))]
    pub start_minute: u16,
    #[schemars(range(max = 1439))]
    pub end_minute: u16,
}

impl AutomaticUpdateWindow {
    /// None when a minute is not on the clock or the window is shorter than
    /// [UPDATE_WINDOW_MIN_MINUTES].
    #[must_use]
    pub fn new(start_minute: u16, end_minute: u16) -> Option<Self> {
        let window = Self {
            start_minute,
            end_minute,
        };
        (start_minute < DAY_MINUTES
            && end_minute < DAY_MINUTES
            && window.minutes() >= UPDATE_WINDOW_MIN_MINUTES)
            .then_some(window)
    }

    fn minutes(self) -> u16 {
        (self.end_minute + DAY_MINUTES - self.start_minute) % DAY_MINUTES
    }

    /// Minutes left while `minute` of the day is inside, else None.
    #[must_use]
    pub fn minutes_left(self, minute: u16) -> Option<u16> {
        let since = (minute % DAY_MINUTES + DAY_MINUTES - self.start_minute) % DAY_MINUTES;
        self.minutes().checked_sub(since).filter(|left| *left > 0)
    }

    /// `04:00-05:00`, as a person writes it in `goat2 settings`.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let minute = |clock: &str| {
            let (h, m) = clock.trim().split_once(':')?;
            let (h, m): (u16, u16) = (h.parse().ok()?, m.parse().ok()?);
            (h < 24 && m < 60).then_some(h * 60 + m)
        };
        let (start, end) = text.split_once('-')?;
        Self::new(minute(start)?, minute(end)?)
    }
}

impl<'de> Deserialize<'de> for AutomaticUpdateWindow {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Raw {
            start_minute: u16,
            end_minute: u16,
        }
        let raw = Raw::deserialize(d)?;
        Self::new(raw.start_minute, raw.end_minute)
            .ok_or_else(|| serde::de::Error::custom("invalid AutomaticUpdateWindow"))
    }
}

/// For `settings.json`: a window this build cannot read is no window, so updates wait for idle and
/// the rest of the file still loads.
pub(crate) fn deserialize_file<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Option<AutomaticUpdateWindow>, D::Error> {
    let value = Option::<serde_json::Value>::deserialize(d)?;
    Ok(value.and_then(|v| serde_json::from_value(v).ok()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_counts_down_to_its_end_also_across_midnight() {
        let night = AutomaticUpdateWindow::new(4 * 60, 5 * 60).unwrap();
        assert_eq!(night.minutes_left(4 * 60 - 1), None);
        assert_eq!(night.minutes_left(4 * 60), Some(60));
        assert_eq!(night.minutes_left(5 * 60 - 1), Some(1));
        assert_eq!(night.minutes_left(5 * 60), None);
        let midnight = AutomaticUpdateWindow::new(23 * 60 + 30, 30).unwrap();
        assert_eq!(midnight.minutes_left(23 * 60 + 30), Some(60));
        assert_eq!(midnight.minutes_left(0), Some(30));
        assert_eq!(midnight.minutes_left(30), None);
        assert_eq!(midnight.minutes_left(12 * 60), None);
    }

    #[test]
    fn a_window_off_the_clock_or_too_short_is_refused() {
        for (start, end) in [(1440, 60), (0, 1440), (60, 60), (60, 89)] {
            assert_eq!(
                AutomaticUpdateWindow::new(start, end),
                None,
                "{start}-{end}"
            );
        }
        assert!(AutomaticUpdateWindow::new(60, 90).is_some());
        assert_eq!(
            AutomaticUpdateWindow::parse("04:00-05:00"),
            AutomaticUpdateWindow::new(240, 300)
        );
        for text in [
            "",
            "4-5",
            "04:00",
            "24:00-01:00",
            "04:60-05:30",
            "05:00-05:10",
        ] {
            assert_eq!(AutomaticUpdateWindow::parse(text), None, "{text}");
        }
    }

    #[test]
    fn a_settings_file_without_a_readable_window_still_loads_and_waits_for_idle() {
        let file = |window: &str| {
            let mut settings = serde_json::to_value(crate::HostSettings::default()).unwrap();
            assert!(
                settings.get("automaticUpdateWindow").is_none(),
                "off by default"
            );
            settings["automaticUpdateWindow"] = serde_json::from_str(window).unwrap();
            serde_json::from_value::<crate::HostSettings>(settings)
        };
        let read = file(r#"{"startMinute":240,"endMinute":300}"#).unwrap();
        assert_eq!(
            read.automatic_update_window,
            AutomaticUpdateWindow::new(240, 300)
        );
        for bad in ["null", "7", r#"{"startMinute":240,"endMinute":241}"#] {
            assert_eq!(file(bad).unwrap().automatic_update_window, None, "{bad}");
        }
    }
}
