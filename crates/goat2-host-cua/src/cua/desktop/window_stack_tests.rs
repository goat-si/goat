//! Unit tests for G-06 live window-stack safety (`check_desktop_target_safe`) and metadata redaction.

use super::*;
use serde_json::json;

fn win(
    window_id: u64,
    pid: u32,
    bundle_id: Option<&str>,
    title: Option<&str>,
    bounds: (f64, f64, f64, f64),
    layer: i32,
    z_order: usize,
) -> LiveWindowRecord {
    LiveWindowRecord {
        window_id,
        pid,
        bundle_id: bundle_id.map(str::to_owned),
        title: title.map(str::to_owned),
        title_readable: true,
        bounds: Rect {
            x: bounds.0,
            y: bounds.1,
            w: bounds.2,
            h: bounds.3,
        },
        layer,
        z_order,
        is_on_screen: true,
        alpha: 1.0,
        is_host_owned: false,
        is_goat_overlay: false,
    }
}

fn target(pid: u32, window_id: u64, bundle_id: Option<&str>) -> WindowStackTarget {
    WindowStackTarget {
        pid,
        window_id,
        bundle_id: bundle_id.map(str::to_owned),
        private_mode_enabled: true,
        secure_input_active: false,
        helper_verifies_private_titles: false,
        overlay_pid: None,
        target_pid_alive: true,
    }
}

#[test]
fn fail_closed_on_empty_stack_missing_target_and_secure_input() {
    let t = target(100, 10, Some("com.apple.Notes"));
    let empty = check_desktop_target_safe(
        &t,
        DeliveryMode::CoordinateOrForeground,
        &[],
        &[(50.0, 50.0)],
        &[],
    );
    assert!(matches!(
        empty,
        DesktopTargetSafetyOutcome::Unsafe(ref r) if r.code == "window_stack_unverified"
    ));

    let other = vec![win(
        99,
        200,
        Some("com.apple.Finder"),
        Some("Home"),
        (0.0, 0.0, 500.0, 500.0),
        0,
        0,
    )];
    let missing = check_desktop_target_safe(
        &t,
        DeliveryMode::CoordinateOrForeground,
        &other,
        &[(50.0, 50.0)],
        &[],
    );
    assert!(matches!(
        missing,
        DesktopTargetSafetyOutcome::Unsafe(ref r) if r.code == "target_missing"
    ));

    let mut sec_t = t;
    sec_t.secure_input_active = true;
    let sec = check_desktop_target_safe(&sec_t, DeliveryMode::BackgroundElement, &other, &[], &[]);
    assert!(matches!(
        sec,
        DesktopTargetSafetyOutcome::Unsafe(ref r) if r.code == "secure_input"
    ));
}

#[test]
fn coordinate_occlusion_refuses_and_redacts_peer_and_excluded_windows() {
    let secret_peer_title = "TopSecret Banking Ledger - Account 9981";
    let peer = win(
        20,
        200,
        Some("com.example.SecretPeer"),
        Some(secret_peer_title),
        (0.0, 0.0, 400.0, 400.0),
        0,
        0,
    );
    let target_w = win(
        10,
        100,
        Some("com.apple.Notes"),
        Some("Scratchpad"),
        (0.0, 0.0, 800.0, 600.0),
        0,
        1,
    );
    let t = target(100, 10, Some("com.apple.Notes"));

    // Point (200, 200) is occluded by peer -> refused `window_occluded` with zero peer title/bundle leak.
    let occluded = check_desktop_target_safe(
        &t,
        DeliveryMode::CoordinateOrForeground,
        &[peer.clone(), target_w.clone()],
        &[(200.0, 200.0)],
        &[],
    );
    let DesktopTargetSafetyOutcome::Unsafe(refusal) = occluded else {
        panic!("expected occluded refusal");
    };
    assert_eq!(refusal.code, "window_occluded");
    let serialized = format!(
        "{refusal:?} {}",
        refusal.redacted_occluder.as_ref().unwrap().to_json()
    );
    assert!(!serialized.contains(secret_peer_title));
    assert!(!serialized.contains("SecretPeer"));
    assert_eq!(
        refusal.redacted_occluder.as_ref().unwrap().title,
        "[REDACTED]"
    );

    // Unoccluded point (600, 300) on the same target succeeds.
    let clear = check_desktop_target_safe(
        &t,
        DeliveryMode::CoordinateOrForeground,
        &[peer.clone(), target_w.clone()],
        &[(600.0, 300.0)],
        &[],
    );
    assert_eq!(clear, DesktopTargetSafetyOutcome::Safe);

    // Background AX element delivery is NOT blocked by normal unrelated peer windows.
    let bg = check_desktop_target_safe(
        &t,
        DeliveryMode::BackgroundElement,
        &[peer, target_w.clone()],
        &[],
        &[],
    );
    assert_eq!(bg, DesktopTargetSafetyOutcome::Safe);

    // Excluded password manager covering target point -> refused `app_excluded` and redacted.
    let vault = win(
        30,
        300,
        Some("com.1password.1password"),
        Some("1Password Master Vault"),
        (0.0, 0.0, 400.0, 400.0),
        0,
        0,
    );
    let excl = check_desktop_target_safe(
        &t,
        DeliveryMode::CoordinateOrForeground,
        &[vault, target_w],
        &[(100.0, 100.0)],
        &[],
    );
    let DesktopTargetSafetyOutcome::Unsafe(excl_refusal) = excl else {
        panic!("expected excluded refusal");
    };
    assert_eq!(excl_refusal.code, "app_excluded");
    assert!(
        excl_refusal
            .redacted_occluder
            .as_ref()
            .unwrap()
            .is_excluded_or_private
    );
    assert!(!format!("{excl_refusal:?}").contains("1Password"));
}

