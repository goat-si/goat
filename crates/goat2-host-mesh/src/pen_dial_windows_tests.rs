//! The host side of op service.dial on Windows, against a stand-in node: an AF_UNIX socket in a scratch folder whose
//! DACL admits only this user, as Pen's own control socket (pen/internal/daemon/control.go:146-157,
//! pen/internal/state/private_windows.go:24-50). The goat2-pen given for a pipe does not exist, so a host that fell back
//! to a pipe fails to open: before this, every Windows host stream ran a `goat2-pen pipe` process (two per bound peer).

use std::io::{BufRead as _, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::mpsc as std_mpsc;
use std::time::Duration;

use goat2_mesh::pen::{PenChannel, PenNode, ServiceTarget, encode_key32};
use socket2::{Domain, SockAddr, Socket, Type};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

use super::*;

const ID: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbb";

fn target() -> ServiceTarget {
    ServiceTarget {
        node_id: ID.into(),
        noise_pub: encode_key32(&[7u8; 32]),
    }
}

/// A release-channel node folder in a fresh temp folder, removed on drop.
struct NodeDir(tempfile::TempDir);

impl NodeDir {
    fn new() -> NodeDir {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("channel"), "release\n").unwrap();
        NodeDir(dir)
    }
    fn node(&self) -> PenNode {
        PenNode {
            dir: self.0.path().to_owned(),
            channel: PenChannel::Release,
        }
    }
    /// A goat2-pen that does not exist: a pipe fallback cannot start.
    fn no_pen(&self) -> PathBuf {
        self.0.path().join("no-such-goat2-pen.exe")
    }
}

/// Pen's state.RestrictFile: replace the file's DACL with one protected ACE for this process's user.
fn restrict_to_user(path: &Path) {
    use std::os::windows::ffi::OsStrExt as _;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::Security::Authorization::{SE_FILE_OBJECT, SetNamedSecurityInfoW};
    use windows_sys::Win32::Security::{
        ACCESS_ALLOWED_ACE, ACL, ACL_REVISION, AddAccessAllowedAce, DACL_SECURITY_INFORMATION,
        GetLengthSid, GetTokenInformation, InitializeAcl, PROTECTED_DACL_SECURITY_INFORMATION,
        TOKEN_QUERY, TOKEN_USER, TokenUser,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    const FILE_ALL_ACCESS: u32 = 0x001F_01FF;
    // SAFETY: every pointer handed to the calls below points into a live buffer sized as the call asks.
    unsafe {
        let mut token: HANDLE = std::ptr::null_mut();
        assert_ne!(
            OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token),
            0
        );
        let mut len = 0u32;
        GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &mut len);
        let mut user = vec![0u64; (len as usize).div_ceil(8)];
        assert_ne!(
            GetTokenInformation(token, TokenUser, user.as_mut_ptr().cast(), len, &mut len),
            0
        );
        CloseHandle(token);
        let sid = (*user.as_ptr().cast::<TOKEN_USER>()).User.Sid;
        let ace = std::mem::size_of::<ACCESS_ALLOWED_ACE>() - std::mem::size_of::<u32>();
        let acl_len =
            (std::mem::size_of::<ACL>() + ace + GetLengthSid(sid) as usize).next_multiple_of(4);
        let mut acl_buf = vec![0u64; acl_len.div_ceil(8)];
        let acl = acl_buf.as_mut_ptr().cast::<ACL>();
        assert_ne!(InitializeAcl(acl, acl_len as u32, ACL_REVISION), 0);
        assert_ne!(
            AddAccessAllowedAce(acl, ACL_REVISION, FILE_ALL_ACCESS, sid),
            0
        );
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        let err = SetNamedSecurityInfoW(
            wide.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            acl,
            std::ptr::null(),
        );
        assert_eq!(err, 0, "SetNamedSecurityInfoW");
    }
}

/// What the stand-in node saw on its one connection.
#[derive(Debug, Default)]
struct Seen {
    request: String,
    /// The stream bytes in the host's frames, in order.
    data: Vec<u8>,
    /// The host's zero-length frame (its half-close) arrived.
    fin: bool,
    /// The socket ended afterwards, by EOF or a reset (the host dropped the stream); a read timeout leaves it false.
    ended: bool,
    /// How the socket's last read ended.
    end: Option<std::io::ErrorKind>,
}

/// A node that answers service.dial with ready, sends `hello` raw, echoes every frame raw, and reports what it saw
/// once the connection ends (bounded by a 10 s read timeout).
fn listen(dir: &NodeDir) -> Socket {
    let path = dir.0.path().join("control.sock");
    let listener = Socket::new(Domain::UNIX, Type::STREAM, None).unwrap();
    listener.bind(&SockAddr::unix(&path).unwrap()).unwrap();
    listener.listen(4).unwrap();
    listener
}

