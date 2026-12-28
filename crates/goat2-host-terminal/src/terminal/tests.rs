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
        if let TerminalEvent::Exited { reason, .. } = next_event(events).await {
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
    let TerminalEvent::Cleared { at: cleared } = next_event(&mut sub.events).await else {
        panic!("expected Cleared")
    };
    assert_eq!(cleared.position, 0);
    assert_ne!(cleared.epoch, before.epoch);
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
    let env = core.run_envs().last().cloned().unwrap();
    assert_eq!(env["GOAT_PROJECT_ROOT"], "/p/thr_1");
    if cfg!(unix) && std::env::var_os("HC_SOCKET").is_none() {
        assert_eq!(env["HC_SOCKET"], "", "the core's own address stays out");
    }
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
        terminals
            .write(&info.address, b"echo \"socket=[$HC_SOCKET]\"\r")
            .await
            .unwrap();
        shown_until(&mut sub, "socket=[]").await;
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

/// C4 review: a close of the Pool's main bot whose kill landed but whose removal comes after the
/// brain deadline (the kill's answer was slow) is reported as LateWrite (it took effect in part),
/// never as nothing done; the terminal is not removed.
#[tokio::test]
async fn a_close_whose_kill_landed_before_the_brain_deadline_reports_a_late_write() {
    use goat2_engine_api::brain_deadline::{BrainDeadline, CALL_BRAIN_DEADLINE, wall_now_ms};
    let core = FakeCore::start(vec![]).await;
    let terminals = std::sync::Arc::new(TerminalService::new(config(&core)));
    let info = terminals
        .open("thr_1", "/work", vec![], 100, 30)
        .await
        .unwrap();
    let (held, release) = core.hold_next_kill();
    let soon = BrainDeadline {
        until: std::time::Instant::now() + Duration::from_millis(300),
        until_wall_ms: wall_now_ms() + 60_000,
    };
    let closing = {
        let terminals = terminals.clone();
        let address = info.address.clone();
        tokio::spawn(
            CALL_BRAIN_DEADLINE.scope(soon, async move { terminals.close(&address).await }),
        )
    };
    held.await.unwrap();
    // The kill has landed; its answer comes after the deadline.
    tokio::time::sleep(Duration::from_millis(500)).await;
    release.send(()).unwrap();
    let closed = closing.await.unwrap();
    assert!(
        matches!(closed, Err(TerminalError::Core(HcError::LateWrite))),
        "{closed:?}"
    );
    let log = core.log();
    assert!(log.contains(&format!("kill {}", info.address)), "{log:?}");
    assert!(!log.contains(&format!("rm {}", info.address)), "{log:?}");
}

/// macOS TCC judges a running program by the path its executable has now
/// (docs/design/macos-tcc-external-volumes.md): a core started from the bundled hc would move
/// (or vanish) with the next update, so the host starts it from `<data_dir>/bin/hc`.
#[tokio::test]
async fn a_bundled_hc_starts_the_core_from_the_stable_copy_in_the_data_dir() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    std::fs::create_dir(&data).unwrap();
    let ran = dir.path().join("ran-from");
    let bundled = dir.path().join("hc");
    write_test_script(
        &bundled,
        &format!(
            "#!/bin/sh\nprintf '%s' \"$0\" > '{}'\nexit 1\n",
            ran.display()
        ),
    );
    let mut terminals = TerminalService::new(TerminalConfig {
        data_dir: data.clone(),
        socket: dir.path().join("missing.sock"),
        hc_program: Some(bundled.clone()),
        history_lines: 100,
        history_bytes: 1024,
    });
    terminals.set_stable_hc(true);
    let err = terminals.list("thr_x").await.unwrap_err();
    let stable = std::fs::canonicalize(&data).unwrap().join("bin").join("hc");
    assert_eq!(
        std::fs::read_to_string(&ran).unwrap(),
        stable.display().to_string(),
        "{err}"
    );
    assert!(
        err.to_string().contains(&stable.display().to_string()),
        "{err}"
    );
}

/// A host whose hc is not the bundled one (`GOAT2_HC_BIN`, PATH) runs it where it is.
#[tokio::test]
async fn a_chosen_hc_starts_the_core_where_it_is() {
    let dir = tempfile::tempdir().unwrap();
    let ran = dir.path().join("ran-from");
    let chosen = dir.path().join("hc");
    write_test_script(
        &chosen,
        &format!(
            "#!/bin/sh\nprintf '%s' \"$0\" > '{}'\nexit 1\n",
            ran.display()
        ),
    );
    let terminals = TerminalService::new(TerminalConfig {
        data_dir: dir.path().to_path_buf(),
        socket: dir.path().join("missing.sock"),
        hc_program: Some(chosen.clone()),
        history_lines: 100,
        history_bytes: 1024,
    });
    terminals.list("thr_x").await.unwrap_err();
    assert_eq!(
        std::fs::read_to_string(&ran).unwrap(),
        chosen.display().to_string()
    );
    assert!(!dir.path().join("bin").exists());
}

#[tokio::test]
async fn stale_hc_version_drift_is_reported_in_diagnostics_without_killing_active_sessions() {
    use super::{HC_PINNED_VERSION, HcVersionStatus};

    // 1. Stale running hc (0.1.21 vs pinned 0.1.22): existing terminal session stays alive and
    //    readable, while daemon_diagnostics reports stale version drift + actionable warning.
    let stale_preload = vec![fake_core::record(
        "t1",
        json!({LABEL_DATA: DATA, LABEL_THREAD: "thr_live"}),
        "live",
    )];
    let stale_core = FakeCore::start_with_version(stale_preload, Some("0.1.21".to_owned())).await;
    let stale_service = TerminalService::new(config(&stale_core));
    let before = stale_service.daemon_diagnostics();
    assert!(!before.connected);
    assert!(!before.stale);
    assert_eq!(before.expected_version, HC_PINNED_VERSION);

    let listed = stale_service.list("thr_live").await.unwrap();
    assert_eq!(listed.len(), 1);
    assert!(
        listed[0].live,
        "active session must not be killed on hc version drift"
    );

    let diag = stale_service.daemon_diagnostics();
    assert!(diag.connected);
    assert!(diag.stale);
    assert_eq!(diag.running_version.as_deref(), Some("0.1.21"));
    assert_eq!(diag.expected_version, HC_PINNED_VERSION);
    assert_eq!(
        diag.version_status,
        Some(HcVersionStatus::Stale {
            running: "0.1.21".to_owned(),
            expected: HC_PINNED_VERSION.to_owned(),
        })
    );
    let warning = diag.warning.as_deref().unwrap_or("");
    assert!(
        warning.contains("0.1.21") && warning.contains(HC_PINNED_VERSION),
        "expected warning naming both running and pinned versions, got: {warning}"
    );

    // 2. Pinned running hc reports matched and non-stale with no warning.
    let pinned_core =
        FakeCore::start_with_version(vec![], Some(HC_PINNED_VERSION.to_owned())).await;
    let pinned_service = TerminalService::new(config(&pinned_core));
    let _ = pinned_service.list("thr_ok").await.unwrap();
    let pinned_diag = pinned_service.daemon_diagnostics();
    assert!(pinned_diag.connected);
    assert!(!pinned_diag.stale);
    assert_eq!(
        pinned_diag.running_version.as_deref(),
        Some(HC_PINNED_VERSION)
    );
    assert_eq!(pinned_diag.warning, None);
    assert_eq!(
        pinned_diag.version_status,
        Some(HcVersionStatus::Matched {
            version: HC_PINNED_VERSION.to_owned(),
        })
    );

    // 3. Omitted version in hello reports Unknown with warning and non-stale.
    let unknown_core = FakeCore::start_with_version(vec![], None).await;
    let unknown_service = TerminalService::new(config(&unknown_core));
    let _ = unknown_service.list("thr_unknown").await.unwrap();
    let unknown_diag = unknown_service.daemon_diagnostics();
    assert!(unknown_diag.connected);
    assert!(!unknown_diag.stale);
    assert_eq!(unknown_diag.running_version, None);
    assert!(unknown_diag.warning.is_some());
    assert_eq!(
        unknown_diag.version_status,
        Some(HcVersionStatus::Unknown {
            expected: HC_PINNED_VERSION.to_owned(),
        })
    );
}

