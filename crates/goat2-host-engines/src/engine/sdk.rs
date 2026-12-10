//! SDK and RPC engines (lane P2-S, `goat2-engine-sdk`). Pi and OmO are driven from Rust over
//! `--mode rpc`. Cursor, OpenCode and Muse run on native Rust drivers by default (Node Exit EH-1),
//! with or without the engine helper: Cursor over `cursor-agent acp` (`goat2_engine_cursor`), Muse
//! over MSP and `muse serve` (`goat2_engine_sdk::MuseFactory`), OpenCode 1.x and 2.x over HTTP and SSE
//! (`goat2_engine_opencode`). A switch set to `0` (`GOAT2_CURSOR_NATIVE`, [MUSE_NATIVE_ENV],
//! `GOAT2_OPENCODE_NATIVE`; [goat2_engine_api::native_switch]) puts that engine back behind one
//! `apps/engine-helper` Node process per thread for one soak cycle, until EH-2 deletes the helper.
//! The host supplies what the drivers cannot see: where an attachment's saved file is (the same
//! rule as Codex) and where the Pi extension file lives under the data dir.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use goat2_contracts::{ChatAttachment, EngineDriver, ThreadId};
use goat2_engine_sdk::helper::AttachmentResolver;
use goat2_engine_sdk::{HelperFactory, HelperLaunch, MuseFactory, PiFactory};

use crate::engine::EngineFactory;

/// Default-on switch for the native Rust Muse driver: `0`, `false`, `no` or `off` keeps Muse on the
/// engine helper; anything else (or unset) runs it natively.
pub const MUSE_NATIVE_ENV: &str = "GOAT2_MUSE_NATIVE";

/// Whether [MUSE_NATIVE_ENV]'s value selects the native Muse driver.
pub fn muse_native_selected(value: Option<&std::ffi::OsStr>) -> bool {
    goat2_engine_api::native_switch::native_selected(value)
}

/// Which helper engines run on their native Rust driver instead (all of them by default).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NativeEngines {
    pub cursor: bool,
    pub muse: bool,
    pub opencode: bool,
}

impl NativeEngines {
    /// Every engine native: the default, and what a host with no switch set runs.
    pub const ALL: Self = Self {
        cursor: true,
        muse: true,
        opencode: true,
    };
    /// Every engine on the engine helper (each switch `0`).
    pub const NONE: Self = Self {
        cursor: false,
        muse: false,
        opencode: false,
    };

    /// The switches from the host's environment.
    pub fn from_env() -> Self {
        Self {
            cursor: goat2_engine_cursor::native_enabled_from_env(),
            muse: muse_native_selected(std::env::var_os(MUSE_NATIVE_ENV).as_deref()),
            opencode: goat2_engine_opencode::native_switch_on(),
        }
    }

    /// True when some engine is switched back to the engine helper.
    pub fn needs_helper(self) -> bool {
        !(self.cursor && self.muse && self.opencode)
    }
}

/// What a host runs: the switches ([NativeEngines::from_env]) and, with `GOAT2_CURSOR_NATIVE` unset
/// (`cursor_unset`), Cursor kept on the engine helper when this host has one and no Cursor CLI
/// (`cursor_cli`, [goat2_engine_cursor::cli_available]): the helper embeds Cursor's SDK and its
/// sign-ins (API key, GOAT's browser sign-in, the Cursor app's macOS Keychain login) and needs no
/// CLI, so an existing Cursor user keeps working through the soak. `resolve_helper`
/// ([HelperLaunch::from_env] on a host) runs only when an engine may run on the helper, so a host
/// whose engines are all native resolves no helper and starts no Node process for them.
pub fn host_selection(
    switches: NativeEngines,
    cursor_unset: bool,
    cursor_cli: impl FnOnce() -> bool,
    resolve_helper: impl FnOnce() -> Option<HelperLaunch>,
) -> (NativeEngines, Option<HelperLaunch>) {
    let cursor_without_cli = switches.cursor && cursor_unset && !cursor_cli();
    let helper = if switches.needs_helper() || cursor_without_cli {
        resolve_helper()
    } else {
        None
    };
    let mut native = switches;
    if cursor_without_cli && helper.is_some() {
        native.cursor = false;
    }
    (native, helper)
}

/// The SDK engines a host registers ([host_selection] over this process's environment), and which
/// of them run natively.
pub fn host_sdk_factories(
    data_dir: &Path,
    resolve_helper: impl FnOnce() -> Option<HelperLaunch>,
) -> (NativeEngines, BTreeMap<String, Arc<dyn EngineFactory>>) {
    let cursor_unset = goat2_engine_cursor::native_choice_from_env().is_none();
    let (native, helper) = host_selection(
        NativeEngines::from_env(),
        cursor_unset,
        goat2_engine_cursor::cli_available,
        resolve_helper,
    );
    if cursor_unset && !native.cursor {
        tracing::info!(
            "Cursor CLI (cursor-agent) not found: Cursor stays on the engine helper (GOAT2_CURSOR_NATIVE=1 forces the native driver)"
        );
    }
    (native, sdk_factories_native(data_dir, helper, native))
}

