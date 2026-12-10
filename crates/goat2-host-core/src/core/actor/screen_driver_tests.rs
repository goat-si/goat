use std::sync::Arc;

use async_trait::async_trait;
use goat2_contracts::ProviderCapabilities;

use crate::engine::{EngineError, EngineFactory, EngineHandle, SessionSpec, fake::FakeEngine};

struct BareCustomFactory;

#[async_trait]
impl EngineFactory for BareCustomFactory {
    async fn start(&self, _spec: SessionSpec) -> Result<EngineHandle, EngineError> {
        Err(EngineError::Unsupported("start".into()))
    }

    fn capabilities(&self) -> ProviderCapabilities {
        crate::engine::codex::codex_capabilities()
    }
}

#[test]
fn only_engines_with_trustworthy_approval_identity_get_screen() {
    // Fail-closed default for any custom/third-party factory that does not opt in.
    assert!(!BareCustomFactory.screen_approval_identity());

    // FakeEngine defaults to true and respects builder/setter overrides.
    let fake = FakeEngine::default();
    assert!(fake.screen_approval_identity());
    fake.set_screen_approval_identity(false);
    assert!(!fake.screen_approval_identity());
    fake.set_screen_approval_identity(true);
    assert!(fake.screen_approval_identity());
    let untrusted_fake = FakeEngine::default().with_screen_approval_identity(false);
    assert!(!untrusted_fake.screen_approval_identity());

    // Every built-in engine factory across all 11 drivers reports screen_approval_identity() == true.
    let dir = tempfile::tempdir().unwrap();
    let registry = crate::engine::acp::RegistrySource::new(dir.path()).unwrap();
    // Both registrations of Cursor, OpenCode and Muse: native (the default) and the engine helper
    // (each switch `0`), whatever this process's environment says.
    let helper = || {
        Some(goat2_engine_sdk::HelperLaunch::new(
            "node",
            "/opt/engine-helper/dist/main.js",
        ))
    };
    use crate::engine::sdk::{NativeEngines, sdk_factories_native};
    let sdk = sdk_factories_native(dir.path(), helper(), NativeEngines::ALL);
    let helper_sdk = sdk_factories_native(dir.path(), helper(), NativeEngines::NONE);
    // Native Cursor has no screen approval identity yet (the ACP flavor default, P2-B
    // docs/gaps/acp-screen-identity.md), which is one reason a host keeps Cursor on the engine helper
    // by default (goat2-host-engines engine::sdk::host_selection). Flip this with that checklist item.
    assert!(!sdk["cursor"].screen_approval_identity());
    let built_ins: Vec<(&str, Arc<dyn EngineFactory>)> = vec![
        (
            "codex",
            Arc::new(crate::engine::codex::codex_factory(dir.path(), None)),
        ),
        (
            "claudeAgent",
            Arc::new(crate::engine::claude::claude_factory(dir.path(), None)),
        ),
        (
            "antigravity",
            Arc::new(crate::engine::acp::antigravity_factory(dir.path(), None)),
        ),
        (
            "grok",
            Arc::new(crate::engine::acp::grok_factory(dir.path(), None)),
        ),
        (
            "fx",
            Arc::new(crate::engine::acp::fx_factory(dir.path(), None)),
        ),
        ("acpRegistry", registry.factory("test-agent")),
        ("pi", sdk["pi"].clone()),
        ("omo", sdk["omo"].clone()),
        ("opencode", sdk["opencode"].clone()),
        ("muse", sdk["muse"].clone()),
        ("cursor (helper)", helper_sdk["cursor"].clone()),
        ("opencode (helper)", helper_sdk["opencode"].clone()),
        ("muse (helper)", helper_sdk["muse"].clone()),
    ];
    for (driver, factory) in built_ins {
        assert!(
            factory.screen_approval_identity(),
            "{driver} must report screen_approval_identity() == true"
        );
    }
}

/// P0-01.8: which production engines pass memory-bearing writes through the host's send gate
/// (EngineFactory::send_gate_support). A driver without it relies on the actor's own check
/// right before the call (a window remains inside the engine). Each per-engine slice flips its
/// entry here, red-first, together with its override; an entry that turns false again fails.
#[test]
fn production_engines_declare_their_send_gate_support() {
    let dir = tempfile::tempdir().unwrap();
    let registry = crate::engine::acp::RegistrySource::new(dir.path()).unwrap();
    // Both registrations of Cursor, OpenCode and Muse: native (the default) and the engine helper
    // (each switch `0`), whatever this process's environment says.
    let helper = || {
        Some(goat2_engine_sdk::HelperLaunch::new(
            "node",
            "/opt/engine-helper/dist/main.js",
        ))
    };
    use crate::engine::sdk::{NativeEngines, sdk_factories_native};
    let sdk = sdk_factories_native(dir.path(), helper(), NativeEngines::ALL);
    let helper_sdk = sdk_factories_native(dir.path(), helper(), NativeEngines::NONE);
    let built_ins: Vec<(&str, Arc<dyn EngineFactory>, bool)> = vec![
        (
            "codex",
            Arc::new(crate::engine::codex::codex_factory(dir.path(), None)),
            true,
        ),
        (
            "claudeAgent",
            Arc::new(crate::engine::claude::claude_factory(dir.path(), None)),
            true,
        ),
        (
            "antigravity",
            Arc::new(crate::engine::acp::antigravity_factory(dir.path(), None)),
            true,
        ),
        (
            "grok",
            Arc::new(crate::engine::acp::grok_factory(dir.path(), None)),
            true,
        ),
        (
            "fx",
            Arc::new(crate::engine::acp::fx_factory(dir.path(), None)),
            true,
        ),
        ("acpRegistry", registry.factory("test-agent"), true),
        ("pi", sdk["pi"].clone(), true),
        ("omo", sdk["omo"].clone(), true),
        ("cursor", sdk["cursor"].clone(), true),
        // OpenCode is gated since the host withdraws the memory a live session keeps in the
        // OpenCode 2 server's 'goat' instructions entry (EngineSession::withdraw_memory).
        ("opencode", sdk["opencode"].clone(), true),
        ("muse", sdk["muse"].clone(), true),
        ("cursor (helper)", helper_sdk["cursor"].clone(), true),
        ("opencode (helper)", helper_sdk["opencode"].clone(), true),
        ("muse (helper)", helper_sdk["muse"].clone(), true),
    ];
    for (driver, factory, gated) in built_ins {
        assert_eq!(factory.send_gate_support(), gated, "{driver}");
    }
}
