use std::path::PathBuf;
use std::time::Duration;

use serde_json::json;
use tokio::sync::broadcast;

use super::fake_core::{FakeCore, record};
use super::service::{Subscription, TerminalCursor};
use super::*;

const DATA: &str = "/Users/test/.goat2-dev";

fn config(core: &FakeCore) -> TerminalConfig {
    TerminalConfig {
        data_dir: PathBuf::from(DATA),
        socket: core.socket.clone(),
        hc_program: None,
        history_lines: 5_000,
        history_bytes: 1 << 20,
    }
}

async fn next_event(events: &mut broadcast::Receiver<TerminalEvent>) -> TerminalEvent {
    tokio::time::timeout(Duration::from_secs(5), events.recv())
        .await
        .expect("event within 5 s")
        .expect("event")
}

async fn next_output(events: &mut broadcast::Receiver<TerminalEvent>) -> String {
    loop {
        if let TerminalEvent::Output { data, .. } = next_event(events).await {
            return String::from_utf8_lossy(&data).into_owned();
        }
    }
}

async fn until_exited(events: &mut broadcast::Receiver<TerminalEvent>) -> serde_json::Value {
    loop {
        if let TerminalEvent::Exited { reason } = next_event(events).await {
            return reason;
        }
    }
}

/// Everything shown so far: the replay, then live output until `want` appears.
async fn shown_until(sub: &mut Subscription, want: &str) -> String {
    let mut shown = String::from_utf8_lossy(&sub.read.read.data).into_owned();
    while !shown.contains(want) {
        shown.push_str(&next_output(&mut sub.events).await);
    }
    shown
}

#[tokio::test]
async fn opens_streams_writes_resizes_and_closes_a_thread_terminal() {
    let core = FakeCore::start(vec![]).await;
    let terminals = TerminalService::new(config(&core));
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
    let a = info.address.clone();

    let mut sub = terminals
        .subscribe(&a, None, 1 << 20, 100, 30)
        .await
        .unwrap();
    // The first paint lands in the replay or as the first live event, never both.
    assert_eq!(shown_until(&mut sub, "\n").await, format!("PAINT {a}\r\n"));

    terminals.write(&a, b"git status\r").await.unwrap();
    assert_eq!(next_output(&mut sub.events).await, "echo:git status\r");
    terminals.resize(&a, 120, 40).await.unwrap();
    terminals.resize(&a, 120, 40).await.unwrap();

    // A second view replays the whole buffer from the start, with no second attach.
    let again = terminals
        .subscribe(&a, None, 1 << 20, 100, 30)
        .await
        .unwrap();
    assert_eq!(
        String::from_utf8(again.read.read.data.clone()).unwrap(),
        format!("PAINT {a}\r\necho:git status\r")
    );
    let cursor = TerminalCursor {
        epoch: again.read.epoch,
        position: again.read.read.position,
    };
    let from = terminals.read(&a, Some(cursor), 1 << 20).unwrap();
    assert!(from.read.data.is_empty() && from.read.eof && !from.reset);

    assert_eq!(terminals.list("thr_1").await.unwrap().len(), 1);
    assert!(terminals.list("thr_2").await.unwrap().is_empty());
    terminals.close(&a).await.unwrap();
    assert_eq!(until_exited(&mut sub.events).await["reason"], "killed");
    assert_eq!(
        terminals.write(&a, b"x").await,
        Err(TerminalError::NotAttached(a.clone()))
    );

    // A person's close clears its history (the lifted close dialog's promise): gone from the core's
    // records and from this host's buffer, for every later view. The open stream ended with the kill.
    assert!(terminals.list("thr_1").await.unwrap().is_empty());
    assert!(matches!(
        terminals.read(&a, Some(cursor), 1 << 20),
        Err(TerminalError::NotAttached(_))
    ));
    assert!(matches!(
        terminals.subscribe(&a, None, 1 << 20, 100, 30).await,
        Err(TerminalError::Core(HcError::Rpc { kind, .. })) if kind == "not_found"
    ));
    // A resent close (the client's outbox retries) finds nothing left and still succeeds.
    terminals.close(&a).await.unwrap();

    let log = core.log();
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
    let kill = log.iter().position(|l| *l == format!("kill {a}"));
    let rm = log.iter().position(|l| *l == format!("rm {a}"));
    assert!(kill.is_some() && rm > kill, "kill, then rm: {log:?}");
}

/// Two closes of one live terminal (another view, or a resend arriving mid-close): the second saw it
/// live, but the first killed and removed it before the second's kill. Both succeed; one kill, one rm.
#[tokio::test]
async fn two_concurrent_closes_of_a_live_terminal_both_succeed() {
    let core = FakeCore::start(vec![]).await;
    let terminals = TerminalService::new(config(&core));
    let a = terminals
        .open("thr_1", "/work", vec![], 80, 24)
        .await
        .unwrap()
        .address;

    let (held, release) = core.hold_next_get();
    let (second, first) = tokio::join!(terminals.close(&a), async {
        // The second close's lookup is held after it found the terminal live.
        held.await.unwrap();
        let first = terminals.close(&a).await;
        release.send(()).unwrap();
        first
    });
    first.unwrap();
    second.unwrap();

    assert!(terminals.list("thr_1").await.unwrap().is_empty());
    let log = core.log();
    for line in [format!("kill {a}"), format!("rm {a}")] {
        assert_eq!(log.iter().filter(|l| **l == line).count(), 1, "{log:?}");
    }
}

/// Only a person's close clears: a terminal that ended on its own stays listed and readable until then.
#[tokio::test]
async fn a_terminal_that_ended_on_its_own_stays_readable_until_a_person_closes_it() {
    let core = FakeCore::start(vec![]).await;
    let terminals = TerminalService::new(config(&core));
    let a = terminals
        .open("thr_1", "/work", vec![], 80, 24)
        .await
        .unwrap()
        .address;
    let mut sub = terminals
        .subscribe(&a, None, 1 << 20, 80, 24)
        .await
        .unwrap();
    terminals.write(&a, b"exit\r").await.unwrap();
    shown_until(&mut sub, "echo:exit").await;
    core.finish(&a, "exited", Some(0));
    core.close_streams(&a, json!({"reason": "exited", "exit_code": 0}));
    assert_eq!(until_exited(&mut sub.events).await["reason"], "exited");

    let listed = terminals.list("thr_1").await.unwrap();
    assert_eq!(listed.len(), 1);
    assert!(!listed[0].live);
    let late = terminals
        .subscribe(&a, None, 1 << 20, 80, 24)
        .await
        .unwrap();
    assert_eq!(late.exited.unwrap()["reason"], "exited");
    assert!(
        String::from_utf8(late.read.read.data)
            .unwrap()
            .ends_with("echo:exit\r")
    );
    assert!(!core.log().iter().any(|l| l.starts_with("rm")));

    // The person closes it: nothing to kill, the record and history go.
    terminals.close(&a).await.unwrap();
    assert!(terminals.list("thr_1").await.unwrap().is_empty());
    assert!(matches!(
        terminals.read(&a, None, 64),
        Err(TerminalError::NotAttached(_))
    ));
    let log = core.log();
    assert!(!log.contains(&format!("kill {a}")), "{log:?}");
    assert!(log.contains(&format!("rm {a}")), "{log:?}");
}

