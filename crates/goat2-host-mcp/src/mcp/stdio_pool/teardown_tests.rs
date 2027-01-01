//! Teardown of real servers that do not stop when asked. Every server and helper holds the write end of a FIFO, so
//! reading its end proves that all of them have ended, without polling or fixed waits. Every server answers a ping
//! before it is stopped, which proves it started and set its traps, and every fake ends by itself within a minute.

use super::*;
use futures_util::poll;
use std::collections::BTreeMap;
use std::os::{fd::AsRawFd, unix::fs::OpenOptionsExt};
use tokio::io::{AsyncBufReadExt, BufReader, Lines};

/// Far above what any step needs, so a hang fails the test instead of the run.
const HANG: Duration = Duration::from_secs(20);
/// A cycle for servers that never stop when asked.
const SHORT: Duration = Duration::from_millis(50);
/// A cycle for servers that do: they must not be killed on a loaded machine.
const LONG: Duration = Duration::from_secs(5);

/// Keeps running through stdin EOF and SIGTERM.
const IGNORES_STOP: &str = "exec sleep 60";
const IGNORE_TERM: &str = "trap '' TERM";
/// A helper that ignores SIGTERM and holds the server's stdout.
const HELPER: &str = "( trap '' TERM; echo helper >&3; exec sleep 60 ) &";
/// Waits where a trap can run; a shell defers traps while a foreground program runs. Says `up` once SIGTERM reaches
/// the background program too.
const WAITS: &str = "for _ in 1 2 3 4; do ( echo up >&3; exec sleep 15 ) & wait; done";

struct Fake {
    dir: tempfile::TempDir,
    /// Read on a thread. macOS 27 tells nobody who waits for the end of a FIFO that its last writer has gone.
    alive: Lines<BufReader<tokio::fs::File>>,
}