#[test]
fn skips_explicit_non_interactive_overlay_but_blocks_host_owned_app_window() {
    let mut overlay = win(500, 1, None, None, (0.0, 0.0, 900.0, 700.0), 25, 0);
    overlay.is_host_owned = true;
    let mut goat_app = win(
        501,
        1,
        Some("si.goat.goat2.dev"),
        Some("GOAT 2"),
        (0.0, 0.0, 400.0, 400.0),
        0,
        1,
    );
    goat_app.is_host_owned = true;
    let target_w = win(
        10,
        100,
        Some("com.apple.Notes"),
        Some("Notes"),
        (0.0, 0.0, 800.0, 600.0),
        0,
        2,
    );
    let t = target(100, 10, Some("com.apple.Notes"));

    // Explicit overlay window ID 500 is ignored; point (600, 300) outside GOAT app is Safe.
    assert_eq!(
        check_desktop_target_safe(
            &t,
            DeliveryMode::CoordinateOrForeground,
            &[overlay.clone(), goat_app.clone(), target_w.clone()],
            &[(600.0, 300.0)],
            &[500],
        ),
        DesktopTargetSafetyOutcome::Safe
    );

    // Point (100, 100) covered by GOAT app window 501 MUST still be refused `app_excluded`.
    let blocked = check_desktop_target_safe(
        &t,
        DeliveryMode::CoordinateOrForeground,
        &[overlay, goat_app, target_w],
        &[(100.0, 100.0)],
        &[500],
    );
    assert!(matches!(
        blocked,
        DesktopTargetSafetyOutcome::Unsafe(ref r) if r.code == "app_excluded"
    ));
}

#[test]
fn private_browsing_and_unreadable_browser_title_fail_closed() {
    let private_safari = win(
        77,
        700,
        Some("com.apple.Safari"),
        Some("Bank Login — Private Browsing"),
        (0.0, 0.0, 1000.0, 700.0),
        0,
        0,
    );
    let t = target(700, 77, Some("com.apple.Safari"));
    let res = check_desktop_target_safe(
        &t,
        DeliveryMode::BackgroundElement,
        &[private_safari],
        &[],
        &[],
    );
    assert!(matches!(
        res,
        DesktopTargetSafetyOutcome::Unsafe(ref r) if r.code == "private_surface"
    ));

    // Unreadable browser title without helper verification -> fails closed `window_stack_unverified`.
    let mut unreadable = win(
        78,
        700,
        Some("com.google.Chrome"),
        None,
        (0.0, 0.0, 1000.0, 700.0),
        0,
        0,
    );
    unreadable.title_readable = false;
    let t_chrome = target(700, 78, Some("com.google.Chrome"));
    let unverified = check_desktop_target_safe(
        &t_chrome,
        DeliveryMode::BackgroundElement,
        &[unreadable.clone()],
        &[],
        &[],
    );
    assert!(matches!(
        unverified,
        DesktopTargetSafetyOutcome::Unsafe(ref r) if r.code == "window_stack_unverified"
    ));

    // When TCC-granted helper verifies private titles directly, host does not false-refuse.
    let mut t_helper = t_chrome;
    t_helper.helper_verifies_private_titles = true;
    assert_eq!(
        check_desktop_target_safe(
            &t_helper,
            DeliveryMode::BackgroundElement,
            &[unreadable],
            &[],
            &[]
        ),
        DesktopTargetSafetyOutcome::Safe
    );
}

