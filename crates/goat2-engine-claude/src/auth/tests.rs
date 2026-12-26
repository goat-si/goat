#[cfg(unix)]
#[test]
fn the_capture_script_keeps_the_page_it_is_given_and_goes_with_its_flow() {
    let capture = super::Capture::new().expect("a capture script");
    let page = "https://claude.com/cai/oauth/authorize?code=true&redirect_uri=http%3A%2F%2Flocalhost%3A1%2Fcallback&state=s";
    let status = std::process::Command::new(&capture.browser)
        .arg(page)
        .status()
        .unwrap();
    assert!(status.success());
    assert_eq!(capture.url().as_deref(), Some(page));
    let dir = capture.dir.path().to_path_buf();
    drop(capture);
    assert!(!dir.exists(), "the folder goes with the flow");
}

#[test]
fn only_claude_and_anthropic_https_pages_are_offered() {
    use super::{line_sign_in_url, valid_sign_in_url};
    for good in [
        "https://claude.com/cai/oauth/authorize?code=true&x=%2F",
        "https://claude.ai/oauth/authorize?a=1",
        "https://console.anthropic.com/oauth/authorize",
        "https://platform.claude.com/oauth/code/callback",
    ] {
        assert!(valid_sign_in_url(good), "{good}");
    }
    for bad in [
        "http://claude.com/oauth",
        "https://user:pw@claude.com/oauth",
        "https://claude.com@evil.test/oauth",
        "https://claude.com:8443/oauth",
        "https://evilclaude.com/oauth",
        "https://claude.com.evil.test/oauth",
        "https://claude.example.test/oauth",
        "https://claude.com/a b",
        "https://claude.com/\"x",
        "https://claude.com/x\u{7f}",
        "https:///oauth",
    ] {
        assert!(!valid_sign_in_url(bad), "{bad}");
    }
    let long = format!(
        "https://claude.com/{}",
        "a".repeat(super::MAX_SIGN_IN_URL_BYTES)
    );
    assert!(!valid_sign_in_url(&long));
    let osc8 = "visit: \x1b]8;;https://claude.com/cai/oauth/authorize?a=1\x07https://claude.com/cai/oauth/authorize?a=1\x1b]8;;\x07\r";
    assert_eq!(
        line_sign_in_url(osc8).as_deref(),
        Some("https://claude.com/cai/oauth/authorize?a=1")
    );
    assert_eq!(
        line_sign_in_url("see https://claude.com/x."),
        Some("https://claude.com/x".into())
    );
    assert_eq!(line_sign_in_url("docs at https://example.com/claude"), None);
}

#[test]
fn output_is_measured_in_utf16_units_like_v1() {
    let mut transcript = String::new();
    assert_eq!(super::append_output(&mut transcript, "a😀"), 3);
    let filler = "x".repeat(super::TRANSCRIPT_CHARS - 1);
    assert_eq!(
        super::append_output(&mut transcript, &filler),
        filler.len() as u64
    );
    // 3 + 16,383 units: the oldest whole characters go until 16,384 units remain.
    assert_eq!(
        transcript.encode_utf16().count(),
        super::TRANSCRIPT_CHARS - 1
    );
    assert!(transcript.starts_with('x'));
    let mut emoji = "😀".repeat(super::TRANSCRIPT_CHARS / 2);
    emoji.push('z');
    super::append_output(&mut transcript, &emoji);
    assert!(transcript.encode_utf16().count() <= super::TRANSCRIPT_CHARS);
    assert!(transcript.ends_with('z'));
    assert!(!transcript.starts_with('\u{FFFD}'), "no character is split");
}
