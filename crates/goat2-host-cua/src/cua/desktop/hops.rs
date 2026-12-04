//! Port of v1 apps/server/src/screenCode/DesktopHops.ts @ 916b5ccc1b2

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HopTimes {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub queue_ms: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub admit_ms: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub driver_ms: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_ms: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub channel_ms: Option<f64>,
}

/// Owned by one guest call, in place of v1's WeakMap keyed by that call.
#[derive(Default, Debug)]
pub struct HopsNote(Option<HopTimes>);

impl HopsNote {
    pub fn note(&mut self, hops: Option<&HopTimes>, total_ms: f64) {
        let Some(hops) = hops else { return };
        let proxied = hops.queue_ms.unwrap_or(0.0)
            + hops.admit_ms.unwrap_or(0.0)
            + hops.driver_ms.unwrap_or(0.0)
            + hops.reply_ms.unwrap_or(0.0);
        let mut recorded = hops.clone();
        recorded.channel_ms = Some((total_ms - proxied).max(0.0));
        self.0 = Some(recorded);
    }

    pub fn get(&self) -> Option<&HopTimes> {
        self.0.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn latest_present_hops_replace_previous_and_missing_does_not() {
        let mut note = HopsNote::default();
        let hops = HopTimes {
            queue_ms: Some(2.0),
            driver_ms: Some(5.0),
            ..Default::default()
        };
        note.note(Some(&hops), 10.0);
        assert_eq!(note.get().unwrap().channel_ms, Some(3.0));
        note.note(None, 100.0);
        assert_eq!(note.get().unwrap().channel_ms, Some(3.0));
        note.note(Some(&hops), 1.0);
        assert_eq!(note.get().unwrap().channel_ms, Some(0.0));
    }
}
