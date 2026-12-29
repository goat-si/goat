use std::path::PathBuf;

use goat2_contracts::CodexHooksRequest;
use goat2_engine_api::vault_fence::{fence_for_this_thread, run_as_own_device};

use super::super::fence_support_tests::{Fence, Host, Patch, in_own_home};
use super::super::{FILE, SECRETS_FILE};
use super::*;

const SECRET: &str = "canary-secret-value";

fn name(test: &str) -> String {
    format!("providers::fence_change::tests::{test}")
}

fn on() -> (Arc<Fence>, goat2_engine_api::vault_fence::ThreadFence) {
    let fence = Arc::new(Fence::default());
    let installed = fence_for_this_thread(Some(fence.clone()));
    (fence, installed)
}

/// Both files as they are on the disk.
fn files(data: &Path) -> [Vec<u8>; 2] {
    [FILE, SECRETS_FILE].map(|name| std::fs::read(data.join(name)).unwrap_or_default())
}

fn refused(answer: Result<Option<String>, ProviderRefusal>) -> String {
    match answer {
        Err(ProviderRefusal::NotAllowed(text)) => text,
        other => panic!("{other:?}"),
    }
}

/// (what, driver, settings, variables). Each names something that the account runs or reads.
const GUARDED: &[(&str, &str, Patch<'static>, Patch<'static>)] = &[
    (
        "program",
        "claudeAgent",
        &[("binaryPath", Some("/work/x"))],
        &[],
    ),
    ("home", "claudeAgent", &[("homePath", Some("/work/x"))], &[]),
    (
        "private home",
        "codex",
        &[("shadowHomePath", Some("/work/x"))],
        &[],
    ),
    (
        "arguments",
        "claudeAgent",
        &[("launchArgs", Some("--settings x"))],
        &[],
    ),
    (
        "address",
        "opencode",
        &[("serverUrl", Some("http://127.0.0.1:1"))],
        &[],
    ),
    (
        "old program",
        "grok",
        &[("grokLegacyBinaryPath", Some("/work/x"))],
        &[],
    ),
    (
        "private address",
        "grok",
        &[("grokPrivateEndpoint", Some("https://x.example"))],
        &[],
    ),
    (
        "route",
        "grok",
        &[("grokOcxPassthrough", Some("true"))],
        &[],
    ),
    (
        "variable",
        "claudeAgent",
        &[],
        &[("SOME_NAME", Some(SECRET))],
    ),
];

#[test]
fn only_the_persons_own_device_changes_what_an_account_runs_or_reads() {
    let test = "only_the_persons_own_device_changes_what_an_account_runs_or_reads";
    in_own_home(&name(test), async |home| {
        let host = Host::open(home);
        for (_, driver, ..) in GUARDED {
            // Before the setting went on.
            host.set(&format!("{driver}-2"), driver, &[], &[])
                .await
                .unwrap();
        }
        let (fence, _on) = on();
        for (what, driver, config, variables) in GUARDED {
            let known = format!("{driver}-2");
            for id in [known.as_str(), "new"] {
                let before = files(home);
                let text = refused(host.set(id, driver, config, variables).await);
                assert!(text.contains("own window"), "{what}: {text}");
                assert!(!text.contains("/work") && !text.contains(SECRET), "{text}");
                assert_eq!(files(home), before, "{what}: nothing is saved");
            }
            assert!(fence.changes.lock().unwrap().is_empty(), "{what}");
            let set = host.set(&known, driver, config, variables);
            assert_eq!(run_as_own_device(set).await, Ok(None), "{what}");
            let changes = std::mem::take(&mut *fence.changes.lock().unwrap());
            assert_eq!(changes.len(), 1, "{what}");
            assert_eq!(changes[0].accounts, std::slice::from_ref(&known));
            assert!(changes[0].chosen.is_some(), "{what}");
            assert!(!format!("{changes:?}").contains(SECRET), "{what}");
            // To take it away is a change too, and so is another value under the same name.
            for value in [None, Some("/work/y")] {
                let new = |patch: Patch<'static>| -> Vec<_> {
                    patch.iter().map(|(name, _)| (*name, value)).collect()
                };
                let (config, variables) = (new(config), new(variables));
                if value.is_some() && !["program", "home", "variable"].contains(what) {
                    continue;
                }
                refused(host.set(&known, driver, &config, &variables).await);
            }
        }
    });
}

