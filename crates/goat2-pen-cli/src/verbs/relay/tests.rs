//! The `relay` verbs on scratch homes: Go's texts and exit codes offline (`relaycmd_test.go`), unchanged bytes on a
//! refused or no-op edit, `download`, the online path through op `relays` on an in-process Rust daemon, and a Go
//! daemon refused with nothing changed.

use std::path::Path;
use std::sync::Arc;

use goat2_pen_node::links::{LinkOptions, LinksLane};
use goat2_pen_node::runtime::{Daemon, Options, StopReason};
use goat2_pen_proto::mesh::record;
use goat2_pen_proto::wire::ChannelTag;
use goat2_pen_store::Home;
use goat2_pen_store::config::Config;
use goat2_pen_store::mesh_file::MeshFile;

use super::{Io, dispatch};

struct Scratch {
    _dir: tempfile::TempDir,
    home: Home,
}

fn scratch(ch: ChannelTag, relays: &[&str]) -> Scratch {
    let dir = tempfile::Builder::new()
        .prefix("p2c-cli-")
        .tempdir_in("/tmp")
        .unwrap();
    let home = Home::open_dir_with(ch, &dir.path().join("pen"), Some(dir.path())).unwrap();
    let (id, _) = home.ensure_identity().unwrap();
    let mut c = Config {
        name: "node-a".into(),
        ..Config::default()
    };
    c.set_relays(&relays.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>());
    home.save_config(&c).unwrap();
    MeshFile::found(
        &home,
        record::EPOCH_SHARED,
        &id,
        "node-a",
        1_700_000_000_000,
    )
    .unwrap();
    Scratch { _dir: dir, home }
}

/// Runs `relay <args>`: exit code, stdout, stderr.
fn relay(s: &Scratch, args: &[&str]) -> (i32, String, String) {
    let home = s.home.clone();
    let open = move || Ok(home.clone());
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let args: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
    let code = dispatch(
        &args,
        &mut Io {
            channel: s.home.channel(),
            open: &open,
            out: &mut out,
            err: &mut err,
        },
    );
    (
        code,
        String::from_utf8(out).unwrap(),
        String::from_utf8(err).unwrap(),
    )
}

fn config_bytes(s: &Scratch) -> Vec<u8> {
    std::fs::read(s.home.path("config.json")).unwrap()
}

const A: &str = "https://a.example";
const B: &str = "https://b.example";

#[test]
fn offline_edits_print_and_save_as_go_does() {
    let s = scratch(ChannelTag::Release, &[A]);
    assert_eq!(
        relay(&s, &[]),
        (
            2,
            String::new(),
            "usage: goat2-pen relay serve|add|rm|ls|download|check\n".into()
        )
    );
    assert_eq!(
        relay(&s, &["add"]),
        (
            2,
            String::new(),
            "usage: goat2-pen relay add [--standby] <url>\n".into()
        )
    );
    assert_eq!(
        relay(&s, &["rm", A, B]),
        (2, String::new(), "usage: goat2-pen relay rm <url>\n".into())
    );
    assert_eq!(
        relay(&s, &["nope"]),
        (
            2,
            String::new(),
            "goat2-pen relay: unknown command \"nope\"\n".into()
        )
    );
    assert_eq!(
        relay(&s, &["add", "https://b.example//"]),
        (0, format!("{A}\n{B}\n"), String::new())
    );
    assert_eq!(s.home.load_config().unwrap().relay_list(), vec![A, B]);
    // no-op and refused edits leave the file's bytes as they were
    let before = config_bytes(&s);
    assert_eq!(
        relay(&s, &["add", B]),
        (0, format!("{B} is already a relay\n"), String::new())
    );
    assert_eq!(
        relay(&s, &["add", "http://c.example"]),
        (
            1,
            String::new(),
            "pen: relay \"http://c.example\": plain http only for loopback hosts\n".into()
        )
    );
    assert_eq!(
        relay(&s, &["add", "wss://A.example"]),
        (
            1,
            String::new(),
            "pen: duplicate relay \"wss://A.example\"\n".into()
        )
    );
    assert_eq!(
        relay(&s, &["rm", "https://c.example"]),
        (
            1,
            String::new(),
            "pen: https://c.example is not one of this node's relays\n".into()
        )
    );
    assert_eq!(config_bytes(&s), before);
    assert_eq!(
        relay(&s, &["ls"]),
        (
            0,
            format!("{A}\tdaemon not running\n{B}\tdaemon not running\n"),
            String::new()
        )
    );
    assert_eq!(relay(&s, &["rm", A]), (0, format!("{B}\n"), String::new()));
    // removing the last relay is direct / Tailscale mode, kept by up --default-relays
    assert_eq!(
        relay(&s, &["rm", B]),
        (0, "none (direct / Tailscale mode)\n".into(), String::new())
    );
    let c = s.home.load_config().unwrap();
    assert!(c.relay_list().is_empty() && c.relays_off);
    assert_eq!(relay(&s, &["ls"]), (0, String::new(), String::new()));
}

