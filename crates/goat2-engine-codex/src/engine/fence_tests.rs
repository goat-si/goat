use goat2_engine_api::vault_fence::{FenceDecision, FixedFence, fence_for_this_thread};

use super::*;

fn options(home: &Path) -> CodexEngineOptions {
    CodexEngineOptions {
        env_set: vec![("CODEX_HOME".into(), home.into())],
        ..CodexEngineOptions::default()
    }
}

fn launch_in(folder: &Path) -> Launch {
    let mut launch = Launch::new("codex").arg("app-server").arg("--of-person");
    launch.cwd = Some(folder.to_path_buf());
    launch
}

fn args(launch: &Launch) -> Vec<String> {
    let args = launch.args.iter();
    args.map(|arg| arg.to_string_lossy().into_owned()).collect()
}

#[test]
fn what_a_start_is_for_and_where_the_sign_in_is_decide_how_it_starts() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let (home, work) = (root.join("home"), root.join("work"));
    std::fs::create_dir(&home).unwrap();
    std::fs::create_dir_all(work.join(".git")).unwrap();
    let options = options(&home);
    let set = |purpose| {
        let mut launch = launch_in(&work);
        set(&mut launch, &options, None, purpose).map(|()| launch)
    };
    let all = [
        Purpose::Session,
        Purpose::Helper,
        Purpose::Text,
        Purpose::Settings,
    ];
    {
        let _none = fence_for_this_thread(None);
        for purpose in all {
            assert!(set(purpose).unwrap() == launch_in(&work));
        }
    }
    let _seen = fence_for_this_thread(FixedFence::new(FenceDecision::Plain).shared());

    let of_home = ProgramFence::Helper {
        home: Some(home.clone()),
        folder: Some(work.clone()),
    };
    for purpose in [Purpose::Helper, Purpose::Text] {
        let launch = set(purpose).unwrap();
        assert_eq!(launch.fence, of_home);
        assert_eq!(args(&launch), ["app-server", "--of-person"]);
    }
    // Another access mode: only the settings in the home have to be unchanged.
    let session = set(Purpose::Session).unwrap();
    let ProgramFence::Unfenced {
        homes, settings, ..
    } = &session.fence
    else {
        panic!("{:?}", session.fence);
    };
    assert!(homes.is_empty());
    for name in ["config.toml", "hooks.json", "skills", "rules"] {
        assert!(settings.contains(&home.join(name)), "{name}");
    }
    let given = args(&session);
    assert_eq!(given[..3], ["app-server", "--of-person", "-c"]);
    let mark = format!(
        "projects={{\"{}\"={{trust_level=\"untrusted\"}}}}",
        work.display()
    );
    assert_eq!(given[3..], [mark]);

    // The sign-in is in the system's store: nothing runs behind the fence, and the whole home counts.
    let config = home.join("config.toml");
    std::fs::write(&config, "cli_auth_credentials_store = \"keyring\"\n").unwrap();
    for purpose in all {
        let launch = set(purpose).unwrap();
        let ProgramFence::Unfenced { homes, .. } = &launch.fence else {
            panic!("{:?}", launch.fence);
        };
        assert!(homes.contains(&home));
        let is_marked = args(&launch).iter().any(|arg| arg.contains("untrusted"));
        // In a folder of its own there is no project, and for its settings a person sees the project's hooks.
        let wants_mark = matches!(purpose, Purpose::Session | Purpose::Helper);
        assert_eq!(is_marked, wants_mark);
    }
    std::fs::write(&config, "cli_auth_credentials_store = 3\n").unwrap();
    assert!(set(Purpose::Session).is_err());
}

#[test]
fn a_worktree_names_its_repository_too() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let (main, tree) = (root.join("main"), root.join("tree"));
    let kept = main.join(".git/worktrees/tree");
    std::fs::create_dir_all(&kept).unwrap();
    std::fs::create_dir_all(tree.join("a/b")).unwrap();
    std::fs::write(tree.join(".git"), format!("gitdir: {}\n", kept.display())).unwrap();
    let projects = projects_of(&tree.join("a/b"));
    assert_eq!(projects, [tree.join("a/b"), tree.join("a"), tree, main]);
}

#[test]
fn a_project_layer_counts_as_on_unless_it_says_otherwise() {
    let on = [
        json!({ "name": { "type": "project" } }),
        json!({ "name": { "type": "project" }, "disabledReason": null }),
        json!({ "name": "project" }),
        json!({}),
    ];
    let off = [
        json!({ "name": { "type": "user" } }),
        json!({ "name": { "type": "project" }, "disabledReason": "untrusted" }),
    ];
    assert!(on.iter().all(is_project_layer_on));
    assert!(!off.iter().any(is_project_layer_on));
}
