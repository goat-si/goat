//! Tests of the resident `- Images` and `- Antigravity` rules ([super::image_rules]).

use goat2_contracts::{MediaCapabilitiesResponse, MediaKind, MediaModelCapability, MediaOperation};

use super::*;

/// Most bytes both rules may add to a session with every provider ready.
const IMAGE_RULES_MAX_BYTES: usize = 480;

fn model(
    provider: &str,
    model_id: &str,
    configured: bool,
    transparent: bool,
) -> MediaModelCapability {
    MediaModelCapability {
        provider: provider.into(),
        model_id: model_id.into(),
        display_name: model_id.into(),
        kind: MediaKind::Image,
        operations: vec![MediaOperation::GenerateImage, MediaOperation::EditImage],
        configured,
        route_kind: None,
        route_detail: None,
        required_secret_name: None,
        max_reference_images: 16,
        supports_transparent_background: transparent,
        supports_mask: false,
        supports_svg: false,
        supports_first_frame: false,
        supports_last_frame: false,
        max_keyframes: 0,
        supports_audio: false,
        supports_video_edit: false,
        supports_video_extend: false,
        aspect_ratios: Vec::new(),
        resolutions: Vec::new(),
        durations_seconds: Vec::new(),
        r2v_max_resolution: None,
        output_formats: Vec::new(),
        qualities: Vec::new(),
        output_sizes: Vec::new(),
        output_sizes_approximate: false,
    }
}

fn images(models: Vec<MediaModelCapability>) -> Option<ImageTools> {
    ImageTools::from_capabilities(&MediaCapabilitiesResponse {
        models,
        providers: Vec::new(),
    })
}

fn openai_and_codex() -> Option<ImageTools> {
    images(vec![
        model("google", "gemini-nano-banana-3", false, true),
        model("openai", "gpt-image-2.6-sunburst", true, true),
        model("openai", "gpt-image-2.6-flare", true, true),
        model("codex_cli", "codex-cli-image", true, true),
    ])
}

fn session(harness: &str, images: Option<ImageTools>) -> String {
    let ctx = SessionInstructionsContext {
        has_goat_tools: true,
        harness: harness.into(),
        images,
        ..Default::default()
    };
    compose_with_cells(&ctx, |_| true, None)
}

/// The one line of `text` that starts with `lead`.
fn line<'a>(text: &'a str, lead: &str) -> &'a str {
    let lines: Vec<&str> = text.lines().filter(|l| l.starts_with(lead)).collect();
    assert_eq!(lines.len(), 1, "one `{lead}` line in: {text}");
    lines[0]
}

#[test]
fn a_ready_route_is_named_with_its_capabilities() {
    let text = session("Codex", openai_and_codex());
    let rule = line(&text, "- Images");
    for needle in [
        "when asked",
        "`media.generate_image`",
        "`media.edit_image`",
        "openai:gpt-image-2.6-sunburst",
        "also codex_cli",
        "`transparentBackground`",
        "`referenceImages`",
        "`outputPath`",
    ] {
        assert!(rule.contains(needle), "`{needle}` missing: {rule}");
    }
    // One model per provider, and no provider that is not configured.
    assert!(
        !rule.contains("flare") && !rule.contains("google"),
        "{rule}"
    );
}

#[test]
fn nothing_is_said_without_a_ready_route_or_the_tools() {
    assert_eq!(images(Vec::new()), None);
    let off = images(vec![model("openai", "gpt-image-2.6-sunburst", false, true)]);
    assert_eq!(off, None);
    let mut video = model("xai", "grok-imagine-video-1.5", true, false);
    video.kind = MediaKind::Video;
    video.operations = vec![MediaOperation::GenerateVideo];
    assert_eq!(images(vec![video]), None);

    let silent = |text: &str| !text.contains("- Images") && !text.contains("image-generator");
    assert!(silent(&session("Antigravity", None)));
    let ctx = SessionInstructionsContext {
        has_goat_tools: false,
        harness: "Antigravity".into(),
        images: openai_and_codex(),
        ..Default::default()
    };
    assert!(silent(&compose_with_cells(&ctx, |_| true, None)));
    let ctx = SessionInstructionsContext {
        has_goat_tools: true,
        ..ctx
    };
    assert!(silent(&compose_with_cells(
        &ctx,
        |p| !p.starts_with("media."),
        None
    )));
}

#[test]
fn only_antigravity_is_told_to_prefer_goat_over_its_image_generator() {
    let text = session("Antigravity", openai_and_codex());
    line(&text, "- Images");
    let rule = line(&text, "- Antigravity");
    for needle in [
        "`image-generator`",
        "transparent PNGs",
        "reference-image edits",
        "workspace path",
    ] {
        assert!(rule.contains(needle), "`{needle}` missing: {rule}");
    }
    for harness in ["Codex", "Claude Code", "Grok", "Cursor", "OpenCode"] {
        let text = session(harness, openai_and_codex());
        assert!(!text.contains("image-generator"), "{harness}: {text}");
        assert!(!text.contains("Antigravity"), "{harness}: {text}");
    }
}

#[test]
fn a_capability_no_ready_route_has_is_not_claimed() {
    let mut only_agy = model("antigravity_cli", "antigravity-cli-image", true, false);
    let text = session("Antigravity", images(vec![only_agy.clone()]));
    assert!(line(&text, "- Images").contains("antigravity_cli:antigravity-cli-image"));
    assert!(!text.contains("transparentBackground"), "{text}");
    assert!(!text.contains("transparent PNGs"), "{text}");
    assert!(text.contains("reference-image edits"), "{text}");

    only_agy.operations = vec![MediaOperation::GenerateImage];
    let text = session("Antigravity", images(vec![only_agy]));
    line(&text, "- Images");
    assert!(!text.contains("media.edit_image"), "{text}");
    assert!(!text.contains("reference-image edits"), "{text}");
}

#[test]
fn the_rules_stay_short_with_every_provider_ready() {
    let every = images(vec![
        model("google", "gemini-nano-banana-3", true, true),
        model("openai", "gpt-image-2.6-sunburst", true, true),
        model("xai", "grok-imagine-image-2.0", true, false),
        model("codex_cli", "codex-cli-image", true, true),
        model("antigravity_cli", "antigravity-cli-image", true, false),
        model("grok_cli", "grok-cli-image", true, false),
    ]);
    let added = session("Antigravity", every.clone()).len() - session("Antigravity", None).len();
    assert!(added > 0 && added <= IMAGE_RULES_MAX_BYTES, "{added} B");
    let routes = every.expect("ready routes").routes;
    let order: Vec<&str> = routes
        .iter()
        .map(|(provider, _)| provider.as_str())
        .collect();
    assert_eq!(
        order,
        [
            "google",
            "openai",
            "xai",
            "codex_cli",
            "antigravity_cli",
            "grok_cli"
        ]
    );
}
