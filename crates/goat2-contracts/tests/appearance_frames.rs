//! Settings > Appearance on the wire: the closed local UI frames `read_appearance` and
//! `update_appearance` (patch fields flat on the frame), their answer `value.appearance` and
//! `host_status.appearanceSync`.

use goat2_contracts::{ClientFrame, CommandValue, HostFrame};
use serde_json::{Value, json};

fn dusk() -> Value {
    json!({
        "id": "custom-dusk",
        "label": "Dusk",
        "appearance": "dark",
        "colors": {"canvas": "#101014", "text": "#f5f5f5", "accent": "#7aa2f7"},
        "variants": {"light": {"canvas": "#ffffff", "text": "#111111"}},
        "updatedAt": "2026-12-08T00:00:00.000Z"
    })
}

#[test]
fn appearance_frames_decode_and_round_trip() {
    for frame in [
        json!({"type": "read_appearance", "reqId": "r1", "clientRequestId": "c1"}),
        json!({"type": "update_appearance", "reqId": "r2", "clientRequestId": "c2"}),
        json!({"type": "update_appearance", "reqId": "r3", "clientRequestId": "c3", "themeMode": "dark"}),
        json!({"type": "update_appearance", "reqId": "r4", "clientRequestId": "c4", "themeId": null}),
        json!({"type": "update_appearance", "reqId": "r5", "clientRequestId": "c5", "themeId": ""}),
        json!({"type": "update_appearance", "reqId": "r6", "clientRequestId": "c6",
            "themeMode": "system", "themeId": "custom-dusk", "customThemes": [dusk()]}),
        json!({"type": "update_appearance", "reqId": "r7", "clientRequestId": "c7", "customThemes": []}),
    ] {
        let parsed: ClientFrame =
            serde_json::from_value(frame.clone()).unwrap_or_else(|e| panic!("{frame}: {e}"));
        assert_eq!(serde_json::to_value(parsed).unwrap(), frame);
    }
}

#[test]
fn appearance_frames_are_closed() {
    for frame in [
        // Unknown fields, including the agent-owned ones only appearance.theme_set and
        // machine.color_set may change.
        json!({"type": "read_appearance", "reqId": "r", "clientRequestId": "c", "note": 1}),
        json!({"type": "update_appearance", "reqId": "r", "clientRequestId": "c", "note": 1}),
        json!({"type": "update_appearance", "reqId": "r", "clientRequestId": "c",
            "environmentTheme": dusk()}),
        json!({"type": "update_appearance", "reqId": "r", "clientRequestId": "c",
            "machineColor": {"color": "#0169cc"}}),
        // Patch fields keep their types; only themeId may be null (it clears the palette).
        json!({"type": "update_appearance", "reqId": "r", "clientRequestId": "c", "themeMode": null}),
        json!({"type": "update_appearance", "reqId": "r", "clientRequestId": "c", "themeMode": 1}),
        json!({"type": "update_appearance", "reqId": "r", "clientRequestId": "c", "themeId": 7}),
        json!({"type": "update_appearance", "reqId": "r", "clientRequestId": "c", "customThemes": null}),
        json!({"type": "update_appearance", "reqId": "r", "clientRequestId": "c", "customThemes": [1]}),
        // Both ids are required.
        json!({"type": "read_appearance", "reqId": "r"}),
        json!({"type": "update_appearance", "clientRequestId": "c"}),
    ] {
        assert!(
            serde_json::from_value::<ClientFrame>(frame.clone()).is_err(),
            "accepted {frame}"
        );
    }
}

#[test]
fn command_value_carries_the_saved_appearance() {
    let value = json!({"appearance": {
        "themeMode": "dark",
        "themeId": "custom-dusk",
        "customThemes": [dusk()],
        "machineColor": {"color": "#0169cc", "label": "cobalt", "updatedAt": "2026-12-02T00:00:00Z"}
    }});
    let parsed: CommandValue = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), value);
    assert!(serde_json::from_value::<CommandValue>(json!({"appearance": null})).is_err());
}

#[test]
fn host_status_advertises_appearance_sync() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/host_frame/host_status.json"
    );
    let mut status: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    assert!(status.get("appearanceSync").is_none());
    let without: HostFrame = serde_json::from_value(status.clone()).unwrap();
    assert!(
        serde_json::to_value(without)
            .unwrap()
            .get("appearanceSync")
            .is_none()
    );
    status["appearanceSync"] = json!(true);
    let with: HostFrame = serde_json::from_value(status).unwrap();
    assert_eq!(serde_json::to_value(with).unwrap()["appearanceSync"], true);
}

