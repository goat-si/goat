//! The supervisor against fake goat2-pen and ocx-child programs (shell scripts; the fake forward is a perl loopback
//! listener that prints the forwarding line and stops on stdin EOF, as goat2-pen does with --stop-on-stdin-eof).
//! Every fake records its argv and environment, and ocx-child its stdin, so the tests see what really crossed.

use std::sync::atomic::{AtomicBool, Ordering};

use super::*;

const KEY: &str = "ocx_data_0123456789abcdef0123456789abcdef01234567";
const LINK: &str = "lnk_00000000000000ab";
const NODE: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
const NOISE: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
const WAIT: Duration = Duration::from_secs(30);

struct Allow(AtomicBool);

impl OwnerCheck for Allow {
    fn still_owner(&self, owner: &LinkOwner) -> bool {
        owner.node_id == NODE && self.0.load(Ordering::SeqCst)
    }
}

fn owner() -> LinkOwner {
    LinkOwner {
        node_id: NODE.into(),
        device_id: "device-home".into(),
        noise_pub: NOISE.into(),
    }
}

fn other() -> LinkOwner {
    LinkOwner {
        node_id: "bbbbbbbbbbbbbbbbbbbbbbbbbb".into(),
        device_id: "device-other".into(),
        noise_pub: NOISE.into(),
    }
}

fn free_port() -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.local_addr().unwrap().port()
}

fn config() -> ChildLinkConfig {
    ChildLinkConfig {
        ready_timeout: WAIT,
        attach_timeout: WAIT,
        detach_timeout: WAIT,
        status_timeout: WAIT,
        stop_grace: Duration::from_secs(2),
        backoff_base: Duration::from_millis(50),
        backoff_max: Duration::from_millis(200),
        max_quick_failures: 3,
        healthy_after: Duration::from_secs(30),
        owner_check_every: Duration::from_millis(100),
    }
}

fn write_exec(path: &Path, text: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(path, text).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

struct Fake {
    dir: tempfile::TempDir,
    programs: ChildLinkPrograms,
}

impl Fake {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path().display().to_string();
        write_exec(
            &dir.path().join("goat2-pen"),
            &format!(
                r#"#!/bin/sh
D='{d}'
printf '%s\n' "$@" > "$D/pen.argv"
env > "$D/pen.env"
echo $$ > "$D/pen.pid"
case "$(cat "$D/pen.mode" 2>/dev/null)" in
  exit) exit 1 ;;
esac
exec perl -MIO::Socket::INET -e '
  my $s = IO::Socket::INET->new(LocalAddr => "127.0.0.1", LocalPort => $ARGV[0], Listen => 8, ReuseAddr => 1) or exit 1;
  $| = 1;
  print "forwarding 127.0.0.1:$ARGV[0] -> home:$ARGV[1] (Ctrl-C stops)\n";
  my $rin = ""; vec($rin, fileno(STDIN), 1) = 1; vec($rin, fileno($s), 1) = 1;
  while (1) {{
    my $r = $rin; select($r, undef, undef, undef);
    if (vec($r, fileno(STDIN), 1)) {{ my $n = sysread(STDIN, my $b, 4096); exit 0 if !$n; }}
    if (vec($r, fileno($s), 1)) {{ my $c = $s->accept; close $c if $c; }}
  }}
' "$7" "$8"
"#
            ),
        );
        write_exec(
            &dir.path().join("ocx-child"),
            &format!(
                r#"#!/bin/sh
D='{d}'
printf '%s\n' "$@" >> "$D/ocx.argv"
echo --- >> "$D/ocx.argv"
env > "$D/ocx.env.$1"
case "$1" in
  connect) cat "$D/ocx.connect" 2>/dev/null || echo '{{"state":"disconnected"}}' ;;
  attach)
    cat > "$D/ocx.stdin"
    n=0
    while [ -f "$D/ocx.attach.block" ] && [ $n -lt 600 ]; do sleep 0.05; n=$((n+1)); done
    code=$(cat "$D/ocx.attach.code" 2>/dev/null || echo 0)
    if [ "$code" = 0 ]; then
      printf '{{"state":"connected","link":{{"linkId":"%s","tunnelPort":%s}}}}' "$3" "$5" > "$D/ocx.connect"
    fi
    exit "$code" ;;
  detach)
    code=$(cat "$D/ocx.detach.code" 2>/dev/null || echo 0)
    [ "$code" = 0 ] && echo '{{"state":"disconnected"}}' > "$D/ocx.connect"
    exit "$code" ;;
