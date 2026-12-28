//! `pipe`: connect stdin and stdout to a TCP port on a member (an ssh `ProxyCommand`), or, in the exact form
//! (`--node` and `--noise`), to a port or a registered service on exactly that node. For `@service` the exact
//! `pen-ready v1 <id> <pub>` and `pen-path v1 ...` lines go to stderr in one write before stdin is read. A revoke of
//! the member or of this node (watched through the running daemon) closes the session 4401; the stop signals and a
//! reader that went away (the program that started the pipe is gone) end it. Every failure exits 255.
//!
//! The helpers `forward` shares are here too: the peer read from the home (no daemon needed), `Resolve` and
//! `ResolveExact`, the revoke watch, and [`session_opener`], the one place lane P2-D's outgoing sessions are wired
//! in (`goat2_pen_node::wiring::cli_opener`: the sessions lane's initiator and path race, run from this process with
//! the node's identity and the process PQ policy, as Go's CLI dials). Not ported here: the traffic report (`traffic.go`, op
//! `traffic.report` is lane P2-D's and best effort: without it nothing printed changes) and the race trace
//! (`trace.go`, the opener's, printed only with `GOAT2_PEN_TRACE=1`).
//!
//! Owner: lane P2-E (services). Ports: `pen/internal/cli/pipe.go`, `pipe_orphan_unix.go`, `pipe_orphan_other.go`,
//! `resolve.go`, `WatchRevoked` (`pen/internal/daemon/control.go:994-1040`), and `sessionStopSignals` from
//! `common.go`.
//! Scaffolded by P2-0; the scope and gate are in `docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md` ("Phase 2").

use std::future::Future;
use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use goat2_pen_net::splice::splice;
use goat2_pen_node::runtime::ERR_NO_IDENTITY;
use goat2_pen_node::services::opener::{
    OpenRequest, SessionOpener, Target, direct_urls, on_path, open_error, open_service_error,
    path_line,
};
use goat2_pen_node::standby::StandbyPolicy;
use goat2_pen_proto::identity::PenIdentity;
use goat2_pen_proto::mesh::view::{Member, View};
use goat2_pen_proto::tokens::service::valid_service_name;
use goat2_pen_proto::wire::close_code;
use goat2_pen_store::Home;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::mpsc;

use super::Invocation;
use super::common::{Flags, local_view, open_state, short, tag};
use super::service::{Out, Stream, dial_rust, say, try_say};
use crate::channel::Channel;
use crate::pq_flag::quote;

/// What `pipe` and `forward` say when no opener is given (tests of the seam).
pub(super) const NO_OPENER: &str =
    "opening a session to a member is not supported by goat2-pen-rust yet";
const ORPHANED: &str =
    "nothing reads its output any more (the program that started it ended); session closed";
const ERR_WATCH_DROPPED: &str = "the pen daemon hung up before it could watch for revocations (it may be stopping or leaving the mesh); run this again once goat2-pen ls answers";
/// How often a pipe checks that something still reads its output (`readerCheckEvery`).
#[cfg(unix)]
const READER_CHECK_EVERY: Duration = Duration::from_millis(250);

/// What dialing a member needs, read from the home (`peer`).
pub(super) struct Peer {
    pub id: Arc<PenIdentity>,
    pub channel: Channel,
    pub relays: Vec<String>,
    pub view: View,
    /// The home's relay roles and standby backoff, shared with its daemon through their files.
    pub standby: StandbyPolicy,
}

/// `loadPeer`: identity, relays (`<PREFIX>RELAYS` replaces the configured ones) and the local view.
pub(super) fn load_peer(home: &Home, ch: Channel) -> Result<Peer, String> {
    let id = match home.load_identity() {
        Ok(Some(id)) => id,
        Ok(None) => return Err(ERR_NO_IDENTITY.into()),
        Err(e) => return Err(e.to_string()),
    };
    let cfg = home.load_config().map_err(|e| e.to_string())?;
    let view = local_view(home)?;
    let env: Vec<String> = std::env::var(format!("{}RELAYS", ch.prefix()))
        .unwrap_or_default()
        .split_whitespace()
        .map(str::to_owned)
        .collect();
    let relays = if env.is_empty() {
        cfg.relay_list()
    } else {
        env
    };
    Ok(Peer {
        id: Arc::new(id),
        channel: ch,
        relays,
        view,
        standby: home_standby(home),
    })
}