/// 075 P1-5: a grid counts as the terminal's only once its resize frame was written. A guarded
/// resize the guard refuses leaves the size and tells nobody; one that is written tells every
/// subscription once, and a subscription taken afterwards starts from that size. After another
/// client of the core changed the grid, asking for the earlier grid again reaches the core again.
#[tokio::test]
async fn a_resize_is_announced_once_after_it_was_written() {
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
    assert_eq!((sub.grid.cols, sub.grid.rows, sub.grid.seq), (80, 24, 0));

    let refuse: client::FrameGuard = std::sync::Arc::new(|| false);
    terminals.resize_guarded(&a, 90, 30, refuse).await.unwrap();
    let allow: client::FrameGuard = std::sync::Arc::new(|| true);
    terminals
        .resize_guarded(&a, 100, 40, allow.clone())
        .await
        .unwrap();
    terminals.resize_guarded(&a, 100, 40, allow).await.unwrap();
    terminals.resize(&a, 100, 40).await.unwrap();
    assert_eq!(
        next_grid(&mut sub.events).await,
        (100, 40, 1),
        "the refused 90x30 never counted"
    );
    let later = terminals
        .subscribe(&a, None, 1 << 20, 80, 24)
        .await
        .unwrap();
    assert_eq!(
        (later.grid.cols, later.grid.rows, later.grid.seq),
        (100, 40, 1)
    );
    // Repeats queued before the first write committed may reach the core again (same grid), but
    // nobody is told twice.
    terminals.write(&a, b"x").await.unwrap();
    loop {
        match next_event(&mut sub.events).await {
            TerminalEvent::Resized(_) => panic!("a repeated grid was announced again"),
            TerminalEvent::Output { data, .. } if data.ends_with(b"echo:x") => break,
            _ => {}
        }
    }
    let written = |core: &FakeCore| {
        core.log()
            .iter()
            .filter(|l| *l == &format!("resize {a} 100x40"))
            .count()
    };
    assert!(!core.log().iter().any(|l| l == &format!("resize {a} 90x30")));
    let before = written(&core);
    assert!(before >= 1);

    core.resized_elsewhere(&a, 80, 24);
    assert_eq!(next_grid(&mut sub.events).await, (80, 24, 2));
    terminals.resize(&a, 100, 40).await.unwrap();
    assert_eq!(next_grid(&mut sub.events).await, (100, 40, 3));
    // The fake core logs the frame when it reads it, a moment after the writer sent it.
    for _ in 0..100 {
        if written(&core) > before {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(written(&core), before + 1);
}

async fn next_grid(events: &mut broadcast::Receiver<TerminalEvent>) -> (u16, u16, u64) {
    loop {
        if let TerminalEvent::Resized(grid) = next_event(events).await {
            return (grid.cols, grid.rows, grid.seq);
        }
    }
}

/// A fake `hc` for the older-core tests. It appends its arguments to `<dir>/calls`. On
/// `server restart` it writes `next_version` to `<dir>/version` (the version the fake core's
/// next `hello` reports, as a core restarted onto this `hc` would) and succeeds, or fails as hc does
/// when `next_version` is None. Every other command fails.
fn fake_restarting_hc(dir: &std::path::Path, next_version: Option<&str>) -> PathBuf {
    let hc = dir.join("hc");
    let calls = dir.join("calls");
    let version = dir.join("version");
    let restart = match next_version {
        Some(v) => format!("printf '%s' '{v}' > '{}'\n  exit 0", version.display()),
        None => {
            "printf '%s' '{\"error\":{\"message\":\"restart refused\"}}' >&2\n  exit 1".to_owned()
        }
    };
    write_test_script(
        &hc,
        &format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\nif [ \"$1 $2\" = 'server restart' ]; then\n  {restart}\nfi\nexit 1\n",
            calls.display()
        ),
    );
    hc
}

fn hc_calls(dir: &std::path::Path) -> Vec<String> {
    std::fs::read_to_string(dir.join("calls"))
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}

fn config_with_hc(core: &FakeCore, hc: PathBuf) -> TerminalConfig {
    TerminalConfig {
        hc_program: Some(hc),
        ..config(core)
    }
}

/// Waits (bounded) until the service saw its core connection end.
async fn until_disconnected(terminals: &TerminalService) {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while terminals.daemon_diagnostics().connected {
        assert!(
            std::time::Instant::now() < deadline,
            "the core connection did not end"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// An app update leaves the machine's core on the previous release's `hc`. With no terminal
/// running in it, the host moves the core to its own `hc` with `hc server restart` and talks to the
/// new core; finished terminals stay readable.
#[tokio::test]
async fn an_older_core_with_no_running_terminals_moves_to_this_hosts_hc() {
    let dir = tempfile::tempdir().unwrap();
    let finished = fake_core::record(
        "t1",
        json!({LABEL_DATA: DATA, LABEL_THREAD: "thr_1"}),
        "finished",
    );
    let core = FakeCore::start_with_version(vec![finished], Some("0.1.21".to_owned())).await;
    core.set_version_file(dir.path().join("version"));
    let hc = fake_restarting_hc(dir.path(), Some(HC_PINNED_VERSION));
    let terminals = TerminalService::new(config_with_hc(&core, hc));

    let listed = terminals.list("thr_1").await.unwrap();
    assert_eq!(listed.len(), 1, "{listed:?}");
    assert!(!listed[0].live);
    assert_eq!(hc_calls(dir.path()), vec!["server restart"]);
    assert_eq!(
        core.hellos(),
        vec![
            Some("0.1.21".to_owned()),
            Some(HC_PINNED_VERSION.to_owned())
        ]
    );
    let diag = terminals.daemon_diagnostics();
    assert!(diag.connected);
    assert!(!diag.stale, "{diag:?}");
    assert_eq!(diag.running_version.as_deref(), Some(HC_PINNED_VERSION));
    assert_eq!(diag.warning, None);
}

/// A terminal running in the older core (anyone's: here a person's own `hc` terminal) keeps the
/// core as it is: the host only reports the drift, also after it reconnects.
#[tokio::test]
async fn an_older_core_with_a_running_terminal_is_kept() {
    let dir = tempfile::tempdir().unwrap();
    let theirs = fake_core::record("t1", json!({}), "live");
    let core = FakeCore::start_with_version(vec![theirs], Some("0.1.21".to_owned())).await;
    core.set_version_file(dir.path().join("version"));
    let hc = fake_restarting_hc(dir.path(), Some(HC_PINNED_VERSION));
    let terminals = TerminalService::new(config_with_hc(&core, hc));

    assert!(terminals.list("thr_1").await.unwrap().is_empty());
    core.drop_clients();
    until_disconnected(&terminals).await;
    assert!(terminals.list("thr_1").await.unwrap().is_empty());

    assert_eq!(hc_calls(dir.path()), Vec::<String>::new());
    assert!(!core.log().iter().any(|l| l.starts_with("kill")));
    assert_eq!(
        core.hellos(),
        vec![Some("0.1.21".to_owned()), Some("0.1.21".to_owned())]
    );
    let diag = terminals.daemon_diagnostics();
    assert!(diag.stale, "{diag:?}");
    assert_eq!(diag.running_version.as_deref(), Some("0.1.21"));
}

/// A core on this host's version or a newer one (another channel's newer app, a person's
/// `hc update`), or one that does not say its version, is never restarted.
#[tokio::test]
async fn a_matching_newer_or_unversioned_core_is_kept() {
    for running in [
        Some(HC_PINNED_VERSION.to_owned()),
        Some(format!("v{HC_PINNED_VERSION}")),
        Some("0.2.0".to_owned()),
        Some("1.0.0-rc.1".to_owned()),
        None,
    ] {
        let dir = tempfile::tempdir().unwrap();
        let core = FakeCore::start_with_version(vec![], running.clone()).await;
        let hc = fake_restarting_hc(dir.path(), Some(HC_PINNED_VERSION));
        let terminals = TerminalService::new(config_with_hc(&core, hc));
        terminals.list("thr_1").await.unwrap();
        assert_eq!(hc_calls(dir.path()), Vec::<String>::new(), "{running:?}");
        assert_eq!(core.hellos(), vec![running.clone()]);
    }
}

/// A restart that fails, or that leaves an older core answering (another older `hc` won the
/// start), is tried once per host start: later connections keep the core and report it.
#[tokio::test]
async fn a_failed_restart_is_tried_once_per_host_start() {
    for next_version in [None, Some("0.1.21")] {
        let dir = tempfile::tempdir().unwrap();
        let core = FakeCore::start_with_version(vec![], Some("0.1.21".to_owned())).await;
        core.set_version_file(dir.path().join("version"));
        let hc = fake_restarting_hc(dir.path(), next_version);
        let terminals = TerminalService::new(config_with_hc(&core, hc));

        terminals.list("thr_1").await.unwrap();
        for _ in 0..3 {
            core.drop_clients();
            until_disconnected(&terminals).await;
            terminals.list("thr_1").await.unwrap();
        }

        assert_eq!(
            hc_calls(dir.path()),
            vec!["server restart"],
            "{next_version:?}"
        );
        // The first connection, the one after the restart attempt, and three reconnects.
        assert_eq!(core.hellos().len(), 5, "{next_version:?}");
        let diag = terminals.daemon_diagnostics();
        assert!(diag.connected);
        assert!(diag.stale, "{next_version:?}: {diag:?}");
    }
}

/// Real herdr-core, an app update: `GOAT2_HC_SMOKE_BIN=<this release's hc>
/// GOAT2_HC_SMOKE_OLD_BIN=<an older release's hc> cargo test -p goat2-host-terminal --lib
/// terminal::tests::real_hc_older -- --ignored`. An isolated core (private state, config and
/// socket) started from the older `hc` is kept while a terminal runs in it and moves to this
/// release's `hc` at the next host start once none does.
#[tokio::test]
#[ignore = "needs herdr-core binaries in GOAT2_HC_SMOKE_BIN and GOAT2_HC_SMOKE_OLD_BIN"]
async fn real_hc_older_core_moves_to_this_hosts_hc_once_no_terminal_runs() {
    let hc = PathBuf::from(std::env::var("GOAT2_HC_SMOKE_BIN").expect("GOAT2_HC_SMOKE_BIN"));
    let old =
        PathBuf::from(std::env::var("GOAT2_HC_SMOKE_OLD_BIN").expect("GOAT2_HC_SMOKE_OLD_BIN"));
    let root = tempfile::Builder::new()
        .prefix("hco")
        .tempdir_in("/tmp")
        .unwrap();
    let socket = root.path().join("c.sock");
    let session_env = format!(
        "XDG_STATE_HOME='{}' XDG_CONFIG_HOME='{}' HC_SOCKET='{}' HC_SESSION=s",
        root.path().join("state").display(),
        root.path().join("config").display(),
        socket.display()
    );
    // The host runs this `hc` in the isolated session.
    let wrapper = root.path().join("hc");
    write_test_script(
        &wrapper,
        &format!(
            "#!/bin/sh\nexec env {session_env} '{}' \"$@\"\n",
            hc.display()
        ),
    );
    let run = |program: &PathBuf, args: &[&str]| {
        let out = std::process::Command::new(program)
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
    let status = |program: &PathBuf| -> serde_json::Value {
        serde_json::from_str(&run(program, &["server", "status", "--json"])).unwrap()
    };
    /// Stops the isolated core however the test ends (the core outlives a panicking test).
    struct StopCore<'a>(&'a dyn Fn(&[&str]));
    impl Drop for StopCore<'_> {
        fn drop(&mut self) {
            (self.0)(&["server", "stop"]);
        }
    }
    let stop = |args: &[&str]| {
        let _ = std::process::Command::new(&hc)
            .args(args)
            .env("XDG_STATE_HOME", root.path().join("state"))
            .env("XDG_CONFIG_HOME", root.path().join("config"))
            .env("HC_SOCKET", &socket)
            .env("HC_SESSION", "s")
            .output();
    };
    run(&old, &["server", "start"]);
    let _stop = StopCore(&stop);
    let old_version = status(&old)["version"].as_str().unwrap().to_owned();
    assert_ne!(
        old_version, HC_PINNED_VERSION,
        "GOAT2_HC_SMOKE_OLD_BIN must be older"
    );
    let config = TerminalConfig {
        data_dir: PathBuf::from(DATA),
        socket: socket.clone(),
        hc_program: Some(wrapper),
        history_lines: 5_000,
        history_bytes: 1 << 20,
    };

    // A person's own terminal runs in the older core: the host keeps the core.
    run(&old, &["run", "--bg", "--name", "jun-own", "sh"]);
    let terminals = TerminalService::new(config.clone());
    terminals.list("thr_1").await.unwrap();
    assert!(terminals.daemon_diagnostics().stale);
    assert_eq!(status(&old)["version"], old_version.as_str());
    drop(terminals);

    // Once it ended, the next host start moves the core to this release's hc.
    run(&old, &["kill", "jun-own"]);
    let terminals = TerminalService::new(config);
    terminals.list("thr_1").await.unwrap();
    let diag = terminals.daemon_diagnostics();
    assert!(!diag.stale, "{diag:?}");
    assert_eq!(diag.running_version.as_deref(), Some(HC_PINNED_VERSION));
    let now = status(&hc);
    assert_eq!(now["version"], HC_PINNED_VERSION, "{now}");
    assert_eq!(now["live"], 0, "{now}");
    drop(terminals);
}

/// A core that answers `hello` but never answers the terminal count keeps its connection usable:
/// the count gives up, the core is kept, and later connections do not ask again.
#[tokio::test]
async fn an_older_core_that_hangs_on_the_count_is_kept_and_asked_once() {
    let dir = tempfile::tempdir().unwrap();
    let core = FakeCore::start_with_version(vec![], Some("0.1.21".to_owned())).await;
    core.set_version_file(dir.path().join("version"));
    core.hang_status();
    let hc = fake_restarting_hc(dir.path(), Some(HC_PINNED_VERSION));
    let terminals = TerminalService::new(config_with_hc(&core, hc));

    let started = std::time::Instant::now();
    tokio::time::timeout(Duration::from_secs(10), terminals.list("thr_1"))
        .await
        .expect("a hung count must not hold the connection")
        .unwrap();
    assert!(started.elapsed() < Duration::from_secs(10));
    core.drop_clients();
    until_disconnected(&terminals).await;
    terminals.list("thr_1").await.unwrap();

    assert_eq!(hc_calls(dir.path()), Vec::<String>::new());
    assert_eq!(core.log().iter().filter(|l| *l == "status").count(), 1);
    assert!(terminals.daemon_diagnostics().stale);
}

/// A status without usable counts (no `live`, holders without a count) is never read as zero.
#[tokio::test]
async fn an_older_core_whose_count_is_malformed_is_kept() {
    for status in [
        json!({"holders": []}),
        json!({"live": 0}),
        json!({"live": 0, "holders": [{"pid": 7}]}),
        json!({"live": 0, "holders": [{"terminals": "1"}]}),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let core = FakeCore::start_with_version(vec![], Some("0.1.21".to_owned())).await;
        core.set_version_file(dir.path().join("version"));
        core.status_result(status.clone());
        let hc = fake_restarting_hc(dir.path(), Some(HC_PINNED_VERSION));
        let terminals = TerminalService::new(config_with_hc(&core, hc));
        terminals.list("thr_1").await.unwrap();
        assert_eq!(hc_calls(dir.path()), Vec::<String>::new(), "{status}");
        assert!(terminals.daemon_diagnostics().stale, "{status}");
    }
    // Terminals a holder keeps count as running.
    let dir = tempfile::tempdir().unwrap();
    let core = FakeCore::start_with_version(vec![], Some("0.1.21".to_owned())).await;
    core.status_result(json!({"live": 0, "holders": [{"pid": 7, "terminals": 1}]}));
    let hc = fake_restarting_hc(dir.path(), Some(HC_PINNED_VERSION));
    let terminals = TerminalService::new(config_with_hc(&core, hc));
    terminals.list("thr_1").await.unwrap();
    assert_eq!(hc_calls(dir.path()), Vec::<String>::new());
}

/// The close and reap paths never start a core, so they never restart one either: an idle older
/// core they connected to is checked by the next caller that may start a core, on the same cached
/// connection, once.
#[tokio::test]
async fn paths_that_never_start_a_core_never_restart_one() {
    let dir = tempfile::tempdir().unwrap();
    let core = FakeCore::start_with_version(vec![], Some("0.1.21".to_owned())).await;
    core.set_version_file(dir.path().join("version"));
    let hc = fake_restarting_hc(dir.path(), Some(HC_PINNED_VERSION));
    let terminals = TerminalService::new(config_with_hc(&core, hc));

    terminals
        .terminals_under_path(std::path::Path::new("/work"))
        .await
        .unwrap();
    terminals.close_thread("thr_1").await.unwrap();
    assert_eq!(hc_calls(dir.path()), Vec::<String>::new());
    assert!(!core.log().iter().any(|l| l == "status"));
    assert!(terminals.daemon_diagnostics().stale);

    terminals.list("thr_1").await.unwrap();
    assert_eq!(hc_calls(dir.path()), vec!["server restart"]);
    assert!(!terminals.daemon_diagnostics().stale);
    terminals.list("thr_1").await.unwrap();
    terminals.close_thread("thr_1").await.unwrap();
    assert_eq!(hc_calls(dir.path()), vec!["server restart"]);
    assert_eq!(
        core.hellos(),
        vec![
            Some("0.1.21".to_owned()),
            Some(HC_PINNED_VERSION.to_owned())
        ]
    );

    // A terminal running in the older core keeps it on that check too, and the check is not
    // repeated on the same connection.
    let dir = tempfile::tempdir().unwrap();
    let theirs = fake_core::record("t1", json!({}), "live");
    let core = FakeCore::start_with_version(vec![theirs], Some("0.1.21".to_owned())).await;
    core.set_version_file(dir.path().join("version"));
    let hc = fake_restarting_hc(dir.path(), Some(HC_PINNED_VERSION));
    let terminals = TerminalService::new(config_with_hc(&core, hc));
    terminals.close_thread("thr_1").await.unwrap();
    terminals.list("thr_1").await.unwrap();
    terminals.list("thr_1").await.unwrap();
    assert_eq!(hc_calls(dir.path()), Vec::<String>::new());
    assert_eq!(core.log().iter().filter(|l| *l == "status").count(), 1);
    assert_eq!(core.hellos().len(), 1);
    assert!(terminals.daemon_diagnostics().stale);
}

/// #4756: an update replaced the `hc` file the core runs from, so it refuses every new holder
/// ("holder build .. is not current for core build .."). The open restarts the core onto this
/// host's hc (herdr-core's own hand-over) and runs once more; whatever runs in the core (here a
/// person's own terminal) keeps running.
#[tokio::test]
async fn an_open_refused_for_a_replaced_hc_restarts_the_core_and_runs_again() {
    for preload in [vec![], vec![fake_core::record("t1", json!({}), "live")]] {
        let dir = tempfile::tempdir().unwrap();
        let core = FakeCore::start_with_version(preload, Some(HC_PINNED_VERSION.to_owned())).await;
        core.refuse_holders_until(dir.path().join("version"));
        let hc = fake_restarting_hc(dir.path(), Some(HC_PINNED_VERSION));
        let terminals = TerminalService::new(config_with_hc(&core, hc));

        let info = terminals
            .open("thr_1", "/work", vec![], 80, 24)
            .await
            .unwrap();
        assert_eq!(info.thread_id, "thr_1");
        assert_eq!(hc_calls(dir.path()), vec!["server restart"]);
        let log = core.log();
        let refused = log.iter().filter(|l| *l == "run refused: holder build");
        assert_eq!(refused.count(), 1, "{log:?}");
        assert!(
            log.iter().any(|l| l == &format!("run {}", info.address)),
            "{log:?}"
        );
        assert!(!log.iter().any(|l| l.starts_with("kill")), "{log:?}");
        assert_eq!(
            core.hellos().len(),
            2,
            "one connection before the restart, one after"
        );
        assert!(terminals.daemon_diagnostics().connected);
    }
}

/// A restart that does not help leaves the core's refusal (with hc's hint), and a refused open
/// inside the window does not restart again; after the window (a later update) it does.
#[tokio::test]
async fn a_refused_holder_restarts_the_core_at_most_once_per_window() {
    let dir = tempfile::tempdir().unwrap();
    let core = FakeCore::start_with_version(vec![], Some(HC_PINNED_VERSION.to_owned())).await;
    // The fake restart writes <dir>/version; the core keeps refusing until <dir>/never exists.
    core.refuse_holders_until(dir.path().join("never"));
    let hc = fake_restarting_hc(dir.path(), Some(HC_PINNED_VERSION));
    let mut terminals = TerminalService::new(config_with_hc(&core, hc.clone()));
    terminals.set_holder_restart_window(Duration::from_secs(3600));

    for _ in 0..2 {
        let error = terminals
            .open("thr_1", "/work", vec![], 80, 24)
            .await
            .unwrap_err();
        assert!(
            error.to_string().contains("is not current for core build"),
            "{error}"
        );
    }
    assert_eq!(hc_calls(dir.path()), vec!["server restart"]);
    let refused = core
        .log()
        .into_iter()
        .filter(|l| l == "run refused: holder build");
    assert_eq!(refused.count(), 3, "first open twice, second once");

    let mut terminals = TerminalService::new(config_with_hc(&core, hc));
    terminals.set_holder_restart_window(Duration::ZERO);
    for _ in 0..2 {
        terminals
            .open("thr_1", "/work", vec![], 80, 24)
            .await
            .unwrap_err();
    }
    assert_eq!(
        hc_calls(dir.path()).len(),
        3,
        "a restart per open once the window passed"
    );
}

/// Two opens refused at once restart the core once; both run again and succeed.
#[tokio::test]
async fn concurrent_refused_opens_restart_the_core_once() {
    let dir = tempfile::tempdir().unwrap();
    let core = FakeCore::start_with_version(vec![], Some(HC_PINNED_VERSION.to_owned())).await;
    core.refuse_holders_until(dir.path().join("version"));
    let hc = fake_restarting_hc(dir.path(), Some(HC_PINNED_VERSION));
    let terminals = TerminalService::new(config_with_hc(&core, hc));
    // Both opens share the first connection.
    terminals.list("thr_1").await.unwrap();

    let (a, b) = tokio::join!(
        terminals.open("thr_1", "/work", vec![], 80, 24),
        terminals.open("thr_2", "/work", vec![], 80, 24),
    );
    let (a, b) = (a.unwrap(), b.unwrap());
    assert_ne!(a.address, b.address);
    assert_eq!(hc_calls(dir.path()), vec!["server restart"]);
    let refused = core
        .log()
        .into_iter()
        .filter(|l| l == "run refused: holder build");
    assert_eq!(
        refused.count(),
        2,
        "both opens were refused before the restart"
    );
}

/// A session's terminal hand-off refused the same way launches on the restarted core through a
/// relay bound for that attempt.
#[cfg(unix)]
#[tokio::test]
async fn a_refused_tui_open_launches_after_the_restart() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    std::fs::create_dir_all(data.join("threads").join("thr_1")).unwrap();
    let core = FakeCore::start_with_version(vec![], Some(HC_PINNED_VERSION.to_owned())).await;
    core.refuse_holders_until(dir.path().join("version"));
    let hc = fake_restarting_hc(dir.path(), Some(HC_PINNED_VERSION));
    let terminals = TerminalService::new(TerminalConfig {
        data_dir: data,
        ..config_with_hc(&core, hc)
    });

    let launch = crate::engine::TerminalLaunch {
        program: PathBuf::from("/bin/codex"),
        args: vec!["resume".into(), "s1".into()],
        env: Default::default(),
        display_args: vec!["resume".into(), "s1".into()],
    };
    let info = terminals
        .open_tui("thr_1", "/work", (80, 24), launch)
        .await
        .unwrap();
    assert_eq!(info.thread_id, "thr_1");
    assert_eq!(hc_calls(dir.path()), vec!["server restart"]);
    let runs = core.tui_runs();
    assert_eq!(runs.len(), 1);
    assert_eq!(
        runs[0].args,
        vec![std::ffi::OsString::from("resume"), "s1".into()]
    );
}

/// After an update the host's first contact restarts an idle core that started before this host
/// and has no current holder (the next open would start one from the replaced file), also when a
/// close connected first. A current holder, a running terminal, a newer core, a core younger
/// than this host, or a status that does not say keeps the core.
#[tokio::test]
async fn an_idle_core_from_before_this_host_without_a_holder_moves_to_this_hosts_hc() {
    let old = json!({"live": 0, "holders": [], "holder": null, "uptime_ms": 3_600_000u64});
    for close_first in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let core = FakeCore::start_with_version(vec![], Some(HC_PINNED_VERSION.to_owned())).await;
        core.status_result(old.clone());
        let hc = fake_restarting_hc(dir.path(), Some(HC_PINNED_VERSION));
        let terminals = TerminalService::new(config_with_hc(&core, hc));
        if close_first {
            terminals.close_thread("thr_1").await.unwrap();
            assert_eq!(hc_calls(dir.path()), Vec::<String>::new());
        }
        terminals.list("thr_1").await.unwrap();
        // Once per host start: a reconnect does not restart again.
        core.drop_clients();
        until_disconnected(&terminals).await;
        terminals.list("thr_1").await.unwrap();
        assert_eq!(
            hc_calls(dir.path()),
            vec!["server restart"],
            "{close_first}"
        );
    }

    let holder = json!({"current": true, "pid": 7, "terminals": 0});
    for (version, status) in [
        (
            HC_PINNED_VERSION,
            json!({"live": 0, "holders": [holder], "holder": holder, "uptime_ms": 3_600_000u64}),
        ),
        (
            HC_PINNED_VERSION,
            json!({"live": 1, "holders": [], "holder": null, "uptime_ms": 3_600_000u64}),
        ),
        ("0.2.0", old.clone()),
        (
            HC_PINNED_VERSION,
            json!({"live": 0, "holders": [], "holder": null, "uptime_ms": 0}),
        ),
        (
            HC_PINNED_VERSION,
            json!({"live": 0, "holders": [], "holder": null}),
        ),
        (
            HC_PINNED_VERSION,
            json!({"live": 0, "holders": [], "uptime_ms": 3_600_000u64}),
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let core = FakeCore::start_with_version(vec![], Some(version.to_owned())).await;
        core.status_result(status.clone());
        let hc = fake_restarting_hc(dir.path(), Some(HC_PINNED_VERSION));
        let terminals = TerminalService::new(config_with_hc(&core, hc));
        terminals.list("thr_1").await.unwrap();
        assert_eq!(
            hc_calls(dir.path()),
            Vec::<String>::new(),
            "{version} {status}"
        );
    }
}

/// Real herdr-core, #4756 on Linux: `GOAT2_HC_SMOKE_BIN=<hc> cargo test -p goat2-host-terminal --lib
/// terminal::tests::real_hc_replaced -- --ignored` (needs `objcopy`). Linux names a
/// build by its ELF build id; without one hc uses the file identity, as on macOS and Windows. An
/// isolated core starts from such a copy, an update replaces the file, and the host's first open
/// (refused by hc) restarts the core and opens the terminal.
#[cfg(target_os = "linux")]
#[tokio::test]
#[ignore = "needs a herdr-core binary in GOAT2_HC_SMOKE_BIN and objcopy"]
async fn real_hc_replaced_file_open_restarts_the_core_and_opens() {
    let hc = PathBuf::from(std::env::var("GOAT2_HC_SMOKE_BIN").expect("GOAT2_HC_SMOKE_BIN"));
    let root = tempfile::Builder::new()
        .prefix("hcr")
        .tempdir_in("/tmp")
        .unwrap();
    let socket = root.path().join("c.sock");
    let plain = root.path().join("hc.nobid");
    let status = std::process::Command::new("objcopy")
        .args(["--remove-section", ".note.gnu.build-id"])
        .arg(&hc)
        .arg(&plain)
        .status()
        .expect("objcopy");
    assert!(status.success());
    std::fs::create_dir_all(root.path().join("bin")).unwrap();
    let bin = root.path().join("bin").join("hc");
    let install = || {
        let staged = root.path().join("bin").join(".hc.new");
        std::fs::copy(&plain, &staged).unwrap();
        std::fs::rename(&staged, &bin).unwrap();
    };
    install();
    let session_env = format!(
        "XDG_STATE_HOME='{}' XDG_CONFIG_HOME='{}' HC_SOCKET='{}' HC_SESSION=s",
        root.path().join("state").display(),
        root.path().join("config").display(),
        socket.display()
    );
    let wrapper = root.path().join("hc");
    write_test_script(
        &wrapper,
        &format!(
            "#!/bin/sh\nexec env {session_env} '{}' \"$@\"\n",
            bin.display()
        ),
    );
    let run = |args: &[&str]| {
        std::process::Command::new(&bin)
            .args(args)
            .current_dir("/tmp")
            .env("XDG_STATE_HOME", root.path().join("state"))
            .env("XDG_CONFIG_HOME", root.path().join("config"))
            .env("HC_SOCKET", &socket)
            .env("HC_SESSION", "s")
            .output()
            .unwrap()
    };
    struct StopCore<'a>(&'a dyn Fn(&[&str]) -> std::process::Output);
    impl Drop for StopCore<'_> {
        fn drop(&mut self) {
            (self.0)(&["server", "stop"]);
        }
    }
    assert!(run(&["server", "start"]).status.success());
    let _stop = StopCore(&run);
    // The update: a new file (inode, mtime) where the core's hc was.
    std::thread::sleep(Duration::from_millis(1_100));
    install();
    let refused = run(&["run", "--bg", "true"]);
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&refused.stdout),
        String::from_utf8_lossy(&refused.stderr)
    );
    assert!(
        said.contains("is not current for core build"),
        "the reproduction ({}): {said}",
        refused.status
    );

    let terminals = TerminalService::new(TerminalConfig {
        data_dir: PathBuf::from(DATA),
        socket: socket.clone(),
        hc_program: Some(wrapper),
        history_lines: 5_000,
        history_bytes: 1 << 20,
    });
    let info = terminals
        .open("thr_1", "/tmp", vec![], 80, 24)
        .await
        .unwrap();
    assert!(info.live, "{info:?}");
    let status: serde_json::Value =
        serde_json::from_slice(&run(&["server", "status", "--json"]).stdout).unwrap();
    assert_eq!(status["holder"]["current"], true, "{status}");
    terminals.close(&info.address).await.unwrap();
}

