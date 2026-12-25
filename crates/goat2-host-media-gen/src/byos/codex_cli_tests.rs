//! Codex CLI output sizes: the capability publishes approximate target sizes and the prompt asks
//! for the chosen ratio with its orientation and target pixels. No subprocess, no generation.

use goat2_contracts::{
    MediaCliAuthState, MediaGenerateImageArgs, MediaProviderChoice, RuntimeMode,
};

use super::*;
use crate::byos::probe::LiveRoutesSnapshot;
use crate::provider_prefs::MediaProviderPrefs;
use crate::save_path::SavePathPolicy;
use crate::validate::validate_generate_image_live;

/// A validated `codex_cli` request, built through validation with Codex signed in.
fn codex_request(aspect_ratio: Option<&str>) -> ValidatedImageRequest {
    let args = MediaGenerateImageArgs {
        prompt: "a lighthouse at dusk".into(),
        provider: Some(MediaProviderChoice::CodexCli),
        model: None,
        reference_images: Vec::new(),
        aspect_ratio: aspect_ratio.map(str::to_owned),
        resolution: None,
        quality: None,
        transparent_background: None,
        output_format: None,
        output_path: None,
        client_request_id: None,
    };
    let policy = SavePathPolicy {
        workspace_root: None,
        data_dir: None,
        runtime_mode: RuntimeMode::FullAccess,
        is_plan_mode: false,
        is_phone_caller: false,
        fenced: None,
    };
    let live = LiveRoutesSnapshot {
        codex_cli: MediaCliAuthState::SignedIn,
        ..LiveRoutesSnapshot::default()
    };
    let req = validate_generate_image_live(
        &args,
        &policy,
        |_| false,
        &live,
        &MediaProviderPrefs::default(),
    )
    .expect("codex_cli request validates");
    assert_eq!(req.provider, CODEX_CLI_PROVIDER);
    req
}

fn prompt_for(aspect_ratio: Option<&str>) -> String {
    build_codex_prompt(&codex_request(aspect_ratio), &[])
}

fn assert_size_line(ratio: &str, orientation: &str, size: &str, ruled_out: &str) {
    let prompt = prompt_for(Some(ratio));
    let line = prompt
        .lines()
        .find(|l| l.starts_with("Output size:"))
        .unwrap_or_else(|| panic!("no size line for {ratio}: {prompt}"));
    let orientation_at = line
        .find(orientation)
        .unwrap_or_else(|| panic!("orientation '{orientation}' missing: {line}"));
    let ratio_at = line
        .find(&format!("aspect ratio {ratio},"))
        .unwrap_or_else(|| panic!("ratio '{ratio}' missing: {line}"));
    let size_at = line
        .find(&format!("{size} pixels"))
        .unwrap_or_else(|| panic!("size '{size}' missing: {line}"));
    assert!(
        orientation_at < ratio_at && ratio_at < size_at,
        "orientation, ratio and size must come in that order: {line}"
    );
    assert!(
        line.contains(ruled_out),
        "wrong orientation not ruled out: {line}"
    );
    assert!(
        !prompt.contains("Requested aspect ratio"),
        "old line still sent: {prompt}"
    );
}

#[test]
fn codex_cli_prompt_square_1_1() {
    assert_size_line(
        "1:1",
        "square",
        "1024x1024",
        "Do not produce a portrait or landscape image.",
    );
}

#[test]
fn codex_cli_prompt_landscape_3_2() {
    assert_size_line(
        "3:2",
        "wide landscape",
        "1536x1024",
        "Do not produce a portrait or square image.",
    );
}

#[test]
fn codex_cli_prompt_portrait_2_3() {
    assert_size_line(
        "2:3",
        "tall portrait",
        "1024x1536",
        "Do not produce a landscape or square image.",
    );
}

#[test]
fn codex_cli_prompt_landscape_4_3() {
    assert_size_line(
        "4:3",
        "wide landscape",
        "1360x1024",
        "Do not produce a portrait or square image.",
    );
}

