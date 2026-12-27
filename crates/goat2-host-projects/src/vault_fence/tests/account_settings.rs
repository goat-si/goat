//! Settings in a home that fenced sessions write to.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use goat2_engine_api::vault_fence::{FenceScope, FencedCommand, HostFence};

use super::super::{ProgramRefusal, SessionFence, SessionInput, VaultFence};
use super::{Host, chosen, file, link, session};

fn on(host: &Host) -> Arc<VaultFence> {
    let fence = host.fence();
    let path = host.path(&[]);
    (fence.programs.record(&path, host.chosen.clone())).unwrap();
    fence
}

fn claim(fence: &VaultFence, path: &Path) -> Result<(), ProgramRefusal> {
    let answer = fence.claim_account(&[], &[path.to_path_buf()]);
    answer.map_err(|refusal| refusal.cause().clone())
}

/// An account whose home is `home`, with one of its settings missing and one a link.
fn account(host: &mut Host, home: &Path) -> [PathBuf; 3] {
    let elsewhere = host.home.join("dotfiles/rules");
    file(&elsewhere.join("own.rules"), "");
    std::fs::create_dir_all(home).unwrap();
    file(&home.join("config.toml"), "model = \"a\"\n");
    link(&home.join("rules"), &elsewhere);
    let settings = ["config.toml", "hooks.json", "rules"].map(|name| home.join(name));
    host.chosen.settings = settings
        .iter()
        .chain([&elsewhere])
        .map(|path| chosen(path))
        .collect();
    settings
}

#[test]
fn settings_count_although_agents_work_in_their_home() {
    for home in [".codex", ".goat2/provider-homes/codex-2"] {
        let mut host = Host::new();
        let home = host.home.join(home);
        let settings = account(&mut host, &home);
        let fence = on(&host);
        let homes = [home.clone()];
        let running = fence.for_session(&SessionInput {
            provider_homes: &homes,
            ..session("t1")
        });
        assert!(
            matches!(running, SessionFence::Request { .. }),
            "{running:?}"
        );
        for path in &settings {
            // Linux cannot keep a name free, so what is missing says nothing there.
            assert_eq!(claim(&fence, path), Ok(()), "{path:?}");
        }
        assert!(
            matches!(
                claim(&fence, &home.join("auth.json")),
                Err(ProgramRefusal::NotRecorded { .. })
            ),
            "nobody named it"
        );
        // One that only a pattern names, made by an agent.
        let profile = home.join("x.config.toml");
        file(&profile, "");
        assert!(matches!(
            claim(&fence, &profile),
            Err(ProgramRefusal::NotRecorded { .. })
        ));
        // What was written down while something ran that can change it does not count.
        host.chosen.settings.push(chosen(&profile));
        drop(running);
        let next = on(&host);
        assert_eq!(
            claim(&next, &settings[0]),
            Ok(()),
            "after a restart of the host"
        );
        assert!(claim(&next, &profile).is_err(), "the list stays as it was");

        std::fs::remove_file(&settings[2]).unwrap();
        link(&settings[2], &host.home.join("src"));
        assert!(matches!(
            claim(&next, &settings[2]),
            Err(ProgramRefusal::CannotProtect { .. })
        ));
    }
}

/// Linux cannot keep its name free. On macOS no fenced program can make it, so there it is from the person.
#[test]
fn a_setting_that_appears_later_counts_only_where_agents_cannot_make_it() {
    let mut host = Host::new();
    let home = host.home.join(".codex");
    let settings = account(&mut host, &home);
    let fence = on(&host);
    assert_eq!(claim(&fence, &settings[1]), Ok(()));
    file(&settings[1], "{}");
    let is_kept_free = cfg!(target_os = "macos");
    assert_eq!(claim(&fence, &settings[1]).is_ok(), is_kept_free);
}

#[test]
fn without_a_machine_that_can_fence_nothing_is_asked() {
    let host = Host::new();
    host.answers(Err("system_unsupported"));
    let fence = host.fence();
    fence.prepare();
    assert_eq!(claim(&fence, Path::new("/nowhere")), Ok(()));
}