/// An open cancelled while `hc server restart` runs does not use up the restart window: the next
/// refused open restarts again and succeeds.
#[tokio::test]
async fn a_cancelled_recovery_leaves_the_restart_window_open() {
    let dir = tempfile::tempdir().unwrap();
    let core = FakeCore::start_with_version(vec![], Some(HC_PINNED_VERSION.to_owned())).await;
    core.refuse_holders_until(dir.path().join("version"));
    let (calls, slow, started) = (
        dir.path().join("calls"),
        dir.path().join("slow"),
        dir.path().join("started"),
    );
    let hc = dir.path().join("hc");
    write_test_script(
        &hc,
        &format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{calls}'\nif [ ! -e '{slow}' ]; then\n  : > '{slow}'\n  : > '{started}'\n  exec sleep 30\nfi\nprintf '%s' '{HC_PINNED_VERSION}' > '{version}'\n",
            calls = calls.display(),
            slow = slow.display(),
            started = started.display(),
            version = dir.path().join("version").display(),
        ),
    );
    let mut terminals = TerminalService::new(config_with_hc(&core, hc));
    terminals.set_holder_restart_window(Duration::from_secs(3600));

    let mut open = Box::pin(terminals.open("thr_1", "/work", vec![], 80, 24));
    // Cancel only once the restart is running (bounded wait for the fake hc to prove it started).
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        tokio::select! {
            result = &mut open => panic!("the open ended before the restart ran: {result:?}"),
            () = tokio::time::sleep(Duration::from_millis(20)) => {}
        }
        if started.exists() {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the restart never started"
        );
    }
    drop(open);

    let info = terminals
        .open("thr_1", "/work", vec![], 80, 24)
        .await
        .unwrap();
    assert_eq!(info.thread_id, "thr_1");
    assert_eq!(
        hc_calls(dir.path()),
        vec!["server restart", "server restart"]
    );
}

