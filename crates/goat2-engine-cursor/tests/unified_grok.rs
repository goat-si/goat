//! The Cursor probe when `cursor-agent` is the unified Grok Build binary: the same program as `grok`
//! by canonical path or SHA-256 (goat2-engine-acp `grok_probe_diag`). Only the program the probe runs
//! is ever executed (the offline fixture `goat2-fake-cursor-acp`); `grok` is only hashed.
use goat2_contracts::{ProviderProbeResult, ServerProviderState};
use goat2_engine_api::{LaunchSpec, ProviderTarget};
use goat2_engine_cursor::probe::{GROK_MESSAGE, UNIFIED_GROK_MESSAGE, probe};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const FIXTURE: &str = env!("CARGO_BIN_EXE_goat2-fake-cursor-acp");

/// A scratch machine: `bin/` is the only PATH entry and `home/` an empty home, so the person's own
/// `~/.grok/bin` and `~/.local/bin` never take part.
struct Machine {
    dir: tempfile::TempDir,
}

impl Machine {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("bin")).unwrap();
        std::fs::create_dir_all(dir.path().join("home")).unwrap();
        Self { dir }
    }

    fn bin(&self) -> PathBuf {
        self.dir.path().join("bin")
    }

    /// `grok` on PATH as a byte-identical copy of the fixture (the same unified binary).
    fn grok_copy_of_fixture(&self) {
        std::fs::copy(FIXTURE, self.bin().join("grok")).unwrap();
    }

    /// `grok` on PATH as some other program.
    fn independent_grok(&self) {
        std::fs::write(self.bin().join("grok"), b"another program: grok 2.0.6").unwrap();
    }

    /// The Cursor instance: `binary` (None: `cursor-agent` looked up on the scratch PATH) with the
    /// fixture answering as Grok Build when `grok_identity`.
    fn target(&self, binary: Option<&Path>, grok_identity: bool) -> ProviderTarget {
        let mut env = BTreeMap::from([
            ("PATH".to_owned(), self.bin().to_string_lossy().into_owned()),
            (
                "HOME".to_owned(),
                self.dir.path().join("home").to_string_lossy().into_owned(),
            ),
            (
                "FAKE_CURSOR_LOG".to_owned(),
                self.dir
                    .path()
                    .join("log.jsonl")
                    .to_string_lossy()
                    .into_owned(),
            ),
        ]);
        if grok_identity {
            env.insert("FAKE_CURSOR_IDENTITY".into(), "grok".into());
        }
        ProviderTarget {
            instance_id: "cursor".into(),
            launch: Some(LaunchSpec {
                binary: binary.map(Path::to_path_buf),
                args: vec![],
                env,
            }),
            home: None,
            shared_home: None,
            server_url: None,
            server_password: None,
        }
    }
}

fn without_clock(mut probe: ProviderProbeResult) -> ProviderProbeResult {
    probe.checked_at = String::new();
    probe.catalog_fetched_at = None;
    probe
}

#[tokio::test]
async fn cursor_agent_identical_to_grok_reports_the_unified_grok_build_notice() {
    let machine = Machine::new();
    machine.grok_copy_of_fixture();
    let result = probe(&machine.target(Some(Path::new(FIXTURE)), true)).await;
    assert!(result.installed);
    assert_eq!(result.version.as_deref(), Some("2026.12.01"));
    // Sessions refuse a Grok binary (flavor guard), so the provider still cannot start.
    assert_eq!(result.status, ServerProviderState::Error);
    assert_eq!(result.message.as_deref(), Some(UNIFIED_GROK_MESSAGE));
    assert!(result.models.is_empty());
}

#[cfg(unix)]
#[tokio::test]
async fn cursor_agent_and_grok_symlinked_to_one_binary_report_the_unified_notice() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let machine = Machine::new();
    // Identity checks intentionally cannot inherit FAKE_CURSOR_IDENTITY.
    let unified = machine.bin().join("agent-host");
    std::fs::write(&unified, "#!/bin/sh\necho 'grok 2026.12.01'\n").unwrap();
    std::fs::set_permissions(&unified, std::fs::Permissions::from_mode(0o700)).unwrap();
    symlink(&unified, machine.bin().join("cursor-agent")).unwrap();
    symlink(&unified, machine.bin().join("grok")).unwrap();
    let result = probe(&machine.target(None, false)).await;
    assert!(result.installed);
    assert_eq!(result.status, ServerProviderState::Error);
    assert_eq!(result.message.as_deref(), Some(UNIFIED_GROK_MESSAGE));
}

#[tokio::test]
async fn a_grok_program_that_is_not_the_grok_on_path_keeps_the_grok_message() {
    let machine = Machine::new();
    machine.independent_grok();
    let result = probe(&machine.target(Some(Path::new(FIXTURE)), true)).await;
    assert_eq!(result.status, ServerProviderState::Error);
    assert_eq!(result.message.as_deref(), Some(GROK_MESSAGE));

    let alone = Machine::new();
    let result = probe(&alone.target(Some(Path::new(FIXTURE)), true)).await;
    assert_eq!(result.message.as_deref(), Some(GROK_MESSAGE));
}

#[tokio::test]
async fn standalone_cursor_agent_is_unchanged_with_or_without_grok_on_path() {
    let alone = Machine::new();
    let standalone = without_clock(probe(&alone.target(Some(Path::new(FIXTURE)), false)).await);
    assert_eq!(standalone.status, ServerProviderState::Ready);
    assert_eq!(standalone.message, None);
    assert_eq!(standalone.models.len(), 2);

    // A separate Grok Build next to it changes nothing.
    let beside_grok = Machine::new();
    beside_grok.independent_grok();
    let result = without_clock(probe(&beside_grok.target(Some(Path::new(FIXTURE)), false)).await);
    assert_eq!(result, standalone);

    // Neither does a byte-identical grok: a Cursor CLI that says it is Cursor is Cursor.
    let identical = Machine::new();
    identical.grok_copy_of_fixture();
    let result = without_clock(probe(&identical.target(Some(Path::new(FIXTURE)), false)).await);
    assert_eq!(result, standalone);
}
