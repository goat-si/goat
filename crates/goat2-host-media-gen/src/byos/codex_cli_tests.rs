use goat2_contracts::{
    MediaCliAuthState, MediaGenerateImageArgs, MediaProviderChoice, RuntimeMode,
};

use crate::byos::probe::LiveRoutesSnapshot;
use crate::provider_prefs::MediaProviderPrefs;
use crate::save_path::SavePathPolicy;
use crate::validate::validate_generate_image_live;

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