/// The SDK engines, keyed by driver kind (v1 ProviderDriverKind slug) for the host's factory
/// registry, with the native drivers the host's environment selects ([NativeEngines::from_env]).
/// Pi and OmO are always registered: their CLIs come from PATH and the provider check reports when
/// one is missing. Cursor, OpenCode and Muse are registered natively unless their switch is `0`; a
/// switched-off engine is registered on the helper only when `helper` is set (the Dev app sets
/// GOAT2_ENGINE_HELPER_ENTRY / _NODE / _RUN_AS_NODE; see [HelperLaunch::from_env]).
pub fn sdk_factories(
    data_dir: &Path,
    helper: Option<HelperLaunch>,
) -> BTreeMap<String, Arc<dyn EngineFactory>> {
    sdk_factories_native(data_dir, helper, NativeEngines::from_env())
}

/// Select the native Cursor driver alone (Muse and OpenCode on the helper).
pub fn sdk_factories_with(
    data_dir: &Path,
    helper: Option<HelperLaunch>,
    cursor_native: bool,
) -> BTreeMap<String, Arc<dyn EngineFactory>> {
    sdk_factories_native(
        data_dir,
        helper,
        NativeEngines {
            cursor: cursor_native,
            ..NativeEngines::NONE
        },
    )
}