#[test]
fn theme_actions_decode_round_trip_and_stay_closed() {
    for action in [
        json!({"kind": "keep", "generation": 3}),
        json!({"kind": "keep", "generation": 3, "saveAs": {"id": "custom-warm", "label": "Warm"}}),
        json!({"kind": "revert", "generation": 4}),
        json!({"kind": "restore", "snapshotId": "snap-1"}),
        json!({"kind": "resetToDefault"}),
    ] {
        let frame = json!({"type": "update_appearance", "reqId": "r", "clientRequestId": "c",
            "themeAction": action});
        let parsed: ClientFrame =
            serde_json::from_value(frame.clone()).unwrap_or_else(|e| panic!("{frame}: {e}"));
        assert_eq!(serde_json::to_value(parsed).unwrap(), frame);
    }
    for action in [
        json!(null),
        json!({"kind": "approve"}),
        json!({"kind": "keep"}),
        json!({"kind": "keep", "generation": 1, "note": 1}),
        json!({"kind": "revert", "generation": "1"}),
        json!({"kind": "restore"}),
        json!({"kind": "keep", "generation": 1, "saveAs": {"id": "x"}}),
    ] {
        let frame = json!({"type": "update_appearance", "reqId": "r", "clientRequestId": "c",
            "themeAction": action});
        assert!(
            serde_json::from_value::<ClientFrame>(frame.clone()).is_err(),
            "accepted {frame}"
        );
    }
}

#[test]
fn theme_set_layout_input_is_strict() {
    use goat2_contracts::AppearanceThemeSetInput;
    let ok = json!({"clientRequestId": "k", "layout": {
        "composerStyle": "docked", "toolbarDensity": "compact", "cornerRadius": "soft",
        "sidebarStyle": "compact", "chatWidth": "narrow",
        "toolbarVisibility": {"voice": false, "attach": true}
    }});
    let parsed: AppearanceThemeSetInput = serde_json::from_value(ok.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), ok);
    for layout in [
        json!({"composerStyle": "hidden"}),
        json!({"chatWidth": "full"}),
        json!({"display": "none"}),
        json!({"toolbarVisibility": {"send": "no"}}),
    ] {
        let input = json!({"clientRequestId": "k", "layout": layout});
        assert!(
            serde_json::from_value::<AppearanceThemeSetInput>(input.clone()).is_err(),
            "accepted {input}"
        );
    }
}

#[test]
fn persisted_layout_history_and_review_decode_leniently() {
    use goat2_contracts::{ClientAppearanceSettings, ComposerStyle};
    // A newer build's values: unknown slot values and keys, a malformed history entry, a review
    // in a shape this build does not know. None of it may refuse the file.
    let raw = json!({
        "themeMode": "dark",
        "layout": {"composerStyle": "docked", "chatWidth": "ultra", "futureSlot": 1,
            "toolbarVisibility": {"voice": false, "laterAccessory": false, "bad": "x"}},
        "themeHistory": [
            {"id": "s1", "savedAt": "2026-12-11T00:00:00Z", "themeId": "dusk",
                "layout": {"cornerRadius": "round"}},
            {"id": 7},
            "nonsense"
        ],
        "themeReview": {"generation": "soon"},
        "someNewerField": {"kept": true}
    });
    let settings: ClientAppearanceSettings = serde_json::from_value(raw).unwrap();
    let layout = settings.layout.clone().unwrap();
    assert_eq!(layout.composer_style, Some(ComposerStyle::Docked));
    assert_eq!(layout.chat_width, None);
    let visibility = layout.toolbar_visibility.unwrap();
    assert_eq!(visibility.get("voice"), Some(&false));
    assert!(!visibility.contains_key("bad"));
    assert_eq!(settings.theme_history.len(), 1);
    assert_eq!(
        settings.theme_history[0]
            .layout
            .as_ref()
            .unwrap()
            .corner_radius,
        None
    );
    assert!(settings.theme_review.is_none());
    // Unknown top-level keys survive a write (how an older build keeps this lane's fields).
    let written = serde_json::to_value(&settings).unwrap();
    assert_eq!(written["someNewerField"], json!({"kept": true}));
}

#[test]
fn host_status_advertises_appearance_review() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/host_frame/host_status.json"
    );
    let mut status: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let without: HostFrame = serde_json::from_value(status.clone()).unwrap();
    assert!(
        serde_json::to_value(without)
            .unwrap()
            .get("appearanceReview")
            .is_none()
    );
    status["appearanceReview"] = json!(true);
    let with: HostFrame = serde_json::from_value(status).unwrap();
    assert_eq!(
        serde_json::to_value(with).unwrap()["appearanceReview"],
        true
    );
}

