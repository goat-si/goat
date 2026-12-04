//! The Windows control socket against a real AF_UNIX listener in a temp folder, set up like Pen's own
//! (pen/internal/daemon/control.go:146-157: `net.Listen("unix")`, then state.RestrictFile gives the socket file
//! one protected ACE for its user, pen/internal/state/private_windows.go:24-50).

use super::super::home::PenChannel;
use super::*;
use socket2::{Domain, SockAddr, Socket, Type};
use std::io::{BufRead as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::mpsc as std_mpsc;

/// A release-channel node folder in a fresh temp folder, removed on drop.
struct NodeDir {
    dir: PathBuf,
}

impl NodeDir {
    fn new(tag: &str) -> NodeDir {
        let dir = std::env::temp_dir().join(format!("goat2-mesh-ctl-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("channel"), "release\n").unwrap();
        NodeDir { dir }
    }
    fn node(&self) -> PenNode {
        PenNode {
            dir: self.dir.clone(),
            channel: PenChannel::Release,
        }
    }
    fn socket(&self) -> PathBuf {
        self.dir.join("control.sock")
    }
}

impl Drop for NodeDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn listen(path: &Path) -> Socket {
    let s = Socket::new(Domain::UNIX, Type::STREAM, None).unwrap();
    s.bind(&SockAddr::unix(path).unwrap()).unwrap();
    s.listen(4).unwrap();
    s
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

/// A node that takes one connection: it answers the request line with `answer`, then reports the
/// request and whether the client's end reached it as EOF.
fn serve_once(listener: Socket, answer: &'static str) -> std_mpsc::Receiver<(String, bool)> {
    let (tx, rx) = std_mpsc::channel();
    std::thread::spawn(move || {
        let (conn, _) = listener.accept().unwrap();
        conn.set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let mut r = std::io::BufReader::new(conn.try_clone().unwrap());
        let mut req = String::new();
        r.read_line(&mut req).unwrap();
        (&conn).write_all(answer.as_bytes()).unwrap();
        let mut rest = String::new();
        let eof = matches!(r.read_line(&mut rest), Ok(0));
        let _ = tx.send((req, eof));
    });
    rx
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn connect_reaches_an_owner_only_socket_and_a_dropped_stream_ends_the_connection() {
    let d = NodeDir::new("talk");
    let listener = listen(&d.socket());
    restrict_to_user(&d.socket());
    let served = serve_once(listener, "{\"nodeId\":\"n1\"}\n");
    let stream = connect(&d.node()).await.expect("connect");
    let (read, mut write) = tokio::io::split(stream);
    write.write_all(b"{\"op\":\"status\"}\n").await.unwrap();
    let mut r = BufReader::new(read);
    let answer = read_answer(&mut r).await.unwrap().expect("an answer");
    assert_eq!(answer["nodeId"], "n1");
    drop(r);
    drop(write);
    let (req, eof) = served
        .recv_timeout(Duration::from_secs(10))
        .expect("the node saw the client go");
    assert_eq!(req, "{\"op\":\"status\"}\n");
    assert!(eof, "a dropped stream reaches the node as EOF");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_registration_over_the_windows_socket_lives_until_dropped() {
    let d = NodeDir::new("reg");
    let listener = listen(&d.socket());
    restrict_to_user(&d.socket());
    let served = serve_once(
        listener,
        "{\"t\":\"registered\",\"id\":\"r1\",\"name\":\"goat2\",\"port\":4100}\n",
    );
    let reg = register(
        &d.node(),
        "goat2",
        4100,
        &ServiceKey::from_bytes([0x11; 32]),
    )
    .await
    .expect("registered");
    assert_eq!(reg.id, "r1");
    drop(reg);
    let (req, eof) = served
        .recv_timeout(Duration::from_secs(10))
        .expect("the node saw the holder go");
    assert!(req.contains("\"op\":\"service.register\""), "{req}");
    assert!(
        eof,
        "dropping the registration closes it on the node (CONTRACT \"Registration\")"
    );
}

#[tokio::test]
async fn connect_refuses_a_socket_other_accounts_can_reach() {
    let d = NodeDir::new("open");
    // Not restricted: the temp folder's inherited DACL also admits SYSTEM and Administrators.
    let _listener = listen(&d.socket());
    let err = connect(&d.node())
        .await
        .expect_err("a socket others can reach is refused");
    assert!(
        matches!(&err, ControlError::Io(e) if e.kind() == std::io::ErrorKind::PermissionDenied),
        "{err:?}"
    );
}

#[tokio::test]
async fn connect_without_a_socket_is_no_node() {
    let d = NodeDir::new("none");
    let err = connect(&d.node()).await.expect_err("no node");
    assert!(matches!(err, ControlError::NoNode(_)), "{err:?}");
}

#[tokio::test]
async fn a_socket_file_nobody_listens_on_is_no_node() {
    let d = NodeDir::new("stale");
    drop(listen(&d.socket())); // the file stays, as after a node that crashed
    assert!(d.socket().exists());
    restrict_to_user(&d.socket());
    let err = connect(&d.node()).await.expect_err("no node");
    assert!(matches!(err, ControlError::NoNode(_)), "{err:?}");
}
/// A node that takes one connection, reads the request line and then neither answers nor closes; it reports
/// when the connection ended on our side.
fn serve_silent(listener: Socket, read_more: bool) -> std_mpsc::Receiver<()> {
    let (tx, rx) = std_mpsc::channel();
    std::thread::spawn(move || {
        let (conn, _) = listener.accept().unwrap();
        conn.set_read_timeout(Some(Duration::from_secs(30)))
            .unwrap();
        let mut r = std::io::BufReader::new(conn.try_clone().unwrap());
        let mut req = String::new();
        r.read_line(&mut req).unwrap();
        if read_more {
            let mut rest = Vec::new();
            let _ = std::io::Read::read_to_end(&mut r, &mut rest);
        } else {
            // stop reading: our writes fill the socket and block until the connection is shut down
            std::thread::sleep(Duration::from_secs(30));
        }
        let _ = tx.send(());
    });
    rx
}

async fn bridge_threads_end(threads: &std::sync::atomic::AtomicUsize) -> bool {
    for _ in 0..100 {
        if threads.load(std::sync::atomic::Ordering::SeqCst) == 0 {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    false
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dropped_stream_ends_the_bridge_while_the_node_stays_silent() {
    let d = NodeDir::new("silent");
    let listener = listen(&d.socket());
    restrict_to_user(&d.socket());
    let _served = serve_silent(listener, true);
    let mut stream = connect(&d.node()).await.expect("connect");
    let threads = stream.bridge_threads();
    stream.write_all(b"{\"op\":\"status\"}\n").await.unwrap();
    assert_eq!(threads.load(std::sync::atomic::Ordering::SeqCst), 2);
    drop(stream);
    assert!(
        bridge_threads_end(&threads).await,
        "both bridge threads end within 5 s of the drop, though the node never answers"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dropped_stream_ends_the_bridge_while_the_node_stops_reading() {
    let d = NodeDir::new("full");
    let listener = listen(&d.socket());
    restrict_to_user(&d.socket());
    let _served = serve_silent(listener, false);
    let stream = connect(&d.node()).await.expect("connect");
    let threads = stream.bridge_threads();
    let writer = tokio::spawn(async move {
        let mut stream = stream;
        stream.write_all(b"{\"op\":\"status\"}\n").await.unwrap();
        // far more than the socket and the bridge hold: this blocks until the connection is shut down
        let _ = stream.write_all(&vec![b'x'; 16 << 20]).await;
    });
    tokio::time::sleep(Duration::from_millis(500)).await;
    writer.abort();
    let _ = writer.await;
    assert!(
        bridge_threads_end(&threads).await,
        "both bridge threads end within 5 s of the drop, though the node stopped reading"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn data_written_before_a_drop_still_reaches_the_node() {
    let d = NodeDir::new("drain");
    let listener = listen(&d.socket());
    restrict_to_user(&d.socket());
    let (tx, rx) = std_mpsc::channel();
    std::thread::spawn(move || {
        let (conn, _) = listener.accept().unwrap();
        conn.set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        // a slow node: 4 KiB every 10 ms, so the bridge still holds bytes when the caller drops the stream
        let mut total = 0;
        let mut chunk = [0u8; 4096];
        loop {
            match std::io::Read::read(&mut &conn, &mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => total += n,
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = tx.send(total);
    });
    let mut stream = connect(&d.node()).await.expect("connect");
    let threads = stream.bridge_threads();
    stream.write_all(&vec![b'x'; 1 << 20]).await.unwrap();
    drop(stream);
    assert_eq!(
        rx.recv_timeout(Duration::from_secs(10))
            .expect("the node read to EOF"),
        1 << 20,
        "every byte written before the drop reaches the node, as on a Unix socket"
    );
    assert!(bridge_threads_end(&threads).await);
}
