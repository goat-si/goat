//! #4437: the decommission state machine, wipe guardrails and power-off hook checks.

use super::*;
use goat2_contracts::MachineDecommissionMode;

fn opts() -> MachineDecommissionOptions {
    MachineDecommissionOptions::default()
}

fn status(
    r: &MachineDecommissionRecord,
    st: MachineDecommissionStage,
) -> MachineDecommissionStageStatus {
    r.stage(st).unwrap().status
}

#[test]
fn unsafe_options_are_refused_before_anything_runs() {
    let mut o = opts();
    o.wipe.goat_data = true;
    o.uninstall = false;
    assert_eq!(validate_options(&o).unwrap_err().reason, "invalid_options");
    o.uninstall = true;
    o.leave_mesh = false;
    assert_eq!(validate_options(&o).unwrap_err().reason, "invalid_options");
    o.leave_mesh = true;
    assert!(validate_options(&o).is_ok());
    o.wait_timeout_secs = MAX_DECOMMISSION_WAIT_SECS + 1;
    assert!(validate_options(&o).is_err());
}

#[test]
fn a_new_record_skips_what_was_not_asked_for_and_runs_in_order() {
    let mut o = opts();
    o.uninstall = false;
    o.forget_across_fleet = false;
    let r = new_record("cc-11", None, None, o, false, 10);
    assert_eq!(r.state, MachineDecommissionState::Running);
    assert_eq!(
        status(&r, MachineDecommissionStage::UninstallWipe),
        MachineDecommissionStageStatus::Skipped
    );
    assert_eq!(
        status(&r, MachineDecommissionStage::FleetForget),
        MachineDecommissionStageStatus::Skipped
    );
    assert_eq!(
        status(&r, MachineDecommissionStage::PoweroffHook),
        MachineDecommissionStageStatus::Skipped
    );
    assert_eq!(
        status(&r, MachineDecommissionStage::PenLeave),
        MachineDecommissionStageStatus::Pending
    );
    assert_eq!(next_stage(&r), Some(MachineDecommissionStage::Drain));
    let order: Vec<_> = r.stages.iter().map(|s| s.stage).collect();
    assert_eq!(order, MachineDecommissionStage::ALL.to_vec());

    let dry = new_record("cc-11", None, None, opts(), true, 10);
    assert_eq!(dry.state, MachineDecommissionState::Planned);
}

#[test]
fn the_opencodex_cleanup_runs_before_the_first_retiring_stage_and_never_for_old_records() {
    let at = |uninstall: bool, wipe_caches: bool, leave: bool, forget: bool| {
        let mut o = opts();
        o.uninstall = uninstall;
        o.wipe.caches = wipe_caches;
        o.leave_mesh = leave;
        o.forget_across_fleet = forget;
        opencodex_cleanup_stage(&new_record("cc-11", None, None, o, false, 10))
    };
    assert_eq!(
        at(true, false, true, true),
        Some(MachineDecommissionStage::UninstallWipe)
    );
    // A caches-only wipe does not retire the machine, but it runs before a later leave.
    assert_eq!(
        at(false, true, true, true),
        Some(MachineDecommissionStage::UninstallWipe)
    );
    assert_eq!(
        at(false, false, true, true),
        Some(MachineDecommissionStage::PenLeave)
    );
    assert_eq!(
        at(false, false, false, true),
        Some(MachineDecommissionStage::FleetForget)
    );
    // Caches only, or power-off only: the machine stays in the fleet and keeps its link.
    assert_eq!(at(false, true, false, false), None);
    let mut power_off_only = opts();
    power_off_only.uninstall = false;
    power_off_only.leave_mesh = false;
    power_off_only.forget_across_fleet = false;
    power_off_only.power_off = goat2_contracts::MachineDecommissionPowerOff::ProviderHook;
    let r = new_record("cc-11", None, None, power_off_only, false, 10);
    assert_eq!(r.opencodex_cleanup, Some(false));
    assert_eq!(opencodex_cleanup_stage(&r), None);
    // A record written before the cleanup existed has no flag and never runs it.
    let mut old = new_record("cc-11", None, None, opts(), false, 10);
    old.opencodex_cleanup = None;
    assert_eq!(opencodex_cleanup_stage(&old), None);
    // The dry run shows it.
    assert_eq!(
        new_record("cc-11", None, None, opts(), true, 10).opencodex_cleanup,
        Some(true)
    );
}