/// #4766: a core kept because a terminal ran in it is moved to this host's `hc` once none runs
/// (it was never looked at again for the host's lifetime), and not before.
#[tokio::test]
async fn a_core_kept_for_a_running_terminal_moves_once_none_runs() {
    let dir = tempfile::tempdir().unwrap();
    let theirs = fake_core::record("t1", json!({}), "live");
    let core = FakeCore::start_with_version(vec![theirs], Some("0.1.21".to_owned())).await;
    core.set_version_file(dir.path().join("version"));
    let hc = fake_restarting_hc(dir.path(), Some(HC_PINNED_VERSION));
    let mut terminals = TerminalService::new(config_with_hc(&core, hc));
    terminals.set_adoption_recheck(Duration::ZERO);

    terminals.list("thr_1").await.unwrap();
    terminals.list("thr_1").await.unwrap();
    assert_eq!(hc_calls(dir.path()), Vec::<String>::new());

    core.finish("t1", "exited", Some(0));
    terminals.list("thr_1").await.unwrap();
    assert_eq!(hc_calls(dir.path()), vec!["server restart"]);
    assert_eq!(
        core.hellos().last().cloned().flatten().as_deref(),
        Some(HC_PINNED_VERSION)
    );
    // Moved once: later callers do not restart again.
    terminals.list("thr_1").await.unwrap();
    assert_eq!(hc_calls(dir.path()), vec!["server restart"]);
}

