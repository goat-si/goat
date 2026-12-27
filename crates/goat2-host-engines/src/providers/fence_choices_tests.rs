use std::collections::BTreeSet;
use std::os::unix::fs::symlink;

use serde_json::json;

use super::super::Providers;
use super::super::SECRETS_FILE;
use super::super::secrets_wal::{SECRETS_WAL_FILE, SecretsWal, sha256_hex};
use super::*;

/// A person with a scratch home folder, and GOAT's data folder in it.
struct Person {
    home: PathBuf,
    data: PathBuf,
}

/// Run the test `name` again in a process of its own whose home folder is a scratch one. Settings and drivers take the home
/// folder from the environment, and the one of whoever runs the tests is none of their business.
fn in_own_home(name: &str, test: impl FnOnce(&Person)) {
    const MARK: &str = "FENCE_CHOICES_TEST_HOME";
    if let Some(home) = std::env::var_os(MARK) {
        let home = PathBuf::from(home);
        let data = home.join("goat");
        std::fs::create_dir(&data).unwrap();
        return test(&Person { home, data });
    }
    let dir = tempfile::tempdir().unwrap();
    let home = std::fs::canonicalize(dir.path()).unwrap();
    let mut again = std::process::Command::new(std::env::current_exe().unwrap());
    goat2_engine_api::process::scrub_host_runtime_env(&mut again);
    for name in [
        "CODEX_HOME",
        "CLAUDE_CONFIG_DIR",
        "USERPROFILE",
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
        "XDG_CACHE_HOME",
        "XDG_STATE_HOME",
        "OPENCODE_CONFIG",
        "OPENCODE_CONFIG_DIR",
        "OPENCODE_CONFIG_CONTENT",
        "OPENCODE_TUI_CONFIG",
    ] {
        again.env_remove(name);
    }
    let output = again
        .args([
            "--exact",
            &format!("providers::fence_choices::tests::{name}"),
        ])
        .args(["--nocapture", "--test-threads=1"])
        .env("HOME", &home)
        .env(MARK, &home)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{text}\n{errors}");
    assert!(text.contains("1 passed"), "{text}");
}

fn write(path: &Path, text: &str) -> PathBuf {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
    path.to_path_buf()
}

impl Person {
    fn accounts(&self, accounts: serde_json::Value, values: serde_json::Value) {
        write(&self.data.join(FILE), &accounts.to_string());
        write(&self.data.join(SECRETS_FILE), &values.to_string());
    }

    fn chosen(&self) -> Chosen {
        chosen(&self.data, &[])
    }
}

fn account(
    id: &str,
    driver: &str,
    config: serde_json::Value,
    variables: &[&str],
) -> serde_json::Value {
    json!({
        "instanceId": id, "driver": driver, "enabled": true, "displayName": format!("Work {id}"),
        "config": config, "environment": variables,
    })
}

/// Every setting that chose `path`.
fn sources(choices: &[Choice], path: &Path) -> Vec<String> {
    let of_path = choices.iter().filter(|choice| choice.path == path);
    of_path.map(|choice| choice.source.clone()).collect()
}

fn refusals(chosen: &Chosen, account: &str) -> Vec<String> {
    (chosen.refused.iter())
        .filter(|refused| refused.is_about(account))
        .map(|refused| refused.refusal.to_string())
        .collect()
}