#[tokio::test]
async fn never_lists_attaches_writes_or_closes_terminals_without_this_data_dirs_labels() {
    let core = FakeCore::start(vec![
        // A person's own hc terminal, a GOAT v1 one, one from another GOAT 2 data dir, one without a thread.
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
    let terminals = TerminalService::new(config(&core));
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
            terminals.write(foreign, b"rm -rf /\r").await,
            Err(TerminalError::NotAttached(_))
        ));
        assert!(matches!(
            terminals.resize(foreign, 1, 1).await,
            Err(TerminalError::NotAttached(_))
        ));
    }
    // Names are refused: the core lets a later terminal take a name.
    assert_eq!(
        terminals.close("jun-own").await,
        Err(TerminalError::BadAddress("jun-own".into()))
    );
    assert!(matches!(
        terminals.subscribe("box/jun-own", None, 1024, 80, 24).await,
        Err(TerminalError::BadAddress(_))
    ));
    terminals.close_thread("thr_1").await.unwrap();
    let log = core.log();
    let touched: Vec<&String> = log
        .iter()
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
async fn a_terminal_that_loses_goats_labels_is_detached_at_once() {
    let core = FakeCore::start(vec![]).await;
    let terminals = TerminalService::new(config(&core));
    let info = terminals
        .open("thr_1", "/work", vec![], 80, 24)
        .await
        .unwrap();
    let a = info.address.clone();
    let mut sub = terminals
        .subscribe(&a, None, 1 << 20, 80, 24)
        .await
        .unwrap();
    // A person takes the terminal over: `hc label t1 goat2.data=`.
    core.relabel(&a, json!({LABEL_THREAD: "thr_1"}));
    assert_eq!(until_exited(&mut sub.events).await["reason"], "not_owned");
    assert_eq!(
        terminals.write(&a, b"x").await,
        Err(TerminalError::NotAttached(a.clone()))
    );
    assert_eq!(
        terminals.resize(&a, 90, 30).await,
        Err(TerminalError::NotAttached(a.clone()))
    );
    assert!(matches!(
        terminals.read(&a, None, 64),
        Err(TerminalError::NotAttached(_))
    ));
    assert_eq!(
        terminals.subscribe(&a, None, 64, 80, 24).await.err(),
        Some(TerminalError::NotOwned(a.clone()))
    );
    assert_eq!(
        terminals.close(&a).await,
        Err(TerminalError::NotOwned(a.clone()))
    );
    let log = core.log();
    assert!(
        !log.iter()
            .any(|l| l.starts_with("input") || l.starts_with("kill")),
        "{log:?}"
    );
}

#[tokio::test]
async fn a_cursor_from_another_attach_reads_as_a_reset() {
    let core = FakeCore::start(vec![]).await;
    let terminals = TerminalService::new(config(&core));
    let info = terminals
        .open("thr_1", "/work", vec![], 80, 24)
        .await
        .unwrap();
    let mut sub = terminals
        .subscribe(&info.address, None, 1 << 20, 80, 24)
        .await
        .unwrap();
    shown_until(&mut sub, "PAINT").await;
    let stale = TerminalCursor {
        epoch: sub.read.epoch.wrapping_add(7),
        position: 65_541,
    };
    let read = terminals.read(&info.address, Some(stale), 1 << 20).unwrap();
    assert!(read.reset);
    assert_eq!(read.epoch, sub.read.epoch);
    assert_eq!(
        String::from_utf8(read.read.data).unwrap(),
        format!("PAINT {}\r\n", info.address)
    );
}

/// v1 terminal.clear (Manager.ts:2762-2789): the buffer is dropped under a new epoch, so the old cursor
/// and a fresh view read nothing old; nothing is typed into the program; others' terminals are refused.
#[tokio::test]
async fn clear_drops_the_buffer_under_a_new_epoch_and_sends_nothing_to_the_program() {
    let core = FakeCore::start(vec![record("t1", json!({}), "live")]).await;
    let terminals = TerminalService::new(config(&core));
    let info = terminals
        .open("thr_1", "/work", vec![], 80, 24)
        .await
        .unwrap();
    let mut sub = terminals
        .subscribe(&info.address, None, 1 << 20, 80, 24)
        .await
        .unwrap();
    shown_until(&mut sub, "PAINT").await;
    let before = sub.attach.read(None, 1 << 20);
    terminals.clear(&info.address).await.unwrap();
    assert_eq!(next_event(&mut sub.events).await, TerminalEvent::Cleared);
    let old = TerminalCursor {
        epoch: before.epoch,
        position: before.read.position,
    };
    let read = terminals.read(&info.address, Some(old), 1 << 20).unwrap();
    assert!(read.reset, "the cursor from before the clear is stale");
    assert_ne!(read.epoch, before.epoch);
    assert!(read.read.data.is_empty() && read.read.position == 0);
    core.emit(&info.address, b"after");
    assert_eq!(next_output(&mut sub.events).await, "after");
    let fresh = terminals
        .subscribe(&info.address, None, 1 << 20, 80, 24)
        .await
        .unwrap();
    assert_eq!(fresh.read.read.data, b"after");
    assert!(
        !core.log().iter().any(|l| l.starts_with("input ")),
        "{:?}",
        core.log()
    );
    assert!(matches!(
        terminals.clear("t1").await,
        Err(TerminalError::NotOwned(_))
    ));
}

/// v1 terminal.restart (Manager.ts:2794-2884): the same folder, arguments and labels at the new grid with
/// empty history, under a new address (core ids are never reused); views of the old one get `killed`; a
/// repeat is deduped; others' terminals, a hand-off and a missing folder are refused before anything ends.
#[tokio::test]
async fn restart_runs_the_terminal_again_under_a_new_address() {
    let tui = json!({"goat2.data": DATA, "goat2.thread": "thr_1", "goat2.role": "tui"});
    let core = FakeCore::start(vec![
        record("t1", json!({}), "live"),
        record("t2", tui, "live"),
    ])
    .await;
    let terminals = TerminalService::new(config(&core));
    let cwd = std::env::temp_dir().display().to_string();
    let argv = vec!["/bin/bash".to_string(), "-l".into()];
    let info = terminals
        .open("thr_1", &cwd, argv.clone(), 80, 24)
        .await
        .unwrap();
    let mut old = terminals
        .subscribe(&info.address, None, 1 << 20, 80, 24)
        .await
        .unwrap();
    shown_until(&mut old, "PAINT").await;
    let (new, deduped) = terminals
        .restart_once("k1", &info.address, 120, 30, |thread| {
            [("GOAT_PROJECT_ROOT".to_string(), format!("/p/{thread}"))].into()
        })
        .await
        .unwrap();
    assert!(!deduped);
    assert_eq!(
        core.run_envs().last(),
        Some(&json!({"GOAT_PROJECT_ROOT": "/p/thr_1"}))
    );
    assert_ne!(new.address, info.address);
    assert_eq!(
        (&*new.thread_id, &*new.cwd, &new.argv),
        ("thr_1", &*cwd, &argv)
    );
    assert_eq!((new.cols, new.rows, new.live), (120, 30, true));
    assert_eq!(until_exited(&mut old.events).await["reason"], "killed");
    let repeat = terminals
        .restart_once("k1", &info.address, 120, 30, |_| unreachable!())
        .await;
    assert_eq!(repeat, Ok((new.clone(), true)));
    let listed = terminals.list("thr_1").await.unwrap();
    assert!(listed.iter().any(|t| t.address == new.address));
    assert!(!listed.iter().any(|t| t.address == info.address));
    let fresh = terminals
        .subscribe(&new.address, None, 1 << 20, 120, 30)
        .await
        .unwrap();
    assert!(!String::from_utf8_lossy(&fresh.read.read.data).contains(&info.address));

    assert_eq!(
        terminals.restart("t1", 80, 24, |_| unreachable!()).await,
        Err(TerminalError::NotOwned("t1".into()))
    );
    assert_eq!(
        terminals.restart("t2", 80, 24, |_| unreachable!()).await,
        Err(TerminalError::NotRestartable("t2".into()))
    );
    let gone = terminals
        .open("thr_1", "/nonexistent/goat2", vec![], 80, 24)
        .await
        .unwrap();
    assert!(matches!(
        terminals
            .restart(&gone.address, 80, 24, |_| unreachable!())
            .await,
        Err(TerminalError::Cwd(_))
    ));
    assert!(terminals.record(&gone.address).await.unwrap().live);
    let ended: Vec<String> = core
        .log()
        .into_iter()
        .filter(|l| l.starts_with("kill "))
        .collect();
    assert_eq!(ended, vec![format!("kill {}", info.address)]);

    // A rerun that fails after the old terminal was closed says so (a retry cannot help), and a
    // repeat of the request gets the same answer without trying again.
    core.fail_runs();
    let failed = terminals
        .restart_once("k2", &new.address, 80, 24, |_| Default::default())
        .await
        .unwrap_err();
    assert!(
        matches!(&failed, TerminalError::RestartFailed(a, _) if *a == new.address),
        "{failed:?}"
    );
    assert!(
        failed.to_string().contains("was closed")
            && failed.to_string().contains("open a new terminal"),
        "{failed}"
    );
    assert_eq!(
        terminals
            .restart_once("k2", &new.address, 80, 24, |_| unreachable!())
            .await,
        Err(failed)
    );
    let refused = core.log().iter().filter(|l| *l == "run refused").count();
    assert_eq!(refused, 1);
    let listed = terminals.list("thr_1").await.unwrap();
    assert!(!listed.iter().any(|t| t.address == new.address));
}