/// The relay roles and the standby backoff of `home`, for a command that dials by itself.
pub(super) fn home_standby(home: &Home) -> StandbyPolicy {
    StandbyPolicy::open(home, Arc::new(std::time::SystemTime::now), &|m| {
        eprintln!("pen: {m}");
    })
}

/// The one place lane P2-D's outgoing sessions are wired in: the PQ policy is the process's (`GOAT2_PEN_PQ`, then
/// `--require-pq`, `main.go:67-70`).
pub(super) fn session_opener(peer: &Peer, require_pq: bool) -> Option<Arc<dyn SessionOpener>> {
    let env = std::env::var_os(goat2_pen_proto::pq::env_name(tag(peer.channel)))
        .map(|v| v.to_string_lossy().into_owned());
    let mode =
        goat2_pen_proto::pq::process_policy(env.as_deref().map(str::as_bytes), require_pq).mode;
    Some(goat2_pen_node::wiring::cli_opener(
        tag(peer.channel),
        Arc::clone(&peer.id),
        mode,
        peer.standby.clone(),
    ))
}

fn ambiguous(arg: &str, ms: &[&Member]) -> String {
    let c: Vec<String> = ms
        .iter()
        .map(|m| format!("{} ({})", m.name, short(&m.node_id)))
        .collect();
    format!(
        "{} matches {}; use a longer nodeId",
        quote(arg),
        c.join(", ")
    )
}

/// `Resolve`: one member by name, nodeId or a unique nodeId prefix of at least 4 characters; a leading ssh alias
/// prefix (`goat2-pen-`) is ignored.
pub(super) fn resolve(members: &[Member], arg: &str, ch: Channel) -> Result<Member, String> {
    let alias = format!("{}-", ch.text_name());
    let q = arg
        .strip_prefix(alias.as_str())
        .unwrap_or(arg)
        .to_lowercase();
    if q.is_empty() {
        return Err(format!("no node named {}", quote(arg)));
    }
    if let Some(m) = members.iter().find(|m| m.node_id == q) {
        return Ok(m.clone());
    }
    let by_name = |n: &str| members.iter().filter(|m| m.name == n).collect::<Vec<_>>();
    let named = by_name(&q);
    match named.len() {
        1 => return Ok(named[0].clone()),
        0 => {}
        _ => return Err(ambiguous(arg, &named)),
    }
    // a name that itself starts with the alias: the alias reading above wins, the literal name comes next
    let full = arg.to_lowercase();
    if full != q {
        let named = by_name(&full);
        match named.len() {
            1 => return Ok(named[0].clone()),
            0 => {}
            _ => return Err(ambiguous(arg, &named)),
        }
    }
    if q.len() < 4 {
        return Err(format!(
            "no node named {} (a nodeId prefix needs at least 4 characters)",
            quote(arg)
        ));
    }
    let by_prefix: Vec<&Member> = members
        .iter()
        .filter(|m| m.node_id.starts_with(&q))
        .collect();
    match by_prefix.len() {
        1 => Ok(by_prefix[0].clone()),
        0 => Err(format!("no node named {}", quote(arg))),
        _ => Err(ambiguous(arg, &by_prefix)),
    }
}

/// `ResolveExact`: the member whose node id is exactly `node`, only with exactly the Noise key `noise`.
pub(super) fn resolve_exact(members: &[Member], node: &str, noise: &str) -> Result<Member, String> {
    match members.iter().find(|m| m.node_id == node) {
        Some(m) if m.noise_pub == noise => Ok(m.clone()),
        Some(_) => Err(format!(
            "node {node} has a different Noise key in this machine's view than --noise"
        )),
        None => Err(format!("node {node} is not a member")),
    }
}