/// #4766: the host refreshes `<data>/bin/hc` right before `hc server restart`; when the restart
/// fails and the old core still answers, the old file comes back (same inode), so that core keeps
/// starting holders of its own build. A restart that works keeps the new file and drops the old.
#[cfg(unix)]
#[tokio::test]
async fn a_failed_restart_puts_the_running_cores_hc_back() {
    use std::os::unix::fs::MetadataExt;
    // A status without `uptime_ms` cannot say the core is new: the old file comes back too.
    for (works, uptime) in [
        (false, Some(3_600_000u64)),
        (false, None),
        (true, Some(3_600_000)),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        std::fs::create_dir_all(data.join("bin")).unwrap();
        let stable = std::fs::canonicalize(&data).unwrap().join("bin").join("hc");
        std::fs::write(&stable, b"the running core's hc").unwrap();
        let inode = std::fs::metadata(&stable).unwrap().ino();
        let core = FakeCore::start_with_version(vec![], Some("0.1.21".to_owned())).await;
        core.set_version_file(dir.path().join("version"));
        let mut status = json!({"live": 0, "holders": [], "holder": null});
        if let Some(uptime) = uptime {
            status["uptime_ms"] = json!(uptime);
        }
        core.status_result(status);
        let hc = fake_restarting_hc(dir.path(), works.then_some(HC_PINNED_VERSION));
        let mut terminals = TerminalService::new(TerminalConfig {
            data_dir: data.clone(),
            ..config_with_hc(&core, hc.clone())
        });
        terminals.set_stable_hc(true);

        terminals.list("thr_1").await.unwrap();
        assert_eq!(hc_calls(dir.path()), vec!["server restart"], "{works}");
        if works {
            assert_eq!(std::fs::read(&stable).unwrap(), std::fs::read(&hc).unwrap());
        } else {
            assert_eq!(std::fs::read(&stable).unwrap(), b"the running core's hc");
            assert_eq!(std::fs::metadata(&stable).unwrap().ino(), inode);
        }
        assert!(!stable.with_file_name(".hc.prev").exists(), "{works}");
    }
}

