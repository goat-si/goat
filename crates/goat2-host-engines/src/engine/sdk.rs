//! SDK and RPC engines (lane P2-S, `goat2-engine-sdk`): Cursor, OpenCode and Muse run behind one
//! `apps/engine-helper` Node process per thread; Pi and OmO are driven from Rust over
//! `--mode rpc`. The host supplies what the drivers cannot see: where an attachment's saved file
//! is (the same rule as Codex) and where the Pi extension file lives under the data dir.
//! `GOAT2_OPENCODE_NATIVE=1` moves OpenCode off the helper onto `goat2-engine-opencode`.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use goat2_contracts::{ChatAttachment, EngineDriver, ThreadId};
use goat2_engine_sdk::helper::AttachmentResolver;
use goat2_engine_sdk::{HelperFactory, HelperLaunch, PiFactory};

use crate::engine::EngineFactory;

/// The SDK engines, keyed by driver kind (v1 ProviderDriverKind slug) for the host's factory
/// registry. Pi and OmO are always registered: their CLIs come from PATH and the provider check
/// reports when one is missing. Cursor, OpenCode and Muse need the helper, so they are registered
/// only when `helper` is set (the Dev app sets GOAT2_ENGINE_HELPER_ENTRY / _NODE / _RUN_AS_NODE;
/// see [HelperLaunch::from_env]).
pub fn sdk_factories(
    data_dir: &Path,
    helper: Option<HelperLaunch>,
) -> BTreeMap<String, Arc<dyn EngineFactory>> {
    sdk_factories_with(data_dir, helper, goat2_engine_opencode::native_switch_on())
}

/// [sdk_factories] with the OpenCode switch spelled out: with `native_opencode`
/// (`GOAT2_OPENCODE_NATIVE=1`, [goat2_engine_opencode::NATIVE_SWITCH_ENV]) OpenCode runs natively
/// (`goat2-engine-opencode`), registered even without the helper; otherwise it stays on the helper.
pub fn sdk_factories_with(
    data_dir: &Path,
    helper: Option<HelperLaunch>,
    native_opencode: bool,
) -> BTreeMap<String, Arc<dyn EngineFactory>> {
    let threads = data_dir.join("threads");
    let resolver: AttachmentResolver =
        Arc::new(move |thread: &ThreadId, attachment: &ChatAttachment| {
            super::codex::attachment_path(&threads, thread, attachment)
        });
    let mut factories: BTreeMap<String, Arc<dyn EngineFactory>> = BTreeMap::new();
    for driver in [EngineDriver::Pi, EngineDriver::Omo] {
        let kind = driver.driver_kind().to_owned();
        if let Some(factory) = PiFactory::for_driver(driver) {
            let factory = factory
                .with_cache_dir(data_dir.join("cache").join("pi"))
                .with_attachment_resolver(resolver.clone());
            factories.insert(kind, Arc::new(factory));
        }
    }
    match helper {
        Some(launch) => {
            for driver in [
                EngineDriver::Cursor,
                EngineDriver::Opencode,
                EngineDriver::Muse,
            ] {
                if native_opencode && driver == EngineDriver::Opencode {
                    continue;
                }
                let kind = driver.driver_kind().to_owned();
                if let Some(factory) = HelperFactory::new(driver, launch.clone()) {
                    factories.insert(
                        kind,
                        Arc::new(
                            factory
                                .with_data_dir(data_dir.to_path_buf())
                                .with_attachment_resolver(resolver.clone()),
                        ),
                    );
                }
            }
        }
        None => tracing::info!(
            "engine helper not configured (GOAT2_ENGINE_HELPER_ENTRY unset): Cursor, OpenCode and Muse are not registered"
        ),
    }
    if native_opencode {
        tracing::info!(
            "OpenCode runs natively ({}=1)",
            goat2_engine_opencode::NATIVE_SWITCH_ENV
        );
        factories.insert(
            EngineDriver::Opencode.driver_kind().to_owned(),
            Arc::new(
                goat2_engine_opencode::OpencodeFactory::new().with_attachment_resolver(resolver),
            ),
        );
    }
    factories
}

#[cfg(test)]
mod tests {
    use goat2_contracts::{BlobRef, ChatAttachmentType};

    use super::*;