esac
"#
            ),
        );
        let programs = ChildLinkPrograms {
            pen: Some(dir.path().join("goat2-pen")),
            pen_home_env: "GOAT2_PEN_HOME",
            pen_home: dir.path().join("pen-node"),
            ocx_child: Some(dir.path().join("ocx-child")),
            lock_file: dir.path().join("locks").join("home.lock"),
        };
        Self { dir, programs }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.path(name)).unwrap_or_default()
    }

    fn set(&self, name: &str, text: &str) {
        std::fs::write(self.path(name), text).unwrap();
    }

    fn supervisor(&self, record: &str) -> ChildLinkSupervisor {
        let s = ChildLinkSupervisor::new(config(), Arc::new(tokio::sync::Mutex::new(())));
        s.set_record_path(self.path(record));
        s
    }

    fn pen_pid(&self) -> Option<i32> {
        self.read("pen.pid").trim().parse().ok()
    }

    /// Every file a fake wrote, and the record, joined (the key's secret part must be in none but ocx.stdin).
    fn everything_but_stdin(&self) -> String {
        let mut all = String::new();
        for entry in std::fs::read_dir(self.dir.path()).unwrap() {
            let path = entry.unwrap().path();
            if path.is_file() && path.file_name().is_some_and(|n| n != "ocx.stdin") {
                all.push_str(&std::fs::read_to_string(&path).unwrap_or_default());
            }
        }
        all
    }

    fn ocx_calls(&self, verb: &str) -> usize {
        self.read("ocx.argv")
            .split("---\n")
            .filter(|c| c.starts_with(&format!("{verb}\n")))
            .count()
    }
}

fn attach_request(tunnel_port: u16) -> AttachRequest {
    AttachRequest {
        link_id: LINK.into(),
        api_key_id: "key_1".into(),
        key: OpenCodexLinkKey::parse(KEY.into()).unwrap(),
        tunnel_port,
        home_listener_port: 4510,
    }
}

fn allow() -> Arc<Allow> {
    Arc::new(Allow(AtomicBool::new(true)))
}

fn alive(pid: i32) -> bool {
    // SAFETY: signal 0 only checks that the process exists.
    unsafe { libc::kill(pid, 0) == 0 }
}

fn accepts(port: u16) -> bool {
    std::net::TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_secs(1))
        .is_ok()
}