#[test]
fn layout_takes_sidebar_rows_composer_layout_and_allowlisted_typography() {
    use goat2_contracts::AppearanceThemeSetInput;
    let ok = json!({"clientRequestId": "k", "layout": {
        "sidebarRowLayout": "slim",
        "composerLayout": "compact-bar",
        "typography": {"uiFont": "pretendard", "monoFont": "jetbrains", "fontScale": 1.05}
    }});
    let parsed: AppearanceThemeSetInput = serde_json::from_value(ok.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), ok);
    for layout in [
        json!({"sidebarRowLayout": "three-line"}),
        json!({"composerLayout": "compactBar"}),
        json!({"typography": {"uiFont": "https://fonts.example/x.woff2"}}),
        json!({"typography": {"monoFont": "Comic"}}),
        json!({"typography": {"fontFace": "x"}}),
        json!({"typography": {"fontScale": "big"}}),
    ] {
        let input = json!({"clientRequestId": "k", "layout": layout});
        assert!(
            serde_json::from_value::<AppearanceThemeSetInput>(input.clone()).is_err(),
            "accepted {input}"
        );
    }
}

#[test]
fn persisted_new_slots_decode_leniently() {
    use goat2_contracts::{ClientAppearanceSettings, ComposerLayout, SidebarRowLayout, UiFont};
    let settings: ClientAppearanceSettings = serde_json::from_value(json!({
        "layout": {"sidebarRowLayout": "card", "composerLayout": "inline",
            "typography": {"uiFont": "serif", "monoFont": "later-font", "fontScale": 1.1}}
    }))
    .unwrap();
    let layout = settings.layout.unwrap();
    assert_eq!(layout.sidebar_row_layout, Some(SidebarRowLayout::Card));
    assert_eq!(layout.composer_layout, Some(ComposerLayout::Inline));
    let typography = layout.typography.unwrap();
    assert_eq!(typography.ui_font, Some(UiFont::Serif));
    assert_eq!(typography.mono_font, None);
    assert_eq!(typography.font_scale.map(|s| s.get()), Some(1.1));
}

#[test]
fn local_font_family_names_round_trip_and_unsafe_stored_names_are_dropped() {
    use goat2_contracts::{AppearanceThemeSetInput, ClientAppearanceSettings};
    let ok = json!({"clientRequestId": "k", "layout": {
        "typography": {"uiFontFamily": "나눔스퀘어", "monoFontFamily": "D2Coding"}
    }});
    let parsed: AppearanceThemeSetInput = serde_json::from_value(ok.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), ok);

    let settings: ClientAppearanceSettings = serde_json::from_value(json!({
        "layout": {"composerLayout": "inline", "typography": {
            "uiFontFamily": "Evil\"; } body { display: none",
            "monoFontFamily": "Maple Mono"
        }}
    }))
    .unwrap();
    let layout = settings.layout.unwrap();
    let typography = layout.typography.unwrap();
    assert_eq!(typography.ui_font_family, None);
    assert_eq!(typography.mono_font_family.as_deref(), Some("Maple Mono"));
}

#[test]
fn a_newer_builds_layout_survives_a_read_and_write_by_this_build() {
    use goat2_contracts::{AppearanceThemeSetInput, ClientAppearanceSettings};
    // A later build's slots and slot values, in the active layout, a history entry and a review baseline.
    let newer = json!({
        "composerStyle": "docked",
        "chatWidth": "ultra",
        "futureSlot": {"rows": 4},
        "typography": {"uiFont": "serif", "monoFont": "later-mono", "letterSpacing": "wide"}
    });
    let file = json!({
        "themeMode": "system",
        "customThemes": [],
        "layout": newer,
        "themeHistory": [{"id": "s1", "savedAt": "2026-12-12T00:00:00.000Z", "layout": newer}],
        "themeReview": {"generation": 2, "snapshotId": "s1", "expiresAt": "2026-12-12T00:00:15.000Z",
            "applied": {"layout": newer}},
        "themeReviewGeneration": 2
    });
    let settings: ClientAppearanceSettings = serde_json::from_value(file.clone()).unwrap();
    let layout = settings.layout.as_ref().unwrap();
    assert_eq!(
        layout.composer_style,
        Some(goat2_contracts::ComposerStyle::Docked)
    );
    assert_eq!(layout.chat_width, None);
    let written = serde_json::to_value(&settings).unwrap();
    assert_eq!(written["layout"], newer);
    assert_eq!(written["themeHistory"][0]["layout"], newer);
    assert_eq!(written["themeReview"]["applied"]["layout"], newer);
    // Input stays strict: an unknown slot is still refused.
    for layout in [
        json!({"futureSlot": 1}),
        json!({"typography": {"letterSpacing": "wide"}}),
    ] {
        let input = json!({"clientRequestId": "k", "layout": layout});
        assert!(serde_json::from_value::<AppearanceThemeSetInput>(input).is_err());
    }
}