#[test]
fn every_setting_that_names_a_program_is_a_choice() {
    in_own_home("every_setting_that_names_a_program_is_a_choice", |person| {
        let script = write(&person.home.join("agent/cli.js"), "");
        let hook = write(&person.home.join("agent/hook.js"), "");
        let bare = json!({"source": "local", "commandPath": "my-agent"});
        person.accounts(
            json!([
                account("codex", "codex", json!({"binaryPath": "/own/codex"}), &["NODE_OPTIONS"]),
                account("grok", "grok", json!({"binaryPath": "~/bin/grok", "grokLegacyBinaryPath": "~/old/grok"}), &[]),
                account("local", "acpRegistry", json!({
                    "source": "local", "commandPath": "~/bin/node", "commandArgs": format!("{} acp", script.display()),
                }), &[]),
                account("bare", "acpRegistry", bare, &[]),
                account("slash", "acpRegistry", json!({"source": "local", "commandPath": "bin/agent"}), &[]),
            ]),
            json!({"codex": {"NODE_OPTIONS": format!("--require {}", hook.display())}}),
        );
        let host = |variable, driver, program: &str| HostProgram {
            variable,
            driver,
            program: program.into(),
        };
        let chosen = chosen(
            &person.data,
            &[
                host("GOAT2_FX_BIN", "fx", "/own/fx"),
                host("GOAT2_ANTIGRAVITY_BIN", "antigravity", "./agy"),
            ],
        );
        for (path, account, setting) in [
            (
                PathBuf::from("/own/codex"),
                "Work codex (Codex)",
                "binaryPath",
            ),
            (
                person.home.join("bin/grok"),
                "Work grok (Grok)",
                "binaryPath",
            ),
            (
                person.home.join("old/grok"),
                "Work grok (Grok)",
                "grokLegacyBinaryPath",
            ),
            (person.home.join("bin/node"), "Work local", "commandPath"),
            // Looked for on PATH later, as its start does.
            ("my-agent".into(), "Work bare", "commandPath"),
            ("/own/fx".into(), "", "GOAT2_FX_BIN"),
        ] {
            let found = sources(&chosen.programs, &path);
            assert!(
                matches!(&found[..], [one] if one.contains(account) && one.contains(setting)),
                "{path:?} {found:?}"
            );
        }
        for (path, account, setting) in [
            (&script, "Work local", "commandArgs"),
            (&hook, "Work codex (Codex)", "NODE_OPTIONS"),
        ] {
            let found = sources(&chosen.arguments, path);
            assert!(
                matches!(&found[..], [one] if one.contains(account) && one.contains(setting)),
                "{path:?} {found:?}"
            );
        }
        assert!(
            refusals(&chosen, "slash")
                .iter()
                .any(|text| text.contains("commandPath"))
        );
        assert!(
            refusals(&chosen, "antigravity")
                .iter()
                .any(|text| text.contains("GOAT2_ANTIGRAVITY_BIN"))
        );
    });
}

#[test]
fn every_setting_that_names_a_home_is_a_choice() {
    in_own_home("every_setting_that_names_a_home_is_a_choice", |person| {
        let variables = json!({
            "HOME": "/homes/a", "XDG_CONFIG_HOME": "/homes/b", "XDG_DATA_DIRS": "/homes/c:/homes/d",
            "MUSE_HOME": "/homes/e", "PI_CODING_AGENT_DIR": "~/pi", "XDG_CURRENT_DESKTOP": "/homes/none",
            "OTHER": "/homes/none", "OMO_CODING_AGENT_DIR": "~/omo", "SENPI_CODING_AGENT_DIR": "~/engine",
            "OMO_CODING_AGENT_SESSION_DIR": "~/omo-sessions",
            "SENPI_CODING_AGENT_SESSION_DIR": "/homes/engine-sessions",
        });
        let names: Vec<&str> = variables
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        person.accounts(
            json!([
                account(
                    "muse-2",
                    "muse",
                    json!({"homePath": "/homes/f", "shadowHomePath": "~/muse-2"}),
                    &names
                ),
                account("muse", "muse", json!({}), &["HOME", "XDG_STATE_HOME"]),
            ]),
            json!({"muse-2": variables, "muse": {"HOME": "~/x", "XDG_STATE_HOME": "state"}}),
        );
        let chosen = person.chosen();
        for (path, setting) in [
            (PathBuf::from("/homes/a"), "variable HOME"),
            ("/homes/b".into(), "XDG_CONFIG_HOME"),
            ("/homes/c".into(), "XDG_DATA_DIRS"),
            ("/homes/d".into(), "XDG_DATA_DIRS"),
            ("/homes/e".into(), "MUSE_HOME"),
            (person.home.join("pi"), "PI_CODING_AGENT_DIR"),
            (person.home.join("omo"), "OMO_CODING_AGENT_DIR"),
            (person.home.join("engine"), "SENPI_CODING_AGENT_DIR"),
            (
                person.home.join("omo-sessions"),
                "OMO_CODING_AGENT_SESSION_DIR",
            ),
            (
                "/homes/engine-sessions".into(),
                "SENPI_CODING_AGENT_SESSION_DIR",
            ),
            ("/homes/f".into(), "homePath"),
            (person.home.join("muse-2"), "private home folder"),
        ] {
            let found = sources(&chosen.homes, &path);
            assert!(
                matches!(&found[..], [one] if one.contains(setting) && one.contains("Work muse-2 (Muse Code)")),
                "{path:?} {found:?}"
            );
        }
        assert!(sources(&chosen.homes, Path::new("/homes/none")).is_empty());
        // Nobody expands these two, so they start from the work folder.
        let refused = refusals(&chosen, "muse").join("\n");
        assert!(
            refused.contains("variable HOME") && refused.contains("XDG_STATE_HOME"),
            "{refused}"
        );
    });
}

