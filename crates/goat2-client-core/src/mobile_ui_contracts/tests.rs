use serde::Deserialize;

use super::*;

fn is_opaque_hex(hex: &str) -> bool {
    hex.len() == 7 && hex.starts_with('#') && hex.as_bytes()[1..].iter().all(u8::is_ascii_hexdigit)
}

#[test]
fn bot_avatar_path_validator_accepts_valid_host_paths_and_rejects_traversal_and_schemes() {
    let valid = [
        "/api/bots/avatars/av_0123456789abcdef0123456789abcdef.png",
        "/api/bots/avatars/av_0123456789abcdef0123456789abcdef.jpg",
        "/api/bots/avatars/av_0123456789abcdef0123456789abcdef.jpeg",
        "/api/bots/avatars/av_0123456789abcdef0123456789abcdef.webp",
        "/api/bots/avatars/av_0123456789abcdef0123456789abcdef.gif",
        "/api/bots/avatars/custom-avatar_1.PNG",
        "  /api/bots/avatars/av_0123456789abcdef0123456789abcdef.png?machine=mac-studio  ",
        "/api/media-gen/file/item-123.png",
        "/api/media-gen/file/2026/render_01.jpeg?thumb=1",
        "/api/media-gen/file/anim.gif",
        "/api/media-gen/file/hero.webp",
        "/api/media-gen/file/photo.jpg",
    ];
    for raw in valid {
        let result = validate_bot_avatar_path(raw);
        assert_eq!(result.as_deref(), Ok(raw.trim()), "expected valid: {raw:?}");
        assert!(is_valid_bot_avatar_path(raw), "expected true: {raw:?}");
    }

    let invalid = [
        "",
        "   ",
        "/api/bots/avatars/",
        "/api/media-gen/file/",
        "/api/bots/avatars/.png",
        "/api/bots/avatars/..png",
        "/api/bots/avatars/a..b.png",
        "/api/bots/avatars/../secret.png",
        "/api/bots/avatars/foo/../bar.png",
        "/api/media-gen/file/../../etc/passwd.png",
        "/api/bots/avatars/./avatar.png",
        "/api/bots/avatars/foo\\bar.png",
        "/api/media-gen/file/foo\\bar.jpg",
        "https://evil.example/api/bots/avatars/a.png",
        "http://localhost/api/bots/avatars/a.png",
        "file:///api/bots/avatars/a.png",
        "data:image/png;base64,AAAA",
        "javascript:alert(1).png",
        "//evil.example/api/bots/avatars/a.png",
        "/api/bots/avatars//a.png",
        "/api/bots/avatars/a.svg",
        "/api/bots/avatars/a.html",
        "/api/bots/avatars/a.txt",
        "/api/bots/avatars/noext",
        "/api/bots/avatars/a.png#frag",
        "/api/bots/avatars/%2e%2e/secret.png",
        "/api/bots/avatars/a%2fb.png",
        "/api/bots/avatars/a%5cb.png",
        "/api/bots/avatars/a.png?machine=..%2fetc",
        "/api/bots/avatars/a.png?machine=%252e%252e",
        "/api/bots/avatars/a.png?machine=foo%0d%0aX-Inject%3a%201",
        "/api/bots/avatars/a.png?machine=foo%0a",
        "/api/bots/avatars/a.png?machine=foo%09",
        "/api/bots/avatars/a.png?machine=foo%7f",
        "/api/bots/avatars/a.png?machine=foo%3fbar",
        "/api/bots/avatars/a.png?machine=foo%00bar",
        "/api/bots/avatars/a.png?machine=foo%80bar",
        "/api/bots/avatars/a.png?redirect=https://evil.test",
        "/api/bots/avatars/a.png?",
        "/api/bots/avatars/a.png?&",
        "/api/bots/avatars/a.png?=1",
        "/api/bots/avatars/a.png?a=1&&b=2",
        "/api/bots/avatars/a.png?a=1&",
        "/api/bots/avatars/a.png?a=1?b=2",
        "/api/bots/avatars/a.png\r\n",
        "\n/api/bots/avatars/a.png",
        "\t/api/bots/avatars/a.png",
        "\u{2028}/api/bots/avatars/a.png",
        "/api/media-gen/file/.hidden/a.png",
        "/api/media-gen/file/dir./a.png",
        "/api/bots/avatars/a.png\0.jpg",
        "/api/bots/avatars/a.png\r\nX-Inject: 1",
        "/api/bots/avatars/space name.png",
        "/api/other/avatars/a.png",
    ];
    for raw in invalid {
        assert!(
            validate_bot_avatar_path(raw).is_err(),
            "expected invalid path to be rejected: {raw:?}"
        );
        assert!(!is_valid_bot_avatar_path(raw), "expected false: {raw:?}");
    }

    let overlong = format!(
        "/api/bots/avatars/{}.png",
        "a".repeat(MAX_BOT_AVATAR_PATH_BYTES)
    );
    assert_eq!(
        validate_bot_avatar_path(&overlong),
        Err(BotAvatarPathError::TooLong)
    );
}

