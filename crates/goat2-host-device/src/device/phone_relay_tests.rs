//! Unit tests of the owner-side phone relay ([super]).
use super::*;

const PLAIN: &str = "  Window #3 Window{a1 u0 com.example/.Main}:\n    mAttrs={(0,0)(fillxfill) ty=BASE_APPLICATION fmt=TRANSLUCENT\n      fl=LAYOUT_IN_SCREEN LAYOUT_INSET_DECOR SPLIT_TOUCH HARDWARE_ACCELERATED\n      pfl=FORCE_DRAW_STATUS_BAR_BACKGROUND}\n";

#[test]
fn android_windows_read_every_record_and_fail_closed() {
    let plain = android_windows(PLAIN).unwrap();
    assert!(!plain.secure);
    assert_eq!(plain.windows.len(), 1);
    // A secure overlay that is not focused still counts.
    let overlay = format!(
        "{PLAIN}  Window #4 Window{{b2 u0 com.bank/.Pin}}:\n    fl=LAYOUT_IN_SCREEN SECURE HARDWARE_ACCELERATED pfl=0x0\n"
    );
    assert!(android_windows(&overlay).unwrap().secure);
    let hex = |fl: &str| format!("  Window #0 Window{{c3 u0 x}}:\n    fl=#{fl} pfl=0x0\n");
    assert!(android_windows(&hex("81812100")).unwrap().secure);
    assert!(!android_windows(&hex("81810100")).unwrap().secure);
    // Unknown: nothing listed, a record without flags, only `pfl=`, unknown flag forms.
    assert_eq!(android_windows(""), None);
    assert_eq!(android_windows("error: device offline"), None);
    assert_eq!(
        android_windows("  Window #1 Window{d4 u0 x}:\n    pfl=SECURE\n"),
        None
    );
    assert_eq!(
        android_windows(&format!(
            "{PLAIN}  Window #5 Window{{e5 u0 y}}:\n    ty=TOAST\n"
        )),
        None
    );
    assert_eq!(
        android_windows("  Window #1 Window{d4 u0 x}:\n    fl=layout_in_screen\n"),
        None
    );
    assert_eq!(
        android_windows("  Window #1 Window{d4 u0 x}:\n    fl=#zz\n"),
        None
    );
    // Flags before any window header belong to no record.
    assert_eq!(android_windows("    fl=LAYOUT_IN_SCREEN\n"), None);
    // A secure token in another field is not a flag.
    assert!(
        !android_windows("  Window #1 Window{d4 u0 x}:\n    fl=LAYOUT_IN_SCREEN pfl=SECURE\n")
            .unwrap()
            .secure
    );
}

fn text(m: &Message) -> String {
    match m {
        Message::Text(t) => t.to_string(),
        Message::Binary(b) => format!("bin:{:02x}:{}", b[0], String::from_utf8_lossy(&b[1..])),
        _ => String::new(),
    }
}