#[test]
fn stages_advance_wait_fail_and_resume_from_the_failed_stage() {
    let mut r = new_record("cc-11", None, None, opts(), false, 1);
    set_stage(
        &mut r,
        MachineDecommissionStage::Drain,
        MachineDecommissionStageStatus::Running,
        StageUpdate::default(),
        2,
    );
    set_stage(
        &mut r,
        MachineDecommissionStage::Drain,
        MachineDecommissionStageStatus::Done,
        StageUpdate::detail("drained"),
        3,
    );
    assert_eq!(
        r.stage(MachineDecommissionStage::Drain).unwrap().attempts,
        1
    );
    assert_eq!(next_stage(&r), Some(MachineDecommissionStage::WaitRuns));
    set_stage(
        &mut r,
        MachineDecommissionStage::WaitRuns,
        MachineDecommissionStageStatus::Waiting,
        StageUpdate::detail("1 run"),
        4,
    );
    assert_eq!(r.state, MachineDecommissionState::Waiting);
    set_stage(
        &mut r,
        MachineDecommissionStage::WaitRuns,
        MachineDecommissionStageStatus::Failed,
        StageUpdate::detail("timeout").with_reason("wait_timeout"),
        5,
    );
    assert_eq!(r.state, MachineDecommissionState::Failed);

    // Other options never take over a stored decommission.
    let mut other = opts();
    other.mode = MachineDecommissionMode::FailIfBusy;
    assert_eq!(
        resume(&mut r, &other, 6).unwrap_err().reason,
        "options_changed"
    );
    resume(&mut r, &opts(), 6).unwrap();
    assert_eq!(r.state, MachineDecommissionState::Running);
    assert_eq!(next_stage(&r), Some(MachineDecommissionStage::WaitRuns));
    assert_eq!(
        status(&r, MachineDecommissionStage::Drain),
        MachineDecommissionStageStatus::Done,
        "a done stage never runs again"
    );

    for st in [
        MachineDecommissionStage::WaitRuns,
        MachineDecommissionStage::UninstallWipe,
        MachineDecommissionStage::PenLeave,
        MachineDecommissionStage::FleetForget,
    ] {
        set_stage(
            &mut r,
            st,
            MachineDecommissionStageStatus::Done,
            StageUpdate::default(),
            7,
        );
    }
    assert_eq!(r.state, MachineDecommissionState::Done);
    assert_eq!(abort(&mut r, 8).unwrap_err().reason, "already_done");
}

#[test]
fn abort_stops_a_waiting_decommission_and_a_new_call_resumes_it() {
    let mut r = new_record("cc-11", None, None, opts(), false, 1);
    set_stage(
        &mut r,
        MachineDecommissionStage::Drain,
        MachineDecommissionStageStatus::Done,
        StageUpdate::default(),
        2,
    );
    set_stage(
        &mut r,
        MachineDecommissionStage::WaitRuns,
        MachineDecommissionStageStatus::Waiting,
        StageUpdate::default(),
        3,
    );
    assert!(!machine_side_started(&r));
    assert_eq!(abort(&mut r, 4).unwrap(), None);
    assert_eq!(r.state, MachineDecommissionState::Aborted);
    let wait = r.stage(MachineDecommissionStage::WaitRuns).unwrap();
    assert_eq!(wait.status, MachineDecommissionStageStatus::Failed);
    assert_eq!(wait.reason.as_deref(), Some("aborted"));
    // A later stage update never revives an aborted record on its own.
    set_stage(
        &mut r,
        MachineDecommissionStage::WaitRuns,
        MachineDecommissionStageStatus::Done,
        StageUpdate::default(),
        5,
    );
    assert_eq!(r.state, MachineDecommissionState::Aborted);
    resume(&mut r, &opts(), 6).unwrap();
    assert_eq!(r.state, MachineDecommissionState::Running);
}

#[test]
fn abort_reports_a_stage_that_already_started_and_its_real_outcome_is_kept() {
    let mut r = new_record("cc-11", None, None, opts(), false, 1);
    set_stage(
        &mut r,
        MachineDecommissionStage::Drain,
        MachineDecommissionStageStatus::Done,
        StageUpdate::default(),
        2,
    );
    set_stage(
        &mut r,
        MachineDecommissionStage::WaitRuns,
        MachineDecommissionStageStatus::Done,
        StageUpdate::default(),
        2,
    );
    set_stage(
        &mut r,
        MachineDecommissionStage::UninstallWipe,
        MachineDecommissionStageStatus::Running,
        StageUpdate::default(),
        3,
    );
    assert_eq!(
        abort(&mut r, 4).unwrap(),
        Some(MachineDecommissionStage::UninstallWipe)
    );
    assert_eq!(
        r.stage(MachineDecommissionStage::UninstallWipe)
            .unwrap()
            .status,
        MachineDecommissionStageStatus::Running,
        "its side effect is under way"
    );
    set_stage(
        &mut r,
        MachineDecommissionStage::UninstallWipe,
        MachineDecommissionStageStatus::Done,
        StageUpdate::detail("handed off"),
        5,
    );
    assert_eq!(
        r.state,
        MachineDecommissionState::Aborted,
        "nothing after it runs"
    );
    assert_eq!(next_stage(&r), Some(MachineDecommissionStage::PenLeave));
}