#[test]
fn harmless_changes_stay_open_to_everybody() {
    let test = "harmless_changes_stay_open_to_everybody";
    in_own_home(&name(test), async |home| {
        let host = Host::open(home);
        let own = [("binaryPath", Some("/own/claude"))];
        host.set("claude-2", "claudeAgent", &own, &[("A_KEY", Some(SECRET))])
            .await
            .unwrap();
        let (fence, _on) = on();
        let whole = |enabled, name: &str| ProviderInstance {
            instance_id: "claude-2".into(),
            driver: "claudeAgent".into(),
            enabled,
            display_name: Some(name.into()),
            ..ProviderInstance::default()
        };
        host.set_whole(whole(false, "Work"), &[], &[])
            .await
            .unwrap();
        let models = [
            ("codeMode", Some("off")),
            ("autoCompactWindow", Some("300000")),
            // The same value as before, as a form sends it.
            ("binaryPath", Some("/own/claude")),
        ];
        host.set_whole(whole(true, "Home"), &models, &[])
            .await
            .unwrap();
        let providers = &host.providers;
        providers
            .patch_existing_instance(&host, "claude-2", Some(false), None)
            .unwrap();
        providers
            .set_display_name(&host, "claudeAgent", "claude-2", None)
            .unwrap();
        assert!(fence.changes.lock().unwrap().is_empty());
        // A new account with nothing of its own. The fence hears of it, and that nobody chose anything.
        host.set("claude-3", "claudeAgent", &[("codeMode", Some("off"))], &[])
            .await
            .unwrap();
        providers.delete_instance(&host, "claude-3").unwrap();
        let changes = fence.changes.lock().unwrap();
        assert_eq!(changes.len(), 2);
        for change in &*changes {
            assert_eq!(change.accounts, ["claude-3"]);
            assert_eq!(change.chosen, None);
        }
    });
}

/// The command of an agent can run in a task that a person's command started.
#[test]
fn a_task_that_a_persons_command_started_is_refused() {
    let test = "a_task_that_a_persons_command_started_is_refused";
    in_own_home(&name(test), async |home| {
        let host = Host::open(home);
        let (_fence, _on) = on();
        let task = host.clone();
        let answer = run_as_own_device(async move {
            let program = [("binaryPath", Some("/work/x"))];
            let set = async move { task.set("codex", "codex", &program, &[]).await };
            tokio::spawn(set).await.unwrap()
        });
        refused(answer.await);
    });
}

#[test]
fn without_a_fence_everything_is_as_before() {
    let test = "without_a_fence_everything_is_as_before";
    in_own_home(&name(test), async |home| {
        let host = Host::open(home);
        for (what, driver, config, variables) in GUARDED {
            let id = format!("{driver}-2");
            let set = host.set(&id, driver, config, variables).await;
            assert_eq!(set, Ok(None), "{what}");
        }
        let hook = "HOME".to_owned();
        let values = BTreeMap::from([(hook, "/somewhere".to_owned())]);
        (host.providers)
            .store_sign_in_environment(&host, "codex", values)
            .unwrap();
        host.providers.delete_instance(&host, "grok-2").unwrap();
        check_hooks_change().unwrap();
    });
}

/// Only what the change names now. What the disk did meanwhile, or another account names, is not the person's choice.
#[test]
fn the_fence_hears_what_the_person_chose_and_nothing_else() {
    let test = "the_fence_hears_what_the_person_chose_and_nothing_else";
    in_own_home(&name(test), async |home| {
        let host = Host::open(home);
        let (script, other) = (home.join("work/hook.js"), home.join("own/hook.js"));
        std::fs::create_dir(home.join("own")).unwrap();
        std::fs::write(&other, "").unwrap();
        let missing = format!("--require {}", script.display());
        let program = [("binaryPath", Some("/own/claude"))];
        host.set(
            "claude-2",
            "claudeAgent",
            &program,
            &[("NODE_OPTIONS", Some(&missing))],
        )
        .await
        .unwrap();
        // An agent puts it there.
        std::fs::create_dir(home.join("work")).unwrap();
        std::fs::write(&script, "").unwrap();
        let (fence, _on) = on();
        *fence.reasons.lock().unwrap() = vec![ProgramRefusal::NotRecorded {
            name: "the new one".into(),
        }];
        let new = [("binaryPath", Some("/own/claude-new"))];
        let set = host.set("claude-2", "claudeAgent", &new, &[]);
        let note = run_as_own_device(set).await.unwrap().unwrap();
        assert!(
            note.contains("saved") && note.contains("the new one"),
            "{note}"
        );
        let paths = |choices: &[Choice]| -> Vec<PathBuf> {
            choices.iter().map(|choice| choice.path.clone()).collect()
        };
        let last = || fence.changes.lock().unwrap().pop().unwrap().chosen.unwrap();
        let chosen = last();
        assert_eq!(paths(&chosen.programs), [PathBuf::from("/own/claude-new")]);
        assert!(
            chosen.arguments.is_empty() && chosen.homes.is_empty(),
            "{chosen:?}"
        );
        assert_eq!(chosen.programs[0].account.as_deref(), Some("claude-2"));

        let repaired = format!("--require {}", other.display());
        let set = [("NODE_OPTIONS", Some(&*repaired))];
        run_as_own_device(host.set("claude-2", "claudeAgent", &[], &set))
            .await
            .unwrap();
        assert_eq!(paths(&last().arguments), [other]);
    });
}