#[test]
fn an_account_whose_settings_lead_to_what_agents_change_is_refused_by_name() {
    in_own_home(
        "an_account_whose_settings_lead_to_what_agents_change_is_refused_by_name",
        |person| {
            let local = |command: &str, args: &str| json!({"source": "local", "commandPath": command, "commandArgs": args});
            person.accounts(
            json!([
                account("script", "acpRegistry", local("node", "agent.js"), &[]),
                account("npx", "acpRegistry", local("npx", "-y some-agent"), &[]),
                account("options", "claudeAgent", json!({}), &["NODE_OPTIONS"]),
                account("loader", "claudeAgent", json!({}), &["DYLD_INSERT_LIBRARIES", "NODE_PATH"]),
                account("launch", "claudeAgent", json!({"launchArgs": "--settings work.json"}), &[]),
                account("fine", "claudeAgent", json!({}), &["ANTHROPIC_MODEL"]),
            ]),
            json!({
                "options": {"NODE_OPTIONS": "--require ./hook.js"},
                "loader": {"DYLD_INSERT_LIBRARIES": "/own/lib.dylib", "NODE_PATH": "/own/modules"},
                "fine": {"ANTHROPIC_MODEL": "x"},
            }),
        );
            let chosen = person.chosen();
            for (id, settings) in [
                ("script", &["commandArgs"][..]),
                ("npx", &["commandArgs"]),
                ("options", &["NODE_OPTIONS"]),
                ("loader", &["DYLD_INSERT_LIBRARIES", "NODE_PATH"]),
                ("launch", &["launchArgs"]),
            ] {
                let text = refusals(&chosen, id).join("\n");
                assert!(text.contains(&format!("Work {id}")), "{id}: {text}");
                assert!(
                    settings.iter().all(|setting| text.contains(setting)),
                    "{id}: {text}"
                );
                assert!(!text.contains("/own/"), "{text}");
            }
            assert_eq!(refusals(&chosen, "fine"), [""; 0]);
        },
    );
}

#[test]
fn files_that_cannot_be_read_count_for_nothing_and_stay_as_they_are() {
    in_own_home(
        "files_that_cannot_be_read_count_for_nothing_and_stay_as_they_are",
        |person| {
            let accounts = json!([account(
                "claudeAgent",
                "claudeAgent",
                json!({"binaryPath": "/own/claude"}),
                &["HOME"]
            )]);
            person.accounts(
                accounts.clone(),
                json!({"claudeAgent": {"HOME": "/homes/a"}}),
            );
            let names = || -> BTreeSet<_> {
                std::fs::read_dir(&person.data)
                    .unwrap()
                    .map(|entry| entry.unwrap().file_name())
                    .collect()
            };
            let before = names();
            // The values are damaged. What does not depend on them still counts.
            write(
                &person.data.join(SECRETS_FILE),
                r#"{"claudeAgent": {"HOME": "sk-canary" "#,
            );
            let chosen = person.chosen();
            assert_eq!(sources(&chosen.programs, Path::new("/own/claude")).len(), 1);
            assert!(sources(&chosen.homes, Path::new("/homes/a")).is_empty());
            let text = refusals(&chosen, "claudeAgent").join("\n");
            assert!(
                text.contains("provider-secrets.json") && !text.contains("canary"),
                "{text}"
            );
            // The accounts are damaged, so nobody knows any of them.
            let broken =
                r#"[{"instanceId": "claudeAgent", "driver": "claudeAgent", "enabled": "canary"}]"#;
            write(&person.data.join(FILE), broken);
            let chosen = person.chosen();
            assert!(
                chosen.programs.is_empty() && chosen.homes.is_empty(),
                "{chosen:?}"
            );
            for id in ["claudeAgent", "codex"] {
                let text = refusals(&chosen, id).join("\n");
                assert!(
                    text.contains(FILE) && text.contains("damaged") && !text.contains("canary"),
                    "{text}"
                );
            }
            assert_eq!(
                std::fs::read_to_string(person.data.join(FILE)).unwrap(),
                broken
            );
            assert_eq!(names(), before);
            // A folder in its place cannot be read either.
            std::fs::remove_file(person.data.join(FILE)).unwrap();
            std::fs::create_dir(person.data.join(FILE)).unwrap();
            assert!(!refusals(&person.chosen(), "codex").is_empty());
        },
    );
}