// P5-07 (v1 storageCleanup.ts hasTerminal :537-547 @ 905c3e48af9): storage cleanup keeps a folder a
// live terminal works in or below, this host's or not; an ended one or a sibling folder's does not
// count, and no core running means none open (it is never started).
#[tokio::test]
async fn open_terminals_names_live_folders_of_every_owner_without_starting_a_core() {
    let base = tempfile::tempdir().unwrap();
    let wt = base.path().join("wt");
    let sibling = base.path().join("wt-sibling");
    let ended_dir = base.path().join("ended");
    for dir in [&wt.join("nested"), &sibling, &ended_dir] {
        std::fs::create_dir_all(dir).unwrap();
    }
    let mut foreign = record("t1", json!({}), "live");
    foreign["cwd"] = json!(wt.join("nested").display().to_string());
    let mut ended = record("t2", json!({}), "finished");
    ended["cwd"] = json!(ended_dir.display().to_string());
    // A state this build does not know (GOAT 1 keeps `starting` too) counts as open.
    let mut starting = record("t3", json!({}), "starting");
    starting["cwd"] = json!(sibling.join("x").display().to_string());
    let core = FakeCore::start(vec![foreign, ended]).await;
    let terminals = TerminalService::new(config(&core));
    let open = terminals.open_terminals().await;
    assert_eq!(open.reason(&wt).as_deref(), Some("open terminal"));
    assert_eq!(open.reason(&sibling), None);
    assert_eq!(open.reason(&ended_dir), None);

    let core2 = FakeCore::start(vec![starting]).await;
    let open = TerminalService::new(config(&core2)).open_terminals().await;
    assert_eq!(open.reason(&sibling).as_deref(), Some("open terminal"));
    // A list without its terminals is no proof that none is open: every folder is kept.
    core2.list_result(Some(json!({"hidden_finished": 0})));
    let open = TerminalService::new(config(&core2)).open_terminals().await;
    assert_eq!(
        open.reason(&ended_dir).as_deref(),
        Some("open terminals could not be read")
    );

    let none = TerminalService::new(TerminalConfig {
        socket: base.path().join("missing.sock"),
        ..config(&core)
    });
    assert_eq!(none.open_terminals().await.reason(&wt), None);
}

