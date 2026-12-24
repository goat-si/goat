//! What the tests of the Codex, Claude and Antigravity drivers share: real provider accounts in a scratch data folder, and
//! programs that are shell scripts. No test here can reach a provider or a program of this machine.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{CloudAgentLifecycle, CloudAgentProviderIdKnown, CloudAgentSpawnRequest};
use goat2_host_engines::providers::Providers;
use goat2_host_kit::settings::SettingsStore;
use goat2_host_ports::cloud::CloudAccounts;
use serde_json::{Value, json};

use super::access::Tools;
use crate::cloud::repos::{self, Repository, Target};
use crate::cloud::sessions::SessionRow;
use crate::drivers::{CloudWakePolicy, DriverCall};

/// Public, on its default branch main, with a branch dev.
pub const PUBLIC: &str = r"printf 'ref: refs/heads/main\tHEAD\nabc\tHEAD\n'
for asked; do case $asked in refs/heads/main|refs/heads/dev) printf 'abc\t%s\n' $asked ;; esac; done";
/// What git says without a sign-in about a private repository, and about a missing one.
pub const NEEDS_SIGN_IN: &str = "echo \"fatal: could not read Username for 'https://github.com': terminal prompts disabled\" >&2; exit 128";

/// Enough for a program on a busy machine, where a new script can take many seconds to start. For tests that do not test a
/// time limit.
pub const SLOW: Duration = Duration::from_secs(60);

pub struct Kit {
    pub dir: tempfile::TempDir,
    pub providers: Providers,
    settings: Arc<SettingsStore>,
}

/// An executable script. cp writes it, so no program started meanwhile holds it open.
pub fn script(path: &Path, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    let source = path.with_extension("src");
    std::fs::write(&source, format!("#!/bin/sh\n{body}\n")).unwrap();
    let copied = std::process::Command::new("cp")
        .arg(&source)
        .arg(path)
        .status();
    assert!(copied.unwrap().success());
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

impl Kit {
    /// Accounts as the host stores them. secrets: account, then variable, then value.
    pub fn new(dir: tempfile::TempDir, accounts: &Value, secrets: &Value) -> Self {
        let write = |name: &str, value: &Value| {
            std::fs::write(dir.path().join(name), value.to_string()).unwrap();
        };
        write("provider-instances.json", accounts);
        write("provider-secrets.json", secrets);
        let settings = Arc::new(SettingsStore::open(dir.path()));
        let providers = Providers::open(dir.path(), BTreeMap::new());
        providers.attach_settings_store(Arc::clone(&settings));
        Self {
            dir,
            providers,
            settings,
        }
    }

    /// One account whose program is a script. What the script finds beside itself: log/, where it notes what it got.
    pub fn with_program(driver: &str, id: &str, config: &Value, body: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("program");
        std::fs::create_dir(dir.path().join("log")).unwrap();
        script(&program, &format!("log=$(dirname \"$0\")/log\n{body}"));
        let mut config = config.clone();
        config["binaryPath"] = json!(program);
        let account =
            json!([{ "instanceId": id, "driver": driver, "enabled": true, "config": config }]);
        Self::new(dir, &account, &json!({}))
    }

    /// The host's provider policy leaves every account of this kit out.
    pub fn forbid(&self) {
        let only_another = |s: &mut goat2_contracts::HostSettings| {
            s.allowed_model_providers = vec!["another".to_owned()];
        };
        self.settings.update(only_another).unwrap();
    }

    pub fn call_for(
        &self,
        provider: CloudAgentProviderIdKnown,
        id: &str,
        wake: CloudWakePolicy,
        time: Duration,
    ) -> DriverCall<'_> {
        let target = CloudAccounts::target(&self.providers, id).unwrap();
        let deadline = tokio::time::Instant::now() + time;
        DriverCall::new(provider, id, target, &self.providers, wake, deadline)
    }

    /// What the script noted, or nothing.
    pub fn log(&self, name: &str) -> String {
        std::fs::read_to_string(self.dir.path().join("log").join(name)).unwrap_or_default()
    }

    pub fn note(&self, name: &str) {
        std::fs::write(self.dir.path().join("log").join(name), "").unwrap();
    }

    /// Waits until the script noted something.
    pub async fn noted(&self, name: &str) {
        eventually(name, || self.dir.path().join("log").join(name).exists()).await;
    }

    /// A git and a gh that are scripts. Each notes how it was called.
    pub fn tools(&self, git: &str, gh: &str) -> Tools {
        let make = |name: &str, body: &str| -> PathBuf {
            let path = self.dir.path().join(name);
            let log = self.dir.path().join("log");
            std::fs::create_dir_all(&log).unwrap();
            let notes = format!(
                "printf '%s\\n' \"$@\" > {0}/{name}-args\nprintf '%s\\n' \"$GIT_CONFIG_GLOBAL\" \"$GIT_CONFIG_NOSYSTEM\" \"$GIT_TERMINAL_PROMPT\" \"$HOME\" > {0}/{name}-env",
                log.display()
            );
            script(&path, &format!("{notes}\n{body}"));
            path
        };
        Tools {
            git: make("git", git),
            gh: make("gh", gh),
            limit: SLOW,
        }
    }
}

pub async fn eventually(what: &str, holds: impl Fn() -> bool) {
    for _ in 0..6000 {
        if holds() {
            return;
        }
        // discipline-allow: test-fixed-sleep polls a condition for up to 60 seconds
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("never happened: {what}");
}

pub fn repo(branch: Option<&str>) -> Repository {
    let target = json!({ "remoteUrl": "https://github.com/acme/app", "branch": branch });
    let target = match branch {
        Some(_) => target,
        None => json!({ "remoteUrl": "https://github.com/acme/app" }),
    };
    let Target::Github(repo) = repos::read(&serde_json::from_value(target).unwrap()) else {
        panic!("not a repository")
    };
    repo
}

pub fn input(provider: &str, extra: &Value) -> CloudAgentSpawnRequest {
    let mut input = json!({ "providerId": provider, "prompt": "Fix it" });
    for (name, value) in extra.as_object().unwrap() {
        input[name] = value.clone();
    }
    serde_json::from_value(input).unwrap()
}

pub fn row(
    account: &str,
    session: &str,
    lifecycle: &CloudAgentLifecycle,
    position: Option<&str>,
) -> SessionRow {
    serde_json::from_value(json!({
        "state": {
            "id": "row", "providerId": "codexCloud", "providerInstanceId": account,
            "sessionId": session, "lifecycle": lifecycle,
            "createdAt": "2026-12-24T00:00:00Z", "updatedAt": "2026-12-24T00:00:00Z",
        },
        "streamPosition": position,
    }))
    .unwrap()
}