#[test]
fn derive_bot_face_matches_rn_shapes_fnv1a_golden_vectors() {
    // Golden vectors verified directly against packages/bot-face/src/shapes.ts `faceFromId`.
    let vectors = [
        ("", 5u32, "tri", 4u32, "ember", "#E9782F"),
        ("a bot", 9, "diamond", 4, "ember", "#E9782F"),
        ("bot-1", 8, "drop", 9, "dusk", "#7259D6"),
        ("goat", 14, "clover", 2, "stone", "#8C8279"),
        ("bot_research_01", 4, "hex", 4, "ember", "#E9782F"),
        ("한글봇", 2, "bean", 9, "dusk", "#7259D6"),
        ("🤖", 5, "tri", 6, "moss", "#5C9A57"),
    ];
    for (bot_id, shape_idx, shape, pal_idx, palette_id, accent_hex) in vectors {
        let derived = derive_bot_face(bot_id);
        assert_eq!(derived.shape_index, shape_idx, "shape_index for {bot_id:?}");
        assert_eq!(derived.shape, shape, "shape for {bot_id:?}");
        assert_eq!(
            derived.palette_index, pal_idx,
            "palette_index for {bot_id:?}"
        );
        assert_eq!(derived.palette_id, palette_id, "palette_id for {bot_id:?}");
        assert_eq!(derived.accent_hex, accent_hex, "accent_hex for {bot_id:?}");
        assert!(!derived.is_goat, "derived face must set is_goat = false");
        assert!(
            derived.accent_foreground_hex == "#000000"
                || derived.accent_foreground_hex == "#FFFFFF"
        );
        let cr = wcag_contrast_ratio(&derived.accent_foreground_hex, &derived.accent_hex)
            .expect("valid accent hex contrast");
        assert!(
            cr >= 4.5,
            "derived bot face foreground {} on {} contrast {cr:.2} < 4.5",
            derived.accent_foreground_hex,
            derived.accent_hex
        );
        assert_eq!(derived, derive_bot_face(bot_id), "must be deterministic");
    }
}

