//! The provider accounts and the Vault fence together: what the settings name is protected, and no secret beside them shows
//! up anywhere.
#![cfg(unix)]

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use goat2_engine_api::vault_fence::{HostFence, VaultFenceSupport, compile_profile};
use goat2_host::config::{EngineChoice, HostConfig, HostOwner};
use goat2_host_projects::vault_fence::{FenceConfig, HostEnv, Running, SessionInput, VaultFence};
use goat2_host_testkit as _;
use serde_json::json;

const MARK: &str = "VAULT_FENCE_ACCOUNTS_TEST_HOME";

/// The test runs in a process of its own, whose home folder and `PATH` are scratch ones.
fn run_in(home: &Path, name: &str) {
    let mut again = std::process::Command::new(std::env::current_exe().unwrap());
    goat2_engine_api::process::scrub_host_runtime_env(&mut again);
    for name in ["CODEX_HOME", "CLAUDE_CONFIG_DIR", "USERPROFILE"] {
        again.env_remove(name);
    }
    let output = again
        .args(["--exact", name, "--nocapture", "--test-threads=1"])
        .env("HOME", home)
        .env(
            "PATH",
            format!("{}:/usr/bin:/bin", home.join("bin").display()),
        )
        .env(MARK, home)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{text}\n{errors}");
    assert!(text.contains("1 passed"), "{text}");
    assert!(
        !text.contains("canary") && !errors.contains("canary"),
        "{text}\n{errors}"
    );
}

fn file(path: &Path, text: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn config(data: &Path, grok: PathBuf) -> HostConfig {
    HostConfig {
        data_dir: data.to_path_buf(),
        port: 0,
        ui_token: None,
        engine: EngineChoice::Codex,
        codex_bin: None,
        claude_bin: None,
        grok_bin: Some(grok),
        fx_bin: None,
        antigravity_bin: None,
        exit_on_stdin_close: false,
        owner: HostOwner::App,
        owner_id: None,
    }
}

/// Everything that is logged at any level.
#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl Write for Log {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn accounts_are_protected_and_their_secrets_stay_where_they_are() {
    let Some(home) = std::env::var_os(MARK).map(PathBuf::from) else {
        let dir = tempfile::tempdir().unwrap();
        let home = std::fs::canonicalize(dir.path()).unwrap();
        return run_in(
            &home,
            "accounts_are_protected_and_their_secrets_stay_where_they_are",
        );
    };
    let log = Log::default();
    let writer = log.clone();
    let _logged = tracing::subscriber::set_default(
        tracing_subscriber::fmt()
            .with_max_level(tracing::Level::TRACE)
            .with_writer(move || writer.clone())
            .finish(),
    );
    let (data, install) = (home.join(".goat2"), home.join("apps/goat"));
    file(&install.join("goat2-host"), "host");
    file(&install.join("goat2-sandbox-exec"), "launcher");
    let (claude, grok) = (home.join("own/claude"), home.join("own/grok"));
    for program in [
        &claude,
        &grok,
        &home.join("bin/my-agent"),
        &home.join("bin/pi"),
    ] {
        file(program, "native");
    }
    let accounts = home.join("accounts/claude-2");
    std::fs::create_dir_all(&accounts).unwrap();
    let instances = json!([
        {
            "instanceId": "claude-2", "driver": "claudeAgent", "displayName": "Work", "enabled": true,
            "config": {"binaryPath": "~/own/claude", "homePath": "~/accounts/claude-2"},
            "environment": ["ANTHROPIC_API_KEY", "XDG_CONFIG_HOME"],
        },
        {
            "instanceId": "local", "driver": "acpRegistry", "enabled": true,
            "config": {
                "source": "local", "commandPath": "my-agent",
                "commandArgs": "acp --key canary-1 --token=/canary/2",
            },
            "environment": ["API_KEY"],
        },
    ]);
    let secrets = json!({
        "claude-2": {"ANTHROPIC_API_KEY": "/canary/3", "XDG_CONFIG_HOME": home.join("accounts")},
        "local": {"API_KEY": "canary-4", "__config__:serverPassword": "canary-5"},
    });
    file(&data.join("settings.json"), "{}");
    file(
        &data.join("provider-instances.json"),
        &instances.to_string(),
    );
    file(&data.join("provider-secrets.json"), &secrets.to_string());

    let chosen = goat2_host::server::vault_fence_accounts(&config(&data, grok.clone()), &data);
    let fence = VaultFence::new(FenceConfig {
        data_dir: data.clone(),
        env: HostEnv {
            home: Some(home.clone()),
            missing_names_stay_open: !cfg!(target_os = "macos"),
            ..HostEnv::default()
        },
        host_program: Some(install.join("goat2-host")),
        probe: Arc::new(|_| Ok(())),
        compile: Arc::new(compile_profile),
        chosen: chosen.clone(),
        running: Running::new(),
    });
    fence.prepare();
    fence.record_programs();

    for program in [&claude, &grok, Path::new("my-agent"), Path::new("pi")] {
        let start = fence.unfenced_start(program, &[], None);
        start.unwrap_or_else(|refused| panic!("{program:?}: {refused}"));
    }
    assert!(!fence.agent_writable(&claude) && !fence.agent_writable(&accounts));
    let mode = goat2_contracts::RuntimeModeKnown::FullAccess.into();
    let homes = [accounts.clone(), home.join("accounts")];
    let session = fence.for_session(&SessionInput {
        thread: "t1",
        mode: &mode,
        support: VaultFenceSupport::KeychainSignIn,
        program: Some(&claude),
        arguments: &[],
        provider_homes: &homes,
        workspaces: &[],
        delivered: &[],
    });
    let unavailable = matches!(
        session,
        goat2_host_projects::vault_fence::SessionFence::Unavailable(_)
    );
    assert!(unavailable, "{session:?}");
    assert_eq!(fence.account_refusal("claude-2"), None);
    let refused = fence.account_refusal("local").unwrap().to_string();
    assert!(refused.contains("commandArgs"), "{refused}");

    let list = std::fs::read_to_string(data.join("vault-fence-programs.json")).unwrap();
    assert!(list.contains("the account Work (Claude Code)"), "{list}");
    let log = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
    assert!(log.contains("commandArgs"), "{log}");
    for text in [&list, &log, &refused, &format!("{:?}", chosen())] {
        assert!(!text.contains("canary"), "{text}");
    }
}

#[test]
fn every_program_of_the_host_config_is_among_the_choices() {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = config(dir.path(), dir.path().join("GOAT2_GROK_BIN"));
    for (variable, program) in [
        ("GOAT2_CODEX_BIN", &mut cfg.codex_bin),
        ("GOAT2_CLAUDE_BIN", &mut cfg.claude_bin),
        ("GOAT2_FX_BIN", &mut cfg.fx_bin),
        ("GOAT2_ANTIGRAVITY_BIN", &mut cfg.antigravity_bin),
    ] {
        *program = Some(dir.path().join(variable));
    }
    let chosen = goat2_host::server::vault_fence_accounts(&cfg, dir.path())();
    let own = (chosen.programs.iter()).filter(|choice| choice.path.starts_with(dir.path()));
    let own: Vec<_> = own
        .map(|choice| {
            let variable = choice.path.file_name().unwrap().to_str().unwrap();
            assert!(choice.source.contains(variable), "{}", choice.source);
            variable
        })
        .collect();
    let expected =
        ["CODEX", "CLAUDE", "GROK", "FX", "ANTIGRAVITY"].map(|name| format!("GOAT2_{name}_BIN"));
    assert_eq!(own, expected);
}