/// [sdk_factories] with the native drivers chosen by the caller.
pub fn sdk_factories_native(
    data_dir: &Path,
    helper: Option<HelperLaunch>,
    native: NativeEngines,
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
    if native.cursor {
        let binary = std::env::var_os(goat2_engine_cursor::BIN_ENV)
            .filter(|value| !value.is_empty())
            .map(Into::into);
        factories.insert(
            "cursor".into(),
            Arc::new(
                goat2_engine_cursor::factory::CursorFactory::new(binary)
                    .with_attachment_resolver(resolver.clone()),
            ),
        );
    }
    if native.muse {
        factories.insert(
            EngineDriver::Muse.driver_kind().to_owned(),
            Arc::new(MuseFactory::new().with_attachment_resolver(resolver.clone())),
        );
    }
    if native.opencode {
        factories.insert(
            EngineDriver::Opencode.driver_kind().to_owned(),
            Arc::new(
                goat2_engine_opencode::OpencodeFactory::new()
                    .with_attachment_resolver(resolver.clone()),
            ),
        );
    }
    match helper {
        Some(launch) => {
            for driver in [
                EngineDriver::Cursor,
                EngineDriver::Opencode,
                EngineDriver::Muse,
            ] {
                if (native.cursor && driver == EngineDriver::Cursor)
                    || (native.muse && driver == EngineDriver::Muse)
                    || (native.opencode && driver == EngineDriver::Opencode)
                {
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
        None if native.needs_helper() => tracing::info!(
            ?native,
            "engine helper not configured (GOAT2_ENGINE_HELPER_ENTRY unset): engines switched off their native driver are not registered"
        ),
        None => {}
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
    fn native_cursor_registers_with_or_without_helper() {
        let dir = tempfile::tempdir().unwrap();
        for helper in [None, Some(HelperLaunch::new("node", "/x/main.js"))] {
            let has_helper = helper.is_some();
            let factories = sdk_factories_with(dir.path(), helper, true);
            assert_eq!(
                factories["cursor"]
                    .capabilities()
                    .turns
                    .supports_active_steering,
                goat2_engine_cursor::capabilities::native()
                    .turns
                    .supports_active_steering
            );
            assert_eq!(factories.contains_key("opencode"), has_helper);
            assert_eq!(factories.contains_key("muse"), has_helper);
        }
        assert!(!sdk_factories_with(dir.path(), None, false).contains_key("cursor"));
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

    const MUSE_ONLY: NativeEngines = NativeEngines {
        cursor: false,
        muse: true,
        opencode: false,
    };

    #[test]
    fn the_native_muse_switch_is_on_unless_explicitly_off() {
        use std::ffi::OsStr;
        for value in ["1", "true", "yes", " 1", ""] {
            assert!(muse_native_selected(Some(OsStr::new(value))), "{value:?}");
        }
        for value in ["0", "false", "no", "off", " Off "] {
            assert!(!muse_native_selected(Some(OsStr::new(value))), "{value:?}");
        }
        assert!(muse_native_selected(None));
    }

    #[test]
    fn native_muse_registers_with_or_without_the_helper_and_matches_the_helper_factory() {
        let dir = tempfile::tempdir().unwrap();
        let without: Vec<String> = sdk_factories_native(dir.path(), None, MUSE_ONLY)
            .into_keys()
            .collect();
        assert_eq!(without, ["muse", "omo", "pi"]);
        let launch = || Some(HelperLaunch::new("node", "/x/main.js"));
        let helper = sdk_factories_native(dir.path(), launch(), NativeEngines::NONE);
        let native = sdk_factories_native(dir.path(), launch(), MUSE_ONLY);
        // Both native drivers at once: each replaces only its own helper engine.
        let both = sdk_factories_native(
            dir.path(),
            launch(),
            NativeEngines {
                cursor: true,
                muse: true,
                opencode: false,
            },
        );
        assert_eq!(
            both.keys().collect::<Vec<_>>(),
            helper.keys().collect::<Vec<_>>()
        );
        assert_eq!(both["muse"].capabilities(), native["muse"].capabilities());
        assert_eq!(
            native.keys().collect::<Vec<_>>(),
            helper.keys().collect::<Vec<_>>()
        );
        for (name, factories) in [("helper", &helper), ("native", &native)] {
            let muse = &factories["muse"];
            assert_eq!(
                muse.capabilities(),
                goat2_engine_sdk::capabilities::for_driver(&EngineDriver::Muse).unwrap(),
                "{name}"
            );
            assert!(muse.send_gate_support(), "{name}");
            assert!(muse.screen_approval_identity(), "{name}");
        }
        assert_eq!(native["muse"].setup(), helper["muse"].setup());
        assert_eq!(native["cursor"].setup(), helper["cursor"].setup());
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

    #[test]
    fn the_native_opencode_switch_moves_only_opencode_off_the_helper() {
        let dir = tempfile::tempdir().unwrap();
        let helper = || Some(HelperLaunch::new("node", "/x/main.js"));
        let opencode = NativeEngines {
            opencode: true,
            ..NativeEngines::NONE
        };
        // Switch on: OpenCode is registered without the helper too, and once with it.
        let without: Vec<String> = sdk_factories_native(dir.path(), None, opencode)
            .into_keys()
            .collect();
        assert_eq!(without, ["omo", "opencode", "pi"]);
        let native = sdk_factories_native(dir.path(), helper(), opencode);
        let keys: Vec<&str> = native.keys().map(String::as_str).collect();
        assert_eq!(keys, ["cursor", "muse", "omo", "opencode", "pi"]);
        // The native factory answers with the helper's static flags, gating and setup.
        let helper_only = sdk_factories_native(dir.path(), helper(), NativeEngines::NONE);
        assert_eq!(
            native["opencode"].capabilities(),
            goat2_engine_sdk::capabilities::for_driver(&EngineDriver::Opencode).unwrap()
        );
        assert!(native["opencode"].send_gate_support());
        assert_eq!(native["opencode"].setup(), helper_only["opencode"].setup());
        // Every switch at once: each native driver replaces only its own helper engine.
        let all = NativeEngines {
            cursor: true,
            muse: true,
            opencode: true,
        };
        assert_eq!(
            sdk_factories_native(dir.path(), helper(), all)
                .keys()
                .collect::<Vec<_>>(),
            helper_only.keys().collect::<Vec<_>>()
        );
    }

    #[test]
    fn the_host_resolves_the_helper_only_for_an_engine_that_runs_on_it() {
        let launch = || Some(HelperLaunch::new("node", "/x/main.js"));
        let calls = std::cell::Cell::new(0);
        let resolve = || {
            calls.set(calls.get() + 1);
            launch()
        };
        // Defaults with the Cursor CLI present: all native, no helper resolved.
        let (native, helper) = host_selection(NativeEngines::ALL, true, || true, resolve);
        assert_eq!(
            (native, helper.is_some(), calls.get()),
            (NativeEngines::ALL, false, 0)
        );
        // An explicit Cursor =1 never asks about the CLI or the helper.
        let (native, helper) =
            host_selection(NativeEngines::ALL, false, || panic!("asked"), resolve);
        assert_eq!(
            (native, helper.is_some(), calls.get()),
            (NativeEngines::ALL, false, 0)
        );
        // Cursor unset without its CLI: on the helper when there is one, else native.
        let (native, helper) = host_selection(NativeEngines::ALL, true, || false, resolve);
        assert!(!native.cursor && native.muse && native.opencode && helper.is_some());
        let (native, helper) = host_selection(NativeEngines::ALL, true, || false, || None);
        assert_eq!((native, helper.is_some()), (NativeEngines::ALL, false));
        // A switch at 0 resolves the helper; the CLI rule leaves an explicit Cursor choice alone.
        let muse_off = NativeEngines {
            muse: false,
            ..NativeEngines::ALL
        };
        let (native, helper) = host_selection(muse_off, false, || false, launch);
        assert_eq!((native, helper.is_some()), (muse_off, true));
    }
}