#[test]
fn an_interrupted_save_counts_as_the_next_start_will_finish_it() {
    in_own_home(
        "an_interrupted_save_counts_as_the_next_start_will_finish_it",
        |person| {
            let of = |home: &str| json!({"claudeAgent": {"HOME": home}});
            person.accounts(
                json!([account("claudeAgent", "claudeAgent", json!({}), &["HOME"])]),
                of("/homes/new"),
            );
            let digest = sha256_hex(&std::fs::read(person.data.join(FILE)).unwrap());
            let journal = |previous: &str, expected: &str| {
                let journal = SecretsWal {
                    previous_providers_sha256: Some(previous.to_owned()),
                    expected_providers_sha256: expected.to_owned(),
                    previous_secrets: serde_json::from_value(of("/homes/old")).unwrap(),
                    previous_secrets_existed: true,
                };
                let text = serde_json::to_string(&journal).unwrap();
                write(&person.data.join(SECRETS_WAL_FILE), &text);
            };
            let files = [FILE, SECRETS_FILE, SECRETS_WAL_FILE].map(|name| person.data.join(name));
            for (previous, expected, home) in [
                (&*digest, "other", Some("/homes/old")),
                ("other", &*digest, Some("/homes/new")),
                ("other", "another", None),
            ] {
                journal(previous, expected);
                let read = || files.clone().map(|file| std::fs::read(file).unwrap());
                let before = read();
                let chosen = person.chosen();
                for each in ["/homes/old", "/homes/new"] {
                    let is_there = !sources(&chosen.homes, Path::new(each)).is_empty();
                    assert_eq!(is_there, home == Some(each), "{each} {home:?}");
                }
                assert_eq!(refusals(&chosen, "claudeAgent").is_empty(), home.is_some());
                assert_eq!(read(), before, "it changes nothing");
            }
            std::fs::write(&files[2], "{damaged").unwrap();
            assert!(!refusals(&person.chosen(), "claudeAgent").is_empty());
        },
    );
}

const KEYRING: &str = "cli_auth_credentials_store = 'keyring'";

#[test]
fn a_codex_account_with_its_sign_in_in_the_keychain_brings_every_home_it_reads() {
    in_own_home(
        "a_codex_account_with_its_sign_in_in_the_keychain_brings_every_home_it_reads",
        |person| {
            let shared = person.home.join(".codex");
            let settings = write(&person.home.join("dotfiles/codex.toml"), KEYRING);
            std::fs::create_dir(&shared).unwrap();
            symlink(&settings, shared.join("config.toml")).unwrap();
            person.accounts(
                json!([account("codex-2", "codex", json!({}), &[])]),
                json!({}),
            );
            let private = person.data.join("provider-homes/codex-2");
            std::fs::create_dir_all(&private).unwrap();
            symlink(shared.join("config.toml"), private.join("config.toml")).unwrap();
            let chosen = person.chosen();
            // The default account is in the Keychain too, so nobody runs fenced on this home.
            assert_eq!(refusals(&chosen, "codex-2"), [""; 0]);
            assert_eq!(sources(&chosen.homes, &shared).len(), 2);
            assert_eq!(sources(&chosen.homes, &settings).len(), 2);
            assert_eq!(sources(&chosen.homes, &private).len(), 1);
        },
    );
}