/// `revokedWho`.
pub(super) fn revoked_who(m: &Member, me: bool) -> String {
    if me {
        "this node left the mesh or was revoked".into()
    } else {
        format!(
            "{} ({}) was revoked from the mesh",
            m.name,
            short(&m.node_id)
        )
    }
}

/// A revoke watch; dropping it ends the watch.
pub(super) struct Watch {
    pub rx: mpsc::UnboundedReceiver<String>,
    sock: Option<Stream>,
    _tx: Option<mpsc::UnboundedSender<String>>,
}

impl Drop for Watch {
    fn drop(&mut self) {
        if let Some(s) = &self.sock {
            let _ = s.shutdown(std::net::Shutdown::Both);
        }
    }
}

/// A NameRef of a watch line (`pen/internal/daemon/control.go:157-169`), decoded with Go's types.
#[derive(serde::Deserialize)]
#[expect(
    dead_code,
    reason = "decoded only so a line with the wrong types is refused, as Go's json.Unmarshal refuses it"
)]
struct WatchRef {
    #[serde(rename = "nodeId")]
    node_id: Option<String>,
    name: Option<String>,
}

/// A watch line (`WatchLine`), decoded with Go's types; unknown members are ignored and null leaves a zero value.
#[derive(serde::Deserialize)]
#[expect(
    dead_code,
    reason = "decoded only so a line with the wrong types is refused, as Go's json.Unmarshal refuses it"
)]
struct WatchLineIn {
    t: Option<String>,
    at: Option<i64>,
    members: Option<Vec<WatchRef>>,
    revoked: Option<Vec<WatchRef>>,
}

#[derive(serde::Deserialize)]
struct ErrorLine {
    error: Option<String>,
}

/// Go's `Next` into a `WatchLine`: the revoked node ids, or none for an `{"error"}` line or a line that does not decode.
pub(super) fn watch_revoked_ids(line: &[u8]) -> Option<Vec<String>> {
    if let Ok(ErrorLine { error: Some(e) }) = serde_json::from_slice(line)
        && !e.is_empty()
    {
        return None;
    }
    let w: WatchLineIn = serde_json::from_slice(line).ok()?;
    Some(
        w.revoked
            .unwrap_or_default()
            .into_iter()
            .filter_map(|r| r.node_id)
            .collect(),
    )
}

fn revoked_in(ids: &[String], watched: &[&str]) -> Option<String> {
    ids.iter()
        .find(|id| watched.contains(&id.as_str()))
        .cloned()
}

/// `watchRevoked`: follows the daemon's view and sends the first of `m` and this node to be revoked. With no daemon
/// it serves unwatched, unless this node has left since the peer was read; a revoke already in the view comes with
/// the watch's first line and opens nothing.
pub(super) fn watch_revoked(home: &Home, me: &str, m: &Member) -> Result<Watch, String> {
    let (tx, rx) = mpsc::unbounded_channel();
    let Some(mut c) = dial_rust(home)? else {
        return match home.load_identity() {
            Ok(Some(id)) if id.node_id() == me => Ok(Watch {
                rx,
                sock: None,
                _tx: Some(tx),
            }),
            Ok(_) => Err("this node left the mesh while this started; nothing was opened".into()),
            Err(e) => Err(e.to_string()),
        };
    };
    let ids = [m.node_id.clone(), me.to_owned()];
    let first = c
        .send(b"{\"op\":\"watch\"}\n")
        .and_then(|()| c.line(256 << 20, Some(Instant::now() + Duration::from_secs(2))))
        .map_err(|_| ERR_WATCH_DROPPED.to_owned())?;
    // Go's Next: an {"error"} line or a line that is not a watch line is a dropped watch, never a served one
    let Some(first) = watch_revoked_ids(&first) else {
        return Err(ERR_WATCH_DROPPED.into());
    };
    if let Some(who) = revoked_in(&first, &[&ids[0], &ids[1]]) {
        return Err(format!("{}; nothing was opened", revoked_who(m, who == me)));
    }
    let sock = c.stream.try_clone().map_err(|e| e.to_string())?;
    std::thread::spawn(move || {
        while let Ok(l) = c.line(256 << 20, None) {
            let Some(l) = watch_revoked_ids(&l) else {
                return;
            };
            if let Some(who) = revoked_in(&l, &[&ids[0], &ids[1]]) {
                let _ = tx.send(who);
                return;
            }
        }
    });
    Ok(Watch {
        rx,
        sock: Some(sock),
        _tx: None,
    })
}