fn roots(dir: &Path) -> WipeRoots {
    WipeRoots {
        home: dir.join("home/me"),
        data_dir: dir.join("home/me/.goat2"),
    }
}

// Unix path literals (Windows paths need a drive prefix to be absolute).
#[cfg(unix)]
#[test]
fn the_wipe_plan_names_only_goat_paths_with_the_data_folder_last() {
    let base = PathBuf::from("/srv");
    let r = roots(&base);
    let plan = plan_wipe(
        &MachineDecommissionWipe {
            goat_data: true,
            worktrees: true,
            provider_auth: true,
            caches: true,
        },
        &r,
    )
    .unwrap();
    let paths: Vec<_> = plan.iter().map(|t| t.path.clone()).collect();
    assert_eq!(paths.first().unwrap(), &r.data_dir.join("worktrees"));
    assert_eq!(paths.last().unwrap(), &r.data_dir);
    assert!(paths.contains(&r.home.join(".cache/goat2")));
    assert!(paths.contains(&r.home.join(".codex/auth.json")));
    assert!(
        !paths.iter().any(|p| p.to_string_lossy().contains(".ssh")),
        "SSH keys are never wiped"
    );
    assert!(
        plan_wipe(&MachineDecommissionWipe::default(), &r)
            .unwrap()
            .is_empty()
    );
}

// Unix path literals (Windows paths need a drive prefix to be absolute).
#[cfg(unix)]
#[test]
fn guardrails_refuse_root_home_parents_dot_dot_and_foreign_paths() {
    let r = roots(Path::new("/srv"));
    let t = |category, p: &str| WipeTarget {
        category,
        path: PathBuf::from(p),
    };
    for bad in [
        t(WipeCategory::Caches, "/"),
        t(WipeCategory::Caches, "/srv/home/me"),
        t(WipeCategory::Caches, "/srv/home"),
        t(WipeCategory::Caches, "/srv/home/me/../other"),
        t(WipeCategory::Caches, "relative/path"),
        t(WipeCategory::ProviderAuth, "/etc/passwd"),
        t(WipeCategory::GoatData, "/srv/home/me/.goat2-other"),
        t(WipeCategory::Worktrees, "/srv/home/me/code"),
        t(WipeCategory::Worktrees, "/srv/home/me/.goat2"),
    ] {
        assert_eq!(
            check_wipe_path(&bad, &r).unwrap_err().reason,
            "unsafe_wipe_path",
            "{bad:?}"
        );
    }
    // A data folder outside home is fine only when it is at least two folders deep.
    let shallow = WipeRoots {
        home: PathBuf::from("/root"),
        data_dir: PathBuf::from("/goat2"),
    };
    assert!(check_wipe_path(&t(WipeCategory::GoatData, "/goat2"), &shallow).is_err());
    let deep = WipeRoots {
        home: PathBuf::from("/root"),
        data_dir: PathBuf::from("/var/goat2"),
    };
    assert!(check_wipe_path(&t(WipeCategory::GoatData, "/var/goat2"), &deep).is_ok());
    // A data folder that is the home folder itself is never wiped.
    let home_is_data = WipeRoots {
        home: PathBuf::from("/root"),
        data_dir: PathBuf::from("/root"),
    };
    assert!(
        plan_wipe(
            &MachineDecommissionWipe {
                goat_data: true,
                ..Default::default()
            },
            &home_is_data
        )
        .is_err()
    );
}