#[test]
fn a_keychain_account_that_shares_its_home_with_a_fenced_one_is_refused() {
    in_own_home(
        "a_keychain_account_that_shares_its_home_with_a_fenced_one_is_refused",
        |person| {
            // With auto, Codex uses the Keychain until there is a file.
            let shared = person.home.join(".codex");
            write(
                &shared.join("config.toml"),
                "cli_auth_credentials_store = 'auto'",
            );
            write(&shared.join("auth.json"), "{}");
            std::fs::create_dir(person.home.join("other")).unwrap();
            symlink(&shared, person.home.join("other/link")).unwrap();
            let linked = json!({"homePath": "~/other/link/skills"});
            person.accounts(
                json!([
                    account("codex-2", "codex", json!({}), &[]),
                    account("claude-2", "claudeAgent", linked, &[]),
                    account(
                        "claude-3",
                        "claudeAgent",
                        json!({"homePath": "~/.claude"}),
                        &[]
                    ),
                ]),
                json!({}),
            );
            let chosen = person.chosen();
            let text = refusals(&chosen, "codex-2").join("\n");
            assert!(
                text.contains("Work codex-2 (Codex)") && text.contains("Keychain"),
                "{text}"
            );
            assert!(text.contains("the account Codex,"), "{text}");
            // Another provider's home in it, under another name.
            let text = refusals(&chosen, "claude-2").join("\n");
            assert!(
                text.contains("homePath") && text.contains("the account Codex,"),
                "{text}"
            );
            assert_eq!(refusals(&chosen, "codex"), [""; 0]);
            // Fenced agents of the default account go on writing to it.
            let homes: Vec<_> = chosen
                .homes
                .iter()
                .filter(|home| real(&home.path).starts_with(&shared))
                .collect();
            assert!(homes.is_empty(), "{homes:?}");
            assert_eq!(
                sources(&chosen.homes, &person.home.join(".claude")).len(),
                1
            );
        },
    );
}

/// Its sessions write there. Read-only homes would stop them.
#[test]
fn the_homes_of_an_account_that_runs_fenced_stay_open() {
    in_own_home(
        "the_homes_of_an_account_that_runs_fenced_stay_open",
        |person| {
            let config = json!({"homePath": "~/work", "binaryPath": "/own/codex"});
            person.accounts(
                json!([account("codex-2", "codex", config, &["HOME"])]),
                json!({"codex-2": {"HOME": person.home.join("other")}}),
            );
            let chosen = person.chosen();
            assert_eq!(refusals(&chosen, "codex-2"), [""; 0]);
            let own = chosen
                .homes
                .iter()
                .filter(|home| home.source.contains("Work codex-2"));
            assert_eq!(own.count(), 0, "{:?}", chosen.homes);
            assert_eq!(sources(&chosen.programs, Path::new("/own/codex")).len(), 1);
        },
    );
}

#[test]
fn the_persons_own_claude_folder_counts_only_when_an_account_uses_it() {
    in_own_home(
        "the_persons_own_claude_folder_counts_only_when_an_account_uses_it",
        |person| {
            std::fs::create_dir(person.home.join(".claude")).unwrap();
            let of_claude = |chosen: &Chosen| -> Vec<PathBuf> {
                let homes = chosen.homes.iter().filter(|home| {
                    home.source.contains("(Claude Code)") || home.source.ends_with("Claude Code")
                });
                homes
                    .map(|home| home.path.clone())
                    .filter(|home| home.starts_with(&person.home))
                    .collect()
            };
            assert_eq!(
                of_claude(&person.chosen()),
                [person.data.join("claude-home")]
            );
            person.accounts(
                json!([account(
                    "claude-2",
                    "claudeAgent",
                    json!({"homePath": "~/.claude"}),
                    &[]
                )]),
                json!({}),
            );
            assert!(of_claude(&person.chosen()).contains(&person.home.join(".claude")));
            assert!(!of_claude(&person.chosen()).contains(&person.home.join(".claude.json")));
        },
    );
}