    #[test]
    fn pi_and_omo_always_register_and_the_helper_engines_only_with_the_helper() {
        let dir = tempfile::tempdir().unwrap();
        let without: Vec<String> = sdk_factories_with(dir.path(), None, false)
            .into_keys()
            .collect();
        assert_eq!(without, ["omo", "pi"]);
        let with: Vec<String> = sdk_factories_with(
            dir.path(),
            Some(HelperLaunch::new("node", "/opt/engine-helper/dist/main.js")),
            false,
        )
        .into_keys()
        .collect();
        assert_eq!(with, ["cursor", "muse", "omo", "opencode", "pi"]);
    }

    #[test]
    fn registered_factories_report_their_own_capabilities() {
        let dir = tempfile::tempdir().unwrap();
        let factories = sdk_factories_with(
            dir.path(),
            Some(HelperLaunch::new("node", "/x/main.js")),
            false,
        );
        for (kind, driver) in [
            ("cursor", EngineDriver::Cursor),
            ("opencode", EngineDriver::Opencode),
            ("muse", EngineDriver::Muse),
            ("pi", EngineDriver::Pi),
        ] {
            assert_eq!(
                factories[kind].capabilities(),
                goat2_engine_sdk::capabilities::for_driver(&driver).unwrap(),
                "{kind}"
            );
        }
    }

    #[test]
    fn the_resolver_is_the_hosts_saved_blob_rule() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("threads/t1/blobs")).unwrap();
        std::fs::write(dir.path().join("threads/t1/blobs/a.txt"), b"x").unwrap();
        std::fs::write(dir.path().join("secret.txt"), b"x").unwrap();
        let threads = dir.path().join("threads");
        let at = |path: &str| ChatAttachment {
            kind: ChatAttachmentType::File,
            id: "a".into(),
            name: "a.txt".into(),
            mime_type: "text/plain".into(),
            size_bytes: 1,
            blob: Some(BlobRef {
                path: path.into(),
                size_bytes: 1,
            }),
        };
        let t1 = ThreadId::new("t1");
        assert_eq!(
            super::super::codex::attachment_path(&threads, &t1, &at("blobs/a.txt")),
            Some(threads.join("t1/blobs/a.txt"))
        );
        assert_eq!(
            super::super::codex::attachment_path(&threads, &t1, &at("../../secret.txt")),
            None
        );
    }

    #[test]
    fn the_native_switch_moves_only_opencode_off_the_helper() {
        let dir = tempfile::tempdir().unwrap();
        let helper = || Some(HelperLaunch::new("node", "/x/main.js"));
        // Switch on: OpenCode is registered without the helper too, and still once with it.
        let without: Vec<String> = sdk_factories_with(dir.path(), None, true)
            .into_keys()
            .collect();
        assert_eq!(without, ["omo", "opencode", "pi"]);
        let native = sdk_factories_with(dir.path(), helper(), true);
        let keys: Vec<&str> = native.keys().map(String::as_str).collect();
        assert_eq!(keys, ["cursor", "muse", "omo", "opencode", "pi"]);
        // The native factory answers with its own (helper-identical) static flags and gating.
        assert_eq!(
            native["opencode"].capabilities(),
            goat2_engine_sdk::capabilities::for_driver(&EngineDriver::Opencode).unwrap()
        );
        assert!(native["opencode"].send_gate_support());
        assert!(!native["opencode"].setup().can_authenticate);
        // Switch off: exactly today's registration.
        let helper_keys: Vec<String> = sdk_factories_with(dir.path(), helper(), false)
            .into_keys()
            .collect();
        assert_eq!(helper_keys, ["cursor", "muse", "omo", "opencode", "pi"]);
        assert_eq!(
            sdk_factories_with(dir.path(), None, false)
                .into_keys()
                .collect::<Vec<_>>(),
            ["omo", "pi"]
        );
    }

    #[test]
    fn cursor_factory_advertises_authentication_setup() {
        let dir = tempfile::tempdir().unwrap();
        let factories = sdk_factories_with(
            dir.path(),
            Some(HelperLaunch::new("node", "/x/main.js")),
            false,
        );
        assert!(factories["cursor"].setup().can_authenticate);
        assert!(!factories["cursor"].setup().can_install);
        assert!(!factories["opencode"].setup().can_authenticate);
        assert!(!factories["muse"].setup().can_authenticate);
    }
}