#[test]
fn composite_drag_resolves_start_midpoint_and_end_screen_points() {
    let args = json!({
        "from_x": 10.0,
        "from_y": 20.0,
        "to_x": 110.0,
        "to_y": 220.0,
        "coordinate_space": "window_points",
        "window_basis": { "x": 100.0, "y": 50.0, "w": 500.0, "h": 400.0 }
    });
    let (mode, pts) =
        resolve_screen_points_for_input("drag", args.as_object().unwrap(), None, None, None);
    assert_eq!(mode, DeliveryMode::CoordinateOrForeground);
    assert_eq!(pts, vec![(110.0, 70.0), (160.0, 170.0), (210.0, 270.0)]);
}

#[test]
fn security_prompt_layer_blocks_even_background_element_delivery() {
    let prompt = win(
        900,
        90,
        Some("com.apple.SecurityAgent"),
        Some("Authentication"),
        (100.0, 100.0, 400.0, 200.0),
        20,
        0,
    );
    let target_w = win(
        10,
        100,
        Some("com.apple.Notes"),
        Some("Notes"),
        (0.0, 0.0, 800.0, 600.0),
        0,
        1,
    );
    let t = target(100, 10, Some("com.apple.Notes"));
    let res = check_desktop_target_safe(
        &t,
        DeliveryMode::BackgroundElement,
        &[prompt, target_w],
        &[],
        &[],
    );
    assert!(matches!(
        res,
        DesktopTargetSafetyOutcome::Unsafe(ref r) if r.code == "app_excluded"
    ));
}

#[test]
fn goat_helper_overlay_pid_and_flag_are_skipped_while_main_host_window_is_blocked() {
    let mut overlay = win(
        700,
        777,
        Some("si.goat.goat2.dev.computer-use"),
        Some("GOAT Cursor Overlay"),
        (0.0, 0.0, 800.0, 600.0),
        0,
        0,
    );
    overlay.is_host_owned = true;
    overlay.is_goat_overlay = true;

    let target_w = win(
        10,
        100,
        Some("com.apple.Notes"),
        Some("Notes"),
        (0.0, 0.0, 800.0, 600.0),
        0,
        1,
    );
    let mut t = target(100, 10, Some("com.apple.Notes"));
    t.overlay_pid = Some(777);

    // Non-interactive GOAT helper overlay covering target must NOT self-block clicks or typing.
    assert_eq!(
        check_desktop_target_safe(
            &t,
            DeliveryMode::CoordinateOrForeground,
            &[overlay.clone(), target_w.clone()],
            &[(200.0, 200.0)],
            &[],
        ),
        DesktopTargetSafetyOutcome::Safe
    );
    assert_eq!(
        check_desktop_target_safe(
            &t,
            DeliveryMode::Keyboard,
            &[overlay, target_w.clone()],
            &[],
            &[],
        ),
        DesktopTargetSafetyOutcome::Safe
    );

    // Interactive main GOAT desktop app window (host-owned, NOT overlay) MUST still block clicks.
    let mut main_app = win(
        701,
        778,
        Some("si.goat.goat2"),
        Some("GOAT 2"),
        (0.0, 0.0, 800.0, 600.0),
        0,
        0,
    );
    main_app.is_host_owned = true;
    main_app.is_goat_overlay = false;
    assert!(matches!(
        check_desktop_target_safe(
            &t,
            DeliveryMode::CoordinateOrForeground,
            &[main_app, target_w],
            &[(200.0, 200.0)],
            &[],
        ),
        DesktopTargetSafetyOutcome::Unsafe(ref r) if r.code == "app_excluded"
    ));
}

#[test]
fn global_screen_coords_are_not_double_offset_and_debug_redacts_foreign_pid() {
    let args = json!({ "x": 250.0, "y": 180.0 });
    let bounds = Some(Rect {
        x: 100.0,
        y: 50.0,
        w: 500.0,
        h: 400.0,
    });
    let (mode, pts) =
        resolve_screen_points_for_input("click", args.as_object().unwrap(), None, bounds, None);
    assert_eq!(mode, DeliveryMode::CoordinateOrForeground);
    assert_eq!(
        pts,
        vec![(250.0, 180.0)],
        "global screen coordinates must NOT be double-offset by window origin"
    );

    // Screenshot pixel coordinates (Windows/Linux `snapshot_id` path) MUST scale into window bounds + origin.
    let win_shot_args = json!({ "x": 500.0, "y": 400.0, "snapshot_id": "snap-1" });
    let (shot_mode, shot_pts) = resolve_screen_points_for_input(
        "click",
        win_shot_args.as_object().unwrap(),
        None,
        bounds,
        Some((1000.0, 800.0)),
    );
    assert_eq!(shot_mode, DeliveryMode::CoordinateOrForeground);
    assert_eq!(
        shot_pts,
        vec![(350.0, 250.0)],
        "screenshot pixels (500/1000, 400/800) must map to (100 + 250, 50 + 200)"
    );

    let secret_win = win(
        88,
        54321,
        Some("com.1password.1password"),
        Some("Master Vault"),
        (0.0, 0.0, 200.0, 200.0),
        0,
        0,
    );
    let dbg = format!("{secret_win:?}");
    assert!(
        !dbg.contains("54321"),
        "Debug output leaked foreign PID: {dbg}"
    );
    assert!(
        !dbg.contains("1password"),
        "Debug output leaked bundle ID: {dbg}"
    );
    assert!(
        !dbg.contains("Master Vault"),
        "Debug output leaked title: {dbg}"
    );
}