#[test]
fn a_driver_that_does_not_say_what_it_reads_is_refused() {
    in_own_home(
        "a_driver_that_does_not_say_what_it_reads_is_refused",
        |person| {
            person.accounts(
                json!([account("pi-2", "pi", json!({"binaryPath": "/own/pi"}), &[])]),
                json!({}),
            );
            let chosen = person.chosen();
            for driver in built_in_drivers().into_iter().chain(["pi-2"]) {
                let says = matches!(driver, "codex" | "claudeAgent" | "opencode");
                let refused = refusals(&chosen, driver);
                let is_refused = refused.iter().any(|text| text.contains(FILES_UNKNOWN));
                assert_eq!(is_refused, !says, "{driver}: {refused:?}");
            }
            // Agents still must not change its program.
            assert_eq!(sources(&chosen.programs, Path::new("/own/pi")).len(), 1);
        },
    );
}

#[test]
fn the_accounts_are_those_that_a_host_opens() {
    in_own_home("the_accounts_are_those_that_a_host_opens", |person| {
        person.accounts(
            json!([account(
                "claude-2",
                "claudeAgent",
                json!({"homePath": "~/work", "launchArgs": "--model x"}),
                &["HOME"]
            )]),
            json!({"claude-2": {"HOME": "/homes/a", "LEFT_OVER": "x"}}),
        );
        let mut factories: BTreeMap<String, std::sync::Arc<dyn EngineFactory>> =
            crate::engine::sdk::host_sdk_factories(&person.data);
        for (driver, factory) in crate::engine::acp::acp_factories(&person.data, None, None, None) {
            factories.insert(driver, std::sync::Arc::new(factory));
        }
        let codex = crate::engine::codex::codex_factory(&person.data, None);
        factories.insert("codex".into(), std::sync::Arc::new(codex));
        let claude = crate::engine::claude::claude_factory(&person.data, None);
        factories.insert("claudeAgent".into(), std::sync::Arc::new(claude));
        let drivers: BTreeSet<&str> = factories.keys().map(String::as_str).collect();
        assert_eq!(drivers, built_in_drivers().into_iter().collect());

        let mut saved = saved::read(&person.data).unwrap();
        saved::add_default_slots(&mut saved.instances, built_in_drivers());
        let providers = Providers::open(&person.data, factories);
        assert_eq!(providers.instance_ids().len(), saved.instances.len());
        let secrets = saved.secrets.unwrap();
        for instance in &saved.instances {
            let id = &instance.instance_id;
            let opened = providers.instance(id).unwrap();
            let planned = planned_target(&person.data.join(HOMES), instance, secrets.get(id));
            assert!(providers.target_of(&opened) == planned, "{id}");
        }
    });
}

/// GOAT must not look for a program that nobody wrote down.
#[test]
fn every_program_that_goat_looks_for_by_name_is_known() {
    let names = program_names();
    let driver = |name: &str| RECIPES.iter().find(|recipe| recipe.driver == name);
    for name in built_in_drivers() {
        let binary = driver(name).map_or("mhc", |recipe| recipe.binary);
        assert!(names.iter().any(|known| known == binary), "{name}");
    }
    let codex = goat2_engine_codex::CodexEngineOptions::default().program;
    let claude = goat2_engine_claude::ClaudeEngineOptions::default()
        .launch
        .binary;
    for program in [
        codex,
        claude,
        goat2_engine_cursor::args::DEFAULT_PROGRAM.into(),
    ] {
        assert!(
            names.iter().any(|known| Path::new(known) == program),
            "{program:?}"
        );
    }
    for name in [
        "agent",
        "agy_acp_server",
        "omp",
        "mcode",
        "npx",
        "uv",
        "uvx",
    ] {
        assert!(names.iter().any(|known| known == name), "{name}");
    }
}