async fn until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = std::time::Instant::now() + WAIT;
    while !done() {
        assert!(std::time::Instant::now() < deadline, "{what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn attach_supervises_the_exact_forward_and_hands_the_key_only_to_stdin() {
    let fake = Fake::new();
    let sup = fake.supervisor("record.json");
    let port = free_port();
    let status = sup
        .attach(
            owner(),
            attach_request(port),
            &fake.programs,
            allow(),
            Box::new(()),
        )
        .await
        .unwrap();
    assert_eq!(status.state, OpenCodexChildLinkState::Attached);
    assert!(status.owned_by_caller && status.forward_running);
    assert_eq!(status.link_id.as_deref(), Some(LINK));
    let pid = fake.pen_pid().unwrap();
    assert_eq!(status.forward_pid, u32::try_from(pid).ok());

    // The forward: exact identity of the asking Home, tied to this host's stdin, on this channel's node.
    let tunnel = port.to_string();
    assert_eq!(
        fake.read("pen.argv").lines().collect::<Vec<_>>(),
        [
            "forward",
            "--node",
            NODE,
            "--noise",
            NOISE,
            "--stop-on-stdin-eof",
            tunnel.as_str(),
            "4510"
        ]
    );
    let home_line = format!("GOAT2_PEN_HOME={}", fake.path("pen-node").display());
    assert!(fake.read("pen.env").lines().any(|l| l == home_line));
    assert!(accepts(port), "the forward does not listen");

    // ocx-child: a closed argv with --key-stdin, and exactly {apiKeyId, key} on stdin.
    let attach_args: Vec<String> = fake
        .read("ocx.argv")
        .split("---\n")
        .find(|c| c.starts_with("attach\n"))
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect();
    assert_eq!(
        attach_args,
        [
            "attach",
            "--link-id",
            LINK,
            "--tunnel-port",
            tunnel.as_str(),
            "--key-stdin"
        ]
    );
    let stdin: serde_json::Value = serde_json::from_str(&fake.read("ocx.stdin")).unwrap();
    assert_eq!(stdin, serde_json::json!({"apiKeyId": "key_1", "key": KEY}));

    // Nowhere else: no argv, no environment, not the record, not the answer.
    let secret = &KEY[9..];
    assert!(
        !fake.everything_but_stdin().contains(secret),
        "the key leaked outside stdin"
    );
    assert!(!serde_json::to_string(&status).unwrap().contains(secret));
    assert!(!format!("{status:?}{:?}", attach_request(port)).contains(secret));
    let record = fake.read("record.json");
    assert!(
        record.contains("\"phase\": \"attached\"") && !record.contains(secret),
        "{record}"
    );

    // Another machine sees the state only.
    let theirs = sup.status(&other().node_id);
    assert_eq!(theirs.state, OpenCodexChildLinkState::Attached);
    assert!(!theirs.owned_by_caller && theirs.link_id.is_none() && theirs.forward_pid.is_none());

    // Detach: ocx-child detach --expect-link, then the forward ends and the record goes. Again: nothing runs.
    let detached = sup
        .detach(&owner(), LINK, &fake.programs, Box::new(()))
        .await
        .unwrap();
    assert_eq!(detached.state, OpenCodexChildLinkState::Detached);
    assert!(
        fake.read("ocx.argv")
            .contains("detach\n--json\n--expect-link\nlnk_00000000000000ab\n")
    );
    assert!(!alive(pid), "the forward outlived the detach");
    assert!(!accepts(port));
    assert!(!fake.path("record.json").exists());
    let again = sup
        .detach(&owner(), LINK, &fake.programs, Box::new(()))
        .await
        .unwrap();
    assert_eq!(again.state, OpenCodexChildLinkState::Detached);
    assert_eq!(fake.ocx_calls("detach"), 1);
}

#[tokio::test]
async fn a_failed_attach_stops_its_forward_and_stays_uncertain_until_the_owner_detaches() {
    let fake = Fake::new();
    let sup = fake.supervisor("record.json");
    let port = free_port();
    fake.set("ocx.attach.code", "1");
    let refused = sup
        .attach(
            owner(),
            attach_request(port),
            &fake.programs,
            allow(),
            Box::new(()),
        )
        .await
        .unwrap_err();
    assert_eq!(refused, Refusal::AttachFailed(Some(1)));
    let pid = fake.pen_pid().unwrap();
    assert!(!alive(pid), "an orphan forward outlived the failed attach");
    assert!(!accepts(port));
    assert_eq!(sup.status(NODE).state, OpenCodexChildLinkState::Uncertain);
    assert!(
        fake.read("record.json")
            .contains("\"phase\": \"attaching\"")
    );
    assert_eq!(
        sup.attach(
            owner(),
            attach_request(port),
            &fake.programs,
            allow(),
            Box::new(())
        )
        .await,
        Err(Refusal::Uncertain)
    );
    assert_eq!(
        sup.detach(&other(), LINK, &fake.programs, Box::new(()))
            .await,
        Err(Refusal::NotOwner)
    );
    let settled = sup
        .detach(&owner(), LINK, &fake.programs, Box::new(()))
        .await
        .unwrap();
    assert_eq!(settled.state, OpenCodexChildLinkState::Detached);
    assert!(!fake.path("record.json").exists());

    // Exit 2 (refused before anything changed): nothing stays behind.
    fake.set("ocx.attach.code", "2");
    let refused = sup
        .attach(
            owner(),
            attach_request(port),
            &fake.programs,
            allow(),
            Box::new(()),
        )
        .await
        .unwrap_err();
    assert_eq!(refused, Refusal::AttachFailed(Some(2)));
    assert!(!alive(fake.pen_pid().unwrap()));
    assert_eq!(sup.status(NODE).state, OpenCodexChildLinkState::Detached);
    assert!(!fake.path("record.json").exists());
}

#[tokio::test]
async fn a_forward_that_never_listens_fails_before_ocx_child_sees_the_key() {
    let fake = Fake::new();
    let sup = fake.supervisor("record.json");
    fake.set("pen.mode", "exit");
    let refused = sup
        .attach(
            owner(),
            attach_request(free_port()),
            &fake.programs,
            allow(),
            Box::new(()),
        )
        .await
        .unwrap_err();
    assert_eq!(refused, Refusal::ForwardFailed);
    assert_eq!(fake.ocx_calls("attach"), 0);
    assert!(!fake.path("ocx.stdin").exists());
    assert!(!fake.path("record.json").exists());
    assert_eq!(sup.status(NODE).state, OpenCodexChildLinkState::Detached);
}

#[tokio::test]
async fn refusals_come_before_any_process_starts() {
    let fake = Fake::new();
    let sup = fake.supervisor("record.json");
    let port = free_port();
    let mut low = attach_request(port);
    low.tunnel_port = 80;
    assert_eq!(
        sup.attach(owner(), low, &fake.programs, allow(), Box::new(()))
            .await,
        Err(Refusal::InvalidRequest)
    );
    fake.set(
        "ocx.connect",
        r#"{"state":"connected","link":{"linkId":"lnk_000000000000ffff","tunnelPort":1}}"#,
    );
    assert_eq!(
        sup.attach(
            owner(),
            attach_request(port),
            &fake.programs,
            allow(),
            Box::new(())
        )
        .await,
        Err(Refusal::UnmanagedAttachment)
    );
    fake.set("ocx.connect", r#"{"state":"invalid","reason":"x"}"#);
    assert_eq!(
        sup.attach(
            owner(),
            attach_request(port),
            &fake.programs,
            allow(),
            Box::new(())
        )
        .await,
        Err(Refusal::OcxChildStateUnknown)
    );
    let mut missing = fake.programs.clone();
    missing.ocx_child = None;
    assert_eq!(
        sup.attach(
            owner(),
            attach_request(port),
            &missing,
            allow(),
            Box::new(())
        )
        .await,
        Err(Refusal::OcxChildMissing)
    );
    assert!(
        fake.pen_pid().is_none(),
        "a refused attach started the forward"
    );
    assert_eq!(fake.ocx_calls("attach"), 0);
}

#[tokio::test]
async fn one_change_at_a_time_across_hosts_sharing_an_opencodex_home() {
    let fake = Fake::new();
    let a = Arc::new(fake.supervisor("record-a.json"));
    // Another GOAT host of this user (its own data folder and child_flight), same OpenCodex home lock.
    let b = fake.supervisor("record-b.json");
    let port = free_port();
    fake.set("ocx.attach.block", "");
    let running = {
        let a = Arc::clone(&a);
        let programs = fake.programs.clone();
        tokio::spawn(async move {
            a.attach(
                owner(),
                attach_request(port),
                &programs,
                allow(),
                Box::new(()),
            )
            .await
        })
    };
    until("the first attach never reached ocx-child", || {
        fake.path("ocx.stdin").exists()
    })
    .await;
    let pen_argv = fake.read("pen.argv");
    assert_eq!(
        b.attach(
            owner(),
            attach_request(free_port()),
            &fake.programs,
            allow(),
            Box::new(())
        )
        .await,
        Err(Refusal::Busy)
    );
    assert_eq!(
        a.attach(
            owner(),
            attach_request(port),
            &fake.programs,
            allow(),
            Box::new(())
        )
        .await,
        Err(Refusal::Busy)
    );
    assert_eq!(a.status(NODE).state, OpenCodexChildLinkState::Attaching);
    assert_eq!(fake.read("pen.argv"), pen_argv);
    assert_eq!(fake.ocx_calls("connect"), 1, "a busy attach ran ocx-child");
    std::fs::remove_file(fake.path("ocx.attach.block")).unwrap();
    let attached = running.await.unwrap().unwrap();
    assert_eq!(attached.state, OpenCodexChildLinkState::Attached);

    // The same request again answers the current status; anything else needs a detach first.
    let same = a
        .attach(
            owner(),
            attach_request(port),
            &fake.programs,
            allow(),
            Box::new(()),
        )
        .await
        .unwrap();
    assert_eq!(same.state, OpenCodexChildLinkState::Attached);
    assert_eq!(fake.ocx_calls("attach"), 1);
    assert_eq!(
        a.attach(
            other(),
            attach_request(port),
            &fake.programs,
            allow(),
            Box::new(())
        )
        .await,
        Err(Refusal::AlreadyAttached)
    );
    assert_eq!(
        a.detach(&other(), LINK, &fake.programs, Box::new(())).await,
        Err(Refusal::NotOwner)
    );
    a.detach(&owner(), LINK, &fake.programs, Box::new(()))
        .await
        .unwrap();
}

#[tokio::test]
async fn the_forward_restarts_after_it_dies_and_stops_with_the_host_and_the_owner() {
    let fake = Fake::new();
    let sup = fake.supervisor("record.json");
    let port = free_port();
    let check = allow();
    sup.attach(
        owner(),
        attach_request(port),
        &fake.programs,
        check.clone(),
        Box::new(()),
    )
    .await
    .unwrap();
    let first = fake.pen_pid().unwrap();
    // SAFETY: the fake forward this test started.
    unsafe { libc::kill(first, libc::SIGKILL) };
    until("the forward was not restarted", || {
        let s = sup.status(NODE);
        s.forward_restarts == 1 && s.forward_running && fake.pen_pid() != Some(first)
    })
    .await;
    until("the restarted forward does not listen", || accepts(port)).await;

    // Shutdown: the forward stops, the record stays for the next start, and nothing new starts.
    let second = fake.pen_pid().unwrap();
    sup.shutdown().await;
    assert!(!alive(second));
    assert!(fake.read("record.json").contains("\"phase\": \"attached\""));
    assert_eq!(
        sup.attach(
            owner(),
            attach_request(port),
            &fake.programs,
            allow(),
            Box::new(())
        )
        .await,
        Err(Refusal::ShuttingDown)
    );

    // The next host start picks the link up again.
    let next = fake.supervisor("record.json");
    next.restore(&fake.programs, check.clone()).await;
    until("restore did not restart the forward", || {
        next.status(NODE).forward_running
    })
    .await;
    until("the restored forward does not listen", || accepts(port)).await;

    // The Home loses its place in this machine's mesh: the forward stops and is not restarted.
    let third = fake.pen_pid().unwrap();
    check.0.store(false, Ordering::SeqCst);
    until("the forward outlived its owner", || {
        let s = next.status(NODE);
        s.state == OpenCodexChildLinkState::Failed && !s.forward_running
    })
    .await;
    assert!(!alive(third));
    assert_eq!(
        next.status(NODE).last_error.as_deref(),
        Some("owner_revoked")
    );
    next.shutdown().await;
}

#[tokio::test]
async fn a_restart_forgets_a_link_ocx_child_no_longer_has_and_gives_up_on_a_failing_forward() {
    let fake = Fake::new();
    let sup = fake.supervisor("record.json");
    let port = free_port();
    sup.attach(
        owner(),
        attach_request(port),
        &fake.programs,
        allow(),
        Box::new(()),
    )
    .await
    .unwrap();
    sup.shutdown().await;

    // ocx-child was detached meanwhile: the record goes and nothing starts.
    fake.set("ocx.connect", r#"{"state":"disconnected"}"#);
    let pid_before = fake.pen_pid();
    let next = fake.supervisor("record.json");
    next.restore(&fake.programs, allow()).await;
    assert_eq!(next.status(NODE).state, OpenCodexChildLinkState::Detached);
    assert!(!fake.path("record.json").exists());
    assert_eq!(fake.pen_pid(), pid_before);

    // A forward that keeps failing is given up after the quick-failure ceiling.
    let sup = fake.supervisor("record.json");
    sup.attach(
        owner(),
        attach_request(port),
        &fake.programs,
        allow(),
        Box::new(()),
    )
    .await
    .unwrap();
    fake.set("pen.mode", "exit");
    // SAFETY: the fake forward this test started.
    unsafe { libc::kill(fake.pen_pid().unwrap(), libc::SIGKILL) };
    until("the failing forward was never given up", || {
        sup.status(NODE).last_error.as_deref() == Some("forward_failed")
    })
    .await;
    let s = sup.status(NODE);
    assert_eq!(
        (s.state, s.forward_running, s.forward_restarts),
        (OpenCodexChildLinkState::Failed, false, 4)
    );
    sup.shutdown().await;
}

#[test]
fn the_home_lock_is_keyed_by_the_opencodex_home() {
    let home = Path::new("/home/someone");
    let a = opencodex_home_lock(home, Path::new("/home/someone/.opencodex"));
    assert_eq!(
        a,
        opencodex_home_lock(home, Path::new("/home/someone/.opencodex"))
    );
    assert_ne!(
        a,
        opencodex_home_lock(home, Path::new("/srv/other-opencodex"))
    );
    assert!(a.starts_with("/home/someone/.cache/goat2/locks"));
}

#[test]
fn every_refusal_has_a_fixed_reason_without_process_output() {
    for (refusal, reason) in [
        (Refusal::Busy, "busy"),
        (Refusal::AttachFailed(Some(1)), "attach_failed"),
        (Refusal::DetachResidual, "detach_residual"),
        (Refusal::UnmanagedAttachment, "unmanaged_attachment"),
    ] {
        assert_eq!(refusal.reason(), reason);
        assert!(!refusal.message().is_empty());
    }
    assert_eq!(
        ocx::parse_connect(br#"{"state":"disconnected"}"#),
        ocx::Connect::Disconnected
    );
    assert_eq!(ocx::parse_connect(b"not json"), ocx::Connect::Unknown);
    assert_eq!(
        ocx::parse_connect(br#"{"state":"invalid"}"#),
        ocx::Connect::Unknown
    );
}