#[test]
fn execute_wipe_removes_targets_and_never_follows_a_link() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    let r = roots(&base);
    let outside = base.join("outside");
    std::fs::create_dir_all(outside.join("keep")).unwrap();
    std::fs::write(outside.join("keep/file"), b"x").unwrap();
    std::fs::create_dir_all(r.data_dir.join("worktrees/a")).unwrap();
    std::fs::write(r.data_dir.join("worktrees/a/f"), b"x").unwrap();
    std::fs::write(r.data_dir.join("host.json"), b"{}").unwrap();
    std::fs::create_dir_all(r.home.join(".codex")).unwrap();
    std::fs::write(r.home.join(".codex/auth.json"), b"{}").unwrap();
    std::fs::write(r.home.join(".codex/config.toml"), b"keep").unwrap();
    std::fs::create_dir_all(r.home.join(".cache")).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, r.home.join(".cache/goat2")).unwrap();

    let plan = plan_wipe(
        &MachineDecommissionWipe {
            goat_data: true,
            worktrees: true,
            provider_auth: true,
            caches: true,
        },
        &r,
    )
    .unwrap();
    let results = execute_wipe(&plan, &r);
    let outcome = |p: &Path| results.iter().find(|(t, _)| t.path == p).unwrap().1.clone();
    assert_eq!(outcome(&r.data_dir.join("worktrees")), WipeOutcome::Removed);
    assert_eq!(outcome(&r.data_dir), WipeOutcome::Removed);
    assert_eq!(
        outcome(&r.home.join(".codex/auth.json")),
        WipeOutcome::Removed
    );
    assert_eq!(
        outcome(&r.home.join(".claude/.credentials.json")),
        WipeOutcome::Absent
    );
    #[cfg(unix)]
    assert_eq!(
        outcome(&r.home.join(".cache/goat2")),
        WipeOutcome::LinkRemoved
    );
    assert!(!r.data_dir.exists());
    assert!(
        r.home.join(".codex/config.toml").exists(),
        "only the sign-in file goes"
    );
    assert!(
        outside.join("keep/file").exists(),
        "a link's target is never touched"
    );
    // Running again is idempotent.
    assert!(
        execute_wipe(&plan, &r)
            .iter()
            .all(|(_, o)| *o == WipeOutcome::Absent)
    );
    // A link above a target never redirects the wipe: ~/.config -> outside, so ~/.config/gh/hosts.yml is refused.
    #[cfg(unix)]
    {
        std::fs::create_dir_all(outside.join("gh")).unwrap();
        std::fs::write(outside.join("gh/hosts.yml"), b"token").unwrap();
        std::os::unix::fs::symlink(&outside, r.home.join(".config")).unwrap();
        let auth = plan_wipe(
            &MachineDecommissionWipe {
                provider_auth: true,
                ..Default::default()
            },
            &r,
        )
        .unwrap();
        let results = execute_wipe(&auth, &r);
        let gh = results
            .iter()
            .find(|(t, _)| t.path.ends_with(".config/gh/hosts.yml"))
            .unwrap();
        assert!(matches!(gh.1, WipeOutcome::Refused(_)), "{gh:?}");
        assert!(outside.join("gh/hosts.yml").exists());
    }
}

// Unix path literals (Windows paths need a drive prefix to be absolute).
#[cfg(unix)]
#[test]
fn hooks_are_validated_and_resolved_without_a_shell() {
    let file = r#"{
        "machines": {"cc-11": {"provider": "cursor-cloud", "argv": ["/usr/local/bin/vm-stop", "--name", "{name}", "{nodeId}"], "timeoutSecs": 60}},
        "default": {"provider": "custom-cmd", "argv": ["/opt/stop", "{penNodeId}"]}
    }"#;
    let h = hook_for_machine(file, "cc-11").unwrap().unwrap();
    assert_eq!(h.timeout_secs, 60);
    assert_eq!(h.grace_secs, HOOK_DEFAULT_GRACE_SECS);
    let argv = resolve_hook_argv(
        &h,
        &HookVars {
            node_id: "cc-11",
            name: Some("cc 11; rm -rf /"),
            pen_node_id: None,
        },
    )
    .unwrap();
    assert_eq!(
        argv,
        vec![
            "/usr/local/bin/vm-stop",
            "--name",
            "cc 11; rm -rf /",
            "cc-11"
        ],
        "one argv item, never shell text"
    );
    let d = hook_for_machine(file, "cc-12").unwrap().unwrap();
    assert_eq!(d.timeout_secs, HOOK_DEFAULT_TIMEOUT_SECS);
    assert!(
        resolve_hook_argv(
            &d,
            &HookVars {
                node_id: "cc-12",
                name: None,
                pen_node_id: None
            }
        )
        .is_err()
    );
    assert!(
        hook_for_machine(r#"{"machines": {}}"#, "cc-11")
            .unwrap()
            .is_none()
    );

    for bad in [
        r#"{"default": {"provider": "nope", "argv": ["/bin/true"]}}"#,
        r#"{"default": {"provider": "aws", "argv": ["vm-stop"]}}"#,
        r#"{"default": {"provider": "aws", "argv": ["/bin/true", "{home}"]}}"#,
        r#"{"default": {"provider": "aws", "argv": ["/bin/true"], "timeoutSecs": 0}}"#,
        r#"{"default": {"provider": "aws", "argv": ["/bin/true"], "shell": "sh -c"}}"#,
        r#"{"default": {"provider": "aws", "argv": []}}"#,
        r#"{"default": {"provider": "aws", "argv": ["/bin/true"], "graceSecs": 601}}"#,
        r#"{"other": {}}"#,
        r#"not json"#,
    ] {
        assert_eq!(
            hook_for_machine(bad, "x").unwrap_err().reason,
            "invalid_poweroff_hook",
            "{bad}"
        );
    }
}