#[test]
fn mobile_theme_registry_covers_all_12_palettes_and_rn_tokens() {
    let all = all_mobile_theme_palettes();
    assert_eq!(all.len(), 12, "expected 6 palettes x 2 appearances = 12");

    assert_eq!(
        normalize_mobile_theme_id("goat-code"),
        MobileThemePaletteId::GoatCode
    );
    assert_eq!(
        normalize_mobile_theme_id("stock"),
        MobileThemePaletteId::GoatCode
    );
    assert_eq!(
        normalize_mobile_theme_id("default"),
        MobileThemePaletteId::GoatCode
    );
    assert_eq!(
        normalize_mobile_theme_id("GOAT"),
        MobileThemePaletteId::GoatCode
    );
    assert_eq!(
        normalize_mobile_theme_id("goat-code-dark"),
        MobileThemePaletteId::GoatCode
    );
    assert_eq!(
        normalize_mobile_theme_id("goat-chat-light"),
        MobileThemePaletteId::GoatChat
    );
    assert_eq!(
        normalize_mobile_theme_id("grove"),
        MobileThemePaletteId::Grove
    );
    assert_eq!(
        normalize_mobile_theme_id("ocean"),
        MobileThemePaletteId::Ocean
    );
    assert_eq!(
        normalize_mobile_theme_id("ember"),
        MobileThemePaletteId::Ember
    );
    assert_eq!(
        normalize_mobile_theme_id("iris"),
        MobileThemePaletteId::Iris
    );
    assert_eq!(
        normalize_mobile_theme_id("unknown-theme"),
        MobileThemePaletteId::GoatCode
    );

    let light_goat = resolve_mobile_theme_palette("goat-code", false);
    assert_eq!(light_goat.id, "goat-code");
    assert_eq!(light_goat.label, "GOAT");
    assert!(!light_goat.is_dark);
    assert_eq!(light_goat.screen, "#F1F2F4");
    assert_eq!(light_goat.canvas, "#FBFCFD");
    assert_eq!(light_goat.surface, "#EFF1F5");
    assert_eq!(light_goat.surface_raised, "#FDFDFE");
    assert_eq!(light_goat.card, "#FDFDFE");
    assert_eq!(light_goat.grouped_card, "#EFF1F5");
    assert_eq!(light_goat.user_bubble, "#EFF1F5");
    assert_eq!(light_goat.goat_person_message, "#15171B");
    assert_eq!(light_goat.goat_person_message_foreground, "#FBFCFD");
    assert_eq!(light_goat.goat_bot_message, "#EBECEE");
    assert_eq!(light_goat.goat_bot_message_border, "#DCDDDE");

    let dark_goat = resolve_mobile_theme_palette("stock", true);
    assert_eq!(dark_goat.id, "goat-code");
    assert!(dark_goat.is_dark);
    assert_eq!(dark_goat.screen, "#0B0B0D");
    assert_eq!(dark_goat.canvas, "#16171A");
    assert_eq!(dark_goat.surface, "#24262C");
    assert_eq!(dark_goat.surface_raised, "#2B2E35");
    assert_eq!(dark_goat.card, "#24262C");
    assert_eq!(dark_goat.grouped_card, "#2B2E35");
    assert_eq!(dark_goat.user_bubble, "#24262C");
    assert_eq!(dark_goat.goat_person_message, "#3B3C3F");
    assert_eq!(dark_goat.goat_person_message_foreground, "#F1F2F5");
    assert_eq!(dark_goat.goat_bot_message, "#212225");
    assert_eq!(dark_goat.goat_bot_message_border, "#2C2D30");
    assert_eq!(dark_goat.pr_draft, "#BCC2CF");

    for palette in &all {
        if palette.is_dark {
            assert_eq!(palette.screen, "#0B0B0D", "{} dark screen", palette.id);
            assert_eq!(palette.pr_draft, "#BCC2CF", "{} dark pr_draft", palette.id);
        } else {
            assert_eq!(palette.screen, "#F1F2F4", "{} light screen", palette.id);
        }
    }
}

