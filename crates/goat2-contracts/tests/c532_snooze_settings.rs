//! C5-32: snooze presets and usage-limit snooze settings.
use goat2_contracts::*;
use serde_json::json;

/// A settings.json written before C5-32 reads v1's defaults (five presets, both switches off).
#[test]
fn older_settings_read_the_v1_defaults() {
    let s: HostSettings = serde_json::from_value(json!({})).unwrap();
    assert_eq!(s.snooze_presets, default_snooze_presets());
    assert_eq!(s.snooze_presets.len(), 5);
    assert!(!s.snooze_limited_threads && !s.auto_resume_limited_threads);
}

/// Presets are checked on write as on read: a host can't store a preset its readers refuse.
#[test]
fn invalid_presets_are_refused_on_write() {
    for bad in [
        SnoozePreset::After { minutes: 0 },
        SnoozePreset::After { minutes: 43_201 },
        SnoozePreset::At {
            day: SnoozePresetDay::Today,
            time: "24:00".into(),
        },
        SnoozePreset::At {
            day: SnoozePresetDay::Today,
            time: "9:00".into(),
        },
    ] {
        assert!(serde_json::to_string(&bad).is_err(), "{bad:?}");
    }
    let s = HostSettings {
        snooze_presets: (1..=9)
            .map(|minutes| SnoozePreset::After { minutes })
            .collect(),
        ..HostSettings::default()
    };
    assert!(serde_json::to_string(&s).is_err());
}

/// A stored day from a newer build reads back; update_settings refuses it.
#[test]
fn an_unknown_stored_day_reads_but_an_update_refuses_it() {
    let s: HostSettings = serde_json::from_value(json!({
        "snoozePresets": [{"kind": "at", "day": "payday", "time": "09:00"}]
    }))
    .unwrap();
    assert!(matches!(&s.snooze_presets[0], SnoozePreset::At { day, .. } if !day.is_known()));
    let frame = json!({"type": "update_settings", "reqId": "r", "clientRequestId": "c",
        "snoozePresets": [{"kind": "at", "day": "payday", "time": "09:00"}]});
    assert!(serde_json::from_value::<ClientFrame>(frame).is_err());
}