/// A home that a fenced account writes to is refused for others. When that account goes, the home would count again.
#[test]
fn an_account_whose_removal_changes_another_one_stays() {
    let test = "an_account_whose_removal_changes_another_one_stays";
    in_own_home(&name(test), async |home| {
        let shared = home.join("shared");
        std::fs::create_dir_all(shared.join("skills")).unwrap();
        std::fs::write(shared.join("auth.json"), "{}").unwrap();
        std::fs::write(
            shared.join("config.toml"),
            "cli_auth_credentials_store = 'file'",
        )
        .unwrap();
        let host = Host::open(home);
        let at = shared.display().to_string();
        let inner = shared.join("skills").display().to_string();
        host.set("codex-2", "codex", &[("homePath", Some(&at))], &[])
            .await
            .unwrap();
        host.set(
            "claude-2",
            "claudeAgent",
            &[("homePath", Some(&inner))],
            &[],
        )
        .await
        .unwrap();
        let (_fence, _on) = on();
        let before = files(home);
        let answer = host.providers.delete_instance(&host, "codex-2");
        assert!(refused(answer.map(|()| None)).contains("shares its home"));
        assert_eq!(files(home), before);
        // The other one changes nothing for anybody.
        host.providers.delete_instance(&host, "claude-2").unwrap();
        host.providers.delete_instance(&host, "codex-2").unwrap();
    });
}

#[test]
fn a_person_removes_every_account() {
    let test = "a_person_removes_every_account";
    in_own_home(&name(test), async |home| {
        let host = Host::open(home);
        let program = [("binaryPath", Some("/own/claude"))];
        host.set("claude-2", "claudeAgent", &program, &[])
            .await
            .unwrap();
        let (fence, _on) = on();
        run_as_own_device(async { host.providers.delete_instance(&host, "claude-2") })
            .await
            .unwrap();
        let change = fence.changes.lock().unwrap().pop().unwrap();
        assert_eq!(change.accounts, ["claude-2"]);
        assert_eq!(change.chosen, Some(Chosen::default()));
    });
}

#[test]
fn an_import_that_names_programs_needs_the_person() {
    let test = "an_import_that_names_programs_needs_the_person";
    in_own_home(&name(test), async |home| {
        let host = Host::open(home);
        let imported = |config: &[(&str, &str)]| {
            let pairs = config.iter();
            vec![ProviderInstance {
                instance_id: "claude-2".into(),
                driver: "claudeAgent".into(),
                enabled: true,
                config: pairs
                    .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                    .collect(),
                ..ProviderInstance::default()
            }]
        };
        let (fence, _on) = on();
        let import =
            |config: &[(&str, &str)]| host.providers.import_if_absent(&host, imported(config));
        let named = [("binaryPath", "/work/x")];
        refused(import(&named).map(|_| None));
        assert!(!home.join(FILE).exists());
        // From another thread, as the command does it.
        let done = run_as_own_device(async {
            let sender = goat2_engine_api::vault_fence::Sender::of_this_task();
            sender.run(|| import(&named))
        });
        assert_eq!(done.await, Ok(Some(1)));
        let change = fence.changes.lock().unwrap().pop().unwrap();
        assert_eq!(change.chosen.unwrap().programs.len(), 1);
        std::fs::remove_file(home.join(FILE)).unwrap();
    });
}