/// The flags before the node (Go's `fs.Parse` stops at the first positional): ssh puts the host name into what
/// follows, and a name that arrives as several arguments must not be read as flags.
pub(super) fn split_flags(args: &[String]) -> (&[String], &[String]) {
    let mut i = 0;
    while let Some(a) = args.get(i) {
        if a == "--" {
            return (&args[..=i], &args[i + 1..]);
        }
        if a.len() < 2 || !a.starts_with('-') {
            break;
        }
        let name = a.trim_start_matches('-');
        i += if name.contains('=') || !matches!(name, "home" | "node" | "noise") {
            1
        } else {
            2
        };
    }
    let i = i.min(args.len());
    (&args[..i], &args[i..])
}

/// `RunPipe` with its home, opener, streams and stop given. `stop` resolves on a stop signal or once nothing reads
/// the output (`orphaned` then says which).
#[allow(clippy::too_many_arguments)] // reason: Go's RunPipe arguments plus the injected home, opener and stop
pub(super) async fn pipe_cmd<R, W>(
    args: &[String],
    ch: Channel,
    home_of: impl FnOnce(&str) -> Result<Home, String>,
    opener_of: impl FnOnce(&Peer) -> Option<Arc<dyn SessionOpener>>,
    stdin: R,
    stdout: W,
    stderr: &Out,
    stop: impl Future<Output = ()>,
    orphaned: &AtomicBool,
) -> i32
where
    R: AsyncRead + Unpin + Send,
    W: AsyncWrite + Unpin + Send,
{
    let die = |e: String| {
        let e = if orphaned.load(Ordering::SeqCst) {
            ORPHANED.to_owned()
        } else {
            e
        };
        say(stderr, &format!("goat2-pen pipe: {e}\n"));
        255
    };
    let (flag_args, pos) = split_flags(args);
    let mut f = Flags::new("pipe")
        .string("home", "", "state directory instead of GOAT2_PEN_HOME or GOAT2_DEV_PEN_HOME (ssh on Windows runs ProxyCommand without a shell)")
        .string("node", "", "exact node id, with --noise: no name or prefix lookup")
        .string("noise", "", "the Noise key the --node member must have in this machine's view");
    if f.parse(flag_args).is_err() {
        return 255;
    }
    let (node, noise) = (f.get_str("node"), f.get_str("noise"));
    let exact = !node.is_empty() || !noise.is_empty();
    if exact && (node.is_empty() || noise.is_empty() || pos.len() != 1) {
        return die(
            "usage: goat2-pen pipe --node <nodeId> --noise <noisePub> (<port> | @<service>)".into(),
        );
    }
    if !exact && pos.len() != 2 {
        return die("usage: goat2-pen pipe <node> <port>".into());
    }
    let target = &pos[pos.len() - 1];
    let what = match target.strip_prefix('@') {
        Some(service) if exact => {
            if !valid_service_name(service) {
                return die(format!("bad service name {}", quote(service)));
            }
            Target::Service(service.to_owned())
        }
        _ => match parse_port(target) {
            Ok(p) => Target::Tcp(p),
            Err(e) => return die(e),
        },
    };
    let peer = match home_of(&f.get_str("home")).and_then(|h| load_peer(&h, ch).map(|p| (h, p))) {
        Ok(hp) => hp,
        Err(e) => return die(e),
    };
    let (home, peer) = peer;
    let members = peer.view.sorted_members();
    let found = if exact {
        resolve_exact(&members, &node, &noise)
    } else {
        resolve(&members, &pos[0], ch)
    };
    let m = match found {
        Ok(m) => m,
        Err(e) => return die(e),
    };
    let me = peer.id.node_id();
    let mut watch = match watch_revoked(&home, &me, &m) {
        Ok(w) => w,
        Err(e) => return die(e),
    };
    let Some(opener) = opener_of(&peer) else {
        return die(NO_OPENER.into());
    };
    let fail = |code: u16, error: &str, confirmed: bool| match &what {
        Target::Service(s) => open_service_error(code, error, &m, s, confirmed),
        Target::Tcp(p) => open_error(code, error, &m, *p, confirmed),
    };
    let request = OpenRequest {
        node_id: m.node_id.clone(),
        noise_pub: m.noise_pub.clone(),
        target: what.clone(),
        direct: direct_urls(&m, false),
        relays: peer.relays.clone(),
        fallback: Vec::new(),
    };
    tokio::pin!(stop);
    let opened = tokio::select! {
        r = opener.open(request) => r,
        () = &mut stop => return die(fail(0, "context canceled", false)),
    };
    let opened = match opened {
        Ok(o) => o,
        Err(e) => return die(fail(e.code, &e.error, false)),
    };
    if matches!(what, Target::Service(_)) {
        // the ready line, then the path line, in one write, before stdin is read
        let ready = format!(
            "pen-ready v1 {} {}\n{}\n",
            m.node_id,
            m.noise_pub,
            path_line(&opened.used, &opened.winner)
        );
        if !try_say(stderr, &ready) {
            // nobody can learn that the stream is ready: Go closes the session and exits 255 without a word
            opened.link.close(close_code::NORMAL).await;
            return 255;
        }
    }
    let link = Arc::clone(&opened.link);
    let ended = tokio::select! {
        r = splice(&*link, stdin, stdout, true) => r,
        Some(who) = watch.rx.recv() => {
            link.close(close_code::NOT_ADMITTED).await;
            return die(format!("{}; session closed", revoked_who(&m, who == me)));
        }
        () = &mut stop => {
            link.close(close_code::NORMAL).await;
            return die(on_path(&opened.used, 0, fail(0, "context canceled", true)));
        }
    };
    match ended {
        Ok(()) => 0,
        Err(e) => {
            let code = e.err.code();
            die(on_path(
                &opened.used,
                code,
                fail(code, &e.to_string(), true),
            ))
        }
    }
}