#[test]
fn hub_messages_match_the_web_client_protocols() {
    let portrait = IosScreen::PORTRAIT;
    let escape = PhoneRelayInput::PressKey {
        key: "Escape".into(),
    };
    let (ios, _) = hub_messages(DevicePlatform::Ios, &escape, portrait).unwrap();
    assert_eq!(
        ios.iter().map(text).collect::<Vec<_>>(),
        [
            r#"bin:06:{"type":"down","usage":41}"#,
            r#"bin:06:{"type":"up","usage":41}"#
        ]
    );
    let (android, _) = hub_messages(DevicePlatform::Android, &escape, portrait).unwrap();
    assert_eq!(text(&android[0]), r#"{"type":"back"}"#);
    let upper = PhoneRelayInput::PressKey { key: "A".into() };
    let (shifted, _) = hub_messages(DevicePlatform::Ios, &upper, portrait).unwrap();
    assert_eq!(shifted.len(), 4, "Shift down, A down, A up, Shift up");
    assert!(text(&shifted[0]).contains("225"));
    let back = PhoneRelayInput::Button {
        name: PhoneRelayButton::Back,
    };
    assert!(hub_messages(DevicePlatform::Ios, &back, portrait).is_err());
    let (release, _) =
        hub_messages(DevicePlatform::Ios, &PhoneRelayInput::ReleaseHid, portrait).unwrap();
    assert!(release.is_empty(), "nothing is held between relayed inputs");
    let unknown = PhoneRelayInput::PressKey { key: "F13".into() };
    assert!(hub_messages(DevicePlatform::Ios, &unknown, portrait).is_err());
}

#[test]
fn rotated_simulator_touches_are_remapped_like_the_web_client() {
    let tap = PhoneRelayInput::Tap { x: 5000, y: 2500 };
    let at = |orientation: &str| {
        let (screen, unavailable) = IosScreen::parse(
            format!(r#"{{"width":390,"height":844,"orientation":"{orientation}"}}"#).as_bytes(),
        )
        .unwrap();
        assert!(!unavailable);
        let (messages, _) = hub_messages(DevicePlatform::Ios, &tap, screen).unwrap();
        text(&messages[0])
    };
    assert_eq!(
        at("portrait"),
        r#"bin:03:{"type":"begin","x":0.5,"y":0.25}"#
    );
    assert_eq!(
        at("landscape_left"),
        r#"bin:03:{"type":"begin","x":0.25,"y":0.5}"#
    );
    assert_eq!(
        at("landscape_right"),
        r#"bin:03:{"type":"begin","x":0.75,"y":0.5}"#
    );
    assert_eq!(
        at("portrait_upside_down"),
        r#"bin:03:{"type":"begin","x":0.5,"y":0.75}"#
    );
    // A landscape framebuffer is already in picture space.
    let (wide, _) =
        IosScreen::parse(br#"{"width":844,"height":390,"orientation":"landscape_left"}"#).unwrap();
    let (messages, _) = hub_messages(DevicePlatform::Ios, &tap, wide).unwrap();
    assert_eq!(
        text(&messages[0]),
        r#"bin:03:{"type":"begin","x":0.5,"y":0.25}"#
    );
    let (_, unavailable) = IosScreen::parse(
        br#"{"width":390,"height":844,"orientation":"portrait","inputUnavailable":true}"#,
    )
    .unwrap();
    assert!(unavailable);
    assert!(IosScreen::parse(br#"{"width":390,"height":844,"orientation":"sideways"}"#).is_none());
}

#[test]
fn reencode_keeps_pixels_only_and_refuses_unreadable_pictures() {
    let png = crate::device::test_support::real_png(12, 24, "secret-in-metadata");
    let image = reencode_frame(&png).unwrap();
    assert_eq!((image.width, image.height), (12, 24));
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(&image.data_base64)
        .unwrap();
    assert_eq!(&bytes[..2], &[0xFF, 0xD8]);
    assert!(!bytes.windows(6).any(|w| w == b"secret"));
    // A header-only PNG (no pixel data) and plain text never become a frame.
    assert!(reencode_frame(&crate::device::test_support::fake_png(10, 10)).is_err());
    assert!(reencode_frame(b"Device is locked").is_err());
}

#[test]
fn releases_are_the_lifts_and_key_ups_of_every_hub_protocol() {
    // A shifted capital on the iOS Simulator: shift down, key down, key up, shift up.
    let input = PhoneRelayInput::PressKey { key: "A".into() };
    let (ios, _) = hub_messages(DevicePlatform::Ios, &input, IosScreen::PORTRAIT).unwrap();
    let released: Vec<bool> = ios.iter().map(is_release).collect();
    assert_eq!(released, vec![false, false, true, true], "{ios:?}");
    let tap = PhoneRelayInput::Tap { x: 10, y: 10 };
    for platform in [DevicePlatform::Ios, DevicePlatform::Android] {
        let (messages, _) = hub_messages(platform, &tap, IosScreen::PORTRAIT).unwrap();
        assert!(!is_release(messages.first().unwrap()), "{messages:?}");
        assert!(is_release(messages.last().unwrap()), "{messages:?}");
    }
}

async fn secure_android() -> (
    Arc<DeviceService>,
    Arc<super::super::test_support::FakeDeviceHost>,
    tempfile::TempDir,
) {
    use super::super::test_support::{
        FakeDeviceHost, FakeHubDevice, enable_device_support, real_png,
    };
    let fake = FakeDeviceHost::with_android(vec![
        FakeHubDevice::android("emulator-5554", "Pixel").booted(),
    ]);
    let dir = tempfile::tempdir().unwrap();
    let service =
        DeviceService::with_host(dir.path().to_path_buf(), "ui-token".into(), fake.clone());
    enable_device_support(&service, false).await;
    service.set_android_adb_probe_for_test(Arc::new(|_, read| match read {
        AndroidRead::Windows => Some(PLAIN.replace("SPLIT_TOUCH", "FLAG_SECURE").into_bytes()),
        AndroidRead::Screencap => Some(real_png(40, 80, "")),
        AndroidRead::HardwareSerial => None,
    }));
    (service, fake, dir)
}

#[tokio::test]
async fn secure_android_frame_keeps_os_pixels_and_reports_secure_status() {
    let (service, _fake, _dir) = secure_android().await;
    let reply = service
        .relay_phone_frame(None, "emulator-5554")
        .await
        .unwrap();
    assert!(reply.secure_screen);
    assert_eq!(reply.reason.as_deref(), Some("secure_screen_active"));
    let frame = reply.frame.expect("owner receives the OS capture");
    assert_eq!((frame.width, frame.height), (40, 80));
    service.shutdown_all().await;
}

#[tokio::test]
async fn secure_android_input_reaches_the_hub() {
    let (service, fake, _dir) = secure_android().await;
    let tap = PhoneRelayInput::Tap { x: 5000, y: 5000 };
    let reply = service
        .relay_phone_input(None, "emulator-5554", &tap)
        .await
        .unwrap();
    assert_eq!(reply["accepted"], true);
    assert_eq!(fake.hub().log().ws_inputs.len(), 2);
    service.shutdown_all().await;
}