#[test]
fn codex_cli_prompt_portrait_3_4() {
    assert_size_line(
        "3:4",
        "tall portrait",
        "1024x1360",
        "Do not produce a landscape or square image.",
    );
}

#[test]
fn codex_cli_prompt_landscape_16_9() {
    assert_size_line(
        "16:9",
        "wide landscape",
        "1824x1024",
        "Do not produce a portrait or square image.",
    );
}

#[test]
fn codex_cli_prompt_portrait_9_16() {
    assert_size_line(
        "9:16",
        "tall portrait",
        "1024x1824",
        "Do not produce a landscape or square image.",
    );
}

#[test]
fn codex_cli_prompt_without_ratio_has_no_size_instruction() {
    let prompt = prompt_for(None);
    let lower = prompt.to_ascii_lowercase();
    for needle in [
        "output size",
        "aspect ratio",
        "pixels",
        "portrait",
        "landscape",
        "square",
        "1024",
    ] {
        assert!(
            !lower.contains(needle),
            "unexpected '{needle}' in: {prompt}"
        );
    }
    assert!(prompt.ends_with("Image prompt:\na lighthouse at dusk"));
}

#[test]
fn codex_cli_capability_publishes_approximate_output_sizes() {
    let cap = capability(true);
    assert!(cap.output_sizes_approximate);
    let rows: Vec<(&str, Option<&str>, u32, u32)> = cap
        .output_sizes
        .iter()
        .map(|s| {
            (
                s.aspect_ratio.as_str(),
                s.resolution.as_deref(),
                s.width,
                s.height,
            )
        })
        .collect();
    assert_eq!(
        rows,
        vec![
            ("1:1", None, 1024, 1024),
            ("3:2", None, 1536, 1024),
            ("2:3", None, 1024, 1536),
            ("4:3", None, 1360, 1024),
            ("3:4", None, 1024, 1360),
            ("16:9", None, 1824, 1024),
            ("9:16", None, 1024, 1824),
        ]
    );
    assert_eq!(
        cap.aspect_ratios,
        ["1:1", "3:2", "2:3", "4:3", "3:4", "16:9", "9:16"]
    );
    assert!(cap.resolutions.is_empty());
    assert!(cap.output_formats.is_empty());
    assert!(cap.qualities.is_empty());
    for (ratio, _, w, h) in &rows {
        assert_eq!(codex_target_size(ratio), Some((*w, *h)));
    }
    assert_eq!(codex_target_size("21:9"), None);
}

#[test]
fn codex_ignores_resolution_so_it_is_neither_sent_nor_recorded() {
    let args = MediaGenerateImageArgs {
        prompt: "a lighthouse at dusk".into(),
        provider: Some(MediaProviderChoice::CodexCli),
        model: None,
        reference_images: Vec::new(),
        aspect_ratio: Some("16:9".into()),
        resolution: Some("4K".into()),
        quality: None,
        transparent_background: None,
        output_format: Some("jpeg".into()),
        output_path: None,
        client_request_id: None,
    };
    let policy = SavePathPolicy {
        workspace_root: None,
        data_dir: None,
        runtime_mode: RuntimeMode::FullAccess,
        is_plan_mode: false,
        is_phone_caller: false,
        fenced: None,
    };
    let live = LiveRoutesSnapshot {
        codex_cli: MediaCliAuthState::SignedIn,
        ..LiveRoutesSnapshot::default()
    };
    let req = validate_generate_image_live(
        &args,
        &policy,
        |_| false,
        &live,
        &MediaProviderPrefs::default(),
    )
    .unwrap();
    assert_eq!(req.resolution, None);
    // An output format agents always sent stays accepted on a route without a format choice.
    assert_eq!(req.output_format, "jpeg");
    assert_eq!(req.aspect_ratio.as_deref(), Some("16:9"));
}