impl Fake {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("alive");
        fifo(&path);
        // Opening must not wait for a writer, and reading must.
        let mut options = std::fs::File::options();
        let alive = options.read(true).custom_flags(libc::O_NONBLOCK);
        let alive = alive.open(path).unwrap();
        // SAFETY: the call only changes the flags of a descriptor that is open.
        let blocks = unsafe { libc::fcntl(alive.as_raw_fd(), libc::F_SETFL, 0) };
        assert_eq!(blocks, 0);
        Self {
            dir,
            alive: BufReader::new(tokio::fs::File::from_std(alive)).lines(),
        }
    }

    /// Runs `before`, answers one ping, then runs `after`.
    fn spec(&self, before: &str, after: &str) -> StdioServerSpec {
        let script = format!(
            r#"exec 3>"$ALIVE"
receive() {{
  IFS= read -r line
  id=${{line#*\"id\":\"}}
  id=${{id%%\"*}}
}}
answer() {{ printf '{{"jsonrpc":"2.0","id":"%s","result":"pong"}}\n' "$id"; }}
{before}
receive
answer
{after}
"#
        );
        StdioServerSpec {
            server_name: "fake".to_owned(),
            command: "/bin/sh".to_owned(),
            args: vec!["-c".to_owned(), script],
            cwd: self.dir.path().to_path_buf(),
            env: BTreeMap::from([(
                "ALIVE".to_owned(),
                self.dir.path().join("alive").display().to_string(),
            )]),
            env_secret_refs: BTreeMap::new(),
            secret_spawn_context: None,
            trust_partition: TrustPartition::new("user", "workspace", "strict"),
            inherit_minimal_env: true,
        }
    }

    async fn says(&mut self, expected: &str) {
        let line = tokio::time::timeout(HANG, self.alive.next_line())
            .await
            .expect("the fake server said nothing")
            .unwrap();
        assert_eq!(line.as_deref(), Some(expected));
    }

    /// Everything said until the server and its helpers have all ended.
    async fn ended(&mut self) -> Vec<String> {
        let mut said = Vec::new();
        while let Some(line) = tokio::time::timeout(HANG, self.alive.next_line())
            .await
            .expect("the server or a helper is still running")
            .unwrap()
        {
            said.push(line);
        }
        said
    }
}

fn fifo(path: &Path) {
    let path = std::ffi::CString::new(path.to_str().unwrap()).unwrap();
    // SAFETY: `path` is a valid C string for the whole call.
    assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
}

fn pool(shutdown_grace: Duration) -> SharedMcpStdioPool {
    SharedMcpStdioPool::new(StdioPoolConfig {
        shutdown_grace,
        ..Default::default()
    })
    .unwrap()
}

/// Starts the server and returns once it answered.
async fn start(pool: &SharedMcpStdioPool, spec: StdioServerSpec) -> PooledStdioLease {
    let lease = pool.acquire(spec).await.unwrap();
    assert_eq!(lease.request("ping", json!({})).await.unwrap(), "pong");
    lease
}

/// Neither running nor a zombie.
fn reaped(pid: u32) -> bool {
    // SAFETY: signal 0 only checks that the process exists.
    let found = unsafe { libc::kill(pid as libc::pid_t, 0) } == 0;
    !found && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
}

async fn evicted(pool: &SharedMcpStdioPool) {
    let mut changes = pool.subscribe_changes();
    tokio::time::timeout(HANG, async {
        while pool.stats().active_servers > 0 {
            changes.changed().await.unwrap();
        }
    })
    .await
    .expect("the server was never evicted");
}

#[tokio::test]
async fn a_server_that_ignores_every_request_is_killed_with_its_helper_and_reaped() {
    let mut fake = Fake::new();
    let pool = pool(SHORT);
    let lease = start(
        &pool,
        fake.spec(&format!("{HELPER}\n{IGNORE_TERM}"), IGNORES_STOP),
    )
    .await;
    let pid = lease.pid().unwrap();
    fake.says("helper").await;

    tokio::time::timeout(HANG, pool.shutdown()).await.unwrap();

    assert!(
        reaped(pid),
        "the server must be reaped before shutdown returns"
    );
    assert!(fake.ended().await.is_empty());
}

#[tokio::test]
async fn a_server_that_ignores_eof_gets_sigterm_and_ends_by_itself() {
    let mut fake = Fake::new();
    let pool = pool(LONG);
    let lease = start(&pool, fake.spec("trap 'echo term >&3; exit 0' TERM", WAITS)).await;
    fake.says("up").await;

    pool.shutdown().await;

    assert_eq!(fake.ended().await, ["term"]);
    drop(lease);
}

#[tokio::test]
async fn a_server_that_ignores_sigterm_ends_when_its_stdin_closes() {
    let mut fake = Fake::new();
    let pool = pool(LONG);
    let _lease = start(
        &pool,
        fake.spec(IGNORE_TERM, "cat >/dev/null; echo eof >&3"),
    )
    .await;

    pool.shutdown().await;

    assert_eq!(fake.ended().await, ["eof"]);
}

/// `npx` and other launchers: the server the person configured is the helper.
#[tokio::test]
async fn a_helper_gets_time_to_clean_up_after_its_launcher_has_exited() {
    let mut fake = Fake::new();
    let pool = pool(LONG);
    // `$$` stays the launcher's pid here, and it is only free once the launcher was reaped.
    let helper = format!(
        "( trap 'while kill -0 $$ 2>/dev/null; do sleep 0.05; done; echo cleaned >&3; exit 0' TERM; {WAITS} ) &"
    );
    let _lease = start(&pool, fake.spec(&helper, IGNORES_STOP)).await;
    fake.says("up").await;

    pool.shutdown().await;

    assert_eq!(fake.ended().await, ["cleaned"]);
}

#[tokio::test]
async fn a_request_the_server_never_reads_does_not_keep_its_stdin_open() {
    let mut fake = Fake::new();
    let pool = pool(LONG);
    let lease = start(
        &pool,
        fake.spec("trap 'cat >/dev/null; echo eof >&3; exit 0' TERM", WAITS),
    )
    .await;
    fake.says("up").await;
    // Larger than a pipe holds, so its write cannot finish.
    let params = json!({ "pad": "x".repeat(1 << 20) });
    let request = lease.request("ping", params);
    tokio::pin!(request);
    assert!(poll!(request.as_mut()).is_pending());
    tokio::task::yield_now().await;

    pool.shutdown().await;

    assert_eq!(fake.ended().await, ["eof"]);
    assert!(matches!(
        request.await,
        Err(StdioPoolError::ProcessCrashed { .. })
    ));
}

#[tokio::test]
async fn an_idle_server_that_ignores_every_request_is_killed_with_its_helper() {
    let mut fake = Fake::new();
    let pool = SharedMcpStdioPool::new(StdioPoolConfig {
        idle_ttl: Duration::ZERO,
        shutdown_grace: SHORT,
        ..Default::default()
    })
    .unwrap();
    let lease = start(
        &pool,
        fake.spec(&format!("{HELPER}\n{IGNORE_TERM}"), IGNORES_STOP),
    )
    .await;
    fake.says("helper").await;

    drop(lease);

    assert!(fake.ended().await.is_empty());
    assert_eq!(pool.stats().total_idle_teardowns, 1);
}

#[tokio::test]
async fn a_cancelled_shutdown_still_ends_every_server() {
    let (mut one, mut two) = (Fake::new(), Fake::new());
    let pool = pool(SHORT);
    let before = format!("{HELPER}\n{IGNORE_TERM}");
    let _one = start(&pool, one.spec(&before, IGNORES_STOP)).await;
    let _two = start(&pool, two.spec(&before, IGNORES_STOP)).await;
    one.says("helper").await;
    two.says("helper").await;

    let mut shutdown = Box::pin(pool.shutdown());
    assert!(poll!(shutdown.as_mut()).is_pending());
    drop(shutdown);

    assert!(one.ended().await.is_empty());
    assert!(two.ended().await.is_empty());
}

#[tokio::test]
async fn an_overlapping_shutdown_waits_until_the_server_is_gone() {
    let fake = Fake::new();
    let pool = pool(SHORT);
    let lease = start(&pool, fake.spec(IGNORE_TERM, IGNORES_STOP)).await;
    let pid = lease.pid().unwrap();

    let mut first = Box::pin(pool.shutdown());
    assert!(poll!(first.as_mut()).is_pending());
    pool.shutdown().await;

    assert!(reaped(pid));
    first.await;
}

#[tokio::test]
async fn shutdown_waits_for_a_server_that_is_already_being_stopped() {
    let fake = Fake::new();
    let pool = pool(SHORT * 10);
    let spec = fake.spec(IGNORE_TERM, &format!("exec >/dev/null\n{IGNORES_STOP}"));
    let lease = pool.acquire(spec).await.unwrap();
    // Read before the ping: right after its reply the server closes stdout and is being stopped.
    let pid = lease.pid().unwrap();
    lease.request("ping", json!({})).await.unwrap();
    evicted(&pool).await;

    pool.shutdown().await;

    assert!(reaped(pid));
}

#[tokio::test]
async fn servers_are_stopped_at_the_same_time() {
    let (mut one, mut two) = (Fake::new(), Fake::new());
    let pool = pool(LONG);
    let meet = one.dir.path().join("meet");
    fifo(&meet);
    // Opening a FIFO waits for the other end, so each ends only while the other is stopping too. A background program
    // that ends during that would interrupt it, so the shell waits for its own first.
    let handler = |open: &str| {
        format!(
            "trap 'wait; : {open}\"{}\"; echo met >&3; exit 0' TERM",
            meet.display()
        )
    };
    let _one = start(&pool, one.spec(&handler(">"), WAITS)).await;
    let _two = start(&pool, two.spec(&handler("<"), WAITS)).await;
    one.says("up").await;
    two.says("up").await;

    pool.shutdown().await;

    assert_eq!(one.ended().await, ["met"]);
    assert_eq!(two.ended().await, ["met"]);
}

#[tokio::test]
async fn a_helper_that_holds_stdout_does_not_hide_that_the_server_exited() {
    let mut fake = Fake::new();
    let pool = pool(LONG);
    let helper = "( exec sleep 60 ) &";
    // The reply is written right before the exit and must still arrive.
    let _lease = start(&pool, fake.spec(helper, "exit 0")).await;

    evicted(&pool).await;

    fake.ended().await;
    assert_eq!(pool.stats().total_evictions, 1);
    pool.shutdown().await;
}

#[test]
fn a_dropped_runtime_leaves_no_server_or_helper_behind() {
    let runtime = || {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
    };
    let (watching, hosting) = (runtime(), runtime());
    let mut fake = watching.block_on(async { Fake::new() });
    let pool = pool(LONG);
    let spec = fake.spec(&format!("{HELPER}\n{IGNORE_TERM}"), IGNORES_STOP);
    let lease = hosting.block_on(start(&pool, spec));
    watching.block_on(fake.says("helper"));

    drop(hosting);

    assert!(watching.block_on(fake.ended()).is_empty());
    drop(lease);
}

/// The server closes its stdin and still owes a reply: the next write fails, and the reply must arrive all the same.
#[tokio::test]
async fn a_failed_write_does_not_lose_the_reply_to_an_earlier_call() {
    let mut fake = Fake::new();
    let pool = pool(LONG);
    let go = fake.dir.path().join("go");
    fifo(&go);
    let after = format!(
        "receive; exec 0<&-; echo closed >&3; : <\"{}\"; answer",
        go.display()
    );
    let lease = start(&pool, fake.spec(IGNORE_TERM, &after)).await;
    let (first, second) = (
        lease.request("ping", json!({})),
        lease.request("ping", json!({})),
    );
    tokio::pin!(first, second);
    assert!(poll!(first.as_mut()).is_pending());
    fake.says("closed").await;
    assert!(poll!(second.as_mut()).is_pending());
    evicted(&pool).await;

    // Returns once the server has opened it; it answers next.
    std::fs::write(&go, "").unwrap();

    assert_eq!(first.await.unwrap(), "pong");
    assert!(matches!(
        second.await,
        Err(StdioPoolError::ProcessCrashed { .. })
    ));
    pool.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn by_default_a_server_is_asked_twice_and_given_up_after_ten_seconds() {
    let start = tokio::time::Instant::now();
    let grace = StdioPoolConfig::default().shutdown_grace;
    let mut asked = Vec::new();

    let request = || asked.push(start.elapsed());
    assert!(!teardown::stop_in_cycles(grace, request, std::future::pending()).await);

    assert_eq!(start.elapsed(), Duration::from_secs(10));
    assert_eq!(asked, [Duration::ZERO, Duration::from_secs(5)]);
}

#[tokio::test(start_paused = true)]
async fn a_server_that_ends_after_the_second_request_is_not_given_up() {
    let start = tokio::time::Instant::now();
    let ended = tokio::time::sleep_until(start + Duration::from_secs(7));
    let mut asked = 0;

    assert!(teardown::stop_in_cycles(LONG, || asked += 1, ended).await);

    assert_eq!(start.elapsed(), Duration::from_secs(7));
    assert_eq!(asked, 2);
}

#[test]
fn a_grace_that_would_break_the_ten_second_limit_is_refused() {
    let config = |shutdown_grace| StdioPoolConfig {
        shutdown_grace,
        ..Default::default()
    };
    assert!(config(MAX_SHUTDOWN_GRACE).validate().is_ok());
    assert_eq!(
        config(MAX_SHUTDOWN_GRACE + Duration::from_millis(1)).validate(),
        Err(StdioPoolError::InvalidConfig(
            "shutdown_grace must be <= 5 s"
        ))
    );
}