#[test]
fn no_secret_leaves_with_the_choices_or_the_reasons() {
    in_own_home(
        "no_secret_leaves_with_the_choices_or_the_reasons",
        |person| {
            let args = json!({
                "source": "local", "commandPath": "node", "commandArgs": "agent.js --key sk-canary-1 --token=/canary-2+x",
                "launchArgs": "--api-key canary-3",
            });
            person.accounts(
            json!([
                account("local", "acpRegistry", args.clone(), &["API_KEY", "NODE_OPTIONS", "HOME"]),
                account("other", "acpRegistry", json!({
                    "source": "local", "commandPath": "agent", "commandArgs": "--token=/canary-2+x",
                }), &[]),
                account("claude-2", "claudeAgent", json!({"launchArgs": "--settings canary-3"}), &["ANTHROPIC_API_KEY"]),
                json!({
                    "instanceId": "opencode", "driver": "opencode", "enabled": true, "secretConfig": ["serverPassword"],
                }),
            ]),
            json!({
                "local": {"API_KEY": "/canary-4", "NODE_OPTIONS": "--require canary-5", "HOME": "canary-6"},
                "claude-2": {"ANTHROPIC_API_KEY": "canary-7"},
                "opencode": {"__config__:serverPassword": "canary-8"},
                "gone": {"API_KEY": "canary-9"},
            }),
        );
            let chosen = person.chosen();
            for id in ["local", "other", "claude-2"] {
                assert!(!refusals(&chosen, id).is_empty(), "{id}");
            }
            let texts: Vec<String> = chosen
                .refused
                .iter()
                .map(|refused| refused.refusal.to_string())
                .collect();
            let all = format!("{chosen:?}\n{texts:?}");
            assert!(!all.contains("canary"), "{all}");
        },
    );
}

/// Claude runs without the fence and its home is closed to agents. The scripts that its settings name are elsewhere.
#[test]
fn a_script_of_claudes_settings_is_kept_also_while_it_is_missing() {
    in_own_home(
        "a_script_of_claudes_settings_is_kept_also_while_it_is_missing",
        |person| {
            let settings = json!({"hooks": {"Stop": [{"hooks": [
                {"type": "command", "command": "~/bin/there.sh"},
                {"type": "command", "command": "~/bin/missing.sh"},
            ]}]}});
            write(
                &person.home.join(".claude/settings.json"),
                &settings.to_string(),
            );
            let there = write(&person.home.join("bin/there.sh"), "");
            person.accounts(
                json!([account(
                    "claudeAgent",
                    "claudeAgent",
                    json!({"homePath": "~/.claude"}),
                    &[]
                )]),
                json!({}),
            );
            let chosen = person.chosen();
            for script in [there, person.home.join("bin/missing.sh")] {
                assert_eq!(sources(&chosen.settings, &script).len(), 1, "{script:?}");
                assert!(sources(&chosen.homes, &script).is_empty(), "{script:?}");
            }
        },
    );
}

/// OpenCode runs without the fence, so agents may change neither its folders nor what its settings run.
#[test]
fn an_opencode_account_brings_its_folders_and_the_scripts_of_its_settings() {
    in_own_home(
        "an_opencode_account_brings_its_folders_and_the_scripts_of_its_settings",
        |person| {
            let script = person.home.join("bin/server.js");
            let config = person.home.join(".config/opencode");
            let settings = |command: serde_json::Value| {
                let settings = json!({"mcp": {"a": {"type": "local", "command": command}}});
                write(&config.join("opencode.json"), &settings.to_string());
            };
            let external = json!({"serverUrl": "http://127.0.0.1:4096"});
            person.accounts(
                json!([account("opencode-2", "opencode", external, &[])]),
                json!({}),
            );
            settings(json!(["node", script, "--api-key", "/canary+key/x"]));
            let chosen = person.chosen();
            assert_eq!(refusals(&chosen, "opencode"), [""; 0]);
            for folder in [
                config.clone(),
                person.home.join(".local/share/opencode"),
                person.home.join(".opencode"),
            ] {
                let found = sources(&chosen.homes, &folder);
                assert!(
                    matches!(&found[..], [one] if one.contains("OpenCode")),
                    "{folder:?} {found:?}"
                );
            }
            assert_eq!(sources(&chosen.settings, &script).len(), 1);
            assert!(!format!("{chosen:?}").contains("canary"));
            // Nobody knows what a server that somebody else started reads.
            let text = refusals(&chosen, "opencode-2").join("\n");
            assert!(text.contains("started by somebody else"), "{text}");
            // Settings that cannot be read as a whole refuse the account.
            settings(json!(["{env:NOT_SET"]));
            write(&config.join("opencode.jsonc"), "{damaged");
            assert!(!refusals(&person.chosen(), "opencode").is_empty());
        },
    );
}