/// `parsePort`.
pub(super) fn parse_port(s: &str) -> Result<u16, String> {
    s.parse::<u16>()
        .ok()
        .filter(|p| *p >= 1)
        .ok_or_else(|| format!("bad port {}", quote(s)))
}

/// `sessionStopSignals`: SIGINT, SIGTERM and SIGHUP unless SIGHUP was inherited as ignored (nohup); Ctrl-C on Windows.
pub(super) async fn stop_signals() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        // SAFETY: a null new action only reads the current disposition into `old`, which is plain data.
        let hup_ignored = unsafe {
            let mut old: libc::sigaction = std::mem::zeroed();
            libc::sigaction(libc::SIGHUP, std::ptr::null(), &mut old) == 0
                && old.sa_sigaction == libc::SIG_IGN
        };
        let mut kinds = vec![SignalKind::interrupt(), SignalKind::terminate()];
        if !hup_ignored {
            kinds.push(SignalKind::hangup());
        }
        let mut sigs: Vec<_> = kinds.into_iter().filter_map(|k| signal(k).ok()).collect();
        if sigs.is_empty() {
            return std::future::pending().await;
        }
        let waits = sigs
            .iter_mut()
            .map(|s| Box::pin(async move { s.recv().await }));
        futures_select_all(waits).await;
    }
    #[cfg(not(unix))]
    {
        if tokio::signal::ctrl_c().await.is_err() {
            std::future::pending::<()>().await;
        }
    }
}

