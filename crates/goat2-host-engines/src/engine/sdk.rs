//! Native SDK and RPC engine registrations for the host.

use crate::engine::EngineFactory;
use goat2_contracts::{ChatAttachment, EngineDriver, ThreadId};
use goat2_engine_sdk::attachments::AttachmentResolver;
use goat2_engine_sdk::{MuseFactory, PiFactory};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

pub fn host_sdk_factories(data_dir: &Path) -> BTreeMap<String, Arc<dyn EngineFactory>> {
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
    let binary = std::env::var_os(goat2_engine_cursor::BIN_ENV)
        .filter(|value| !value.is_empty())
        .map(Into::into);
    factories.insert(
        "cursor".into(),
        Arc::new(
            goat2_engine_cursor::factory::CursorFactory::new(binary)
                .with_data_dir(data_dir.to_path_buf())
                .with_attachment_resolver(resolver.clone()),
        ),
    );
    factories.insert(
        "muse".into(),
        Arc::new(MuseFactory::new().with_attachment_resolver(resolver.clone())),
    );
    factories.insert(
        "opencode".into(),
        Arc::new(goat2_engine_opencode::OpencodeFactory::new().with_attachment_resolver(resolver)),
    );
    factories
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_contracts::{BlobRef, ChatAttachmentType};

    #[test]
    fn all_native_engines_register_with_capabilities() {
        let dir = tempfile::tempdir().unwrap();
        let factories = host_sdk_factories(dir.path());
        assert_eq!(
            factories.keys().map(String::as_str).collect::<Vec<_>>(),
            ["cursor", "muse", "omo", "opencode", "pi"]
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
}