#[test]
fn same_app_popover_and_offscreen_background_element_are_allowed() {
    let popover = win(
        11,
        100,
        Some("com.apple.Notes"),
        Some("Format Menu"),
        (0.0, 0.0, 300.0, 300.0),
        0,
        0,
    );
    let target_w = win(
        10,
        100,
        Some("com.apple.Notes"),
        Some("Notes"),
        (0.0, 0.0, 800.0, 600.0),
        0,
        1,
    );
    let t = target(100, 10, Some("com.apple.Notes"));
    assert_eq!(
        check_desktop_target_safe(
            &t,
            DeliveryMode::CoordinateOrForeground,
            &[popover, target_w],
            &[(100.0, 100.0)],
            &[],
        ),
        DesktopTargetSafetyOutcome::Safe,
        "non-private same-app popover/menu must not be blocked as a foreign occluder"
    );

    // Off-screen target window still permits BackgroundElement when no security prompt is active
    // and target PID is alive and not an unverified browser.
    let other = win(
        20,
        200,
        Some("com.apple.Finder"),
        Some("Desktop"),
        (0.0, 0.0, 500.0, 500.0),
        0,
        0,
    );
    assert_eq!(
        check_desktop_target_safe(
            &t,
            DeliveryMode::BackgroundElement,
            std::slice::from_ref(&other),
            &[],
            &[]
        ),
        DesktopTargetSafetyOutcome::Safe
    );

    // Off-screen BackgroundElement MUST still fail closed when target PID is dead/exited.
    let mut dead_target = t.clone();
    dead_target.target_pid_alive = false;
    assert!(matches!(
        check_desktop_target_safe(
            &dead_target,
            DeliveryMode::BackgroundElement,
            std::slice::from_ref(&other),
            &[],
            &[]
        ),
        DesktopTargetSafetyOutcome::Unsafe(ref r) if r.code == "target_missing"
    ));

    // Off-screen BackgroundElement MUST still fail closed for a browser when private mode is on.
    let offscreen_browser = target(100, 10, Some("com.google.Chrome"));
    assert!(matches!(
        check_desktop_target_safe(
            &offscreen_browser,
            DeliveryMode::BackgroundElement,
            &[other],
            &[],
            &[]
        ),
        DesktopTargetSafetyOutcome::Unsafe(ref r) if r.code == "window_stack_unverified"
    ));
}

#[test]
fn system_probe_delegates_live_stack_probing_to_driver() {
    assert_eq!(
        SystemLiveWindowStackProbe.snapshot(),
        WindowStackProbeResult::PlatformDriverOwned
    );
}

