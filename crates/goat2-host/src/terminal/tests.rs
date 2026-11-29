use std::path::PathBuf;
use std::time::Duration;

use serde_json::json;
use tokio::sync::broadcast;

use super::fake_core::{FakeCore, record};
use super::*;

const DATA: &str = "/Users/test/.goat2-dev";

fn service(core: &FakeCore) -> TerminalService {
    TerminalService::new(TerminalConfig {
        data_dir: PathBuf::from(DATA),
        socket: core.socket.clone(),
        hc_program: None,
        history_lines: 5_000,
        history_bytes: 1 << 20,
    })
}

async fn next_output(events: &mut broadcast::Receiver<TerminalEvent>) -> String {
    loop {
        match tokio::time::timeout(Duration::from_secs(5), events.recv())
            .await
            .unwrap()
            .unwrap()
        {
            TerminalEvent::Output { data, .. } => {
                return String::from_utf8_lossy(&data).into_owned();
            }
            _ => continue,
        }
    }
}

#[tokio::test]
async fn opens_streams_writes_resizes_and_closes_a_thread_terminal() {
    let core = FakeCore::start(vec![]).await;
    let terminals = service(&core);
    let info = terminals
        .open("thr_1", "/work", vec![], 100, 30)
        .await
        .unwrap();
    assert_eq!(
        (
            info.thread_id.as_str(),
            info.cwd.as_str(),
            info.cols,
            info.rows,
            info.live
        ),
        ("thr_1", "/work", 100, 30, true)
    );

    let mut sub = terminals
        .subscribe(&info.address, None, 1 << 20, 100, 30)
        .await
        .unwrap();
    // The first paint may land in the replay or as the first live event, never both.
    let paint = if sub.replay.data.is_empty() {
        next_output(&mut sub.events).await
    } else {
        String::from_utf8(sub.replay.data.clone()).unwrap()
    };
    assert_eq!(paint, format!("PAINT {}\r\n", info.address));

    terminals.write(&info.address, b"git status\r").unwrap();
    assert_eq!(next_output(&mut sub.events).await, "echo:git status\r");
    terminals.resize(&info.address, 120, 40).unwrap();
    terminals.resize(&info.address, 120, 40).unwrap();

    // A second view replays the whole buffer from the start, with no second attach.
    let again = terminals
        .subscribe(&info.address, None, 1 << 20, 100, 30)
        .await
        .unwrap();
    assert_eq!(
        String::from_utf8(again.replay.data).unwrap(),
        format!("PAINT {}\r\necho:git status\r", info.address)
    );
    let from = terminals
        .read(&info.address, Some(again.replay.position), 1 << 20)
        .unwrap();
    assert!(from.data.is_empty() && from.eof);

    assert_eq!(terminals.list("thr_1").await.unwrap().len(), 1);
    assert!(terminals.list("thr_2").await.unwrap().is_empty());
    terminals.close(&info.address).await.unwrap();
    loop {
        match tokio::time::timeout(Duration::from_secs(5), sub.events.recv())
            .await
            .unwrap()
            .unwrap()
        {
            TerminalEvent::Exited { reason } => {
                assert_eq!(reason["reason"], "killed");
                break;
            }
            _ => continue,
        }
    }
    assert!(matches!(
        terminals.write(&info.address, b"x"),
        Err(TerminalError::NotAttached(_))
    ));
    let log = core.log();
    let a = &info.address;
    assert_eq!(
        log.iter().filter(|l| l.starts_with("attach")).count(),
        1,
        "{log:?}"
    );
    assert!(log.contains(&format!("attach {a} 100x30")));
    assert!(log.contains(&format!("input {a} git status\r")));
    assert_eq!(
        log.iter()
            .filter(|l| *l == &format!("resize {a} 120x40"))
            .count(),
        1,
        "{log:?}"
    );
    assert!(log.contains(&format!("kill {a}")));
}

