//! Live check of the OpenCode 2 probe and text generation against a real 2.x `opencode`
//! (ignored by default; the generation needs network).
//!
//! `GOAT2_OPENCODE2_LIVE_BINARY=<path to a 2.x opencode> [GOAT2_OPENCODE2_LIVE_MODEL=<provider/model>]
//! cargo test -p goat2-engine-opencode --test live_opencode2_io -- --ignored --nocapture`.
//! Without a model the first `opencode/` model the probe lists is used. OpenCode keeps its data in
//! scratch XDG folders the test makes and removes, never the person's own.

use std::{collections::BTreeMap, path::PathBuf, time::Duration};

use goat2_contracts::{ProviderInstanceId, ServerProviderState};
use goat2_engine_api::{
    EngineFactory, LaunchSpec, ProbeOptions, ProbeUsageUpdate, ProviderTarget,
    TextGenerationRequest,
};
use goat2_engine_opencode::OpencodeFactory;
use serde_json::json;

fn scratch_launch(binary: PathBuf, root: &std::path::Path) -> LaunchSpec {
    let mut env = BTreeMap::new();
    for (name, folder) in [
        ("XDG_DATA_HOME", "data"),
        ("XDG_CONFIG_HOME", "config"),
        ("XDG_STATE_HOME", "state"),
        ("XDG_CACHE_HOME", "cache"),
    ] {
        let path = root.join(folder);
        std::fs::create_dir_all(&path).unwrap();
        env.insert(name.to_owned(), path.to_string_lossy().into_owned());
    }
    LaunchSpec {
        binary: Some(binary),
        args: Vec::new(),
        env,
    }
}

fn scratch_texts() -> usize {
    std::fs::read_dir(std::env::temp_dir())
        .map(|entries| {
            entries
                .flatten()
                .filter(|entry| {
                    entry
                        .file_name()
                        .to_string_lossy()
                        .starts_with("goat2-opencode2-text-")
                })
                .count()
        })
        .unwrap_or_default()
}

#[tokio::test]
#[ignore = "needs a real 2.x opencode in GOAT2_OPENCODE2_LIVE_BINARY and network"]
async fn live_v2_probe_and_text_generation() {
    let binary = PathBuf::from(
        std::env::var("GOAT2_OPENCODE2_LIVE_BINARY").expect("GOAT2_OPENCODE2_LIVE_BINARY"),
    );
    let scratch = tempfile::tempdir().unwrap();
    let workspace = scratch.path().join("ws");
    std::fs::create_dir_all(&workspace).unwrap();
    let target = ProviderTarget {
        instance_id: ProviderInstanceId::from("opencode"),
        launch: Some(scratch_launch(binary, scratch.path())),
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    };
    let factory = OpencodeFactory::new();

    let outcome = factory
        .probe_instance_full(&target, &ProbeOptions::default())
        .await
        .expect("probe");
    let probe = &outcome.probe;
    println!(
        "probe: installed={} version={:?} status={:?} models={} message={:?} usage={:?}",
        probe.installed,
        probe.version,
        probe.status,
        probe.models.len(),
        probe.message,
        match &outcome.usage {
            ProbeUsageUpdate::Snapshot(usage) => format!("{} windows", usage.windows.len()),
            ProbeUsageUpdate::Clear => "clear".to_owned(),
            ProbeUsageUpdate::Unchanged => "unchanged".to_owned(),
        },
    );
    assert!(probe.installed);
    assert!(
        probe
            .version
            .as_deref()
            .is_some_and(|version| version.starts_with('2')),
        "a 2.x server: {:?}",
        probe.version
    );
    assert!(matches!(
        probe.status,
        ServerProviderState::Ready | ServerProviderState::Warning
    ));

    let model = std::env::var("GOAT2_OPENCODE2_LIVE_MODEL")
        .ok()
        .or_else(|| {
            probe
                .models
                .iter()
                .map(|model| model.slug.to_string())
                .find(|slug| slug.starts_with("opencode/"))
        });
    let Some(model) = model else {
        panic!("no model to generate with: set GOAT2_OPENCODE2_LIVE_MODEL");
    };
    println!("model: {model}");
    let before = scratch_texts();
    let answer = factory
        .generate_text(
            &target,
            TextGenerationRequest {
                thread_id: None,
                model,
                reasoning_effort: None,
                prompt: "Answer with only this JSON object and nothing else: {\"word\": \"pong\"}"
                    .into(),
                output_schema: json!({
                    "type": "object",
                    "properties": {"word": {"type": "string"}},
                    "required": ["word"],
                    "additionalProperties": false,
                }),
                cwd: workspace.clone(),
                timeout: Duration::from_secs(120),
            },
        )
        .await;
    println!("generate_text: {answer:?}");
    let answer = answer.expect("generate_text");
    assert_eq!(
        answer["word"].as_str().map(str::to_lowercase).as_deref(),
        Some("pong")
    );
    assert_eq!(
        scratch_texts(),
        before,
        "the private scratch folder is removed"
    );
}