/// The provider's program names the variables of a sign-in, and whoever signs in gives the values.
#[test]
fn a_sign_in_brings_a_key_and_no_files() {
    let test = "a_sign_in_brings_a_key_and_no_files";
    in_own_home(&name(test), async |home| {
        let host = Host::open(home);
        host.set("claude-2", "claudeAgent", &[], &[]).await.unwrap();
        let (_fence, _on) = on();
        let store = |name: &str, value: &str| {
            let values = BTreeMap::from([(name.to_owned(), value.to_owned())]);
            (host.providers).store_sign_in_environment(&host, "claude-2", values)
        };
        store("ANTHROPIC_API_KEY", SECRET).unwrap();
        let before = files(home);
        for (name, value) in [
            ("HOME", "/work/agent"),
            ("NODE_OPTIONS", "--require /work/x.js"),
            ("NODE_PATH", "/work/modules"),
        ] {
            let text = store(name, value).unwrap_err();
            assert!(!text.contains("/work"), "{text}");
            assert_eq!(files(home), before, "{name}");
        }
        (host.providers)
            .forget_sign_in_environment(&host, "claude-2")
            .unwrap();
    });
}

#[test]
fn only_the_person_changes_which_hooks_run() {
    let test = "only_the_person_changes_which_hooks_run";
    in_own_home(&name(test), async |home| {
        let host = Host::open(home);
        let (_fence, _on) = on();
        let update = || {
            let request = CodexHooksRequest::Update {
                instance_id: None,
                cwd: None,
                thread_id: None,
                updates: Vec::new(),
            };
            host.providers.handle_codex_hooks(&host, request, None)
        };
        let answer = update().await;
        assert!(
            matches!(answer, Err(ProviderRefusal::NotAllowed(_))),
            "{answer:?}"
        );
        // The fake engine knows no hooks. It was asked, so nobody was refused.
        let answer = run_as_own_device(update()).await;
        assert!(
            !matches!(answer, Err(ProviderRefusal::NotAllowed(_))),
            "{answer:?}"
        );
        let list = CodexHooksRequest::List {
            instance_id: None,
            cwd: None,
            thread_id: None,
            force_refresh: None,
        };
        let answer = host.providers.handle_codex_hooks(&host, list, None).await;
        assert!(
            !matches!(answer, Err(ProviderRefusal::NotAllowed(_))),
            "{answer:?}"
        );
    });
}

fn collect_provider_sources(root: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>) {
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_provider_sources(root, &path, out);
            continue;
        }
        let name = path.file_name().unwrap().to_string_lossy();
        if !name.ends_with(".rs") || name.ends_with("_tests.rs") || name == "tests.rs" {
            continue;
        }
        let rel = path
            .strip_prefix(root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        out.push((rel, path));
    }
}

/// Every function that saves the accounts is known here. One that is new has to ask [Before::admit], or say below why its
/// change cannot lead an account to other files.
#[test]
fn every_function_that_saves_the_accounts_is_known() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/providers");
    let mut files = Vec::new();
    collect_provider_sources(&folder, &folder, &mut files);
    let mut found = Vec::new();
    for (name, path) in files {
        let text = std::fs::read_to_string(&path).unwrap();
        let text = text
            .split("\n#[cfg(test)]\nmod ")
            .next()
            .unwrap()
            .to_owned();
        let mut function = "";
        for line in text.lines() {
            if let Some((_, rest)) = line.split_once("fn ")
                && !line.trim_start().starts_with("//")
            {
                function = rest.split(['(', '<']).next().unwrap();
            }
            let saves = [
                "save(&self.path",
                "save_private(&self.secrets_path",
                "save_private_bytes(&self.path",
                "save_private_if_absent(&self.path",
            ];
            if saves.iter().any(|save| line.contains(save)) {
                found.push(format!("{name}: {function}"));
            }
        }
    }
    found.sort();
    found.dedup();
    assert_eq!(
        found,
        [
            // store_sign_in_environment asks check_sign_in_values. forget_sign_in_environment only takes values away.
            "auth/environment.rs: commit_secrets_and_instances_wal",
            "instances.rs: delete_instance",
            "instances.rs: import_if_absent",
            // On or off, and the code mode.
            "instances.rs: patch_existing_instance",
            "instances.rs: set_display_name",
            "instances.rs: write_instance",
            // Whether GOAT found the provider's program.
            "refresh.rs: save_decided",
        ]
    );
}
