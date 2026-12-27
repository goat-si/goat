use super::*;

#[test]
fn aliases_and_guidance() {
    for code in [
        "security_prompt",
        "security_prompt_active",
        "security_prompt_protected",
        "os_security_prompt",
        "os_permission_prompt_requires_trusted_host",
    ] {
        assert_eq!(
            classify_driver_refusal_code(code),
            Some(StructuredDriverRefusal::SecurityPrompt)
        );
    }
    for code in ["pointer_busy", "POINTER_BUSY", "desktop_pointer_busy"] {
        assert_eq!(
            classify_driver_refusal_code(code),
            Some(StructuredDriverRefusal::PointerBusy)
        );
    }
    assert_eq!(classify_driver_refusal_code("other"), None);
    for (code, human) in [
        ("save_panel_restricted", true),
        ("security_prompt", true),
        ("pointer_busy", false),
    ] {
        let r = classify_driver_refusal_code(code).unwrap();
        let g = guidance_for(r, None, Some(250));
        assert_eq!(g.code, code);
        assert_eq!(g.requires_human, human);
        assert!(g.next_step.contains("nothing was sent"));
        let e = to_screen_run_error(r, None, None);
        assert!(!e.effect_started);
        assert_eq!(e.refused, Some(g.refused));
        assert_eq!(e.detail.as_deref(), Some(code));
        assert!(static_app_error_text(code).is_some());
    }
    assert!(
        guidance_for(StructuredDriverRefusal::PointerBusy, None, Some(250))
            .next_step
            .contains("250 ms")
    );
    assert_eq!(
        static_app_error_text("private"),
        static_app_error_text("private_mode")
    );
}

#[test]
fn recovery_action_hard_clamp_never_retries_uncertain_or_partial_outcomes() {
    for effect in [
        Some("partial"),
        Some("unverifiable"),
        Some("suspected_noop"),
        Some("no_drop"),
        Some("not_applied"),
        Some("unknown"),
    ] {
        for raw in [
            None,
            Some(RecoveryAction::Retry),
            Some(RecoveryAction::AskUser),
            Some(RecoveryAction::UseDifferentTool),
            Some(RecoveryAction::Stop),
        ] {
            assert_eq!(
                clamp_recovery_action(effect, false, raw, Some("desktop_busy")),
                RecoveryAction::UseDifferentTool,
                "effect={effect:?} raw={raw:?} must unconditionally clamp to use_different_tool"
            );
        }
    }
    assert_eq!(
        clamp_recovery_action(
            Some("refused"),
            true,
            Some(RecoveryAction::Retry),
            Some("pointer_busy"),
        ),
        RecoveryAction::UseDifferentTool,
        "effect_started=true must never return retry"
    );
    assert_eq!(
        clamp_recovery_action(Some("refused"), false, None, Some("desktop_busy")),
        RecoveryAction::Retry
    );
    assert_eq!(
        clamp_recovery_action(Some("refused"), false, None, Some("confirmation_required")),
        RecoveryAction::AskUser
    );
    assert_eq!(
        clamp_recovery_action(Some("refused"), false, None, Some("aborted_by_user")),
        RecoveryAction::Stop
    );
    assert_eq!(
        clamp_recovery_action(Some("refused"), false, None, Some("screenshot_required")),
        RecoveryAction::UseDifferentTool
    );
}