#[tokio::test]
async fn never_lists_attaches_writes_or_closes_terminals_without_this_data_dirs_labels() {
    let core = FakeCore::start(vec![
        // A person's own hc terminal, a GOAT v1 one, and one from another GOAT 2 data dir.
        record("t1", json!({}), "live"),
        record("t2", json!({"goat.thread": "thr_1"}), "live"),
        record(
            "t3",
            json!({LABEL_THREAD: "thr_1", LABEL_DATA: "/Users/test/.goat2"}),
            "live",
        ),
        record("t4", json!({LABEL_DATA: DATA}), "live"),
    ])
    .await;
    let terminals = service(&core);
    let mine = terminals
        .open("thr_1", "/work", vec![], 80, 24)
        .await
        .unwrap();
    let listed: Vec<String> = terminals
        .list("thr_1")
        .await
        .unwrap()
        .into_iter()
        .map(|t| t.address)
        .collect();
    assert_eq!(listed, vec![mine.address.clone()]);

    for foreign in ["t1", "t2", "t3", "t4"] {
        assert_eq!(
            terminals.close(foreign).await,
            Err(TerminalError::NotOwned(foreign.into()))
        );
        assert!(matches!(
            terminals.subscribe(foreign, None, 1024, 80, 24).await,
            Err(TerminalError::NotOwned(_))
        ));
        assert!(matches!(
            terminals.write(foreign, b"rm -rf /\r"),
            Err(TerminalError::NotAttached(_))
        ));
        assert!(matches!(
            terminals.resize(foreign, 1, 1),
            Err(TerminalError::NotAttached(_))
        ));
    }
    terminals.close_thread("thr_1").await.unwrap();
    let log = core.log();
    let touched: Vec<&String> = log
        .iter()
        .filter(|l| !l.starts_with("list") && !l.starts_with("run"))
        .filter(|l| {
            ["t1", "t2", "t3", "t4"]
                .iter()
                .any(|t| l.split(' ').nth(1) == Some(*t))
        })
        .collect();
    assert!(touched.is_empty(), "foreign terminals touched: {touched:?}");
    assert!(log.contains(&format!("kill {}", mine.address)));
}