/// The first of `futs` to finish.
#[cfg(unix)]
async fn futures_select_all<F: Future + Unpin>(futs: impl Iterator<Item = F>) {
    let mut futs: Vec<F> = futs.collect();
    std::future::poll_fn(|cx| {
        for f in &mut futs {
            if Pin::new(f).poll(cx).is_ready() {
                return Poll::Ready(());
            }
        }
        Poll::Pending
    })
    .await;
}

/// `watchReader`: resolves once nothing can read stdout any more (the read end of its pipe or its socket's peer
/// closed: POLLHUP or POLLERR). A file, a terminal or /dev/null never reports it. Not on Windows (`pipe_orphan_other.go`).
async fn reader_gone() {
    #[cfg(unix)]
    loop {
        tokio::time::sleep(READER_CHECK_EVERY).await;
        let mut fds = [libc::pollfd {
            fd: 1,
            events: libc::POLLOUT,
            revents: 0,
        }];
        // SAFETY: one valid pollfd for stdout, no wait.
        let n = unsafe { libc::poll(fds.as_mut_ptr(), 1, 0) };
        if n == 1 && fds[0].revents & (libc::POLLHUP | libc::POLLERR) != 0 {
            return;
        }
    }
    #[cfg(not(unix))]
    std::future::pending::<()>().await;
}

/// Stdout written through its own descriptor (no line buffer, so a small binary answer goes out at once, as Go's
/// unbuffered `os.Stdout` does) and closed at the member's FIN, as Go closes `os.Stdout`, so the reader sees EOF.
pub(super) struct ClosingStdout(Option<tokio::fs::File>);

impl ClosingStdout {
    pub(super) fn from_std(f: std::fs::File) -> Self {
        ClosingStdout(Some(tokio::fs::File::from_std(f)))
    }

    /// Takes over this process's stdout.
    fn take() -> Self {
        #[cfg(unix)]
        // SAFETY: the pipe owns descriptor 1 for its whole life and nothing else writes it; the File closes it once.
        let f = unsafe { <std::fs::File as std::os::fd::FromRawFd>::from_raw_fd(1) };
        #[cfg(windows)]
        // SAFETY: as on Unix, for the process's standard output handle.
        let f = unsafe {
            <std::fs::File as std::os::windows::io::FromRawHandle>::from_raw_handle(
                std::os::windows::io::AsRawHandle::as_raw_handle(&io::stdout()),
            )
        };
        Self::from_std(f)
    }
}

impl AsyncWrite for ClosingStdout {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        b: &[u8],
    ) -> Poll<io::Result<usize>> {
        match self.0.as_mut() {
            Some(f) => Pin::new(f).poll_write(cx, b),
            None => Poll::Ready(Err(io::ErrorKind::BrokenPipe.into())),
        }
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.0.as_mut() {
            Some(f) => Pin::new(f).poll_flush(cx),
            None => Poll::Ready(Ok(())),
        }
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        if let Some(f) = self.0.as_mut() {
            let r = std::task::ready!(Pin::new(f).poll_flush(cx));
            // dropping the file closes the descriptor once its last write is done
            self.0 = None;
            return Poll::Ready(r);
        }
        Poll::Ready(Ok(()))
    }
}

pub(super) fn run(inv: &Invocation<'_>) -> i32 {
    let Ok(rt) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        eprintln!("goat2-pen pipe: cannot start the runtime");
        return 255;
    };
    let err: Out = Arc::new(std::sync::Mutex::new(io::stderr()));
    let orphaned = AtomicBool::new(false);
    let ch = inv.channel;
    let code = rt.block_on(async {
        let stop = async {
            tokio::select! {
                () = stop_signals() => {}
                () = reader_gone() => orphaned.store(true, Ordering::SeqCst),
            }
        };
        let home_of = |h: &str| {
            if h.is_empty() {
                open_state(ch)
            } else {
                Home::open_dir(tag(ch), std::path::Path::new(h)).map_err(|e| e.to_string())
            }
        };
        pipe_cmd(
            inv.args,
            ch,
            home_of,
            |p: &Peer| session_opener(p, inv.require_pq),
            tokio::io::stdin(),
            ClosingStdout::take(),
            &err,
            stop,
            &orphaned,
        )
        .await
    });
    // a read of stdin may still wait on its blocking thread
    rt.shutdown_background();
    code
}