#[test]
fn two_tier_classification_matrix_and_os_neutral_save_panel() {
    for tier2 in [
        "future_unknown_code_xyz",
        "input_busy",
        "window_not_key",
        "menu_path_unavailable",
        "menu_item_disabled",
        "action_unavailable",
        "element_disabled",
        "not_editable",
        "ax_timeout",
        "save_panel_restricted",
        "pointer_busy",
        "background_unavailable",
        "window_stack_occluded",
        "stage_manager_thumbnail",
        "atspi_unavailable",
        "no_compositor",
    ] {
        assert_eq!(
            classify_refusal_tier(Some(tier2), "driver_refused"),
            RefusalTier::PassThrough,
            "{tier2} must be Tier 2 PassThrough"
        );
        let guidance = pass_through_guidance(tier2);
        assert!(
            matches!(
                guidance.recovery_action,
                RecoveryAction::Retry | RecoveryAction::UseDifferentTool
            ),
            "Tier 2 {tier2} must never return Stop/AskUser"
        );
    }
    for tier1 in [
        "accessibility_denied",
        "screen_recording_denied",
        "automation_denied",
        "permission_denied",
        "stopped_by_person",
        "screen_locked",
        "secure_field",
        "password_field_protected",
        "security_prompt",
        "security_prompt_active",
        "app_excluded",
        "confirmation_required",
        "uac_prompt",
        "uipi_blocked",
        "session_0",
        "wayland_portal_denied",
        "plan_mode_read_only",
        "chat_send_requires_flag",
        "clipboard_paste_blocked",
        "hard_denied_app",
        "HARD_DENIED_APP",
    ] {
        assert_eq!(
            classify_refusal_tier(Some(tier1), tier1),
            RefusalTier::HardBlock,
            "{tier1} must be Tier 1 HardBlock"
        );
    }
    let save_guidance = guidance_for(StructuredDriverRefusal::SavePanelRestricted, None, None);
    assert!(
        !save_guidance.message.contains("macOS"),
        "save_panel_restricted message must be OS-neutral: {}",
        save_guidance.message
    );
    let (_, save_static_next) = static_app_error_text("save_panel_restricted").unwrap();
    assert!(!save_static_next.contains("macOS"));
    assert!(save_static_next.contains("Open/Save"));

    assert_eq!(
        project_safe_next_call(
            serde_json::json!({"next_call": {"tool": "get_window_state", "arguments": {"pid": 1}}})
                .as_object()
        ),
        Some("await app.observe()")
    );
    assert_eq!(
        project_safe_next_call(
            serde_json::json!({"next_call": {"tool": "type_text", "arguments": {"text": "secret"}}})
                .as_object()
        ),
        None
    );
}

#[test]
fn goat7_panel_and_user_busy_refusals_are_tier2_with_safe_guidance() {
    for code in ["panel_key_not_bound", "user_busy"] {
        assert_eq!(
            classify_refusal_tier(Some(code), "driver_refused"),
            RefusalTier::PassThrough,
            "{code} must remain an operational Tier 2 refusal"
        );
        let guidance = pass_through_guidance(code);
        assert_eq!(guidance.next_call, Some("await app.observe()"), "{code}");
        assert_ne!(guidance.recovery_action, RecoveryAction::AskUser, "{code}");
        assert_ne!(guidance.recovery_action, RecoveryAction::Stop, "{code}");
    }
    let panel = pass_through_guidance("panel_key_not_bound");
    assert!(
        panel
            .next_step
            .contains("Do not replay raw Return or Escape")
    );
    assert_eq!(panel.playbook, Some("xpc-sheets-dialogs"));
    let busy = pass_through_guidance("user_busy");
    assert!(busy.next_step.contains("retry the step once"));
}