/// Perf-R2: compressible output large enough to suspend (a colored log), sent in frames.
fn emit_log(core: &FakeCore, address: &str, lines: usize, tag: &str) -> usize {
    let mut sent = 0;
    let mut chunk = String::new();
    for i in 0..lines {
        chunk.push_str(&format!(
            "\x1b[2m09:{:02}:{:02}\x1b[0m \x1b[32mINFO\x1b[0m {tag} request {i} -> \x1b[1m200\x1b[0m {}ms\r\n",
            (i / 60) % 60,
            i % 60,
            i % 41
        ));
        if chunk.len() > 16 * 1024 {
            core.emit(address, chunk.as_bytes());
            sent += chunk.len();
            chunk.clear();
        }
    }
    core.emit(address, chunk.as_bytes());
    sent + chunk.len()
}

/// Waits (bounded) until the buffer of `address` reaches `suspended`; how long that took.
async fn until_suspended(
    terminals: &TerminalService,
    address: &str,
    suspended: bool,
    within: Duration,
) -> Duration {
    let started = std::time::Instant::now();
    loop {
        if terminals.history_suspended(address).map(|(s, _)| s) == Some(suspended) {
            return started.elapsed();
        }
        assert!(
            started.elapsed() < within,
            "{address} not suspended={suspended} within {within:?}"
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

/// Reads until the buffer ends with `tail` (output is still arriving through the pump).
async fn until_buffered(terminals: &TerminalService, address: &str, tail: &str) {
    let started = std::time::Instant::now();
    loop {
        let read = terminals.read(address, None, usize::MAX).unwrap();
        if read.read.data.ends_with(tail.as_bytes()) {
            return;
        }
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "{tail:?} never arrived"
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

#[tokio::test]
async fn an_unwatched_terminal_suspends_after_its_idle_time_and_wakes_on_attach_and_output() {
    let core = FakeCore::start(vec![]).await;
    let mut terminals = TerminalService::new(config(&core));
    let idle = Duration::from_millis(400);
    terminals.set_history_suspend(Some(idle), Some(Duration::from_secs(60)));
    let a = terminals
        .open("thr_1", "/work", vec![], 80, 24)
        .await
        .unwrap()
        .address;
    let sub = terminals
        .subscribe(&a, None, 1 << 20, 80, 24)
        .await
        .unwrap();
    emit_log(&core, &a, 3_000, "first");
    until_buffered(
        &terminals,
        &a,
        "first request 2999 -> \x1b[1m200\x1b[0m 6ms\r\n",
    )
    .await;
    let before = terminals.read(&a, None, usize::MAX).unwrap();
    assert!(
        before.read.data.len() > 64 * 1024,
        "{}",
        before.read.data.len()
    );

    // Watched: never suspended, however long it is quiet.
    tokio::time::sleep(idle * 2).await;
    assert_eq!(terminals.history_suspended(&a).map(|(s, _)| s), Some(false));

    // The last viewer leaves: suspended after the idle time (give or take 15%), not before. A
    // lower bound only, so a slow machine cannot fail it.
    drop(sub);
    let left = std::time::Instant::now();
    until_suspended(&terminals, &a, true, Duration::from_secs(5)).await;
    let waited = left.elapsed();
    assert!(waited >= idle.mul_f64(0.8), "{waited:?}");
    let (_, frame) = terminals.history_suspended(&a).unwrap();
    assert!(frame * 4 < before.read.data.len(), "{frame} B frame");

    // Attaching again wakes it with the same bytes and positions.
    let started = std::time::Instant::now();
    let again = terminals
        .subscribe(&a, None, 1 << 20, 80, 24)
        .await
        .unwrap();
    let wake = started.elapsed();
    eprintln!("re-attach wake of {} B: {wake:?}", before.read.data.len());
    assert_eq!(again.read, before);
    assert_eq!(terminals.history_suspended(&a).map(|(s, _)| s), Some(false));
    drop(again);
    until_suspended(&terminals, &a, true, Duration::from_secs(5)).await;

    // New output wakes it, lands after what it had, and the unwatched terminal suspends again.
    let second = emit_log(&core, &a, 10, "second");
    until_buffered(
        &terminals,
        &a,
        "second request 9 -> \x1b[1m200\x1b[0m 9ms\r\n",
    )
    .await;
    let after = terminals.read(&a, None, usize::MAX).unwrap();
    assert!(after.read.data.starts_with(&before.read.data));
    assert_eq!(after.read.data.len(), before.read.data.len() + second);
    assert_eq!(after.read.position, before.read.position + second as u64);
    assert!(!after.read.gap);
    until_suspended(&terminals, &a, true, Duration::from_secs(5)).await;
    assert_eq!(terminals.read(&a, None, usize::MAX).unwrap(), after);
}

#[tokio::test]
async fn an_ended_terminal_suspends_five_seconds_after_it_ended_even_while_watched() {
    use goat2_contracts::limits::{
        TERMINAL_HISTORY_EXITED_SUSPEND_SECS, TERMINAL_HISTORY_IDLE_SUSPEND_SECS,
    };
    let core = FakeCore::start(vec![]).await;
    let mut terminals = TerminalService::new(config(&core));
    // The shipped defaults.
    terminals.set_history_suspend(
        Some(Duration::from_secs(TERMINAL_HISTORY_IDLE_SUSPEND_SECS)),
        Some(Duration::from_secs(TERMINAL_HISTORY_EXITED_SUSPEND_SECS)),
    );
    let a = terminals
        .open("thr_1", "/work", vec![], 80, 24)
        .await
        .unwrap()
        .address;
    let mut sub = terminals
        .subscribe(&a, None, 1 << 20, 80, 24)
        .await
        .unwrap();
    emit_log(&core, &a, 2_000, "run");
    until_buffered(
        &terminals,
        &a,
        "run request 1999 -> \x1b[1m200\x1b[0m 31ms\r\n",
    )
    .await;
    let before = terminals.read(&a, None, usize::MAX).unwrap();
    // The end comes after this instant, so the time it took is a lower bound however late the
    // test observes it.
    let before_end = std::time::Instant::now();
    core.finish(&a, "exited", Some(0));
    core.close_streams(&a, json!({"reason": "exited", "exit_code": 0}));
    assert_eq!(until_exited(&mut sub.events).await["reason"], "exited");

    until_suspended(&terminals, &a, true, Duration::from_secs(10)).await;
    let waited = before_end.elapsed();
    eprintln!("ended terminal suspended after {waited:?}");
    // 5 s less the 15% jitter at most.
    assert!(waited >= Duration::from_millis(4_250), "{waited:?}");

    // Its last output stays readable, byte for byte.
    let late = terminals.read(&a, None, usize::MAX).unwrap();
    assert_eq!(late.read.data, before.read.data);
    assert_eq!(late.read.position, before.read.position);
}

#[tokio::test]
async fn idle_terminals_take_turns_with_a_pause_between_compressions() {
    let core = FakeCore::start(vec![]).await;
    let mut terminals = TerminalService::new(config(&core));
    terminals.set_history_suspend(Some(Duration::from_millis(150)), None);
    let mut addresses = Vec::new();
    for i in 0..4 {
        let a = terminals
            .open(&format!("thr_{i}"), "/work", vec![], 80, 24)
            .await
            .unwrap()
            .address;
        // Attached and unwatched: the subscription ends at once.
        drop(terminals.subscribe(&a, None, 64, 80, 24).await.unwrap());
        addresses.push(a);
    }
    for a in &addresses {
        emit_log(&core, a, 3_000, a);
    }
    for a in &addresses {
        until_suspended(&terminals, a, true, Duration::from_secs(10)).await;
    }
    // Each compression records its end after it installed the frame: wait for all four.
    let started = std::time::Instant::now();
    let finished = loop {
        let finished = terminals.suspensions_finished();
        if finished.len() >= 4 {
            break finished;
        }
        assert!(started.elapsed() < Duration::from_secs(10), "{finished:?}");
        tokio::time::sleep(Duration::from_millis(5)).await;
    };
    assert_eq!(finished.len(), 4, "{finished:?}");
    for pair in finished.windows(2) {
        let gap = pair[1] - pair[0];
        assert!(
            gap >= Duration::from_millis(25),
            "{gap:?} between compressions"
        );
    }
}

#[tokio::test]
async fn an_unwatched_terminal_that_ends_suspends_on_its_ended_time_not_its_idle_time() {
    let core = FakeCore::start(vec![]).await;
    let mut terminals = TerminalService::new(config(&core));
    terminals.set_history_suspend(
        Some(Duration::from_secs(60)),
        Some(Duration::from_millis(200)),
    );
    let a = terminals
        .open("thr_1", "/work", vec![], 80, 24)
        .await
        .unwrap()
        .address;
    let sub = terminals
        .subscribe(&a, None, 1 << 20, 80, 24)
        .await
        .unwrap();
    emit_log(&core, &a, 2_000, "run");
    until_buffered(
        &terminals,
        &a,
        "run request 1999 -> \x1b[1m200\x1b[0m 31ms\r\n",
    )
    .await;
    // Unwatched: its timer is armed for the 60 s idle time.
    drop(sub);
    tokio::time::sleep(Duration::from_millis(50)).await;
    core.finish(&a, "exited", Some(0));
    core.close_streams(&a, json!({"reason": "exited", "exit_code": 0}));
    until_suspended(&terminals, &a, true, Duration::from_secs(5)).await;
}

#[tokio::test]
async fn a_viewer_that_arrives_during_a_compression_keeps_the_buffer_resident() {
    let core = FakeCore::start(vec![]).await;
    let mut terminals = TerminalService::new(config(&core));
    terminals.set_history_suspend(Some(Duration::from_millis(150)), None);
    let a = terminals
        .open("thr_1", "/work", vec![], 80, 24)
        .await
        .unwrap()
        .address;
    let sub = terminals
        .subscribe(&a, None, 1 << 20, 80, 24)
        .await
        .unwrap();
    emit_log(&core, &a, 2_000, "run");
    until_buffered(
        &terminals,
        &a,
        "run request 1999 -> \x1b[1m200\x1b[0m 31ms\r\n",
    )
    .await;
    let (compressing, release) = terminals.hold_next_compression();
    drop(sub);
    tokio::time::timeout(Duration::from_secs(5), compressing)
        .await
        .expect("compression within 5 s")
        .unwrap();
    // Someone opens the terminal after the copy was taken and before the frame is installed.
    let watcher = terminals
        .subscribe(&a, None, 1 << 20, 80, 24)
        .await
        .unwrap();
    release.send(()).unwrap();
    let started = std::time::Instant::now();
    while terminals.suspensions_finished().is_empty() {
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "compression never finished"
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(terminals.history_suspended(&a).map(|(s, _)| s), Some(false));
    // Once it is unwatched again it suspends as usual.
    drop(watcher);
    until_suspended(&terminals, &a, true, Duration::from_secs(5)).await;
}