#[test]
fn download_prints_and_sets_the_installer_origin() {
    let s = scratch(ChannelTag::Release, &[A]);
    assert_eq!(
        relay(&s, &["download"]),
        (
            0,
            "https://goat2-pen-relay.pos090001.workers.dev\n".into(),
            String::new()
        )
    );
    assert_eq!(
        relay(&s, &["download", "a", "b"]),
        (
            2,
            String::new(),
            "usage: goat2-pen relay download [url]\n".into()
        )
    );
    let before = config_bytes(&s);
    for bad in [
        "http://d.example",
        "https://d.example/x",
        "https://d.example?q",
        "https://$(id).example",
    ] {
        let (code, out, err) = relay(&s, &["download", bad]);
        assert_eq!((code, out.as_str()), (1, ""), "{bad}");
        assert!(
            err.ends_with("want https://<host>[:port] (http:// only for loopback)\n"),
            "{err}"
        );
    }
    assert_eq!(config_bytes(&s), before);
    assert_eq!(
        relay(&s, &["download", "https://d.example/"]),
        (0, String::new(), String::new())
    );
    assert_eq!(
        relay(&s, &["download"]),
        (0, "https://d.example\n".into(), String::new())
    );
    let c = s.home.load_config().unwrap();
    assert_eq!(
        (c.download_relay.as_str(), c.relay_list()),
        ("https://d.example", vec![A.to_owned()])
    );
    let dev = scratch(ChannelTag::Dev, &[]);
    assert_eq!(
        relay(&dev, &["download"]),
        (0, "none (a Dev node has no installer; its invites carry the goat2-dev-pen join command)\n".into(), String::new())
    );
}

#[test]
fn a_running_rust_node_switches_through_op_relays() {
    let s = scratch(ChannelTag::Release, &[]);
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let mut opts = Options::new(s.home.clone());
    opts.log = Arc::new(|_| {});
    opts.zero_relay_anonymous = false;
    let (tx, rx) = std::sync::mpsc::channel();
    opts.ready = Some(Box::new(move || {
        let _ = tx.send(());
    }));
    let mut d = Daemon::new(opts).unwrap();
    d.install(&LinksLane::new(LinkOptions::new(
        ChannelTag::Release,
        false,
    )))
    .unwrap();
    let core = Arc::clone(d.core());
    let task = rt.spawn(async move { d.run(std::future::pending()).await.map(|_| ()) });
    rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
    let dead = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        format!("http://{}", l.local_addr().unwrap())
    };
    assert_eq!(
        relay(&s, &["add", &dead]),
        (
            0,
            format!("the running node now uses:\n{dead}\n"),
            String::new()
        )
    );
    assert_eq!(core.config().relay_list(), vec![dead.clone()]);
    assert_eq!(
        s.home.load_config().unwrap().relay_list(),
        vec![dead.clone()]
    );
    assert_eq!(
        relay(&s, &["ls"]),
        (0, format!("{dead}\tuplink connecting\n"), String::new())
    );
    assert_eq!(
        relay(&s, &["add", &dead]),
        (0, format!("{dead} is already a relay\n"), String::new())
    );
    assert_eq!(
        relay(&s, &["rm", &dead]),
        (
            0,
            "the running node now uses:\nnone (direct / Tailscale mode)\n".into(),
            String::new()
        )
    );
    assert!(s.home.load_config().unwrap().relays_off);
    core.stop(StopReason::Stopped);
    rt.block_on(task).unwrap().unwrap();
}

#[test]
fn a_go_daemon_is_refused_and_nothing_changes() {
    use std::io::{BufRead, Write};
    let s = scratch(ChannelTag::Release, &[A]);
    let sock = s.home.path("control.sock");
    let l = std::os::unix::net::UnixListener::bind(&sock).unwrap();
    let go = std::thread::spawn(move || {
        // a Go daemon answers the check line with a status that names no implementation
        for _ in 0..2 {
            let (c, _) = l.accept().unwrap();
            let mut r = std::io::BufReader::new(c.try_clone().unwrap());
            let mut line = String::new();
            r.read_line(&mut line).unwrap();
            (&c).write_all(b"{\"nodeId\":\"x\",\"version\":\"go\"}\n")
                .unwrap();
        }
    });
    let before = config_bytes(&s);
    let (code, out, err) = relay(&s, &["add", B]);
    assert_eq!((code, out.as_str()), (1, ""));
    assert!(err.contains("is Go goat2-pen"), "{err}");
    let (code, _, err) = relay(&s, &["ls"]);
    assert_eq!(code, 1, "{err}");
    go.join().unwrap();
    assert_eq!(config_bytes(&s), before);
    assert!(!Path::new(&s.home.path("relays-learned.json")).exists());
}

#[test]
fn a_standby_role_is_recorded_beside_an_unchanged_config_and_goes_with_the_relay() {
    let s = scratch(ChannelTag::Release, &[A]);
    let ls = |s: &Scratch| relay(s, &["ls"]).1;
    assert_eq!(
        relay(&s, &["add", "--standby", B]),
        (0, format!("{A}\n{B}\n"), String::new())
    );
    assert_eq!(s.home.load_config().unwrap().relay_list(), vec![A, B]);
    let standby = format!("{A}\tdaemon not running\n{B}\tdaemon not running\trole standby\n");
    assert_eq!(ls(&s), standby);
    let config = config_bytes(&s);
    assert_eq!(
        relay(&s, &["add", "--standby", B]).1,
        format!("{B} is already a relay\n")
    );
    // adding it again without the flag makes it a primary: only the role changes
    assert_eq!(relay(&s, &["add", B]).1, format!("{A}\n{B}\n"));
    assert!(!ls(&s).contains("standby"));
    assert_eq!(config_bytes(&s), config);
    assert_eq!(relay(&s, &["add", "--standby", B]).0, 0);
    assert_eq!(relay(&s, &["rm", B]).0, 0);
    assert_eq!(relay(&s, &["add", B]).0, 0);
    assert!(
        !ls(&s).contains("standby"),
        "a removed relay leaves no role"
    );
}
