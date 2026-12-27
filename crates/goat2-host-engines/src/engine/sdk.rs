//! Native SDK and RPC engine registrations for the host: Pi, OmO, and the native Cursor, Muse and
//! OpenCode drivers (Node Exit EH-2 deleted the engine helper). An engine whose retired
//! `GOAT2_*_NATIVE` switch asks for the removed helper ([goat2_engine_api::retired_switch]) is
//! registered behind a [RefusedEngine]: it stays listed with its own identity, offers no sign-in,
//! and its probe and every session answer the migration message until the variable is unset, as
//! forge Step 6B does for `GOAT2_FORGE_NATIVE=0`.

use super::refused::RefusedEngine;
use crate::engine::EngineFactory;
use goat2_contracts::{ChatAttachment, EngineDriver, ThreadId};
use goat2_engine_api::retired_switch;
use goat2_engine_sdk::attachments::AttachmentResolver;
use goat2_engine_sdk::{MuseFactory, PiFactory};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

/// The Cursor program that this process's environment names, and the variable that does.
pub const CURSOR_PROGRAM: &str = goat2_engine_cursor::BIN_ENV;
pub fn cursor_program() -> Option<std::path::PathBuf> {
    std::env::var_os(CURSOR_PROGRAM)
        .filter(|value| !value.is_empty())
        .map(Into::into)
}

/// The native Cursor driver with the host's folders.
fn cursor_factory(
    data_dir: &Path,
    resolver: AttachmentResolver,
) -> goat2_engine_cursor::factory::CursorFactory {
    goat2_engine_cursor::factory::CursorFactory::new(cursor_program())
        .with_data_dir(data_dir.to_path_buf())
        .with_threads_dir(data_dir.join("threads"))
        .with_attachment_resolver(resolver)
}

/// The SDK engines a host registers, keyed by driver kind, with the retired switches read from
/// this process's environment.
pub fn host_sdk_factories(data_dir: &Path) -> BTreeMap<String, Arc<dyn EngineFactory>> {
    sdk_factories_checked(data_dir, retired_switch::check_env)
}

/// [host_sdk_factories] with the retired-switch check supplied by the caller.
pub fn sdk_factories_checked(
    data_dir: &Path,
    check: impl Fn(&str) -> Result<(), String>,
) -> BTreeMap<String, Arc<dyn EngineFactory>> {
    let threads = data_dir.join("threads");
    let resolver: AttachmentResolver =
        Arc::new(move |thread: &ThreadId, attachment: &ChatAttachment| {
            super::codex::attachment_path(&threads, thread, attachment)
        });
    let mut factories: BTreeMap<String, Arc<dyn EngineFactory>> = BTreeMap::new();
    for driver in [EngineDriver::Pi, EngineDriver::Omo, EngineDriver::Mhc] {
        let kind = driver.driver_kind().to_owned();
        if let Some(factory) = PiFactory::for_driver(driver) {
            let factory = factory
                .with_cache_dir(data_dir.join("cache").join("pi"))
                .with_attachment_resolver(resolver.clone());
            factories.insert(kind, Arc::new(factory));
        }
    }
    let guarded = |switch: &str, factory: Arc<dyn EngineFactory>| -> Arc<dyn EngineFactory> {
        match check(switch) {
            Ok(()) => factory,
            Err(message) => Arc::new(RefusedEngine::new(factory, message)),
        }
    };
    factories.insert(
        "cursor".into(),
        guarded(
            retired_switch::CURSOR,
            Arc::new(cursor_factory(data_dir, resolver.clone())),
        ),
    );
    factories.insert(
        "muse".into(),
        guarded(
            retired_switch::MUSE,
            Arc::new(MuseFactory::new().with_attachment_resolver(resolver.clone())),
        ),
    );
    factories.insert(
        "opencode".into(),
        guarded(
            retired_switch::OPENCODE,
            Arc::new(
                goat2_engine_opencode::OpencodeFactory::new().with_attachment_resolver(resolver),
            ),
        ),
    );
    factories
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_contracts::{BlobRef, ChatAttachmentType};
    use goat2_engine_api::ProviderTarget;

    #[test]
    fn all_native_engines_register_with_capabilities() {
        let dir = tempfile::tempdir().unwrap();
        let factories = host_sdk_factories(dir.path());
        assert_eq!(
            factories.keys().map(String::as_str).collect::<Vec<_>>(),
            ["cursor", "mhc", "muse", "omo", "opencode", "pi"]
        );
        for kind in ["cursor", "muse", "opencode"] {
            assert!(factories[kind].screen_approval_identity(), "{kind}");
        }
        let probe = serde_json::from_value(serde_json::json!({
            "installed": true, "version": "test", "status": "ready",
            "auth": {"status": "authenticated"}, "models": [],
            "checkedAt": "2026-12-11T00:00:00Z"
        }))
        .unwrap();
        assert!(factories["cursor"].supports_plan_mode(&probe));
        assert!(factories["cursor"].setup().can_authenticate);
    }

    /// The SDK crate's Cursor flags are the ones the registered native driver reports.
    #[test]
    fn the_cursor_flag_file_equals_the_native_driver() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            goat2_engine_sdk::capabilities::for_driver(&EngineDriver::Cursor),
            Some(host_sdk_factories(dir.path())["cursor"].capabilities())
        );
    }

    #[test]
    fn the_cursor_driver_gets_the_hosts_thread_folders() {
        let dir = tempfile::tempdir().unwrap();
        let resolver: AttachmentResolver = Arc::new(|_: &ThreadId, _: &ChatAttachment| None);
        assert_eq!(
            cursor_factory(dir.path(), resolver).threads_dir(),
            Some(dir.path().join("threads").as_path())
        );
    }

    #[tokio::test]
    async fn a_switch_that_asks_for_the_removed_helper_refuses_only_its_engine() {
        let dir = tempfile::tempdir().unwrap();
        let check = |name: &str| {
            retired_switch::check(
                name,
                (name == retired_switch::MUSE).then_some(std::ffi::OsStr::new("0")),
            )
        };
        let factories = sdk_factories_checked(dir.path(), check);
        let native = host_sdk_factories(dir.path());
        assert_eq!(
            factories.keys().collect::<Vec<_>>(),
            native.keys().collect::<Vec<_>>()
        );
        // Still listed with its own identity, offers no sign-in, and every probe and sign-in answers
        // the migration message.
        assert_eq!(
            factories["muse"].capabilities(),
            native["muse"].capabilities()
        );
        assert!(!factories["muse"].setup().can_authenticate);
        let err = factories["muse"].probe().await.unwrap_err().to_string();
        assert!(
            err.contains(
                "GOAT2_MUSE_NATIVE asks for the Node engine helper, which was removed; unset it"
            ),
            "{err}"
        );
        let target = ProviderTarget {
            instance_id: "muse".into(),
            launch: None,
            home: None,
            shared_home: None,
            server_url: None,
            server_password: None,
        };
        let err = factories["muse"].auth_methods(&target).await.unwrap_err();
        assert!(err.to_string().contains("GOAT2_MUSE_NATIVE"), "{err}");
        // The other engines are untouched.
        for kind in ["cursor", "opencode"] {
            assert!(
                !factories[kind]
                    .probe()
                    .await
                    .err()
                    .is_some_and(|e| e.to_string().contains("engine helper")),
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
            duration_ms: None,
            width: None,
            height: None,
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
}
