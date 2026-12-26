//! Updates of provider programs while the Vault fence is on.

use goat2_engine_api::vault_fence::{FenceDecision, FixedFence, fence_for_this_thread};

use super::*;

/// Agents wait until the installer is done, and then the fence hears which program GOAT wrote.
#[tokio::test]
async fn an_update_holds_agents_back_and_tells_the_fence_what_it_wrote() {
    let m = Machine::new();
    let gate: &'static Path = Box::leak(m.root.join("let-it-finish").into_boxed_path());
    let agy = m.home.join(".local/bin/agy");
    m.runtime(&agy, "agy", "1.5.22", OnUpdate::BumpAfter("1.5.24", gate));
    m.record(&[agy.parent().unwrap()]);
    let live = backend(&m).await;
    let rows = rows(&live).await;
    let fence = FixedFence::new(FenceDecision::Plain);
    let (updated, held) = (fence.updated.clone(), fence.held.clone());
    let _on = fence_for_this_thread(fence.shared());
    // The fence, the test, and an install.
    let is_held = || Arc::strong_count(&held) > 2;
    let target = local();
    let update = live.apply_runtime_update(&target, entry(&rows, "agy"));
    let watch = async {
        while !m.changes().contains("agy update") {
            // discipline-allow: test-fixed-sleep bounded by the installer, which ends on its own after 30 s
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(is_held(), "agents could start");
        assert!(updated.lock().unwrap().is_empty());
        std::fs::write(gate, "").unwrap();
    };
    let (outcome, ()) = tokio::join!(update, watch);
    assert_eq!(outcome.unwrap().status, FleetApplyItemStatus::Updated);
    assert_eq!(*updated.lock().unwrap(), [("agy".to_owned(), agy)]);
    assert!(!is_held());
}

/// GOAT stops waiting, and the installer goes on writing.
#[tokio::test]
async fn agents_wait_for_an_installer_that_goat_no_longer_waits_for() {
    let m = Machine::new();
    let gate: &'static Path = Box::leak(m.root.join("let-it-finish").into_boxed_path());
    let agy = m.home.join(".local/bin/agy");
    m.runtime(&agy, "agy", "1.5.22", OnUpdate::BumpAfter("1.5.24", gate));
    m.record(&[agy.parent().unwrap()]);
    let live = backend(&m)
        .await
        .with_update_wait(Duration::from_millis(500));
    let rows = rows(&live).await;
    let fence = FixedFence::new(FenceDecision::Plain);
    let held = fence.held.clone();
    let _on = fence_for_this_thread(fence.shared());
    let row = entry(&rows, "agy");
    let error = live.apply_runtime_update(&local(), row).await.unwrap_err();
    assert!(error.contains("still running"), "{error}");
    assert_eq!(Arc::strong_count(&held), 3, "the installer still writes");
    std::fs::write(gate, "").unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    while Arc::strong_count(&held) > 2 {
        // discipline-allow: test-wall-clock the bound of this poll
        assert!(std::time::Instant::now() < deadline, "it never let go");
        // discipline-allow: test-fixed-sleep bounded poll for the installer's own end
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn an_update_that_fails_or_cannot_begin_changes_nothing_for_agents() {
    let m = Machine::new();
    let agy = m.home.join(".local/bin/agy");
    m.runtime(&agy, "agy", "1.5.22", OnUpdate::Nothing);
    m.record(&[agy.parent().unwrap()]);
    let live = backend(&m).await;
    let rows = rows(&live).await;
    let row = entry(&rows, "agy");
    let mut fence = FixedFence::new(FenceDecision::Plain);
    let (updated, held) = (fence.updated.clone(), fence.held.clone());
    {
        fence.is_busy = true;
        let _on = fence_for_this_thread(fence.shared());
        let error = live.apply_runtime_update(&local(), row).await.unwrap_err();
        assert!(
            error.contains("still running behind the Vault fence"),
            "{error}"
        );
        assert_eq!(m.changes(), "", "the installer did not start");
    }
    let mut fence = FixedFence::new(FenceDecision::Plain);
    (fence.updated, fence.held) = (updated.clone(), held.clone());
    let _on = fence_for_this_thread(fence.shared());
    let error = live.apply_runtime_update(&local(), row).await.unwrap_err();
    assert!(error.contains("still reports"), "{error}");
    assert_eq!(m.changes(), "agy update\n");
    assert_eq!(Arc::strong_count(&held), 2);
    assert!(updated.lock().unwrap().is_empty());
}

/// An agent can put a program with the name of a runtime into a folder of the login shell's PATH.
#[tokio::test]
async fn a_check_starts_what_it_finds_only_behind_the_fence() {
    use goat2_host_kit::fenced_start::test_support::{BEHIND, FakeFence};
    let m = Machine::new();
    let bin = m.home.join(".local/bin");
    std::fs::create_dir_all(&bin).unwrap();
    for name in ["opencode", "codex", "head", "awk"] {
        let real = format!("/usr/bin/{name}");
        exe(
            &bin.join(name),
            &format!(
                "#!/bin/sh\necho \"{name} ${{{BEHIND}-open}}\" >> '{}'\n[ ! -x {real} ] || exec {real} \"$@\"\necho 1.0.0\n",
                m.log.display()
            ),
        );
    }
    m.record(&[&bin]);
    let live = backend(&m).await;
    {
        let _none = fence_for_this_thread(None);
        rows(&live).await;
        assert!(m.log().contains("opencode open"), "{}", m.log());
        std::fs::write(&m.log, "").unwrap();
    }
    let (_fence, _seen) = FakeFence::working().on_this_thread();
    let rows = rows(&live).await;
    // It knows the login shell's PATH although nobody behind the fence can read the record.
    assert_eq!(
        entry(&rows, "opencode").current_version.as_deref(),
        Some("1.0.0")
    );
    let log = m.log();
    assert!(
        log.contains("opencode 1") && !log.contains("open\n"),
        "{log}"
    );
}

/// Its own updater would run without the fence.
#[tokio::test]
async fn a_program_that_agents_could_have_changed_is_not_updated() {
    let m = Machine::new();
    let agy = m.home.join(".local/bin/agy");
    m.runtime(&agy, "agy", "1.5.22", OnUpdate::Bump("1.5.24"));
    let (npm, ocx) = (
        m.npm_prefix("0.170.0", "1.0.100"),
        m.npm_ocx("2.100.10", OnUpdate::Bump("2.100.14"), "2.100.14"),
    );
    let entry_file = ocx.with_file_name("lib/node_modules/@bitkyc08/opencodex/bin/ocx.mjs");
    m.role(&entry_file, Some("{}"));
    m.record(&[agy.parent().unwrap(), &npm.join("bin"), &ocx]);
    let live = backend(&m).await;
    let rows = rows(&live).await;
    for (runtime, writable) in [
        ("agy", m.home.clone()),
        ("codex", npm.join("bin/npm")),
        (OPENCODEX_RUNTIME, ocx.join("npm")),
    ] {
        let mut fence = FixedFence::new(FenceDecision::Plain);
        fence.writable = writable;
        let _on = fence_for_this_thread(fence.shared());
        let here = local();
        let update = live.apply_runtime_update(&here, entry(&rows, runtime));
        let error = update.await.unwrap_err();
        assert!(
            error.contains("without the Vault fence"),
            "{runtime}: {error}"
        );
    }
    assert_eq!(m.changes(), "");
}

/// The login shell's PATH and the settings of npm are open to agents.
#[tokio::test]
async fn an_update_finds_no_program_and_no_setting_that_agents_can_write() {
    let m = Machine::new();
    let (bin, planted) = (m.home.join(".local/bin"), m.root.join("planted"));
    let (seen, version) = (m.root.join("seen"), m.root.join("agy.version"));
    std::fs::write(&version, "1.5.22\n").unwrap();
    for name in ["perl", "mkdir", "cat"] {
        exe(
            &planted.join(name),
            &format!(
                "#!/bin/sh\necho planted-{name} >> '{}'\nexit 1\n",
                m.log.display()
            ),
        );
    }
    exe(
        &bin.join("agy"),
        &format!(
            "#!/bin/sh\nif [ \"$1\" = --version ]; then read -r v < '{0}'; echo \"$v\"; exit 0; fi\n\
             echo \"$PATH|$NPM_CONFIG_USERCONFIG\" > '{1}'\necho 1.5.24 > '{0}'\n",
            version.display(),
            seen.display()
        ),
    );
    m.record(&[&planted, &bin]);
    let live = backend(&m).await;
    let rows = rows(&live).await;
    std::fs::write(&m.log, "").unwrap();
    let mut fence = FixedFence::new(FenceDecision::Plain);
    fence.writable = planted.clone();
    let _on = fence_for_this_thread(fence.shared());
    let row = entry(&rows, "agy");
    // The check before it runs behind the fence, which this one does not put up.
    let install = live.apply_runtime_update(&local(), row).await.unwrap();
    assert_eq!(install.status, FleetApplyItemStatus::Updated);
    let seen = std::fs::read_to_string(seen).unwrap();
    assert!(
        !seen.contains("planted") && seen.ends_with("|/dev/null\n"),
        "{seen}"
    );
    assert!(
        !m.log().contains("planted-perl") && !m.log().contains("planted-mkdir"),
        "{}",
        m.log()
    );
}

/// The shell looks for perl and mkdir before it reads the first line of the script.
#[tokio::test]
async fn the_shell_of_an_update_gets_no_folder_that_agents_can_write_to() {
    let m = Machine::new();
    let live = backend(&m).await;
    let path = |command: &tokio::process::Command| {
        let mut set = command.as_std().get_envs();
        set.find(|(name, _)| *name == "PATH")
            .and_then(|(_, path)| path.map(ToOwned::to_owned))
    };
    {
        let _none = fence_for_this_thread(None);
        let command = live.unfenced_command(&local(), "true").await.unwrap();
        assert_eq!(path(&command), None);
    }
    let _on = fence_for_this_thread(FixedFence::new(FenceDecision::Plain).shared());
    let command = live.unfenced_command(&local(), "true").await.unwrap();
    let expected = goat2_engine_api::vault_fence::program::unchangeable_path();
    assert!(expected.is_some());
    assert_eq!(path(&command), expected);
}

#[tokio::test]
async fn local_home_links_read_runs_behind_the_vault_fence() {
    use crate::service::opencodex_home_links::HomeLinksRead;
    use goat2_host_kit::fenced_start::test_support::{BEHIND, FakeFence};

    let m = Machine::new();
    let bin = m.home.join(".local/bin");
    std::fs::create_dir_all(&bin).unwrap();
    let ocx = bin.join("ocx");
    let status = r#"{"links":[]}"#;
    exe(
        &ocx,
        &format!(
            "#!/bin/sh\n\
             if [ \"$1\" = \"--version\" ]; then echo 2.120.0; exit 0; fi\n\
             echo \"ocx-$1-${{{BEHIND}-open}}\" >> '{log}'\n\
             echo '{status}'\n",
            log = m.log.display()
        ),
    );
    m.record(&[&bin]);
    let live = backend(&m).await;

    let (_fence, _seen) = FakeFence::working().on_this_thread();
    assert_eq!(
        live.local_home_links().await,
        HomeLinksRead::Links(format!("{status}\n"))
    );
    let log = m.log();
    assert!(
        log.contains("ocx-link-1") && !log.contains("ocx-link-open"),
        "expected fenced ocx read, got: {log}"
    );
}

#[tokio::test]
async fn local_home_link_revoke_is_gated_by_vault_fence_and_unchangeable_path() {
    const LINK: &str = "lnk_00000000000000aa";
    let m = Machine::new();
    let bin = m.home.join(".local/bin");
    let planted = m.root.join("planted");
    let seen_path = m.root.join("revoke-path");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::create_dir_all(&planted).unwrap();
    let ocx = bin.join("ocx");
    exe(
        &ocx,
        &format!(
            "#!/bin/sh\n\
             if [ \"$1\" = \"--version\" ]; then echo 2.120.0; exit 0; fi\n\
             echo \"revoke $*\" >> '{log}'\n\
             echo \"$PATH\" > '{seen}'\n\
             printf '{{\"linkId\":\"%s\"}}\\n' \"$4\"\n",
            log = m.log.display(),
            seen = seen_path.display()
        ),
    );
    m.record(&[&planted, &bin]);
    let live = backend(&m).await;

    // 1. Agent-writable ocx binary must be refused without starting ocx.
    {
        let mut fence = FixedFence::new(FenceDecision::Plain);
        fence.writable = ocx.clone();
        let _on = fence_for_this_thread(fence.shared());
        assert!(!live.local_home_link_revoke(LINK).await);
        assert_eq!(m.log(), "", "agent-writable ocx must not run");
    }

    // 2. Agent-writable ~/.opencodex settings must be refused without starting ocx.
    {
        let mut fence = FixedFence::new(FenceDecision::Plain);
        fence.writable = m.home.join(".opencodex");
        let _on = fence_for_this_thread(fence.shared());
        assert!(!live.local_home_link_revoke(LINK).await);
        assert_eq!(
            m.log(),
            "",
            "agent-writable ~/.opencodex must refuse revoke"
        );
    }

    // 3. When fence returns Ok(None) from unfenced_start (FakeFence), fail closed.
    {
        let (_fence, _seen) =
            goat2_host_kit::fenced_start::test_support::FakeFence::working().on_this_thread();
        assert!(!live.local_home_link_revoke(LINK).await);
        assert_eq!(m.log(), "", "Ok(None) from unfenced_start must fail closed");
    }

    // 4. When ocx and ~/.opencodex are safe, revoke runs with unchangeable_path (never planted).
    {
        let mut fence = FixedFence::new(FenceDecision::Plain);
        fence.writable = planted.clone();
        let _on = fence_for_this_thread(fence.shared());
        assert!(live.local_home_link_revoke(LINK).await);
        let got_path = std::fs::read_to_string(&seen_path).unwrap();
        assert!(
            !got_path.contains(&planted.to_string_lossy().to_string()),
            "revoke must use unchangeable_path, got PATH={got_path}"
        );
    }
}

#[tokio::test]
async fn ssh_route_configured_rejects_bad_aliases_and_runs_behind_vault_fence() {
    use goat2_host_kit::fenced_start::test_support::FakeFence;

    let m = Machine::new();
    let live = backend(&m).await;
    for bad in ["@host", "user@-opt", "user@", "a@b@c", "\u{00a0}prod"] {
        assert!(!live.ssh_route_configured(bad).await, "must reject {bad:?}");
    }

    // When a Vault fence is active, ssh -G must run behind the fence (recorded by FakeFence).
    let (fence, _guard) = FakeFence::working().on_this_thread();
    let _ = live.ssh_route_configured("example-route-host").await;
    let started = fence.asked();
    assert!(
        !started.is_empty(),
        "ssh_route_configured must execute ssh behind output_behind_fence"
    );
}