#[tokio::test]
async fn dropping_the_service_closes_the_core_connection() {
    let core = FakeCore::start(vec![]).await;
    let ended = core.ended.notified();
    tokio::pin!(ended);
    ended.as_mut().enable();
    {
        let terminals = TerminalService::new(config(&core));
        let info = terminals
            .open("thr_1", "/work", vec![], 80, 24)
            .await
            .unwrap();
        let _sub = terminals
            .subscribe(&info.address, None, 1024, 80, 24)
            .await
            .unwrap();
    }
    tokio::time::timeout(Duration::from_secs(5), ended)
        .await
        .expect("the core sees the connection end");
}

#[tokio::test]
async fn a_missing_core_is_an_error_with_no_fallback() {
    let dir = tempfile::tempdir().unwrap();
    let missing = |hc_program| {
        TerminalService::new(TerminalConfig {
            data_dir: PathBuf::from(DATA),
            socket: dir.path().join("none.sock"),
            hc_program,
            history_lines: 10,
            history_bytes: 1024,
        })
    };
    match missing(None).open("thr_1", "/", vec![], 80, 24).await {
        Err(TerminalError::Core(HcError::Unavailable(m))) => {
            assert!(m.contains("no hc program"), "{m}")
        }
        other => panic!("{other:?}"),
    }
    match missing(Some(PathBuf::from("/usr/bin/false")))
        .list("thr_1")
        .await
    {
        Err(TerminalError::Core(HcError::Unavailable(m))) => {
            assert!(m.contains("server start failed"), "{m}")
        }
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn a_lagging_view_catches_up_from_the_buffer() {
    let core = FakeCore::start(vec![]).await;
    let terminals = TerminalService::new(config(&core));
    let info = terminals
        .open("thr_1", "/work", vec![], 80, 24)
        .await
        .unwrap();
    let a = info.address.clone();
    let mut slow = terminals
        .subscribe(&a, None, 1 << 20, 80, 24)
        .await
        .unwrap();
    let mut fast = terminals
        .subscribe(&a, None, 1 << 20, 80, 24)
        .await
        .unwrap();
    let mut expected = String::new();
    for i in 0..600 {
        let line = format!("line {i:04} {}\n", "x".repeat(120));
        core.emit(&a, line.as_bytes());
        expected.push_str(&line);
    }
    // Wait (on live events, falling back to the buffer when it lags too) until all output is buffered.
    let total = (format!("PAINT {a}\r\n").len() + expected.len()) as u64;
    loop {
        match tokio::time::timeout(Duration::from_secs(5), fast.events.recv())
            .await
            .expect("output")
        {
            Ok(TerminalEvent::Output { end, .. }) if end >= total => break,
            Err(broadcast::error::RecvError::Lagged(_))
                if terminals.read(&a, None, usize::MAX).unwrap().read.position >= total =>
            {
                break;
            }
            _ => {}
        }
    }
    let mut lagged = false;
    loop {
        match slow.events.try_recv() {
            Err(broadcast::error::TryRecvError::Lagged(_)) => lagged = true,
            Err(_) => break,
            Ok(_) => {}
        }
    }
    assert!(lagged, "256 live events must overflow with 600 writes");
    let cursor = TerminalCursor {
        epoch: slow.read.epoch,
        position: slow.read.read.position,
    };
    let rest = terminals.read(&a, Some(cursor), usize::MAX).unwrap();
    let mut shown = String::from_utf8(slow.read.read.data).unwrap();
    shown.push_str(&String::from_utf8(rest.read.data).unwrap());
    assert_eq!(shown, format!("PAINT {a}\r\n{expected}"));
    assert!(
        core.log().iter().any(|l| l.starts_with("credit")),
        "credit returned after 64 KiB? {}",
        expected.len()
    );
}

/// Real herdr-core: `GOAT2_HC_SMOKE_BIN=/path/to/hc cargo test -p goat2-host --lib terminal::tests::real_hc -- --ignored`.
/// Runs its own isolated core (private state, config and socket), never the machine's default one.
#[tokio::test]
#[ignore = "needs a herdr-core binary in GOAT2_HC_SMOKE_BIN"]
async fn real_hc_keeps_history_across_a_host_restart_and_never_touches_foreign_terminals() {
    let hc = PathBuf::from(std::env::var("GOAT2_HC_SMOKE_BIN").expect("GOAT2_HC_SMOKE_BIN"));
    let root = tempfile::Builder::new()
        .prefix("hcs")
        .tempdir_in("/tmp")
        .unwrap();
    let socket = root.path().join("c.sock");
    let run = |args: &[&str]| {
        let out = std::process::Command::new(&hc)
            .args(args)
            .env("XDG_STATE_HOME", root.path().join("state"))
            .env("XDG_CONFIG_HOME", root.path().join("config"))
            .env("HC_SOCKET", &socket)
            .env("HC_SESSION", "s")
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
    let config = TerminalConfig {
        data_dir: PathBuf::from(DATA),
        socket: socket.clone(),
        hc_program: None,
        history_lines: 5_000,
        history_bytes: 1 << 20,
    };
    run(&["run", "--bg", "--name", "jun-own", "sh"]);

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
            .await
            .unwrap();
        shown_until(&mut sub, "goat2-42-smoke").await;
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
    let mut sub = terminals
        .subscribe(&address, None, 1 << 20, 80, 24)
        .await
        .unwrap();
    shown_until(&mut sub, "goat2-42-smoke").await;

    // A person relabels it: GOAT lets go at once.
    run(&["label", &address, "goat2.data="]);
    assert_eq!(until_exited(&mut sub.events).await["reason"], "not_owned");
    assert_eq!(
        terminals.write(&address, b"x").await,
        Err(TerminalError::NotAttached(address.clone()))
    );
    run(&["label", &address, &format!("goat2.data={DATA}")]);

    // A kept terminal whose shell dies gets a new shell from the core: GOAT attaches again.
    run(&["keep", &address]);
    let mut sub = terminals
        .subscribe(&address, None, 1 << 20, 80, 24)
        .await
        .unwrap();
    let pid_of =
        |text: &str| serde_json::from_str::<serde_json::Value>(text).unwrap()["pid"].as_u64();
    let old_pid = pid_of(&run(&["get", &address])).expect("pid");
    assert!(
        std::process::Command::new("kill")
            .args(["-9", &old_pid.to_string()])
            .status()
            .unwrap()
            .success()
    );
    let lost = until_exited(&mut sub.events).await;
    assert_ne!(lost["reason"], "not_owned", "{lost}");
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    loop {
        let record: serde_json::Value = serde_json::from_str(&run(&["get", &address])).unwrap();
        if record["state"] == "live" && record["pid"].as_u64().is_some_and(|p| p != old_pid) {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "no new shell: {record}"
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    let mut back = terminals
        .subscribe(&address, None, 1 << 20, 80, 24)
        .await
        .unwrap();
    assert!(back.exited.is_none(), "{:?}", back.exited);
    terminals
        .write(&address, b"echo back-$((1+1))\r")
        .await
        .unwrap();
    shown_until(&mut back, "back-2").await;
    run(&["keep", &address, "--off"]);

    terminals.close_thread("thr_1").await.unwrap();
    let after = run(&["ls", "--all"]);
    assert!(
        after.contains("jun-own"),
        "the person's terminal must survive: {after}"
    );
    // Closing cleared it from the core: no finished record left to list or read.
    let gone = std::process::Command::new(&hc)
        .args(["get", &address])
        .env("XDG_STATE_HOME", root.path().join("state"))
        .env("XDG_CONFIG_HOME", root.path().join("config"))
        .env("HC_SOCKET", &socket)
        .env("HC_SESSION", "s")
        .output()
        .unwrap();
    assert!(
        !gone.status.success(),
        "closed terminal still in the core: {}",
        String::from_utf8_lossy(&gone.stdout)
    );
    run(&["kill", "jun-own"]);
    run(&["server", "stop"]);
}

#[test]
fn only_core_ids_are_addresses() {
    for good in [
        "t1",
        "t9",
        "t10",
        "t9z",
        "t10b",
        "t1zz",
        "box/t3",
        "can-desktop/t9z",
    ] {
        assert!(super::service::check_address(good).is_ok(), "{good}");
    }
    for bad in [
        "t0", "t", "t7a", "t1l", "tt", "jun-own", "T7", "/t7", "box/", "a/b/t1", "Box/t1", "t07",
    ] {
        assert!(super::service::check_address(bad).is_err(), "{bad}");
    }
}

#[tokio::test]
async fn label_events_return_credit_so_ownership_keeps_being_followed() {
    let core = FakeCore::start(vec![record("t1", json!({}), "live")]).await;
    let terminals = TerminalService::new(config(&core));
    let info = terminals
        .open("thr_1", "/work", vec![], 80, 24)
        .await
        .unwrap();
    let mut sub = terminals
        .subscribe(&info.address, None, 1024, 80, 24)
        .await
        .unwrap();
    // 300 KiB of label events about someone else's terminal: more than the core's 256 KiB window.
    let big = "x".repeat(4096);
    for _ in 0..75 {
        core.relabel("t1", json!({"note": big}));
    }
    // Revocation still arrives after them.
    core.relabel(&info.address, json!({}));
    assert_eq!(until_exited(&mut sub.events).await["reason"], "not_owned");
    assert!(
        core.log().iter().any(|l| l == "credit events"),
        "{:?}",
        core.log()
    );
}

#[tokio::test]
async fn a_live_terminal_whose_stream_the_core_closed_is_attached_again() {
    let core = FakeCore::start(vec![]).await;
    let terminals = TerminalService::new(config(&core));
    let info = terminals
        .open("thr_1", "/work", vec![], 80, 24)
        .await
        .unwrap();
    let a = info.address.clone();
    let mut sub = terminals
        .subscribe(&a, None, 1 << 20, 80, 24)
        .await
        .unwrap();
    shown_until(&mut sub, "PAINT").await;
    let first_epoch = sub.read.epoch;
    core.close_streams(
        &a,
        json!({"reason": "signaled", "exit_code": null, "signal": 9}),
    );
    assert_eq!(until_exited(&mut sub.events).await["reason"], "signaled");
    assert_eq!(
        terminals.write(&a, b"x").await,
        Err(TerminalError::Ended(a.clone()))
    );

    // The core still lists it live: the next view attaches again, with a new epoch.
    let mut again = terminals
        .subscribe(&a, None, 1 << 20, 80, 24)
        .await
        .unwrap();
    assert!(again.exited.is_none());
    assert_ne!(again.read.epoch, first_epoch);
    shown_until(&mut again, "PAINT").await;
    terminals.write(&a, b"pwd\r").await.unwrap();
    assert_eq!(next_output(&mut again.events).await, "echo:pwd\r");
    let attaches = core
        .log()
        .iter()
        .filter(|l| l.starts_with("attach"))
        .count();
    assert_eq!(attaches, 2);
}

#[tokio::test]
async fn open_once_is_idempotent_and_keeps_a_terminal_whose_attach_must_wait() {
    let core = FakeCore::start(vec![]).await;
    let terminals = TerminalService::new(config(&core));
    let (first, deduped) = terminals
        .open_once("k1", "thr_1", "/tmp", vec![], Default::default(), 80, 24)
        .await
        .unwrap();
    assert!(!deduped);
    let (again, deduped) = terminals
        .open_once("k1", "thr_1", "/tmp", vec![], Default::default(), 80, 24)
        .await
        .unwrap();
    assert!(deduped);
    assert_eq!(first, again);
    assert_eq!(
        terminals
            .open_once("k1", "thr_1", "/other", vec![], Default::default(), 80, 24)
            .await,
        Err(TerminalError::IdempotencyConflict)
    );
    assert_eq!(
        core.log().iter().filter(|l| l.starts_with("run")).count(),
        1
    );

    // The core created the terminal but cannot attach yet: open still answers with it.
    core.refuse_attach(true);
    let (waiting, _) = terminals
        .open_once("k2", "thr_1", "/tmp", vec![], Default::default(), 80, 24)
        .await
        .unwrap();
    assert!(waiting.live);
    core.refuse_attach(false);
    let mut sub = terminals
        .subscribe(&waiting.address, None, 1024, 80, 24)
        .await
        .unwrap();
    shown_until(&mut sub, "PAINT").await;
}

#[tokio::test]
async fn a_restarting_kept_terminal_keeps_its_last_output_until_the_core_says_restarted() {
    let core = FakeCore::start(vec![]).await;
    let terminals = TerminalService::new(config(&core));
    let info = terminals
        .open("thr_1", "/work", vec![], 80, 24)
        .await
        .unwrap();
    let a = info.address.clone();
    let mut sub = terminals
        .subscribe(&a, None, 1 << 20, 80, 24)
        .await
        .unwrap();
    shown_until(&mut sub, "PAINT").await;
    core.refuse_attach(true);
    core.close_streams(&a, json!({"reason": "signaled", "signal": 9}));
    assert_eq!(until_exited(&mut sub.events).await["reason"], "signaled");
    // Still live in the core, but no new shell yet: the ended attach and its output stand.
    let during = terminals
        .subscribe(&a, None, 1 << 20, 80, 24)
        .await
        .unwrap();
    assert_eq!(during.exited.unwrap()["reason"], "signaled");
    assert!(
        String::from_utf8(during.read.read.data)
            .unwrap()
            .contains("PAINT")
    );
    let mut waiting = during.events;
    core.refuse_attach(false);
    core.event("restarted", &a);
    assert_eq!(next_event(&mut waiting).await, TerminalEvent::Restarted);
    let after = terminals
        .subscribe(&a, None, 1 << 20, 80, 24)
        .await
        .unwrap();
    assert!(after.exited.is_none());
    assert!(
        core.log()
            .iter()
            .all(|l| !l.contains("no resize notifications")),
        "{:?}",
        core.log()
    );
}

#[tokio::test]
async fn close_thread_tears_down_live_and_ended_terminals_leaving_other_threads_untouched() {
    let core = FakeCore::start(vec![]).await;
    let terminals = TerminalService::new(config(&core));

    // thr_1: two live terminals (one opened via open_once + cleared to populate generations/opens)
    // plus one ended terminal.
    let (live_a, _) = terminals
        .open_once(
            "k-thr1-a",
            "thr_1",
            "/tmp",
            vec![],
            Default::default(),
            80,
            24,
        )
        .await
        .unwrap();
    let live_b = terminals
        .open("thr_1", "/tmp", vec![], 80, 24)
        .await
        .unwrap();
    let ended_c = terminals
        .open("thr_1", "/tmp", vec![], 80, 24)
        .await
        .unwrap();
    let mut sub_a = terminals
        .subscribe(&live_a.address, None, 1 << 20, 80, 24)
        .await
        .unwrap();
    let mut sub_c = terminals
        .subscribe(&ended_c.address, None, 1 << 20, 80, 24)
        .await
        .unwrap();
    terminals.clear(&live_a.address).await.unwrap();
    assert_eq!(terminals.generation(&live_a.address), 1);

    core.finish(&ended_c.address, "exited", Some(0));
    core.close_streams(
        &ended_c.address,
        json!({"reason": "exited", "exit_code": 0}),
    );
    assert_eq!(until_exited(&mut sub_c.events).await["reason"], "exited");

    // thr_2: one live terminal and one ended terminal (must stay completely untouched).
    let keep_live = terminals
        .open("thr_2", "/tmp", vec![], 80, 24)
        .await
        .unwrap();
    let keep_ended = terminals
        .open("thr_2", "/tmp", vec![], 80, 24)
        .await
        .unwrap();
    core.finish(&keep_ended.address, "exited", Some(0));
    core.close_streams(
        &keep_ended.address,
        json!({"reason": "exited", "exit_code": 0}),
    );

    assert_eq!(terminals.list("thr_1").await.unwrap().len(), 3);
    assert_eq!(terminals.list("thr_2").await.unwrap().len(), 2);

    terminals.close_thread("thr_1").await.unwrap();

    // Every thr_1 terminal (live AND ended) is gone from core and local state.
    assert!(terminals.list("thr_1").await.unwrap().is_empty());
    assert_eq!(until_exited(&mut sub_a.events).await["reason"], "killed");
    assert_eq!(terminals.generation(&live_a.address), 0);
    for addr in [&live_a.address, &live_b.address, &ended_c.address] {
        assert!(matches!(
            terminals.read(addr, None, 64),
            Err(TerminalError::NotAttached(_))
        ));
    }

    // thr_2's live and ended terminals remain untouched.
    let kept = terminals.list("thr_2").await.unwrap();
    assert_eq!(kept.len(), 2);
    assert!(
        kept.iter()
            .any(|t| t.address == keep_live.address && t.live)
    );
    assert!(
        kept.iter()
            .any(|t| t.address == keep_ended.address && !t.live)
    );

    let log = core.log();
    for addr in [&live_a.address, &live_b.address] {
        assert!(log.contains(&format!("kill {addr}")), "{log:?}");
        assert!(log.contains(&format!("rm {addr}")), "{log:?}");
    }
    assert!(
        !log.contains(&format!("kill {}", ended_c.address)),
        "{log:?}"
    );
    assert!(log.contains(&format!("rm {}", ended_c.address)), "{log:?}");
    for addr in [&keep_live.address, &keep_ended.address] {
        assert!(!log.contains(&format!("kill {addr}")), "{log:?}");
        assert!(!log.contains(&format!("rm {addr}")), "{log:?}");
    }
}

// Copy in a child so a concurrent fork cannot inherit a writable handle to the executable.
fn write_test_script(path: &std::path::Path, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    let source = path.with_extension("src");
    std::fs::write(&source, body).unwrap();
    let status = std::process::Command::new("cp")
        .arg(&source)
        .arg(path)
        .status()
        .unwrap();
    assert!(status.success());
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[tokio::test]
async fn close_thread_without_running_core_never_spawns_hc() {
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("hc-was-spawned");
    let sentinel = dir.path().join("fake-hc");
    write_test_script(
        &sentinel,
        &format!("#!/bin/sh\ntouch '{}'\nexit 1\n", marker.display()),
    );

    let terminals = TerminalService::new(TerminalConfig {
        data_dir: PathBuf::from(DATA),
        socket: dir.path().join("missing.sock"),
        hc_program: Some(sentinel),
        history_lines: 100,
        history_bytes: 1024,
    });

    terminals.close_thread("thr_never_opened").await.unwrap();
    assert!(
        !marker.exists(),
        "close_thread must never spawn hc server start when no core is listening"
    );
}

#[tokio::test]
async fn deleting_a_thread_via_host_closes_its_terminals_and_leaves_others_running() {
    use std::sync::Arc;

    use goat2_contracts::{ClientFrame, ModelSelection, ThreadKind};

    use crate::api::WsHost;
    use crate::core::{Host, HostOptions};
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;

    let core = FakeCore::start(vec![]).await;
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let mut opts = HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into());
    opts.terminal_config = Some(TerminalConfig {
        data_dir: dir.path().to_path_buf(),
        socket: core.socket.clone(),
        hc_program: None,
        history_lines: 5_000,
        history_bytes: 1 << 20,
    });
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();

    let start_thread = |key: &str| {
        let host = host.clone();
        let key = key.to_string();
        async move {
            host.command(ClientFrame::StartThread {
                context_records: None,
                interaction_mode: None,
                attachments: None,
                machine: None,
                req_id: format!("r-{key}"),
                client_request_id: key.clone(),
                kind: ThreadKind::User,
                title: Some(key),
                bot_id: None,
                parent: None,
                side_chat_of: None,
                model_selection: Some(ModelSelection {
                    instance_id: "codex".into(),
                    model: "test-model".into(),
                    options: None,
                }),
                runtime_mode: None,
                cwd: Some("/tmp".into()),
                text: None,
                mode: None,
                workspace_strategy: None,
                project_id: None,
            })
            .await
            .unwrap()
            .thread_id
            .unwrap()
        }
    };

    let doomed = start_thread("doomed").await;
    let kept = start_thread("kept").await;
    let terminals = host.terminals().unwrap();

    let t_live_1 = terminals
        .open(doomed.as_str(), "/tmp", vec![], 80, 24)
        .await
        .unwrap();
    let t_live_2 = terminals
        .open(doomed.as_str(), "/tmp", vec![], 80, 24)
        .await
        .unwrap();
    let t_ended = terminals
        .open(doomed.as_str(), "/tmp", vec![], 80, 24)
        .await
        .unwrap();
    let mut doomed_sub = terminals
        .subscribe(&t_live_1.address, None, 1 << 20, 80, 24)
        .await
        .unwrap();
    core.finish(&t_ended.address, "exited", Some(0));
    core.close_streams(
        &t_ended.address,
        json!({"reason": "exited", "exit_code": 0}),
    );

    let t_kept = terminals
        .open(kept.as_str(), "/tmp", vec![], 80, 24)
        .await
        .unwrap();
    let mut kept_sub = terminals
        .subscribe(&t_kept.address, None, 1 << 20, 80, 24)
        .await
        .unwrap();
    shown_until(&mut kept_sub, "PAINT").await;

    assert_eq!(terminals.list(doomed.as_str()).await.unwrap().len(), 3);
    assert_eq!(terminals.list(kept.as_str()).await.unwrap().len(), 1);

    host.delete_thread(&doomed).await.unwrap();

    // Zero leaked sessions for the deleted thread (cleanup runs asynchronously off command_lock).
    assert_eq!(
        until_exited(&mut doomed_sub.events).await["reason"],
        "killed"
    );
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    while !terminals.list(doomed.as_str()).await.unwrap().is_empty() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for deleted thread terminals to close"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let log = core.log();
    assert!(
        log.contains(&format!("kill {}", t_live_1.address)),
        "{log:?}"
    );
    assert!(log.contains(&format!("rm {}", t_live_1.address)), "{log:?}");
    assert!(
        log.contains(&format!("kill {}", t_live_2.address)),
        "{log:?}"
    );
    assert!(log.contains(&format!("rm {}", t_live_2.address)), "{log:?}");
    assert!(log.contains(&format!("rm {}", t_ended.address)), "{log:?}");

    // The other thread's terminal keeps running and accepts input.
    let kept_list = terminals.list(kept.as_str()).await.unwrap();
    assert_eq!(kept_list.len(), 1);
    assert_eq!(kept_list[0].address, t_kept.address);
    assert!(kept_list[0].live);
    terminals.write(&t_kept.address, b"ok\r").await.unwrap();
    assert_eq!(next_output(&mut kept_sub.events).await, "echo:ok\r");

    host.shutdown().await;
}

#[tokio::test]
async fn archiving_a_thread_via_host_closes_its_terminals_and_leaves_others_running() {
    use std::sync::Arc;

    use goat2_contracts::{ClientFrame, ModelSelection, ThreadKind};

    use crate::api::WsHost;
    use crate::core::{Host, HostOptions};
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;

    let core = FakeCore::start(vec![]).await;
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let mut opts = HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into());
    opts.terminal_config = Some(TerminalConfig {
        data_dir: dir.path().to_path_buf(),
        socket: core.socket.clone(),
        hc_program: None,
        history_lines: 5_000,
        history_bytes: 1 << 20,
    });
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();

    let start_thread = |key: &str| {
        let host = host.clone();
        let key = key.to_string();
        async move {
            host.command(ClientFrame::StartThread {
                context_records: None,
                interaction_mode: None,
                attachments: None,
                machine: None,
                req_id: format!("r-{key}"),
                client_request_id: key.clone(),
                kind: ThreadKind::User,
                title: Some(key),
                bot_id: None,
                parent: None,
                side_chat_of: None,
                model_selection: Some(ModelSelection {
                    instance_id: "codex".into(),
                    model: "test-model".into(),
                    options: None,
                }),
                runtime_mode: None,
                cwd: Some("/tmp".into()),
                text: None,
                mode: None,
                workspace_strategy: None,
                project_id: None,
            })
            .await
            .unwrap()
            .thread_id
            .unwrap()
        }
    };

    let archived = start_thread("to-archive").await;
    let kept = start_thread("kept-active").await;
    let terminals = host.terminals().unwrap();

    let t_arch = terminals
        .open(archived.as_str(), "/tmp", vec![], 80, 24)
        .await
        .unwrap();
    let t_kept = terminals
        .open(kept.as_str(), "/tmp", vec![], 80, 24)
        .await
        .unwrap();

    assert_eq!(terminals.list(archived.as_str()).await.unwrap().len(), 1);
    assert_eq!(terminals.list(kept.as_str()).await.unwrap().len(), 1);

    host.command(ClientFrame::ArchiveThread {
        req_id: "r-archive".into(),
        client_request_id: "c-archive".into(),
        thread_id: archived.clone(),
        archived: true,
    })
    .await
    .unwrap();

    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    while !terminals.list(archived.as_str()).await.unwrap().is_empty() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for archived thread terminals to close"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let log = core.log();
    assert!(log.contains(&format!("kill {}", t_arch.address)), "{log:?}");
    assert!(log.contains(&format!("rm {}", t_arch.address)), "{log:?}");

    let kept_list = terminals.list(kept.as_str()).await.unwrap();
    assert_eq!(kept_list.len(), 1);
    assert_eq!(kept_list[0].address, t_kept.address);
    assert!(kept_list[0].live);

    host.shutdown().await;
}

#[cfg(unix)]
#[tokio::test]
async fn wedged_terminal_daemon_never_blocks_archive_or_delete_or_following_commands() {
    use std::sync::Arc;

    use goat2_contracts::{ClientFrame, ModelSelection, ThreadKind};
    use tokio::net::UnixListener;

    use crate::api::WsHost;
    use crate::core::{Host, HostOptions};
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;

    // Short path under /tmp: a long $TMPDIR exceeds the Unix socket path limit (SUN_LEN).
    let dir = tempfile::Builder::new()
        .prefix("hcw")
        .tempdir_in("/tmp")
        .unwrap();
    let sock = dir.path().join("wedged-hc.sock");
    let listener = UnixListener::bind(&sock).unwrap();
    // Accept every connection and hold it open without ever sending a hello reply.
    let accept_task = tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((stream, _)) = listener.accept().await {
            held.push(stream);
        }
    });

    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let mut opts = HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into());
    opts.terminal_config = Some(TerminalConfig {
        data_dir: dir.path().to_path_buf(),
        socket: sock,
        hc_program: None,
        history_lines: 5_000,
        history_bytes: 1 << 20,
    });
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();

    let start_thread = |key: &str| {
        let host = host.clone();
        let key = key.to_string();
        async move {
            host.command(ClientFrame::StartThread {
                context_records: None,
                interaction_mode: None,
                attachments: None,
                machine: None,
                req_id: format!("r-{key}"),
                client_request_id: key.clone(),
                kind: ThreadKind::User,
                title: Some(key),
                bot_id: None,
                parent: None,
                side_chat_of: None,
                model_selection: Some(ModelSelection {
                    instance_id: "codex".into(),
                    model: "test-model".into(),
                    options: None,
                }),
                runtime_mode: None,
                cwd: Some("/tmp".into()),
                text: None,
                mode: None,
                workspace_strategy: None,
                project_id: None,
            })
            .await
            .unwrap()
            .thread_id
            .unwrap()
        }
    };

    let t_archive = start_thread("wedged-archive").await;
    let t_delete = start_thread("wedged-delete").await;
    let t_follow = start_thread("wedged-follow").await;

    // All three commands must complete promptly (< 1 s) even though the daemon never replies.
    tokio::time::timeout(
        Duration::from_secs(1),
        host.command(ClientFrame::ArchiveThread {
            req_id: "r-w-arch".into(),
            client_request_id: "c-w-arch".into(),
            thread_id: t_archive,
            archived: true,
        }),
    )
    .await
    .expect("archive_thread must not block on wedged terminal daemon")
    .unwrap();

    tokio::time::timeout(
        Duration::from_secs(1),
        host.command(ClientFrame::RenameThread {
            req_id: "r-w-rename".into(),
            client_request_id: "c-w-rename".into(),
            thread_id: t_follow,
            title: "still responsive".into(),
        }),
    )
    .await
    .expect("following locked command must complete immediately")
    .unwrap();

    tokio::time::timeout(
        Duration::from_secs(1),
        host.command(ClientFrame::DeleteThread {
            req_id: "r-w-del".into(),
            client_request_id: "c-w-del".into(),
            thread_id: t_delete,
        }),
    )
    .await
    .expect("delete_thread must not block on wedged terminal daemon")
    .unwrap();

    host.shutdown().await;
    accept_task.abort();
}

#[cfg(unix)]
#[tokio::test]
async fn close_thread_with_timeout_cleans_local_state_when_daemon_is_wedged() {
    use tokio::net::UnixListener;

    // Short path under /tmp: a long $TMPDIR exceeds the Unix socket path limit (SUN_LEN).
    let dir = tempfile::Builder::new()
        .prefix("hct")
        .tempdir_in("/tmp")
        .unwrap();
    let sock = dir.path().join("wedged-timeout.sock");
    let listener = UnixListener::bind(&sock).unwrap();
    let accept_task = tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((stream, _)) = listener.accept().await {
            held.push(stream);
        }
    });

    let terminals = TerminalService::new(TerminalConfig {
        data_dir: PathBuf::from(DATA),
        socket: sock,
        hc_program: None,
        history_lines: 100,
        history_bytes: 1024,
    });

    let err = tokio::time::timeout(
        Duration::from_secs(1),
        terminals.close_thread_with_timeout("thr_wedged", Duration::from_millis(50)),
    )
    .await
    .expect("close_thread_with_timeout must return promptly on wedged daemon")
    .expect_err("wedged daemon should report timeout error");
    assert!(err.to_string().contains("timed out"), "{err}");

    accept_task.abort();
}