#[tokio::test]
async fn a_missing_core_is_an_error_with_no_fallback() {
    let dir = tempfile::tempdir().unwrap();
    let terminals = TerminalService::new(TerminalConfig {
        data_dir: PathBuf::from(DATA),
        socket: dir.path().join("none.sock"),
        hc_program: None,
        history_lines: 10,
        history_bytes: 1024,
    });
    match terminals.open("thr_1", "/", vec![], 80, 24).await {
        Err(TerminalError::Core(HcError::Unavailable(m))) => {
            assert!(m.contains("no hc program"), "{m}")
        }
        other => panic!("{other:?}"),
    }
    let failing = TerminalService::new(TerminalConfig {
        data_dir: PathBuf::from(DATA),
        socket: dir.path().join("none.sock"),
        hc_program: Some(PathBuf::from("/usr/bin/false")),
        history_lines: 10,
        history_bytes: 1024,
    });
    match failing.list("thr_1").await {
        Err(TerminalError::Core(HcError::Unavailable(m))) => {
            assert!(m.contains("server start failed"), "{m}")
        }
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn a_lagging_view_catches_up_from_the_buffer() {
    let core = FakeCore::start(vec![]).await;
    let terminals = service(&core);
    let info = terminals
        .open("thr_1", "/work", vec![], 80, 24)
        .await
        .unwrap();
    let mut sub = terminals
        .subscribe(&info.address, None, 1 << 20, 80, 24)
        .await
        .unwrap();
    let mut expected = String::new();
    for i in 0..600 {
        let line = format!("line {i}\n");
        core.emit(&info.address, line.as_bytes());
        expected.push_str(&line);
    }
    // Wait until all output is buffered.
    let total = (format!("PAINT {}\r\n", info.address).len() + expected.len()) as u64;
    for _ in 0..500 {
        if terminals
            .read(&info.address, None, 1)
            .unwrap()
            .retained_start
            + terminals
                .read(&info.address, None, usize::MAX)
                .unwrap()
                .data
                .len() as u64
            >= total
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let mut lagged = false;
    loop {
        match sub.events.try_recv() {
            Err(broadcast::error::TryRecvError::Lagged(_)) => lagged = true,
            Err(_) => break,
            Ok(_) => {}
        }
    }
    assert!(lagged, "256 live events must overflow with 600 writes");
    let all = terminals
        .read(&info.address, Some(sub.replay.position), usize::MAX)
        .unwrap();
    assert!(String::from_utf8(all.data).unwrap().ends_with(&expected));
    assert!(core.log().iter().any(|l| l.starts_with("credit")) || total < 64 * 1024);
}

/// Real herdr-core: `GOAT2_HC_SMOKE_BIN=/path/to/hc cargo test -p goat2-host --lib terminal::tests::real_hc -- --ignored`.
/// Runs its own isolated core (private state dir and session), never the machine's default one.
#[tokio::test]
#[ignore = "needs a herdr-core binary in GOAT2_HC_SMOKE_BIN"]
async fn real_hc_keeps_history_across_a_host_restart_and_never_touches_foreign_terminals() {
    let hc = PathBuf::from(std::env::var("GOAT2_HC_SMOKE_BIN").expect("GOAT2_HC_SMOKE_BIN"));
    let state = tempfile::Builder::new()
        .prefix("hcs")
        .tempdir_in("/tmp")
        .unwrap();
    let run = |args: &[&str]| {
        let out = std::process::Command::new(&hc)
            .args(args)
            .env("XDG_STATE_HOME", state.path())
            .env("HC_SESSION", "s")
            .env_remove("HC_SOCKET")
            .env_remove("XDG_RUNTIME_DIR")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    run(&["server", "start"]);
    let socket = state.path().join("herdr-core/s/s.sock");
    let config = TerminalConfig {
        data_dir: PathBuf::from(DATA),
        socket: socket.clone(),
        hc_program: None,
        history_lines: 5_000,
        history_bytes: 1 << 20,
    };
    let foreign = run(&["run", "--bg", "--name", "jun-own", "sh"]);
    assert!(
        foreign.contains("jun-own") || foreign.contains('t'),
        "{foreign}"
    );

    let address = {
        let terminals = TerminalService::new(config.clone());
        let info = terminals
            .open("thr_1", "/tmp", vec!["/bin/sh".into()], 80, 24)
            .await
            .unwrap();
        let mut sub = terminals
            .subscribe(&info.address, None, 1 << 20, 80, 24)
            .await
            .unwrap();
        terminals
            .write(&info.address, b"echo goat2-$((40+2))-smoke\r")
            .unwrap();
        let mut seen = String::from_utf8_lossy(&sub.replay.data).into_owned();
        while !seen.contains("goat2-42-smoke") {
            seen.push_str(&next_output(&mut sub.events).await);
        }
        assert_eq!(
            terminals.close("jun-own").await,
            Err(TerminalError::NotOwned("jun-own".into()))
        );
        let listed = terminals.list("thr_1").await.unwrap();
        assert_eq!(
            listed
                .iter()
                .map(|t| t.address.as_str())
                .collect::<Vec<_>>(),
            vec![info.address.as_str()]
        );
        info.address
    };

    // A new host (the app restarted) finds the terminal and its output in the core.
    let terminals = TerminalService::new(config);
    let listed = terminals.list("thr_1").await.unwrap();
    assert_eq!(listed.len(), 1);
    assert!(listed[0].live);
    let sub = terminals
        .subscribe(&address, None, 1 << 20, 80, 24)
        .await
        .unwrap();
    let mut seen = String::from_utf8_lossy(&sub.replay.data).into_owned();
    let mut events = sub.events;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while !seen.contains("goat2-42-smoke") && tokio::time::Instant::now() < deadline {
        if let Ok(Ok(TerminalEvent::Output { data, .. })) =
            tokio::time::timeout(Duration::from_millis(500), events.recv()).await
        {
            seen.push_str(&String::from_utf8_lossy(&data));
        }
    }
    assert!(
        seen.contains("goat2-42-smoke"),
        "history after restart: {seen:?}"
    );
    terminals.close_thread("thr_1").await.unwrap();
    let after = run(&["ls", "--all"]);
    assert!(
        after.contains("jun-own"),
        "the person's terminal must survive: {after}"
    );
    run(&["kill", "jun-own"]);
    run(&["server", "stop"]);
}
