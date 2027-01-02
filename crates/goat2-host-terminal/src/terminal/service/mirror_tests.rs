//! Terminals with `goat2.role=mirror`: launch, listing, and what agents may read.

use serde_json::json;

use super::super::fake_core::{FakeCore, record};
use super::*;

const THREAD: &str = "thr_mirror_1";

fn service(core: &FakeCore, data_dir: &Path) -> TerminalService {
    TerminalService::new(TerminalConfig {
        data_dir: data_dir.to_path_buf(),
        socket: core.socket.clone(),
        hc_program: None,
        history_lines: 500,
        history_bytes: 64 * 1024,
    })
}

fn labels(data_dir: &Path, role: Option<&str>) -> Value {
    let mut labels = json!({
        LABEL_DATA: data_dir.display().to_string(),
        LABEL_THREAD: THREAD,
    });
    if let Some(role) = role {
        labels[LABEL_ROLE] = json!(role);
    }
    labels
}

/// What the launch must not show anywhere outside the relay.
const TASK: &str = "fix the login bug";
const KEY: &str = "relay-only-credential";

fn launch() -> crate::engine::TerminalLaunch {
    crate::engine::TerminalLaunch {
        program: "/opt/cli".into(),
        args: vec!["--task".into(), TASK.into()],
        env: [("CLI_KEY".into(), KEY.into())].into(),
        display_args: vec!["resume".into(), TASK.into()],
    }
}

#[tokio::test]
async fn a_mirror_starts_through_the_relay_without_fencing_its_thread() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().display().to_string();
    std::fs::create_dir_all(dir.path().join("threads").join(THREAD)).unwrap();
    let core = FakeCore::start(vec![]).await;
    let mut terminals = service(&core, dir.path());
    terminals.set_launcher("/opt/goat2-host".into());

    let info = terminals
        .open_mirror(THREAD, &cwd, (80, 24), launch())
        .await
        .unwrap();
    assert!(info.is_mirror && !info.is_tui);
    assert_eq!(info.agent_owner, None);
    assert_eq!(info.argv, ["/opt/cli"]);
    assert!(!terminals.tui_marker(THREAD).exists());
    assert!(!terminals.tui_holds(THREAD).await.unwrap());

    let run = core.tui_runs().remove(0);
    let params = run.params.to_string();
    assert!(!params.contains(TASK) && !params.contains(KEY), "{params}");
    assert_eq!(run.params["labels"][LABEL_ROLE], "mirror");
    assert!(run.params["labels"].get(LABEL_TUI_ARGS).is_none());
    assert_eq!(run.args, ["--task", TASK]);
    assert_eq!(run.env[std::ffi::OsStr::new("CLI_KEY")], KEY);

    // Its arguments are gone, so it cannot start again.
    let restarted = terminals
        .restart(&info.address, 80, 24, |_| BTreeMap::new())
        .await;
    assert_eq!(
        restarted,
        Err(TerminalError::NotRestartable(info.address.clone()))
    );
    assert!(terminals.record(&info.address).await.unwrap().live);

    // A TUI hand-off of the same thread still fences it, whatever the mirror does.
    let tui = terminals
        .open_tui(THREAD, &cwd, (80, 24), launch())
        .await
        .unwrap();
    assert!(tui.is_tui && !tui.is_mirror);
    assert_eq!(tui.argv, ["/opt/cli", "resume", TASK]);
    assert!(terminals.tui_holds(THREAD).await.unwrap());
    terminals.close(&tui.address).await.unwrap();
    assert!(!terminals.tui_holds(THREAD).await.unwrap());
}

#[tokio::test]
async fn records_keep_the_process_and_leave_out_its_arguments() {
    let dir = tempfile::tempdir().unwrap();
    let mut live = record("t1", labels(dir.path(), Some("mirror")), "live");
    live["pid"] = json!(4242);
    live["foreground"] = json!({
        "pid": 4343, "name": "cli", "cwd": "/work", "argv": ["cli", "--task", TASK]
    });
    // A program can put its task into the window title.
    live["title"] = json!(TASK);
    let mut finished = record("t2", labels(dir.path(), None), "finished");
    finished["title"] = json!("vim");
    finished["pid"] = Value::Null;
    finished["foreground"] = Value::Null;
    let core = FakeCore::start(vec![live, finished]).await;
    let terminals = service(&core, dir.path());

    let info = terminals.record("t1").await.unwrap();
    assert_eq!(info.pid, Some(4242));
    assert_eq!(
        info.foreground,
        Some(TerminalForeground {
            pid: 4343,
            name: "cli".into(),
            cwd: "/work".into(),
        })
    );
    assert!(!format!("{info:?}").contains(TASK));
    let info = terminals.record("t2").await.unwrap();
    assert_eq!((info.pid, info.foreground), (None, None));
    assert_eq!(info.title, "vim");
}

#[tokio::test]
async fn agents_never_read_or_write_a_mirror_terminal() {
    let dir = tempfile::tempdir().unwrap();
    let core = FakeCore::start(vec![
        record("t1", labels(dir.path(), Some("mirror")), "live"),
        record("t2", labels(dir.path(), None), "live"),
    ])
    .await;
    let terminals = service(&core, dir.path());
    let refused = Err(TerminalError::NotOwned("t1".into()));

    // Not attached yet, and attached by a person's view: both refused.
    let read = terminals.read_for_mcp("t1", None, 4096, 80, 24).await;
    assert_eq!(read.map(|_| ()), refused);
    let _person = terminals.subscribe("t1", None, 4096, 80, 24).await.unwrap();
    let read = terminals.read_for_mcp("t1", None, 4096, 80, 24).await;
    assert_eq!(read.map(|_| ()), refused);
    assert_eq!(terminals.write_for_mcp("t1", b"y\r", 80, 24).await, refused);
    assert!(!core.log().iter().any(|line| line.starts_with("input t1")));

    terminals
        .read_for_mcp("t2", None, 4096, 80, 24)
        .await
        .unwrap();
}

#[tokio::test]
async fn relay_discards_inherited_vte_and_keeps_an_override() {
    let dir = tempfile::tempdir().unwrap();
    let core = FakeCore::start(vec![]).await;
    let mut terminals = service(&core, dir.path());
    terminals.set_launcher("/opt/goat2-host".into());
    let inherited = std::env::var_os("VTE_VERSION");
    let key = std::ffi::OsStr::new("VTE_VERSION");
    let mut configured = inherited.clone().unwrap_or_default();
    configured.push("-configured");
    for value in [inherited, Some(configured.clone())] {
        let mut cli = launch();
        cli.env.insert("NO_COLOR".into(), "1".into());
        if let Some(value) = value {
            cli.env.insert(key.into(), value);
        }
        terminals
            .open_mirror(THREAD, dir.path().to_str().unwrap(), (80, 24), cli)
            .await
            .unwrap();
    }
    let runs = core.tui_runs();
    assert!(!runs[0].env.contains_key(key));
    assert_eq!(runs[1].env[key], configured);
    assert!(!runs[0].env.contains_key(std::ffi::OsStr::new("NO_COLOR")));
    assert_eq!(runs[0].env[std::ffi::OsStr::new("COLORTERM")], "truecolor");
}