#[tokio::test]
async fn close_under_path_reaps_matching_and_nested_terminals_leaving_siblings_and_foreign_untouched()
 {
    let base = tempfile::tempdir().unwrap();
    let wt = base.path().join("wt");
    let wt_sub = wt.join("nested").join("dir");
    let wt_sibling = base.path().join("wt-sibling");
    let other = base.path().join("other");
    std::fs::create_dir_all(&wt_sub).unwrap();
    std::fs::create_dir_all(&wt_sibling).unwrap();
    std::fs::create_dir_all(&other).unwrap();

    // Verify component-boundary helper directly.
    assert!(super::service::path_within(&wt, &wt));
    assert!(super::service::path_within(&wt_sub, &wt));
    assert!(!super::service::path_within(&wt_sibling, &wt));
    assert!(!super::service::path_within(&other, &wt));

    // Seed foreign unlabelled terminal and other-host terminal inside `wt` (neither may be killed).
    let mut foreign_user = record("t1", json!({}), "live");
    foreign_user["cwd"] = json!(wt.display().to_string());
    let mut other_host = record(
        "t2",
        json!({LABEL_DATA: "/other/host/data", LABEL_THREAD: "thr_other"}),
        "live",
    );
    other_host["cwd"] = json!(wt.display().to_string());

    let core = FakeCore::start(vec![foreign_user, other_host]).await;
    let terminals = TerminalService::new(config(&core));

    let t_root = terminals
        .open("thr_1", &wt.display().to_string(), vec![], 80, 24)
        .await
        .unwrap();
    let t_sub = terminals
        .open("thr_2", &wt_sub.display().to_string(), vec![], 80, 24)
        .await
        .unwrap();
    let t_ended = terminals
        .open("thr_1", &wt.display().to_string(), vec![], 80, 24)
        .await
        .unwrap();
    core.finish(&t_ended.address, "exited", Some(0));
    core.close_streams(
        &t_ended.address,
        json!({"reason": "exited", "exit_code": 0}),
    );

    let t_sibling = terminals
        .open("thr_1", &wt_sibling.display().to_string(), vec![], 80, 24)
        .await
        .unwrap();
    let t_other = terminals
        .open("thr_2", &other.display().to_string(), vec![], 80, 24)
        .await
        .unwrap();

    let closed = terminals.close_under_path(&wt).await.unwrap();
    assert_eq!(closed, 3);

    let log = core.log();
    for addr in [&t_root.address, &t_sub.address] {
        assert!(log.contains(&format!("kill {addr}")), "{log:?}");
        assert!(log.contains(&format!("rm {addr}")), "{log:?}");
    }
    assert!(
        !log.contains(&format!("kill {}", t_ended.address)),
        "{log:?}"
    );
    assert!(log.contains(&format!("rm {}", t_ended.address)), "{log:?}");

    // Sibling, unrelated, foreign-user, and other-host terminals are all untouched.
    for addr in ["t1", "t2", &t_sibling.address, &t_other.address] {
        assert!(!log.contains(&format!("kill {addr}")), "{log:?}");
        assert!(!log.contains(&format!("rm {addr}")), "{log:?}");
    }

    let thr1_left = terminals.list("thr_1").await.unwrap();
    assert_eq!(thr1_left.len(), 1);
    assert_eq!(thr1_left[0].address, t_sibling.address);
    let thr2_left = terminals.list("thr_2").await.unwrap();
    assert_eq!(thr2_left.len(), 1);
    assert_eq!(thr2_left[0].address, t_other.address);
}

