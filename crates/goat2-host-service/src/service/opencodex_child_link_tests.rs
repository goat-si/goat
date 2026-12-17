//! The supervisor against fake goat2-pen and ocx-child programs (shell scripts; the fake forward is a perl loopback
//! listener that prints the forwarding line and stops on stdin EOF, as goat2-pen does with --stop-on-stdin-eof).
//! Every fake records its argv and environment, and ocx-child its stdin, so the tests see what really crossed.

use std::sync::atomic::{AtomicBool, Ordering};

use super::home_lock::HOME_LOCK_WAIT;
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

/// A loopback port nobody listens on, never handed to two tests of this binary (a fake forward binds it later, so
/// two parallel tests must not get the same one).
fn free_port() -> u16 {
    static GIVEN: std::sync::Mutex<Vec<u16>> = std::sync::Mutex::new(Vec::new());
    loop {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let mut given = GIVEN.lock().unwrap();
        if !given.contains(&port) {
            given.push(port);
            return port;
        }
    }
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
printf '%s\n' "$GOAT2_PEN_HOME" > "$D/pen.home"
env | grep -c ocx_data_ > "$D/pen.envkey"
echo $$ > "$D/pen.pid"
case "$(cat "$D/pen.mode" 2>/dev/null)" in
  exit) exit 1 ;;
  silent) exec sleep 60 ;;
  slow) n=0; while [ ! -f "$D/pen.go" ] && [ $n -lt 600 ]; do sleep 0.05; n=$((n+1)); done ;;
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
env | grep -c ocx_data_ > "$D/ocx.envkey.$1"
case "$1" in
  connect)
    if [ -f "$D/ocx.attach.done" ] && [ -f "$D/ocx.connect.block" ]; then
      touch "$D/ocx.connect.waiting"
      n=0
      while [ -f "$D/ocx.connect.block" ] && [ $n -lt 600 ]; do sleep 0.05; n=$((n+1)); done
    fi
    cat "$D/ocx.connect" 2>/dev/null || echo '{{"state":"disconnected"}}' ;;
  attach)
    cat > "$D/ocx.stdin"
    n=0
    while [ -f "$D/ocx.attach.block" ] && [ $n -lt 600 ]; do sleep 0.05; n=$((n+1)); done
    code=$(cat "$D/ocx.attach.code" 2>/dev/null || echo 0)
    if [ "$code" = 0 ]; then
      printf '{{"state":"connected","link":{{"linkId":"%s","tunnelPort":%s}}}}' "$3" "$5" > "$D/ocx.connect"
      touch "$D/ocx.attach.done"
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
            lock_homes: vec![
                dir.path().join("opencodex-home"),
                dir.path().join("codex-home"),
            ],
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

    /// A supervisor of one host whose data folder is `<dir>/<host>`.
    fn supervisor(&self, host: &str) -> ChildLinkSupervisor {
        let s = ChildLinkSupervisor::new(config(), Arc::new(tokio::sync::Mutex::new(())));
        std::fs::create_dir_all(self.path(host)).unwrap();
        s.set_data_dir(self.path(host));
        s
    }

    fn record(&self, host: &str) -> PathBuf {
        self.path(host).join(RECORD_FILE)
    }

    fn pen_pid(&self) -> Option<i32> {
        self.read("pen.pid").trim().parse().ok()
    }

    /// Every file a fake wrote, and the record, joined (the key's secret part must be in none but ocx.stdin).
    fn everything_but_stdin(&self) -> String {
        let mut all = String::new();
        let mut dirs = vec![self.dir.path().to_path_buf()];
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    dirs.push(path);
                } else if path.file_name().is_some_and(|n| n != "ocx.stdin") {
                    all.push_str(&std::fs::read_to_string(&path).unwrap_or_default());
                }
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
    // discipline-allow: test-wall-clock bounded wait for real child processes (fake goat2-pen / ocx-child) to show a state
    let deadline = std::time::Instant::now() + WAIT;
    while !done() {
        // discipline-allow: test-wall-clock same bounded wait; the assertion fires only past WAIT
        assert!(std::time::Instant::now() < deadline, "{what}");
        // discipline-allow: test-fixed-sleep poll interval of the bounded wait, never a wait for a result
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn attach_supervises_the_exact_forward_and_hands_the_key_only_to_stdin() {
    let fake = Fake::new();
    let sup = fake.supervisor("host");
    let port = free_port();
    let status = sup
        .attach(owner(), attach_request(port), &fake.programs, allow())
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
    assert_eq!(
        fake.read("pen.home").trim(),
        fake.path("pen-node").display().to_string()
    );
    // No environment variable of either program holds the key (only a count is written, never a value).
    assert_eq!(fake.read("pen.envkey").trim(), "0");
    assert_eq!(fake.read("ocx.envkey.attach").trim(), "0");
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
    let record = std::fs::read_to_string(fake.record("host")).unwrap_or_default();
    assert!(
        record.contains("\"phase\": \"attached\"") && !record.contains(secret),
        "{record}"
    );

    // Another machine sees the state only.
    let theirs = sup.status(&other());
    assert_eq!(theirs.state, OpenCodexChildLinkState::Attached);
    assert!(!theirs.owned_by_caller && theirs.link_id.is_none() && theirs.forward_pid.is_none());

    // Detach: ocx-child detach --expect-link, then the forward ends and the record goes. Again: nothing runs.
    let detached = sup
        .detach(&owner(), LINK, &fake.programs, allow())
        .await
        .unwrap();
    assert_eq!(detached.state, OpenCodexChildLinkState::Detached);
    assert!(
        fake.read("ocx.argv")
            .contains("detach\n--json\n--expect-link\nlnk_00000000000000ab\n")
    );
    assert!(!alive(pid), "the forward outlived the detach");
    assert!(!accepts(port));
    assert!(!fake.record("host").exists());
    let again = sup
        .detach(&owner(), LINK, &fake.programs, allow())
        .await
        .unwrap();
    assert_eq!(again.state, OpenCodexChildLinkState::Detached);
    assert_eq!(fake.ocx_calls("detach"), 1);
}

#[tokio::test]
async fn a_failed_attach_stops_its_forward_and_stays_uncertain_until_the_owner_detaches() {
    let fake = Fake::new();
    let sup = fake.supervisor("host");
    let port = free_port();
    fake.set("ocx.attach.code", "1");
    let refused = sup
        .attach(owner(), attach_request(port), &fake.programs, allow())
        .await
        .unwrap_err();
    assert_eq!(refused, Refusal::AttachFailed(Some(1)));
    let pid = fake.pen_pid().unwrap();
    assert!(!alive(pid), "an orphan forward outlived the failed attach");
    assert!(!accepts(port));
    assert_eq!(
        sup.status(&owner()).state,
        OpenCodexChildLinkState::Uncertain
    );
    assert!(
        std::fs::read_to_string(fake.record("host"))
            .unwrap_or_default()
            .contains("\"phase\": \"attaching\"")
    );
    assert_eq!(
        sup.attach(owner(), attach_request(port), &fake.programs, allow(),)
            .await,
        Err(Refusal::Uncertain)
    );
    assert_eq!(
        sup.detach(&other(), LINK, &fake.programs, allow()).await,
        Err(Refusal::NotOwner)
    );
    let settled = sup
        .detach(&owner(), LINK, &fake.programs, allow())
        .await
        .unwrap();
    assert_eq!(settled.state, OpenCodexChildLinkState::Detached);
    assert!(!fake.record("host").exists());

    // Exit 2 (refused before anything changed): nothing stays behind.
    fake.set("ocx.attach.code", "2");
    let refused = sup
        .attach(owner(), attach_request(port), &fake.programs, allow())
        .await
        .unwrap_err();
    assert_eq!(refused, Refusal::AttachFailed(Some(2)));
    assert!(!alive(fake.pen_pid().unwrap()));
    assert_eq!(
        sup.status(&owner()).state,
        OpenCodexChildLinkState::Detached
    );
    assert!(!fake.record("host").exists());
}

#[tokio::test]
async fn a_forward_that_never_listens_fails_before_ocx_child_sees_the_key() {
    let fake = Fake::new();
    let sup = fake.supervisor("host");
    fake.set("pen.mode", "exit");
    let refused = sup
        .attach(
            owner(),
            attach_request(free_port()),
            &fake.programs,
            allow(),
        )
        .await
        .unwrap_err();
    assert_eq!(refused, Refusal::ForwardFailed);
    assert_eq!(fake.ocx_calls("attach"), 0);
    assert!(!fake.path("ocx.stdin").exists());
    assert!(!fake.record("host").exists());
    assert_eq!(
        sup.status(&owner()).state,
        OpenCodexChildLinkState::Detached
    );
}

#[tokio::test]
async fn refusals_come_before_any_process_starts() {
    let fake = Fake::new();
    let sup = fake.supervisor("host");
    let port = free_port();
    let mut low = attach_request(port);
    low.tunnel_port = 80;
    assert_eq!(
        sup.attach(owner(), low, &fake.programs, allow()).await,
        Err(Refusal::InvalidRequest)
    );
    fake.set(
        "ocx.connect",
        r#"{"state":"connected","link":{"linkId":"lnk_000000000000ffff","tunnelPort":1}}"#,
    );
    assert_eq!(
        sup.attach(owner(), attach_request(port), &fake.programs, allow(),)
            .await,
        Err(Refusal::UnmanagedAttachment)
    );
    fake.set("ocx.connect", r#"{"state":"invalid","reason":"x"}"#);
    assert_eq!(
        sup.attach(owner(), attach_request(port), &fake.programs, allow(),)
            .await,
        Err(Refusal::OcxChildStateUnknown)
    );
    let mut missing = fake.programs.clone();
    missing.ocx_child = None;
    assert_eq!(
        sup.attach(owner(), attach_request(port), &missing, allow(),)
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
    let a = Arc::new(fake.supervisor("host-a"));
    // Another GOAT host of this user (its own data folder and child_flight), same OpenCodex home lock.
    let b = fake.supervisor("host-b");
    let port = free_port();
    fake.set("ocx.attach.block", "");
    let running = {
        let a = Arc::clone(&a);
        let programs = fake.programs.clone();
        tokio::spawn(async move {
            a.attach(owner(), attach_request(port), &programs, allow())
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
        )
        .await,
        Err(Refusal::Busy)
    );
    assert_eq!(
        a.attach(owner(), attach_request(port), &fake.programs, allow(),)
            .await,
        Err(Refusal::Busy)
    );
    assert_eq!(a.status(&owner()).state, OpenCodexChildLinkState::Attaching);
    assert_eq!(fake.read("pen.argv"), pen_argv);
    assert_eq!(fake.ocx_calls("connect"), 1, "a busy attach ran ocx-child");
    std::fs::remove_file(fake.path("ocx.attach.block")).unwrap();
    let attached = running.await.unwrap().unwrap();
    assert_eq!(attached.state, OpenCodexChildLinkState::Attached);

    // The same request again answers the current status; anything else needs a detach first.
    let same = a
        .attach(owner(), attach_request(port), &fake.programs, allow())
        .await
        .unwrap();
    assert_eq!(same.state, OpenCodexChildLinkState::Attached);
    assert_eq!(fake.ocx_calls("attach"), 1);
    assert_eq!(
        a.attach(other(), attach_request(port), &fake.programs, allow(),)
            .await,
        Err(Refusal::AlreadyAttached)
    );
    assert_eq!(
        a.detach(&other(), LINK, &fake.programs, allow()).await,
        Err(Refusal::NotOwner)
    );
    a.detach(&owner(), LINK, &fake.programs, allow())
        .await
        .unwrap();
}

#[tokio::test]
async fn the_forward_restarts_after_it_dies_and_stops_with_the_host_and_the_owner() {
    let fake = Fake::new();
    let sup = fake.supervisor("host");
    let port = free_port();
    let check = allow();
    sup.attach(owner(), attach_request(port), &fake.programs, check.clone())
        .await
        .unwrap();
    let first = fake.pen_pid().unwrap();
    // SAFETY: the fake forward this test started.
    unsafe { libc::kill(first, libc::SIGKILL) };
    until("the forward was not restarted", || {
        let s = sup.status(&owner());
        s.forward_restarts == 1 && s.forward_running && fake.pen_pid() != Some(first)
    })
    .await;
    until("the restarted forward does not listen", || accepts(port)).await;

    // Shutdown: the forward stops, the record stays for the next start, and nothing new starts.
    let second = fake.pen_pid().unwrap();
    sup.shutdown().await;
    assert!(!alive(second));
    assert!(
        std::fs::read_to_string(fake.record("host"))
            .unwrap_or_default()
            .contains("\"phase\": \"attached\"")
    );
    assert_eq!(
        sup.attach(owner(), attach_request(port), &fake.programs, allow(),)
            .await,
        Err(Refusal::ShuttingDown)
    );

    // The next host start picks the link up again.
    let next = fake.supervisor("host");
    next.restore_once(&fake.programs, check.clone()).await;
    until("restore did not restart the forward", || {
        next.status(&owner()).forward_running
    })
    .await;
    until("the restored forward does not listen", || accepts(port)).await;

    // The Home loses its place in this machine's mesh: the forward stops and is not restarted.
    let third = fake.pen_pid().unwrap();
    check.0.store(false, Ordering::SeqCst);
    until("the forward outlived its owner", || {
        let s = next.status(&owner());
        s.state == OpenCodexChildLinkState::Failed && !s.forward_running
    })
    .await;
    assert!(!alive(third));
    assert_eq!(
        next.status(&owner()).last_error.as_deref(),
        Some("owner_revoked")
    );
    next.shutdown().await;
}

/// Decommission: a restarted Child answers its owner's status with the link its record names (the hub detaches by that
/// id), not `detached` before the record was picked up.
#[tokio::test]
async fn a_restarted_childs_status_names_its_recorded_link() {
    let fake = Fake::new();
    let sup = fake.supervisor("host");
    let port = free_port();
    sup.attach(owner(), attach_request(port), &fake.programs, allow())
        .await
        .unwrap();
    sup.shutdown().await;
    fake.set("ocx.connect", r#"{"state":"disconnected"}"#);
    let next = fake.supervisor("host");
    let status = next
        .restored_status(&owner(), &fake.programs, allow())
        .await;
    assert_eq!(status.state, OpenCodexChildLinkState::Uncertain);
    assert!(status.owned_by_caller);
    assert_eq!(status.link_id.as_deref(), Some(LINK));
    next.detach(&owner(), LINK, &fake.programs, allow())
        .await
        .unwrap();
    assert!(!fake.record("host").exists());
}

#[tokio::test]
async fn a_restart_keeps_a_link_ocx_child_does_not_report_uncertain_and_gives_up_on_a_failing_forward()
 {
    let fake = Fake::new();
    let sup = fake.supervisor("host");
    let port = free_port();
    sup.attach(owner(), attach_request(port), &fake.programs, allow())
        .await
        .unwrap();
    sup.shutdown().await;

    // ocx-child no longer reports the link (an interrupted detach may still need OpenCodex's recovery): the record
    // stays, nothing starts, and only the owner's detach settles it.
    fake.set("ocx.connect", r#"{"state":"disconnected"}"#);
    let pid_before = fake.pen_pid();
    let next = fake.supervisor("host");
    next.restore_once(&fake.programs, allow()).await;
    assert_eq!(
        next.status(&owner()).state,
        OpenCodexChildLinkState::Uncertain
    );
    assert!(fake.record("host").exists());
    assert_eq!(fake.pen_pid(), pid_before);
    assert_eq!(
        next.attach(owner(), attach_request(port), &fake.programs, allow())
            .await,
        Err(Refusal::Uncertain)
    );
    next.detach(&owner(), LINK, &fake.programs, allow())
        .await
        .unwrap();
    assert!(!fake.record("host").exists());
    // Another status than this link's (here: another link) also stays uncertain, with no forward.
    let sup = fake.supervisor("host");
    sup.attach(owner(), attach_request(port), &fake.programs, allow())
        .await
        .unwrap();
    sup.shutdown().await;
    fake.set(
        "ocx.connect",
        r#"{"state":"connected","link":{"linkId":"lnk_000000000000ffff","tunnelPort":1}}"#,
    );
    let pid_before = fake.pen_pid();
    let next = fake.supervisor("host");
    next.restore_once(&fake.programs, allow()).await;
    assert_eq!(
        next.status(&owner()).state,
        OpenCodexChildLinkState::Uncertain
    );
    assert_eq!(fake.pen_pid(), pid_before);
    fake.set("ocx.connect", r#"{"state":"disconnected"}"#);
    next.detach(&owner(), LINK, &fake.programs, allow())
        .await
        .unwrap();

    // A forward that keeps failing is given up after the quick-failure ceiling.
    let sup = fake.supervisor("host");
    sup.attach(owner(), attach_request(port), &fake.programs, allow())
        .await
        .unwrap();
    fake.set("pen.mode", "exit");
    // SAFETY: the fake forward this test started.
    unsafe { libc::kill(fake.pen_pid().unwrap(), libc::SIGKILL) };
    until("the failing forward was never given up", || {
        sup.status(&owner()).last_error.as_deref() == Some("forward_failed")
    })
    .await;
    let s = sup.status(&owner());
    assert_eq!(
        (s.state, s.forward_running, s.forward_restarts),
        (OpenCodexChildLinkState::Failed, false, 4)
    );
    sup.shutdown().await;
}

#[test]
fn the_home_lock_is_the_home_directory_itself_under_any_name() {
    let home = Path::new("/home/someone/.opencodex");
    assert_eq!(home_lock_file(home), home.join(".goat2-child-link.lock"));
}

#[tokio::test]
async fn every_name_of_one_home_takes_the_same_lock_and_a_symlinked_home_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let real = dir.path().join("o");
    std::fs::create_dir_all(real.join("sub")).unwrap();
    std::os::unix::fs::symlink(dir.path(), dir.path().join("alias")).unwrap();
    // The same directory as /o, /o/sub/.. and /alias/o (a symlinked ancestor).
    let held = home_lock(std::slice::from_ref(&real)).await.unwrap();
    for other in [
        real.join("sub").join(".."),
        dir.path().join("alias").join("o"),
    ] {
        let started = std::time::Instant::now();
        assert!(
            home_lock(std::slice::from_ref(&other)).await.is_err(),
            "{}",
            other.display()
        );
        assert!(
            started.elapsed() >= HOME_LOCK_WAIT,
            "{}: gave up before its wait",
            other.display()
        );
    }
    drop(held);
    // One home named twice is locked once (it never waits for itself).
    let twice = home_lock(&[real.clone(), real.join("sub").join("..")]).await;
    assert!(twice.is_ok());
    drop(twice);
    // A missing home is created private, as ocx-child creates it.
    let fresh = dir.path().join("fresh-home");
    drop(home_lock(std::slice::from_ref(&fresh)).await.unwrap());
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(
        std::fs::metadata(&fresh).unwrap().permissions().mode() & 0o777,
        0o700
    );
    // A symlinked home is refused (ocx-child refuses it too), before anything runs.
    std::os::unix::fs::symlink(&real, dir.path().join("o-link")).unwrap();
    assert_eq!(
        home_lock(&[dir.path().join("o-link")]).await.err(),
        Some(Refusal::HomeUnusable)
    );
    let fake = Fake::new();
    let mut linked = fake.programs.clone();
    linked.lock_homes = vec![dir.path().join("o-link")];
    let sup = fake.supervisor("host");
    assert_eq!(
        sup.attach(owner(), attach_request(free_port()), &linked, allow())
            .await,
        Err(Refusal::HomeUnusable)
    );
    assert_eq!(fake.ocx_calls("connect"), 0);
    assert!(fake.pen_pid().is_none());
}

#[test]
fn opencodex_resolves_its_homes_under_the_user_home() {
    let home = Path::new("/home/someone");
    // OpenCodex's own defaults under the home ocx-child resolves.
    if std::env::var_os("OPENCODEX_HOME").is_none() {
        assert_eq!(effective_opencodex_home(home), home.join(".opencodex"));
    }
    if std::env::var_os("CODEX_HOME").is_none() {
        assert_eq!(effective_codex_home(home), home.join(".codex"));
    }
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

#[tokio::test]
async fn shutdown_during_readiness_or_a_running_attach_keeps_no_forward() {
    // During readiness: the forward never got to listen; it is stopped and nothing is kept.
    let fake = Fake::new();
    let sup = Arc::new(fake.supervisor("host"));
    fake.set("pen.mode", "silent");
    let attaching = {
        let sup = Arc::clone(&sup);
        let programs = fake.programs.clone();
        tokio::spawn(async move {
            sup.attach(owner(), attach_request(free_port()), &programs, allow())
                .await
        })
    };
    until("the forward never started", || fake.pen_pid().is_some()).await;
    let pid = fake.pen_pid().unwrap();
    sup.shutdown().await;
    assert_eq!(attaching.await.unwrap(), Err(Refusal::ShuttingDown));
    assert!(!alive(pid), "the forward outlived the shutdown");
    assert_eq!(fake.ocx_calls("attach"), 0);
    assert!(!fake.record("host").exists());

    // During ocx-child attach: the attach settles, but no forward or monitor is kept, and the record stays for the
    // owner's detach.
    let fake = Fake::new();
    let sup = Arc::new(fake.supervisor("host"));
    let port = free_port();
    fake.set("ocx.attach.block", "");
    let attaching = {
        let sup = Arc::clone(&sup);
        let programs = fake.programs.clone();
        tokio::spawn(async move {
            sup.attach(owner(), attach_request(port), &programs, allow())
                .await
        })
    };
    until("the attach never reached ocx-child", || {
        fake.path("ocx.stdin").exists()
    })
    .await;
    let pid = fake.pen_pid().unwrap();
    sup.shutdown().await;
    // Gone as soon as shutdown returns, while ocx-child attach still runs.
    assert!(!alive(pid), "the forward outlived the shutdown");
    assert!(!accepts(port));
    std::fs::remove_file(fake.path("ocx.attach.block")).unwrap();
    assert_eq!(attaching.await.unwrap(), Err(Refusal::ShuttingDown));
    assert_eq!(
        sup.status(&owner()).state,
        OpenCodexChildLinkState::Uncertain
    );
    assert!(
        std::fs::read_to_string(fake.record("host"))
            .unwrap()
            .contains("\"phase\": \"attaching\"")
    );
}

#[tokio::test]
async fn an_owner_that_loses_its_place_before_the_key_is_handed_on_gets_nothing() {
    let fake = Fake::new();
    let sup = Arc::new(fake.supervisor("host"));
    // Already gone before anything changes: no process runs.
    let gone = Arc::new(Allow(AtomicBool::new(false)));
    assert_eq!(
        sup.attach(
            owner(),
            attach_request(free_port()),
            &fake.programs,
            gone.clone()
        )
        .await,
        Err(Refusal::OwnerRevoked)
    );
    assert!(fake.pen_pid().is_none());
    // Gone while the forward gets ready: the forward stops and ocx-child never sees the key.
    fake.set("pen.mode", "slow");
    let check = allow();
    let attaching = {
        let sup = Arc::clone(&sup);
        let programs = fake.programs.clone();
        let check = check.clone();
        tokio::spawn(async move {
            sup.attach(owner(), attach_request(free_port()), &programs, check)
                .await
        })
    };
    until("the forward never started", || fake.pen_pid().is_some()).await;
    let pid = fake.pen_pid().unwrap();
    check.0.store(false, Ordering::SeqCst);
    fake.set("pen.go", "");
    assert_eq!(attaching.await.unwrap(), Err(Refusal::OwnerRevoked));
    assert!(!alive(pid));
    assert_eq!(fake.ocx_calls("attach"), 0);
    assert!(!fake.path("ocx.stdin").exists());
    assert!(!fake.record("host").exists());
}

#[tokio::test]
async fn a_detach_that_does_not_finish_stops_the_forward_and_keeps_the_record() {
    let fake = Fake::new();
    let sup = fake.supervisor("host");
    let port = free_port();
    sup.attach(owner(), attach_request(port), &fake.programs, allow())
        .await
        .unwrap();
    let pid = fake.pen_pid().unwrap();
    for (code, refusal) in [
        ("5", Refusal::LinkMismatch),
        ("6", Refusal::DetachResidual),
        ("1", Refusal::DetachFailed(Some(1))),
    ] {
        fake.set("ocx.detach.code", code);
        assert_eq!(
            sup.detach(&owner(), LINK, &fake.programs, allow()).await,
            Err(refusal)
        );
        assert!(!alive(pid), "exit {code}: the forward outlived the detach");
        assert!(!accepts(port));
        let s = sup.status(&owner());
        assert_eq!(
            (s.state, s.forward_running),
            (OpenCodexChildLinkState::Uncertain, false)
        );
        assert!(
            std::fs::read_to_string(fake.record("host"))
                .unwrap()
                .contains("\"phase\": \"detaching\"")
        );
    }
    assert_eq!(
        fake.pen_pid(),
        Some(pid),
        "a restart started a new forward after the detach"
    );
    fake.set("ocx.detach.code", "0");
    sup.detach(&owner(), LINK, &fake.programs, allow())
        .await
        .unwrap();
    assert!(!fake.record("host").exists());
    assert_eq!(
        sup.status(&owner()).state,
        OpenCodexChildLinkState::Detached
    );
}

#[tokio::test]
async fn status_details_go_only_to_the_exact_owner_identity() {
    let fake = Fake::new();
    let sup = fake.supervisor("host");
    sup.attach(
        owner(),
        attach_request(free_port()),
        &fake.programs,
        allow(),
    )
    .await
    .unwrap();
    let mut rekeyed = owner();
    rekeyed.noise_pub = "BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB".into();
    let mut rebound = owner();
    rebound.device_id = "device-other".into();
    for caller in [rekeyed, rebound] {
        let s = sup.status(&caller);
        assert!(
            !s.owned_by_caller && s.link_id.is_none() && s.forward_pid.is_none(),
            "{caller:?}"
        );
    }
    assert!(sup.status(&owner()).owned_by_caller);
    sup.shutdown().await;
}

#[tokio::test]
async fn a_detach_from_an_owner_that_lost_its_place_changes_nothing() {
    let fake = Fake::new();
    let sup = fake.supervisor("host");
    let port = free_port();
    sup.attach(owner(), attach_request(port), &fake.programs, allow())
        .await
        .unwrap();
    let gone = Arc::new(Allow(AtomicBool::new(false)));
    assert_eq!(
        sup.detach(&owner(), LINK, &fake.programs, gone).await,
        Err(Refusal::OwnerRevoked)
    );
    assert_eq!(fake.ocx_calls("detach"), 0);
    assert!(
        std::fs::read_to_string(fake.record("host"))
            .unwrap()
            .contains("\"phase\": \"attached\"")
    );
    // Another host of this user holding the Codex-home lock: busy, nothing runs.
    let other_host = std::fs::OpenOptions::new()
        .write(true)
        .open(home_lock_file(&fake.programs.lock_homes[1]))
        .unwrap();
    other_host.lock().unwrap();
    assert_eq!(
        sup.detach(&owner(), LINK, &fake.programs, allow()).await,
        Err(Refusal::Busy)
    );
    assert_eq!(fake.ocx_calls("detach"), 0);
    drop(other_host);
    sup.detach(&owner(), LINK, &fake.programs, allow())
        .await
        .unwrap();
}

#[tokio::test]
async fn shutdown_while_the_attach_is_verified_still_stops_the_forward() {
    let fake = Fake::new();
    let sup = Arc::new(fake.supervisor("host"));
    let port = free_port();
    // The second connect status (after ocx-child attach) blocks until released.
    fake.set("ocx.connect.block", "");
    let attaching = {
        let sup = Arc::clone(&sup);
        let programs = fake.programs.clone();
        tokio::spawn(async move {
            sup.attach(owner(), attach_request(port), &programs, allow())
                .await
        })
    };
    until("the attach never reached its verification", || {
        fake.path("ocx.connect.waiting").exists()
    })
    .await;
    let pid = fake.pen_pid().unwrap();
    sup.shutdown().await;
    assert!(!alive(pid), "the forward outlived the shutdown");
    assert!(!accepts(port));
    std::fs::remove_file(fake.path("ocx.connect.block")).unwrap();
    assert_eq!(attaching.await.unwrap(), Err(Refusal::ShuttingDown));
    assert_eq!(
        sup.status(&owner()).state,
        OpenCodexChildLinkState::Uncertain
    );
    assert!(
        std::fs::read_to_string(fake.record("host"))
            .unwrap()
            .contains("\"phase\": \"attaching\"")
    );
}

#[tokio::test]
async fn an_existing_folder_reached_through_a_missing_alias_keeps_its_permissions() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let shared = dir.path().join("shared");
    std::fs::create_dir(&shared).unwrap();
    std::fs::set_permissions(&shared, std::fs::Permissions::from_mode(0o750)).unwrap();
    // `shared/sub/..` is `shared` once `sub` exists: creating the missing `sub` must not tighten `shared`.
    let alias = shared.join("sub").join("..");
    drop(home_lock(std::slice::from_ref(&alias)).await.unwrap());
    assert_eq!(
        std::fs::metadata(&shared).unwrap().permissions().mode() & 0o777,
        0o750
    );
    // An existing home keeps its own permissions too.
    drop(home_lock(std::slice::from_ref(&shared)).await.unwrap());
    assert_eq!(
        std::fs::metadata(&shared).unwrap().permissions().mode() & 0o777,
        0o750
    );
}