#[test]
fn driver_boundary_refusal_codes_route_to_expected_tiers_and_guidance() {
    assert_eq!(
        classify_refusal_tier(Some("security_prompt_active"), "security_prompt"),
        RefusalTier::HardBlock
    );
    assert_eq!(
        recovery_action_for_refusal_code(Some("security_prompt_active")),
        RecoveryAction::AskUser
    );
    assert_eq!(
        classify_refusal_tier(Some("password_field_protected"), "private"),
        RefusalTier::HardBlock
    );
    assert_eq!(
        recovery_action_for_refusal_code(Some("password_field_protected")),
        RecoveryAction::AskUser
    );
    assert_eq!(
        classify_refusal_tier(Some("window_stack_occluded"), "unsupported"),
        RefusalTier::PassThrough
    );
    let occluded = pass_through_guidance("window_stack_occluded");
    assert_eq!(occluded.recovery_action, RecoveryAction::UseDifferentTool);
    assert_eq!(occluded.playbook, Some("multi-window-appkit"));

    assert_eq!(
        classify_refusal_tier(Some("stage_manager_thumbnail"), "unsupported"),
        RefusalTier::PassThrough
    );
    let stage = pass_through_guidance("stage_manager_thumbnail");
    assert_eq!(stage.recovery_action, RecoveryAction::UseDifferentTool);
    assert_eq!(stage.next_call, Some("await screen.discover()"));
    assert!(stage.reason.contains("Stage Manager"));
}

#[test]
fn session_ended_routes_to_retry_not_stop_while_session_revoked_stays_stop() {
    for dead_code in [
        "session_ended",
        "session_not_started",
        "session_unavailable",
    ] {
        assert_eq!(
            classify_refusal_tier(Some(dead_code), "unavailable"),
            RefusalTier::PassThrough,
            "{dead_code} must be Tier 2 PassThrough"
        );
        assert_eq!(
            recovery_action_for_refusal_code(Some(dead_code)),
            RecoveryAction::Retry,
            "recoverable {dead_code} must route to Retry, not Stop"
        );
        assert_eq!(
            pass_through_guidance(dead_code).recovery_action,
            RecoveryAction::Retry,
            "pass_through_guidance({dead_code}) must suggest Retry"
        );
    }
    assert_eq!(
        classify_refusal_tier(Some("session_revoked"), "unavailable"),
        RefusalTier::HardBlock,
        "session_revoked must remain Tier 1 HardBlock"
    );
    assert_eq!(
        recovery_action_for_refusal_code(Some("session_revoked")),
        RecoveryAction::Stop,
        "session_revoked must remain Stop"
    );
}

/// A refused app.menu or right click must not be sent back to app.menu: the way on is another control or the
/// foreground, and an open file panel or sheet comes before that.
#[test]
fn background_unavailable_never_sends_a_refused_menu_back_to_the_menu() {
    let guidance = pass_through_guidance("background_unavailable");
    let step = guidance.next_step;
    let at = |needle: &str| {
        step.find(needle)
            .unwrap_or_else(|| panic!("{needle:?} is missing from: {step}"))
    };
    assert!(at("Do not repeat") < at("app.menu(...)"), "{step}");
    assert!(!step.contains("setValue, menu()"), "{step}");
    assert!(
        at("file panel or sheet") < at("await app.bringToFront()"),
        "{step}"
    );
    assert!(step.contains("cannot make the parent window key"), "{step}");
    assert!(at("await app.bringToFront()") < at("await app.endForeground()"));
    // The circle ends there: a command still refused in front is most likely off.
    assert!(step.contains("still refused"), "{step}");
    assert!(step.contains("switched off"), "{step}");
    // Many Windows apps have no classic menu at all, which is not a disabled item.
    assert!(step.contains("no such menu"), "{step}");
    assert_eq!(guidance.next_call, Some("await app.observe()"));
    assert_eq!(guidance.playbook, Some("multi-window-appkit"));
    assert_eq!(guidance.recovery_action, RecoveryAction::UseDifferentTool);
}

#[test]
fn ambiguous_window_target_routes_to_discover_with_multi_window_playbook() {
    assert_eq!(
        classify_refusal_tier(Some("ambiguous_window_target"), "refused"),
        RefusalTier::PassThrough
    );
    let guidance = pass_through_guidance("ambiguous_window_target");
    assert_eq!(guidance.next_call, Some("await screen.discover()"));
    assert_eq!(guidance.playbook, Some("multi-window-appkit"));
    assert_eq!(guidance.recovery_action, RecoveryAction::UseDifferentTool);
    assert!(guidance.next_step.contains("windowId"));
}