#[tokio::test]
async fn host_startup_reaps_orphan_terminals_and_preserves_active_and_foreign_terminals() {
    use std::sync::Arc;

    use goat2_contracts::{
        EngineConfig, FollowUpMode, LogEvent, ThreadChanged, ThreadCreated, ThreadId, ThreadKind,
    };

    use crate::api::WsHost;
    use crate::core::{Host, HostOptions};
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    use crate::store::{LaneAStore, ThreadStore};

    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().to_path_buf();
    let data_label = data.display().to_string();

    let live_wt = data.join("worktrees").join("live-wt");
    let gone_wt = data.join("worktrees").join("gone-wt");
    std::fs::create_dir_all(&live_wt).unwrap();

    // Populate store before Host::start: one active thread and one archived thread.
    let (store, _) = LaneAStore::open(&data).unwrap();
    let engine: EngineConfig = serde_json::from_value(json!({
        "providerInstanceId": "codex",
        "modelSelection": {"instanceId": "codex", "model": "test"},
        "runtimeMode": "full-access",
        "cwd": "/tmp"
    }))
    .unwrap();
    for tid in ["thr_active", "thr_archived"] {
        store
            .create(
                &ThreadId::from(tid),
                ThreadCreated {
                    kind: ThreadKind::User,
                    title: tid.into(),
                    project_id: None,
                    bot_id: None,
                    parent: None,
                    launched_by: None,
                    side_chat_of: None,
                    forked_from: None,
                    engine_ref: None,
                    workspace: None,
                    client_request_id: None,
                    request_hash: None,
                    engine: engine.clone(),
                    follow_up_mode: FollowUpMode::Steer,
                },
            )
            .unwrap();
    }
    store
        .append(
            &ThreadId::from("thr_archived"),
            vec![LogEvent::ThreadChanged(Box::new(ThreadChanged {
                archived_at: Some(Some("2026-12-01T00:00:00Z".into())),
                ..Default::default()
            }))],
        )
        .unwrap();

    // Seed FakeCore with orphaned, active, and foreign terminals before Host::start.
    let rec = |addr: &str, labels: serde_json::Value, state: &str, cwd: &str| {
        let mut r = record(addr, labels, state);
        r["cwd"] = json!(cwd);
        r
    };
    let preload = vec![
        // t1: deleted thread (live) -> REAP
        rec(
            "t1",
            json!({LABEL_DATA: data_label, LABEL_THREAD: "thr_deleted"}),
            "live",
            "/tmp",
        ),
        // t2: deleted thread (finished) -> REAP
        rec(
            "t2",
            json!({LABEL_DATA: data_label, LABEL_THREAD: "thr_deleted"}),
            "finished",
            "/tmp",
        ),
        // t3: archived thread (live) -> REAP
        rec(
            "t3",
            json!({LABEL_DATA: data_label, LABEL_THREAD: "thr_archived"}),
            "live",
            "/tmp",
        ),
        // t4: active thread whose managed worktree under <data>/worktrees/ is gone -> REAP
        rec(
            "t4",
            json!({LABEL_DATA: data_label, LABEL_THREAD: "thr_active"}),
            "live",
            &gone_wt.display().to_string(),
        ),
        // t5: active thread in existing managed worktree -> KEEP
        rec(
            "t5",
            json!({LABEL_DATA: data_label, LABEL_THREAD: "thr_active"}),
            "live",
            &live_wt.display().to_string(),
        ),
        // t6: active thread finished terminal -> KEEP
        rec(
            "t6",
            json!({LABEL_DATA: data_label, LABEL_THREAD: "thr_active"}),
            "finished",
            "/tmp",
        ),
        // t7: unlabelled user terminal in gone_wt -> KEEP (never kill foreign terminals)
        rec("t7", json!({}), "live", &gone_wt.display().to_string()),
        // t8: another host's terminal claiming thr_deleted -> KEEP
        rec(
            "t8",
            json!({LABEL_DATA: "/another/host/data", LABEL_THREAD: "thr_deleted"}),
            "live",
            "/tmp",
        ),
    ];
    let core = FakeCore::start(preload).await;

    let mut opts = HostOptions::new(data.clone(), 1, "token".into(), "/tmp".into());
    opts.terminal_config = Some(TerminalConfig {
        data_dir: data.clone(),
        socket: core.socket.clone(),
        hc_program: None,
        history_lines: 5_000,
        history_bytes: 1 << 20,
    });
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(&data).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();

    // Poll (bounded, 10s for loaded CI/Dev gates) until startup orphan sweep removes t1..t4.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let log = core.log();
        let all_reaped = ["rm t1", "rm t2", "rm t3", "rm t4"]
            .iter()
            .all(|entry| log.iter().any(|l| l == entry));
        if all_reaped {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for startup orphan terminal reaping; log={log:?}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    let log = core.log();
    for addr in ["t1", "t3", "t4"] {
        assert!(log.contains(&format!("kill {addr}")), "{log:?}");
        assert!(log.contains(&format!("rm {addr}")), "{log:?}");
    }
    assert!(!log.contains(&"kill t2".to_string()), "{log:?}");
    assert!(log.contains(&"rm t2".to_string()), "{log:?}");

    for keep in ["t5", "t6", "t7", "t8"] {
        assert!(!log.contains(&format!("kill {keep}")), "{log:?}");
        assert!(!log.contains(&format!("rm {keep}")), "{log:?}");
    }

    let active_left = host.terminals().unwrap().list("thr_active").await.unwrap();
    let addrs: Vec<&str> = active_left.iter().map(|t| t.address.as_str()).collect();
    assert_eq!(addrs, vec!["t5", "t6"]);

    host.shutdown().await;

    // Also verify persisted terminal-sessions.json triggers startup reaping even when zero
    // threads remain in the store (e.g. crash after deleting the last thread) and removes stale
    // session metadata cleanly once all orphans are reaped.
    let dir2 = tempfile::tempdir().unwrap();
    let data2 = dir2.path().to_path_buf();
    let core2 = FakeCore::start(vec![]).await;
    let cfg2 = TerminalConfig {
        data_dir: data2.clone(),
        socket: core2.socket.clone(),
        hc_program: None,
        history_lines: 5_000,
        history_bytes: 1 << 20,
    };
    let svc_before_crash = TerminalService::new(cfg2.clone());
    let leaked = svc_before_crash
        .open("thr_gone_last", "/tmp", vec![], 80, 24)
        .await
        .unwrap();
    assert!(svc_before_crash.has_persisted_sessions());
    drop(svc_before_crash);

    let (store2, _) = LaneAStore::open(&data2).unwrap();
    let mut opts2 = HostOptions::new(data2.clone(), 2, "token".into(), "/tmp".into());
    opts2.terminal_config = Some(cfg2);
    let host2 = Host::open(
        opts2,
        Arc::new(store2),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(&data2).unwrap(),
    )
    .unwrap();
    host2.start(&[]).await.unwrap();

    let deadline2 = tokio::time::Instant::now() + Duration::from_secs(10);
    while !core2.log().contains(&format!("rm {}", leaked.address)) {
        assert!(
            tokio::time::Instant::now() < deadline2,
            "timed out waiting for persisted-session startup reap; log={:?}",
            core2.log()
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(core2.log().contains(&format!("kill {}", leaked.address)));
    assert!(!host2.terminals().unwrap().has_persisted_sessions());
    assert!(!data2.join("terminal-sessions.json").exists());

    host2.shutdown().await;
}

#[tokio::test]
async fn host_startup_preserves_terminals_for_unindexed_or_corrupt_thread_folders() {
    use std::sync::Arc;

    use crate::api::WsHost;
    use crate::core::{Host, HostOptions};
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    use crate::store::{LaneAStore, ThreadStore};

    // Case 1: A thread folder exists on disk with corrupt/unindexed log so `store.card(...)` is
    // None AND `store.index_complete()` is false. Startup sweep must fail safe and keep both the
    // unindexed thread's terminal AND any other missing-from-index thread's terminal untouched.
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().to_path_buf();
    let data_label = data.display().to_string();

    let corrupt_dir = data.join("threads").join("thr_corrupt");
    std::fs::create_dir_all(&corrupt_dir).unwrap();
    std::fs::write(corrupt_dir.join("log.jsonl"), b"{not valid json\n").unwrap();

    // Force a clean rebuild so `store.index_complete()` reflects the unindexed corrupt folder.
    let (store, report) = LaneAStore::open(&data).unwrap();
    assert!(
        !report.unindexed.is_empty(),
        "expected corrupt thread folder in report.unindexed"
    );
    assert!(
        !store.index_complete(),
        "expected store.index_complete() == false when an unindexed folder exists"
    );
    assert!(
        store
            .card(&goat2_contracts::ThreadId::from("thr_corrupt"))
            .is_none()
    );

    let core = FakeCore::start(vec![
        record(
            "t1",
            json!({LABEL_DATA: data_label, LABEL_THREAD: "thr_corrupt"}),
            "live",
        ),
        record(
            "t2",
            json!({LABEL_DATA: data_label, LABEL_THREAD: "thr_other_missing"}),
            "live",
        ),
    ])
    .await;

    // Seed terminal-sessions.json so Host::start definitely triggers the startup orphan sweep.
    let cfg = TerminalConfig {
        data_dir: data.clone(),
        socket: core.socket.clone(),
        hc_program: None,
        history_lines: 5_000,
        history_bytes: 1 << 20,
    };
    std::fs::write(
        data.join("terminal-sessions.json"),
        serde_json::to_vec(&json!([
            {"address": "t1", "threadId": "thr_corrupt", "cwd": "/tmp"},
            {"address": "t2", "threadId": "thr_other_missing", "cwd": "/tmp"}
        ]))
        .unwrap(),
    )
    .unwrap();

    let mut lists = core.lists();
    let mut opts = HostOptions::new(data.clone(), 1, "token".into(), "/tmp".into());
    opts.terminal_config = Some(cfg);
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(&data).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();

    // Wait until the startup sweep actually ran `terminal.list` on FakeCore.
    tokio::time::timeout(Duration::from_secs(10), lists.wait_for(|&n| n >= 1))
        .await
        .expect("startup sweep should run terminal.list")
        .unwrap();
    // Give the sweep task a moment to complete any follow-up RPCs (there should be none).
    tokio::time::sleep(Duration::from_millis(50)).await;

    let log = core.log();
    assert!(
        !log.iter()
            .any(|l| l.starts_with("kill ") || l.starts_with("rm ")),
        "startup sweep must never reap terminals while index_complete() is false; log={log:?}"
    );
    assert_eq!(
        host.terminals()
            .unwrap()
            .list("thr_corrupt")
            .await
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        host.terminals()
            .unwrap()
            .list("thr_other_missing")
            .await
            .unwrap()
            .len(),
        1
    );
    host.shutdown().await;

    // Case 2: Even when `index_complete()` is true, a thread whose folder still exists on disk
    // (e.g., mid-creation or unindexed dir without a card) is preserved while a genuinely deleted
    // thread (folder absent) IS reaped.
    let dir2 = tempfile::tempdir().unwrap();
    let data2 = dir2.path().to_path_buf();
    let data2_label = data2.display().to_string();
    let (store2, _) = LaneAStore::open(&data2).unwrap();
    assert!(store2.index_complete());
    // Create an unindexed folder on disk after opening the store (folder exists, no card).
    std::fs::create_dir_all(data2.join("threads").join("thr_folder_only")).unwrap();

    let core2 = FakeCore::start(vec![
        record(
            "t1",
            json!({LABEL_DATA: data2_label, LABEL_THREAD: "thr_folder_only"}),
            "live",
        ),
        record(
            "t2",
            json!({LABEL_DATA: data2_label, LABEL_THREAD: "thr_truly_deleted"}),
            "live",
        ),
    ])
    .await;
    std::fs::write(
        data2.join("terminal-sessions.json"),
        serde_json::to_vec(&json!([
            {"address": "t1", "threadId": "thr_folder_only", "cwd": "/tmp"},
            {"address": "t2", "threadId": "thr_truly_deleted", "cwd": "/tmp"}
        ]))
        .unwrap(),
    )
    .unwrap();

    let mut opts2 = HostOptions::new(data2.clone(), 1, "token".into(), "/tmp".into());
    opts2.terminal_config = Some(TerminalConfig {
        data_dir: data2.clone(),
        socket: core2.socket.clone(),
        hc_program: None,
        history_lines: 5_000,
        history_bytes: 1 << 20,
    });
    let host2 = Host::open(
        opts2,
        Arc::new(store2),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(&data2).unwrap(),
    )
    .unwrap();
    host2.start(&[]).await.unwrap();

    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !core2.log().contains(&"rm t2".to_string()) {
        assert!(
            tokio::time::Instant::now() < deadline,
            "expected truly deleted thread terminal t2 to be reaped; log={:?}",
            core2.log()
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let log2 = core2.log();
    assert!(log2.contains(&"kill t2".to_string()), "{log2:?}");
    assert!(!log2.contains(&"kill t1".to_string()), "{log2:?}");
    assert!(!log2.contains(&"rm t1".to_string()), "{log2:?}");
    assert_eq!(
        host2
            .terminals()
            .unwrap()
            .list("thr_folder_only")
            .await
            .unwrap()
            .len(),
        1
    );

    host2.shutdown().await;
}

#[cfg(unix)]
#[tokio::test]
async fn reap_orphan_terminals_without_running_core_never_spawns_hc() {
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("hc-was-spawned");
    let sentinel = dir.path().join("fake-hc");
    write_test_script(
        &sentinel,
        &format!("#!/bin/sh\ntouch '{}'\nexit 1\n", marker.display()),
    );

    let terminals = TerminalService::new(TerminalConfig {
        data_dir: PathBuf::from(DATA),
        socket: dir.path().join("missing.sock"),
        hc_program: Some(sentinel),
        history_lines: 100,
        history_bytes: 1024,
    });

    let reaped = terminals.reap_orphan_terminals(|_| false).await.unwrap();
    assert_eq!(reaped, 0);
    assert!(
        !marker.exists(),
        "reap_orphan_terminals must never spawn hc server start when no core is listening"
    );
}

#[test]
fn terminal_workspace_env_injects_goat_scratch_for_worktree_and_local_workspaces() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let data_dir = dir.path().join("data");
    let root = dir.path().join("project");
    let wt = dir.path().join("worktrees/project/feat-x");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&data_dir).unwrap();
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&wt).unwrap();

    // Worktree workspace gets GOAT_SCRATCH matching resolve_worktree_scratch_dir(home, default_dir, wt).
    let wt_ws = goat2_contracts::ThreadWorkspace {
        mode: goat2_contracts::ThreadEnvMode::Worktree,
        root: root.display().to_string(),
        worktree_path: Some(wt.display().to_string()),
        branch: Some("feat-x".into()),
        base_ref: Some("main".into()),
        managed: true,
        preparation: None,
        note: None,
        repository: None,
        same_repository: None,
    };
    let wt_env = super::ws::workspace_env_with_options(Some(wt_ws), Some(&home), &data_dir);
    let expected_wt_scratch = crate::worktree::directory::resolve_worktree_scratch_dir(
        Some(&home),
        &data_dir.join("worktrees"),
        &wt,
    )
    .unwrap();
    assert_eq!(
        wt_env.get("GOAT_SCRATCH").map(String::as_str),
        Some(expected_wt_scratch.to_string_lossy().as_ref())
    );
    assert!(expected_wt_scratch.is_dir());

    // Local workspace (no worktree_path) gets GOAT_SCRATCH derived from root.
    let local_ws = goat2_contracts::ThreadWorkspace {
        mode: goat2_contracts::ThreadEnvMode::Local,
        root: root.display().to_string(),
        worktree_path: None,
        branch: None,
        base_ref: None,
        managed: false,
        preparation: None,
        note: None,
        repository: None,
        same_repository: None,
    };
    let local_env = super::ws::workspace_env_with_options(Some(local_ws), Some(&home), &data_dir);
    let expected_local_scratch = crate::worktree::directory::resolve_worktree_scratch_dir(
        Some(&home),
        &data_dir.join("worktrees"),
        &root,
    )
    .unwrap();
    assert_eq!(
        local_env.get("GOAT_SCRATCH").map(String::as_str),
        Some(expected_local_scratch.to_string_lossy().as_ref())
    );
    assert!(expected_local_scratch.is_dir());

    // Thread without a workspace gets empty env.
    assert!(super::ws::workspace_env_with_options(None, Some(&home), &data_dir).is_empty());
}