#[test]
fn keyboard_mode_blocks_frontmost_layer0_excluded_or_private_even_below_macos_menubar_chrome() {
    let menubar = win(
        1001,
        10,
        Some("com.apple.WindowServer"),
        Some("Menubar"),
        (0.0, 0.0, 1440.0, 24.0),
        24,
        0,
    );
    let control_center = win(
        1002,
        11,
        Some("com.apple.controlcenter"),
        Some("Control Center"),
        (1100.0, 0.0, 340.0, 24.0),
        25,
        1,
    );
    let target_w = win(
        10,
        100,
        Some("com.apple.Notes"),
        Some("Notes"),
        (0.0, 100.0, 600.0, 500.0),
        0,
        3,
    );
    let t = target(100, 10, Some("com.apple.Notes"));

    // 1. Side-by-side frontmost layer-0 1Password window MUST block Keyboard.
    let one_pw = win(
        200,
        200,
        Some("com.1password.1password"),
        Some("Vault"),
        (700.0, 100.0, 500.0, 500.0),
        0,
        2,
    );
    assert!(matches!(
        check_desktop_target_safe(
            &t,
            DeliveryMode::Keyboard,
            &[
                menubar.clone(),
                control_center.clone(),
                one_pw,
                target_w.clone()
            ],
            &[],
            &[],
        ),
        DesktopTargetSafetyOutcome::Unsafe(ref r) if r.code == "app_excluded"
    ));

    // 2. Frontmost layer-0 main GOAT desktop app window MUST block Keyboard even below Menubar.
    let mut goat_app = win(
        201,
        201,
        Some("si.goat.goat2"),
        Some("GOAT 2"),
        (0.0, 100.0, 600.0, 500.0),
        0,
        2,
    );
    goat_app.is_host_owned = true;
    assert!(matches!(
        check_desktop_target_safe(
            &t,
            DeliveryMode::Keyboard,
            &[
                menubar.clone(),
                control_center.clone(),
                goat_app,
                target_w.clone()
            ],
            &[],
            &[],
        ),
        DesktopTargetSafetyOutcome::Unsafe(ref r) if r.code == "app_excluded"
    ));

    // 3. Side-by-side frontmost layer-0 Safari Private Browsing window MUST block Keyboard.
    let safari_priv = win(
        202,
        202,
        Some("com.apple.Safari"),
        Some("Bank — Private Browsing"),
        (700.0, 100.0, 500.0, 500.0),
        0,
        2,
    );
    assert!(matches!(
        check_desktop_target_safe(
            &t,
            DeliveryMode::Keyboard,
            &[menubar, control_center, safari_priv, target_w],
            &[],
            &[],
        ),
        DesktopTargetSafetyOutcome::Unsafe(ref r) if r.code == "private_surface"
    ));
}

#[test]
fn delivery_mode_foreground_resolves_to_coordinate_or_foreground_delivery_mode() {
    let bounds = Some(Rect {
        x: 100.0,
        y: 50.0,
        w: 400.0,
        h: 300.0,
    });
    for tool in [
        "click",
        "right_click",
        "drag",
        "scroll",
        "type_text",
        "press_key",
    ] {
        let fg_args = json!({ "element_token": "tok-1", "delivery_mode": "foreground" });
        let (mode, pts) =
            resolve_screen_points_for_input(tool, fg_args.as_object().unwrap(), None, bounds, None);
        assert_eq!(
            mode,
            DeliveryMode::CoordinateOrForeground,
            "{tool} with delivery_mode=foreground must enforce CoordinateOrForeground occlusion checks"
        );
        if tool != "drag" {
            assert_eq!(
                pts,
                vec![(300.0, 200.0)],
                "{tool} should verify window center"
            );
        }

        let bg_args = json!({ "element_token": "tok-1", "delivery_mode": "background" });
        let (bg_mode, _) =
            resolve_screen_points_for_input(tool, bg_args.as_object().unwrap(), None, bounds, None);
        let expected_bg = if matches!(tool, "type_text" | "press_key") {
            DeliveryMode::Keyboard
        } else {
            DeliveryMode::BackgroundElement
        };
        assert_eq!(
            bg_mode, expected_bg,
            "{tool} with delivery_mode=background must preserve non-foreground mode"
        );
    }
}

#[test]
fn coverage_counts_overlaps_once_and_ignores_unusable_windows() {
    let r = |x: f64, y: f64, w: f64, h: f64| Rect { x, y, w, h };
    let target = r(0.0, 0.0, 100.0, 100.0);
    let share = |covering: &[Rect]| target_occlusion_coverage(target, covering);
    assert_eq!(share(&[]), 0.0);
    assert_eq!(share(&[r(-10.0, -10.0, 200.0, 200.0)]), 1.0);
    assert_eq!(
        share(&[r(0.0, 0.0, 50.0, 100.0), r(50.0, 0.0, 50.0, 100.0)]),
        1.0
    );
    assert!((share(&[r(0.0, 0.0, 60.0, 100.0), r(40.0, 0.0, 20.0, 100.0)]) - 0.6).abs() < 1e-9);
    assert!((share(&[r(0.0, 0.0, 50.0, 50.0), r(25.0, 25.0, 50.0, 50.0)]) - 0.4375).abs() < 1e-9);
    assert!(share(&[r(0.0, 0.0, 100.0, 99.0)]) < FULLY_COVERED);
    assert_eq!(
        share(&[
            r(200.0, 0.0, 50.0, 50.0),
            r(0.0, 0.0, f64::NAN, 10.0),
            r(0.0, 0.0, -5.0, 10.0)
        ]),
        0.0
    );
    assert_eq!(
        target_occlusion_coverage(r(0.0, 0.0, 0.0, 10.0), &[target]),
        0.0
    );
}