#[test]
fn element_not_actionable_rows_switch_route_and_never_retry() {
    assert_eq!(
        classify_refusal_tier(Some("element_not_actionable"), "driver_refused"),
        RefusalTier::PassThrough
    );
    let guidance = pass_through_guidance("element_not_actionable");
    assert_eq!(guidance.recovery_action, RecoveryAction::UseDifferentTool);
    assert_ne!(guidance, pass_through_guidance("future_unknown_code_xyz"));
    assert!(guidance.next_step.contains("Do not retry"));
    assert!(guidance.next_step.contains("Select All"));
    assert_eq!(
        recovery_action_for_refusal_code(Some("element_not_actionable")),
        RecoveryAction::UseDifferentTool
    );
}

#[test]
fn denylist_input_cancelled_hyprland_abi_and_fresh_view_routing() {
    // Tier 1 HardBlocks
    for code in [
        "computer_denylist_refused",
        "hard_denied_app",
        "app_excluded",
    ] {
        assert_eq!(
            classify_refusal_tier(Some(code), "app_excluded"),
            RefusalTier::HardBlock,
            "{code}"
        );
        assert_eq!(
            recovery_action_for_refusal_code(Some(code)),
            RecoveryAction::AskUser,
            "{code}"
        );
    }
    assert!(static_app_error_text("app_excluded").is_some());

    assert_eq!(
        classify_refusal_tier(Some("input_cancelled"), "stopped_by_person"),
        RefusalTier::HardBlock
    );
    assert_eq!(
        recovery_action_for_refusal_code(Some("input_cancelled")),
        RecoveryAction::Stop
    );

    // Tier 2 PassThrough: Hyprland >= 0.57 plugin ABI mismatch
    for code in ["linux_hyprland_plugin_abi", "linux-hyprland-plugin-abi"] {
        assert_eq!(
            classify_refusal_tier(Some(code), "unavailable"),
            RefusalTier::PassThrough,
            "{code}"
        );
        let guidance = pass_through_guidance(code);
        assert_eq!(guidance.recovery_action, RecoveryAction::UseDifferentTool);
        assert!(
            guidance.next_step.contains("window->backend().pid()")
                && guidance.next_step.contains("0.57"),
            "{guidance:?}"
        );
    }

    // Tier 2 PassThrough: inter_field_fresh_view_blocked
    assert_eq!(
        classify_refusal_tier(Some("inter_field_fresh_view_blocked"), "stale_reference"),
        RefusalTier::PassThrough
    );
    let fresh = pass_through_guidance("inter_field_fresh_view_blocked");
    assert_eq!(fresh.recovery_action, RecoveryAction::UseDifferentTool);
    assert_eq!(fresh.next_call, Some("await app.observe()"));
    assert_ne!(fresh, pass_through_guidance("future_unknown_code_xyz"));
}

#[test]
fn a_disabled_menu_item_has_its_own_guidance() {
    let guidance = pass_through_guidance("menu_item_disabled");
    let text = format!("{} {}", guidance.reason, guidance.next_step);
    assert!(text.contains("did not run"), "{text}");
    assert!(text.contains("Do not take the foreground"), "{text}");
    assert!(!text.contains("bringToFront"), "{text}");
    assert_eq!(guidance.next_call, Some("await app.observe()"));
    // Its driver counterpart carries a next_call of its own.
    assert!(host_next_call_preferred("menu_item_disabled"));
}

/// An open sheet or panel keeps the key focus on macOS, so bringing the window forward is not the way.
#[test]
fn window_not_key_names_an_open_sheet_first_on_macos_only() {
    let next = pass_through_guidance("window_not_key").next_step;
    assert_eq!(next.contains("sheet"), cfg!(target_os = "macos"), "{next}");
    assert!(next.contains("await app.bringToFront()"), "{next}");
}