#[test]
fn wcag_2_2_aa_contrast_all_12_palettes_strictly_at_least_4_50() {
    let all = all_mobile_theme_palettes();
    assert_eq!(all.len(), 12);

    for p in &all {
        let mode = if p.is_dark { "dark" } else { "light" };
        let all_colors = [
            ("screen", &p.screen),
            ("canvas", &p.canvas),
            ("surface", &p.surface),
            ("surface_raised", &p.surface_raised),
            ("surface_overlay", &p.surface_overlay),
            ("card", &p.card),
            ("grouped_card", &p.grouped_card),
            ("sidebar", &p.sidebar),
            ("recessed_tray", &p.recessed_tray),
            ("row_selected", &p.row_selected),
            ("border", &p.border),
            ("input_border", &p.input_border),
            ("foreground", &p.foreground),
            ("foreground_muted", &p.foreground_muted),
            ("foreground_tertiary", &p.foreground_tertiary),
            ("primary", &p.primary),
            ("primary_foreground", &p.primary_foreground),
            ("accent", &p.accent),
            ("accent_foreground", &p.accent_foreground),
            ("focus", &p.focus),
            ("user_bubble", &p.user_bubble),
            ("user_bubble_foreground", &p.user_bubble_foreground),
            ("goat_person_message", &p.goat_person_message),
            (
                "goat_person_message_foreground",
                &p.goat_person_message_foreground,
            ),
            ("goat_bot_message", &p.goat_bot_message),
            ("goat_bot_message_border", &p.goat_bot_message_border),
            ("status_online", &p.status_online),
            ("error", &p.error),
            ("error_surface", &p.error_surface),
            ("warning", &p.warning),
            ("warning_surface", &p.warning_surface),
            ("update", &p.update),
            ("update_surface", &p.update_surface),
            ("pr_open", &p.pr_open),
            ("pr_open_surface", &p.pr_open_surface),
            ("pr_merged", &p.pr_merged),
            ("pr_merged_surface", &p.pr_merged_surface),
            ("pr_closed", &p.pr_closed),
            ("pr_closed_surface", &p.pr_closed_surface),
            ("pr_draft", &p.pr_draft),
            ("pr_draft_surface", &p.pr_draft_surface),
            ("code_background", &p.code_background),
            ("code_foreground", &p.code_foreground),
            ("terminal_background", &p.terminal_background),
            ("terminal_foreground", &p.terminal_foreground),
            ("terminal_muted", &p.terminal_muted),
        ];
        for (token, hex) in all_colors {
            assert!(
                is_opaque_hex(hex),
                "{} ({mode}) {token} must be opaque #RRGGBB, got {hex:?}",
                p.id
            );
            assert_ne!(
                hex.as_str(),
                "#181818",
                "{} ({mode}) {token} must not use legacy #181818",
                p.id
            );
            assert_ne!(
                hex.as_str(),
                "#000000",
                "{} ({mode}) {token} must not use pure #000000",
                p.id
            );
        }

        let main_surfaces = [
            ("screen", &p.screen),
            ("canvas", &p.canvas),
            ("surface", &p.surface),
            ("surface_raised", &p.surface_raised),
            ("surface_overlay", &p.surface_overlay),
            ("card", &p.card),
            ("grouped_card", &p.grouped_card),
            ("sidebar", &p.sidebar),
            ("recessed_tray", &p.recessed_tray),
            ("row_selected", &p.row_selected),
            ("user_bubble", &p.user_bubble),
            ("goat_bot_message", &p.goat_bot_message),
        ];
        let text_inks = [
            ("foreground", &p.foreground),
            ("foreground_muted", &p.foreground_muted),
            ("foreground_tertiary", &p.foreground_tertiary),
        ];
        for (ink_name, ink) in text_inks {
            for (surf_name, surf) in main_surfaces {
                let ratio = wcag_contrast_ratio(ink, surf).expect("valid hex");
                assert!(
                    ratio >= 4.50,
                    "{} ({mode}) {ink_name}({ink}) on {surf_name}({surf}) contrast {ratio:.2} < 4.50",
                    p.id
                );
            }
        }

        let pairs: Vec<(&str, &str, &str, &str)> = vec![
            (
                "primary_foreground",
                &p.primary_foreground,
                "primary",
                &p.primary,
            ),
            (
                "accent_foreground",
                &p.accent_foreground,
                "accent",
                &p.accent,
            ),
            ("accent", &p.accent, "screen", &p.screen),
            ("accent", &p.accent, "canvas", &p.canvas),
            ("accent", &p.accent, "card", &p.card),
            ("accent", &p.accent, "grouped_card", &p.grouped_card),
            ("accent", &p.accent, "user_bubble", &p.user_bubble),
            ("update", &p.update, "update_surface", &p.update_surface),
            (
                "user_bubble_foreground",
                &p.user_bubble_foreground,
                "user_bubble",
                &p.user_bubble,
            ),
            (
                "goat_person_message_foreground",
                &p.goat_person_message_foreground,
                "goat_person_message",
                &p.goat_person_message,
            ),
            ("error", &p.error, "error_surface", &p.error_surface),
            ("error", &p.error, "screen", &p.screen),
            ("error", &p.error, "card", &p.card),
            ("error", &p.error, "grouped_card", &p.grouped_card),
            ("warning", &p.warning, "warning_surface", &p.warning_surface),
            ("warning", &p.warning, "screen", &p.screen),
            ("warning", &p.warning, "card", &p.card),
            ("warning", &p.warning, "grouped_card", &p.grouped_card),
            ("status_online", &p.status_online, "screen", &p.screen),
            ("status_online", &p.status_online, "card", &p.card),
            ("pr_open", &p.pr_open, "pr_open_surface", &p.pr_open_surface),
            ("pr_open", &p.pr_open, "screen", &p.screen),
            ("pr_open", &p.pr_open, "card", &p.card),
            (
                "pr_merged",
                &p.pr_merged,
                "pr_merged_surface",
                &p.pr_merged_surface,
            ),
            ("pr_merged", &p.pr_merged, "screen", &p.screen),
            ("pr_merged", &p.pr_merged, "card", &p.card),
            (
                "pr_closed",
                &p.pr_closed,
                "pr_closed_surface",
                &p.pr_closed_surface,
            ),
            ("pr_closed", &p.pr_closed, "screen", &p.screen),
            ("pr_closed", &p.pr_closed, "card", &p.card),
            (
                "pr_draft",
                &p.pr_draft,
                "pr_draft_surface",
                &p.pr_draft_surface,
            ),
            ("pr_draft", &p.pr_draft, "screen", &p.screen),
            ("pr_draft", &p.pr_draft, "card", &p.card),
            ("pr_draft", &p.pr_draft, "grouped_card", &p.grouped_card),
            (
                "code_foreground",
                &p.code_foreground,
                "code_background",
                &p.code_background,
            ),
            (
                "terminal_foreground",
                &p.terminal_foreground,
                "terminal_background",
                &p.terminal_background,
            ),
            (
                "terminal_muted",
                &p.terminal_muted,
                "terminal_background",
                &p.terminal_background,
            ),
        ];
        for (fg_name, fg, bg_name, bg) in pairs {
            let ratio = wcag_contrast_ratio(fg, bg).expect("valid hex");
            assert!(
                ratio >= 4.50,
                "{} ({mode}) {fg_name}({fg}) on {bg_name}({bg}) contrast {ratio:.2} < 4.50",
                p.id
            );
        }
    }
}