#[cfg(all(test, unix))]
mod tests {
    use std::sync::Mutex;

    use goat2_pen_node::services::{OpenFailure, Target};
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    use super::super::forward::fixture::*;
    use super::*;

    fn args(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| (*s).to_owned()).collect()
    }

    /// Runs `pipe` with `opener`; the test's ends of stdin and stdout, and the verb.
    fn run_pipe(
        s: &Scratch,
        a: &[&str],
        opener: Option<Arc<FakeOpener>>,
    ) -> (
        tokio::io::DuplexStream,
        tokio::io::DuplexStream,
        tokio::task::JoinHandle<i32>,
        Arc<Mutex<Vec<u8>>>,
    ) {
        let (stdin_t, stdin) = tokio::io::duplex(1 << 16);
        let (stdout, stdout_t) = tokio::io::duplex(1 << 16);
        let (err, eb) = capture();
        let (home, a) = (s.home.clone(), args(a));
        let task = tokio::spawn(async move {
            let orphaned = AtomicBool::new(false);
            let opener_of = move |_: &Peer| opener.map(|o| o as Arc<dyn SessionOpener>);
            pipe_cmd(
                &a,
                Channel::Release,
                move |_| Ok(home),
                opener_of,
                stdin,
                stdout,
                &err,
                std::future::pending(),
                &orphaned,
            )
            .await
        });
        (stdin_t, stdout_t, task, eb)
    }

    async fn code(t: tokio::task::JoinHandle<i32>) -> i32 {
        tokio::time::timeout(WAIT, t).await.unwrap().unwrap()
    }

    #[tokio::test]
    async fn an_exact_service_pipe_writes_ready_and_path_then_carries_bytes() {
        let (s, peer) = scratch();
        let opener = Arc::new(FakeOpener::default());
        let (node, noise) = (peer.node_id(), peer.noise_pub_b64());
        let (mut stdin, mut stdout, t, err) = run_pipe(
            &s,
            &["--node", &node, "--noise", &noise, "@echo"],
            Some(Arc::clone(&opener)),
        );
        stdin.write_all(b"hello").await.unwrap();
        stdin.shutdown().await.unwrap();
        let mut got = Vec::new();
        tokio::time::timeout(WAIT, stdout.read_to_end(&mut got))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(got, b"hello");
        assert_eq!(code(t).await, 0, "{}", text(&err));
        assert_eq!(
            text(&err),
            format!("pen-ready v1 {node} {noise}\npen-path v1 relay wss://relay.example\n")
        );
        let req = opener.requests.lock().unwrap()[0].clone();
        assert_eq!(
            (req.node_id, req.target),
            (node, Target::Service("echo".into()))
        );
    }

    #[tokio::test]
    async fn a_named_tcp_pipe_prints_no_ready_line() {
        let (s, _) = scratch();
        let opener = Arc::new(FakeOpener::default());
        let (mut stdin, mut stdout, t, err) =
            run_pipe(&s, &["node-b", "22"], Some(Arc::clone(&opener)));
        stdin.shutdown().await.unwrap();
        let mut got = Vec::new();
        tokio::time::timeout(WAIT, stdout.read_to_end(&mut got))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(code(t).await, 0);
        assert_eq!(text(&err), "");
        assert_eq!(opener.requests.lock().unwrap()[0].target, Target::Tcp(22));
    }

    /// Arguments, opener, expected error.
    type Case<'a> = (Vec<&'a str>, Option<Arc<FakeOpener>>, String);

    #[tokio::test]
    async fn failures_exit_255_with_go_texts() {
        let (s, peer) = scratch();
        let (node, noise) = (peer.node_id(), peer.noise_pub_b64());
        let cases: Vec<Case<'_>> = vec![
            (
                vec!["--node", &node, "@echo"],
                None,
                "usage: goat2-pen pipe --node <nodeId> --noise <noisePub> (<port> | @<service>)"
                    .into(),
            ),
            (
                vec!["node-b"],
                None,
                "usage: goat2-pen pipe <node> <port>".into(),
            ),
            (
                vec!["--node", &node, "--noise", &noise, "@Echo"],
                None,
                "bad service name \"Echo\"".into(),
            ),
            (vec!["node-b", "0"], None, "bad port \"0\"".into()),
            (
                vec!["--node", &node, "--noise", KEY, "@echo"],
                None,
                format!(
                    "node {node} has a different Noise key in this machine's view than --noise"
                ),
            ),
            (
                vec!["nobody", "22"],
                None,
                "no node named \"nobody\"".into(),
            ),
            (vec!["node-b", "22"], None, NO_OPENER.into()),
            (
                vec!["--node", &node, "--noise", &noise, "@echo"],
                Some(Arc::new(FakeOpener {
                    fail: Some(OpenFailure {
                        code: 4404,
                        error: "x".into(),
                    }),
                    ..FakeOpener::default()
                })),
                "node-b is offline".into(),
            ),
            (
                vec!["--node", &node, "--noise", &noise, "@echo"],
                Some(Arc::new(FakeOpener {
                    fail: Some(OpenFailure {
                        code: 4401,
                        error: "x".into(),
                    }),
                    ..FakeOpener::default()
                })),
                "node-b has Pen older than 1.2, or does not count this machine as a member (4401)"
                    .into(),
            ),
        ];
        for (a, opener, want) in cases {
            let (_i, _o, t, err) = run_pipe(&s, &a, opener);
            assert_eq!(code(t).await, 255, "{a:?}");
            assert_eq!(text(&err), format!("goat2-pen pipe: {want}\n"), "{a:?}");
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_revoke_seen_by_the_daemon_closes_the_session() {
        let (s, peer) = scratch();
        let core = start(&s, &[]).await;
        let opener = Arc::new(FakeOpener {
            hold: true,
            ..FakeOpener::default()
        });
        let (_stdin, _stdout, t, err) = run_pipe(&s, &["node-b", "22"], Some(Arc::clone(&opener)));
        until(|| !opener.held.lock().unwrap().is_empty()).await;
        s.revoke(&core, &peer);
        assert_eq!(code(t).await, 255);
        assert_eq!(
            text(&err),
            format!(
                "goat2-pen pipe: node-b ({}) was revoked from the mesh; session closed\n",
                &peer.node_id()[..8]
            )
        );
        let member = opener.held.lock().unwrap().pop().unwrap();
        let closed = tokio::time::timeout(WAIT, member.recv())
            .await
            .unwrap()
            .unwrap_err();
        assert_eq!(closed.code(), close_code::NOT_ADMITTED);
        // a revoke already in the view opens nothing
        let (_i, _o, t, err) =
            run_pipe(&s, &["node-b", "22"], Some(Arc::new(FakeOpener::default())));
        assert_eq!(code(t).await, 255);
        // (the revoked member is no longer in the view on disk)
        assert_eq!(text(&err), "goat2-pen pipe: no node named \"node-b\"\n");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_error_instead_of_a_watch_line_opens_nothing() {
        let (s, _) = scratch();
        let core = start_with(&s, &[], |o| {
            o.signout_every = std::time::Duration::from_millis(20)
        })
        .await;
        std::fs::write(s.home.path("signout.pending"), b"1\n").unwrap();
        until(|| core.fail_closed().is_some()).await;
        let opener = Arc::new(FakeOpener::default());
        let (_i, _o, t, err) = run_pipe(&s, &["node-b", "22"], Some(Arc::clone(&opener)));
        assert_eq!(code(t).await, 255);
        assert_eq!(text(&err), format!("goat2-pen pipe: {ERR_WATCH_DROPPED}\n"));
        assert!(
            opener.requests.lock().unwrap().is_empty(),
            "nothing was opened"
        );
    }
}