fn node(dir: &NodeDir) -> std_mpsc::Receiver<Seen> {
    let listener = listen(dir);
    restrict_to_user(&dir.0.path().join("control.sock"));
    let (tx, rx) = std_mpsc::channel();
    std::thread::spawn(move || {
        let (conn, _) = listener.accept().unwrap();
        conn.set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let mut seen = Seen::default();
        let mut r = std::io::BufReader::new(conn.try_clone().unwrap());
        r.read_line(&mut seen.request).unwrap();
        let ready = serde_json::json!({
            "t": "ready", "nodeId": ID, "noisePub": encode_key32(&[7u8; 32]),
            "path": "pen-path v1 relay https://r.example",
        });
        (&conn)
            .write_all(format!("{ready}\nhello").as_bytes())
            .unwrap();
        loop {
            let mut len = [0u8; 4];
            if let Err(e) = r.read_exact(&mut len) {
                seen.end = Some(e.kind());
                seen.ended = !matches!(
                    e.kind(),
                    std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
                );
                break;
            }
            let n = u32::from_be_bytes(len) as usize;
            if n == 0 {
                seen.fin = true;
                continue;
            }
            let mut body = vec![0u8; n];
            r.read_exact(&mut body).unwrap();
            (&conn).write_all(&body).unwrap();
            seen.data.extend_from_slice(&body);
        }
        let _ = tx.send(seen);
    });
    rx
}

/// Bounded wait for the node thread's report (it ends on the host's drop, or its own read timeout).
async fn report(rx: std_mpsc::Receiver<Seen>) -> Seen {
    tokio::task::spawn_blocking(move || rx.recv_timeout(Duration::from_secs(15)))
        .await
        .unwrap()
        .expect("the stand-in node reported")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_windows_host_stream_runs_through_the_node_with_no_pipe_process() {
    let dir = NodeDir::new();
    let seen = node(&dir);
    let mut stream = open_pen_service(&dir.node(), &dir.no_pen(), &target(), "goat2")
        .await
        .expect("the node opens the stream (a pipe fallback cannot start: its goat2-pen does not exist)");
    assert!(
        !stream.is_pipe(),
        "a Windows host stream must not run a goat2-pen pipe"
    );

    let mut hello = [0u8; 5];
    tokio::time::timeout(Duration::from_secs(5), stream.read_exact(&mut hello))
        .await
        .expect("the node's bytes arrive")
        .unwrap();
    assert_eq!(&hello, b"hello");
    stream.write_all(b"ping").await.unwrap();
    stream.flush().await.unwrap();
    let mut echo = [0u8; 4];
    tokio::time::timeout(Duration::from_secs(5), stream.read_exact(&mut echo))
        .await
        .expect("the echo arrives")
        .unwrap();
    assert_eq!(&echo, b"ping");
    stream.shutdown().await.unwrap();
    drop(stream);

    let seen = report(seen).await;
    let request: serde_json::Value = serde_json::from_str(seen.request.trim()).unwrap();
    assert_eq!(request["op"], "service.dial");
    assert_eq!(request["nodeId"], ID);
    assert_eq!(request["name"], "goat2");
    assert_eq!(seen.data, b"ping");
    assert!(
        seen.fin,
        "the host's half-close reached the node as the FIN frame"
    );
    assert!(
        seen.ended,
        "dropping the stream ended the node's connection: {:?}",
        seen.end
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dropped_windows_stream_ends_the_nodes_session_without_a_fin() {
    let dir = NodeDir::new();
    let seen = node(&dir);
    let mut stream = open_pen_service(&dir.node(), &dir.no_pen(), &target(), "goat2")
        .await
        .expect("the node opens the stream");
    let mut hello = [0u8; 5];
    tokio::time::timeout(Duration::from_secs(5), stream.read_exact(&mut hello))
        .await
        .expect("the node's bytes arrive")
        .unwrap();
    // A link that goes away (peer offline, host stopping) drops its stream without a half-close.
    drop(stream);
    let seen = report(seen).await;
    assert!(!seen.fin, "a drop is not a half-close");
    assert!(
        seen.ended,
        "the node saw the stream end, so its session is aborted: {:?}",
        seen.end
    );
}

/// A control socket whose file admits more than this user (here: the temp folder's inherited DACL) is never used: the
/// host sends it nothing and falls back to the pipe (which fails here: there is no goat2-pen).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_socket_others_can_reach_gets_nothing_and_the_host_falls_back_to_the_pipe() {
    let dir = NodeDir::new();
    let listener = listen(&dir);
    listener.set_nonblocking(true).unwrap();
    let open = open_pen_service(&dir.node(), &dir.no_pen(), &target(), "goat2").await;
    assert!(
        matches!(
            open,
            Err(PenOpenError::Pipe(goat2_mesh::pen::OpenError::Spawn(_)))
        ),
        "expected the pipe fallback"
    );
    match listener.accept() {
        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
        other => panic!(
            "the shared socket was connected to: {:?}",
            other.map(|_| ())
        ),
    }
}