#[test]
fn no_reply_suppression_matches_bot_notify_dedup_parity_vectors() {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct ParityFile {
        placeholder: Vec<(String, bool)>,
        hold_prefix: Vec<(String, bool)>,
    }

    let raw = include_str!("../../../../packages/goat2-client/src/botNotifyDedup.parity.json");
    let vectors: ParityFile = serde_json::from_str(raw).expect("valid parity json");
    assert!(!vectors.placeholder.is_empty());
    assert!(!vectors.hold_prefix.is_empty());

    for (text, expected) in &vectors.placeholder {
        assert_eq!(
            is_no_reply_suppressed(text),
            *expected,
            "is_no_reply_suppressed mismatch for {text:?}"
        );
    }
    for (text, expected) in &vectors.hold_prefix {
        assert_eq!(
            could_be_no_reply_suppressed_prefix(text),
            *expected,
            "could_be_no_reply_suppressed_prefix mismatch for {text:?}"
        );
    }
}

#[test]
fn resolve_latest_read_user_row_id_selects_only_latest_read_user_row() {
    let row = |id: &str, is_user: bool, delivery: FeedRowDeliveryState| FeedReadReceiptRow {
        id: id.to_owned(),
        is_user,
        delivery,
    };

    assert_eq!(resolve_latest_read_user_row_id(&[]), None);
    assert_eq!(
        resolve_latest_read_user_row_id(&[
            row("b1", false, FeedRowDeliveryState::Read),
            row("u1", true, FeedRowDeliveryState::Sent),
            row("u2", true, FeedRowDeliveryState::Delivered),
            row("u3", true, FeedRowDeliveryState::Queued),
            row("u4", true, FeedRowDeliveryState::Sending),
            row("u5", true, FeedRowDeliveryState::Failed),
        ]),
        None
    );
    assert_eq!(
        resolve_latest_read_user_row_id(&[
            row("u1", true, FeedRowDeliveryState::Read),
            row("b1", false, FeedRowDeliveryState::Read),
            row("u2", true, FeedRowDeliveryState::Read),
            row("b2", false, FeedRowDeliveryState::Read),
        ]),
        Some("u2".to_owned())
    );
    assert_eq!(
        resolve_latest_read_user_row_id(&[
            row("u1", true, FeedRowDeliveryState::Read),
            row("b1", false, FeedRowDeliveryState::Delivered),
            row("u2", true, FeedRowDeliveryState::Queued),
        ]),
        Some("u1".to_owned())
    );
    assert_eq!(
        resolve_latest_read_user_row_id(&[
            row("u1", true, FeedRowDeliveryState::Read),
            row("   ", true, FeedRowDeliveryState::Read),
        ]),
        Some("u1".to_owned())
    );
}

#[test]
fn join_assistant_turn_segments_trims_skips_blank_and_suppressed_segments() {
    let s = |v: &[&str]| v.iter().map(|x| (*x).to_owned()).collect::<Vec<_>>();
    assert_eq!(join_assistant_turn_segments(&[]), "");
    assert_eq!(join_assistant_turn_segments(&s(&["", "  \n\t "])), "");
    assert_eq!(join_assistant_turn_segments(&s(&["  Hello  "])), "Hello");
    assert_eq!(
        join_assistant_turn_segments(&s(&[
            "  First paragraph.  ",
            "",
            "   ",
            "NO_REPLY",
            "[SILENT] internal",
            "\nSecond paragraph.\nWith line 2.  ",
        ])),
        "First paragraph.\n\nSecond paragraph.\nWith line 2."
    );
    assert_eq!(
        join_assistant_turn_segments(&s(&["NO_REPLY", "(응답 없음)"])),
        ""
    );
    assert_eq!(
        join_assistant_turn_segments(&s(&[
            "Use `NO_REPLY` when silent.",
            "No response from the staging server yet.",
        ])),
        "Use `NO_REPLY` when silent.\n\nNo response from the staging server yet."
    );
}