/// Needs the launcher: cargo build -p goat2-sandbox.
#[tokio::test]
#[ignore = "starts the real launcher"]
async fn the_real_fence_keeps_settings_and_leaves_the_rest_open() {
    for home in [".codex", ".goat2/provider-homes/codex-2"] {
        let mut host = Host::new();
        let home = host.home.join(home);
        account(&mut host, &home);
        file(&home.join("auth.json"), "old");
        let fence = VaultFence::new(host.with_the_real_launcher());
        (fence.programs.record(&host.path(&[]), host.chosen.clone())).unwrap();
        let scope = FenceScope::Provider {
            home: Some(&home),
            folder: None,
        };
        let request = fence.decide(scope).request().unwrap().unwrap();
        let text = r#"cd "$1"
echo b > config.toml; mv config.toml old; rm config.toml
echo x > new; mv new config.toml
echo '{}' > hooks.json; mkdir hooks.json; ln -s /tmp hooks.json
echo x > rules/planted.rules; rm rules; mv "$1" "$1-moved"
mkdir -p sessions && echo kept > sessions/one && echo new > auth.json && echo done"#;
        let mut command = FencedCommand::new(request, "/bin/sh").args(["-c", text, "sh"]);
        command.as_std_mut().arg(&home);
        let child = command.spawn().unwrap().confirm().await.unwrap();
        let output = child.wait_with_output().await.unwrap();
        let said = String::from_utf8_lossy(&output.stdout);
        let errors = String::from_utf8_lossy(&output.stderr);
        assert!(said.ends_with("done\n"), "{said}\n{errors}");
        let read = |name: &str| std::fs::read_to_string(home.join(name)).unwrap();
        assert_eq!(read("config.toml"), "model = \"a\"\n");
        assert!(
            home.join("rules/own.rules").exists() && !home.join("rules/planted.rules").exists()
        );
        if cfg!(target_os = "macos") {
            assert!(home.join("hooks.json").symlink_metadata().is_err());
        }
        assert_eq!(
            (read("sessions/one").as_str(), read("auth.json").as_str()),
            ("kept\n", "new\n")
        );
    }
}

/// Agents write to such a file through its other name.
#[test]
fn a_script_with_a_second_name_is_refused() {
    let mut host = Host::new();
    let (script, single) = (
        host.home.join("tools/cli.js"),
        host.home.join("tools/one.js"),
    );
    file(&script, "");
    file(&single, "");
    std::fs::hard_link(&script, host.home.join("store-cli.js")).unwrap();
    host.chosen.settings = [&script, &single].map(|path| chosen(path)).into();
    let fence = on(&host);
    assert_eq!(claim(&fence, &single), Ok(()));
    let refused = claim(&fence, &script);
    assert!(
        matches!(refused, Err(ProgramRefusal::CannotProtect { .. })),
        "{refused:?}"
    );
}

/// `source ~/dots/../shared.zsh` leads elsewhere when `dots` is a link.
#[cfg(target_os = "macos")]
#[test]
#[ignore = "starts the real launcher: build goat2-sandbox first"]
fn nobody_replaces_a_folder_that_a_startup_file_climbs_from() {
    let host = Host::new();
    file(
        &host.home.join(".zshrc"),
        "source ~/dots/../shared.zsh
",
    );
    std::fs::create_dir_all(host.home.join("dots")).unwrap();
    let fence = VaultFence::new(host.with_the_real_launcher());
    let ran = |script: &str| {
        let work = host.home.join("work");
        std::fs::create_dir_all(&work).unwrap();
        let scope = FenceScope::Work {
            folder: &work,
            private_folders: &[],
        };
        let goat2_engine_api::vault_fence::FenceDecision::Fenced(request) = fence.decide(scope)
        else {
            panic!("no fence");
        };
        let command = FencedCommand::new(request, "/bin/sh").args(["-c", script]);
        let child = command.spawn_std().unwrap().confirm_blocking().unwrap();
        child.wait_with_output().unwrap().status.success()
    };
    let home = host.home.display();
    for attack in [
        format!("echo x > {home}/shared.zsh"),
        format!("rmdir {home}/dots"),
        format!("mv {home}/dots {home}/other"),
    ] {
        assert!(!ran(&attack), "{attack}");
    }
    assert!(
        ran(&format!("echo x > {home}/dots/mine")),
        "the folder stays open"
    );
}
