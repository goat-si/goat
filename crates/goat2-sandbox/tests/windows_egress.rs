//! Host lists on Windows, with the real launcher, a real container and the real network rules.
//!
//! A copy of this test program runs inside and works through a list of steps. What it says comes back on lines
//! that begin with "=> ". Servers outside count who reaches them.
#![cfg(windows)]

use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

const STEPS: &str = "GOAT2_INSIDE_STEPS";
/// What the program inside sends, so that nobody else's datagram is taken for one of its own.
const FROM_INSIDE: &[u8] = b"goat2-from-inside-the-container";

/// What the program inside does. Outside it has no steps and does nothing.
#[test]
#[ignore = "runs inside the container, started by the other tests"]
fn inside() {
    let Ok(steps) = std::env::var(STEPS) else {
        return;
    };
    for step in steps.lines() {
        let words: Vec<&str> = step.split('|').collect();
        let answer = match words.as_slice() {
            ["tcp", address] => {
                match TcpStream::connect_timeout(&address.parse().unwrap(), Duration::from_secs(2))
                {
                    Ok(_) => "open".to_owned(),
                    Err(error) => error
                        .raw_os_error()
                        .map_or("silent".to_owned(), |code| code.to_string()),
                }
            }
            ["udp", port, address] => {
                let Ok(socket) = UdpSocket::bind(format!("127.0.0.1:{port}")) else {
                    println!("\n=> taken");
                    continue;
                };
                let _ = socket.send_to(FROM_INSIDE, address);
                socket
                    .set_read_timeout(Some(Duration::from_secs(1)))
                    .unwrap();
                socket
                    .recv_from(&mut [0; 16])
                    .map_or("silent", |_| "answered")
                    .to_owned()
            }
            ["lookup", name] => std::net::ToSocketAddrs::to_socket_addrs(&(*name, 80))
                .map_or("unknown", |_| "known")
                .to_owned(),
            // Without the credential in the variable.
            ["bare-proxy", target] => {
                let mut stream = TcpStream::connect(("127.0.0.1", proxy_port())).unwrap();
                write!(stream, "CONNECT {target} HTTP/1.1\r\n\r\n").unwrap();
                let mut head = [0; 12];
                stream.read_exact(&mut head).unwrap();
                String::from_utf8_lossy(&head[9..]).into_owned()
            }
            ["proxy6"] => said(TcpStream::connect((Ipv6Addr::LOCALHOST, proxy_port()))),
            ["curl", form, url] => {
                let mut curl = Command::new("curl.exe");
                curl.args([
                    "-s",
                    "-o",
                    "body",
                    "-m",
                    "20",
                    "-w",
                    &format!("=> %{{{form}}}\n"),
                    url,
                ]);
                curl.status().unwrap();
                continue;
            }
            ["write", path] => said(std::fs::write(path, "changed")),
            ["append", path] => said(std::fs::File::options().append(true).open(path)),
            ["read", path] => said(std::fs::read(path)),
            ["remove", path] => said(std::fs::remove_file(path)),
            ["rename", from, to] => said(std::fs::rename(from, to)),
            ["env", key] => std::env::var(key).unwrap_or("nothing".to_owned()),
            ["wait-for", path] => {
                let until = Instant::now() + Duration::from_secs(60);
                while !Path::new(path).exists() && Instant::now() < until {
                    // discipline-allow: test-fixed-sleep one step of a bounded poll for the other side
                    std::thread::sleep(Duration::from_millis(20));
                }
                continue;
            }
            ["child", rest @ ..] => {
                let status = Command::new(std::env::current_exe().unwrap())
                    .args(["--exact", "inside", "--ignored", "--nocapture"])
                    .env(STEPS, rest.join("|").replace('!', "\n").replace('^', "|"))
                    .status();
                said(status.map(|status| assert!(status.success())))
            }
            ["exit", code] => std::process::exit(code.parse().unwrap()),
            _ => panic!("unknown step {step}"),
        };
        println!("\n=> {answer}");
    }
}

fn said<T>(result: std::io::Result<T>) -> String {
    match result {
        Ok(_) => "done".to_owned(),
        Err(error) => error
            .raw_os_error()
            .map_or(error.to_string(), |code| code.to_string()),
    }
}

fn proxy_port() -> u16 {
    let url = std::env::var("HTTPS_PROXY").unwrap();
    url.rsplit(':').next().unwrap().parse().unwrap()
}

/// Windows refuses a file or a connection.
const DENIED: &str = "5";
const NO_CONNECTION: [&str; 2] = ["10013", "10051"];

struct Bench {
    _root: tempfile::TempDir,
    program: PathBuf,
    ws: PathBuf,
}

impl Bench {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let bin = root.path().join("bin");
        let ws = root.path().join("ws");
        std::fs::create_dir(&bin).unwrap();
        std::fs::create_dir(&ws).unwrap();
        let program = bin.join("inside.exe");
        std::fs::copy(std::env::current_exe().unwrap(), &program).unwrap();
        Self {
            _root: root,
            program,
            ws,
        }
    }

    fn policy(&self, network: Value) -> Value {
        json!({
            "read_paths": [self.program.parent().unwrap()],
            "write_paths": [self.ws],
            "working_dir": self.ws,
            "network": network,
            "allow_fork": true,
            "env": {"allow_keys": ["PATH"]},
        })
    }

    fn start(&self, mut policy: Value, steps: &[&str]) -> Child {
        policy["env"]["set"] = json!({STEPS: steps.join("\n")});
        launch(
            &policy,
            &self.program,
            &["--exact", "inside", "--ignored", "--nocapture"],
        )
    }

    fn run(&self, policy: Value, steps: &[&str]) -> Vec<String> {
        answers(&self.start(policy, steps).wait_with_output().unwrap())
    }
}

/// What the program inside said. A launch that was refused fails the test with the launcher's reason.
fn answers(out: &Output) -> Vec<String> {
    let error = String::from_utf8_lossy(&out.stderr);
    assert!(
        !error.contains("Windows stores the variables"),
        "this computer stores credentials in its environment, so no launch can be tested here: {error}"
    );
    assert!(
        out.status.success(),
        "{}\n{error}\n{}",
        out.status,
        String::from_utf8_lossy(&out.stdout)
    );
    let said = String::from_utf8_lossy(&out.stdout);
    said.lines()
        .filter_map(|line| line.trim_end().strip_prefix("=> ").map(str::to_owned))
        .collect()
}

fn launch(policy: &Value, program: &Path, args: &[&str]) -> Child {
    let mut child = Command::new(env!("CARGO_BIN_EXE_goat2-sandbox-exec"))
        .args(["--policy-stdin", "--"])
        .arg(program)
        .args(args)
        .env("NO_PROXY", "*")
        .env("GOAT2_TEST_CANARY", "not for the program")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // The pipe closes at the end of the statement, which is the end of the policy.
    child
        .stdin
        .take()
        .unwrap()
        .write_all(policy.to_string().as_bytes())
        .unwrap();
    child
}

fn refusal(policy: &Value, program: &Path) -> String {
    let out = launch(policy, program, &[]).wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let error = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(error.starts_with("goat2-sandbox-exec: "), "{error}");
    error
}

fn list(hosts: &[&str], ports: &[u16]) -> Value {
    json!({"mode": "allowlist", "hosts": hosts, "ports": ports})
}

/// A server outside that counts who reaches it.
fn server(ip: IpAddr) -> (SocketAddr, Arc<AtomicUsize>) {
    let listener = TcpListener::bind((ip, 0)).unwrap();
    let address = listener.local_addr().unwrap();
    let seen = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&seen);
    std::thread::spawn(move || {
        for _ in listener.incoming().flatten() {
            count.fetch_add(1, Ordering::SeqCst);
        }
    });
    (address, seen)
}

#[test]
fn the_proxy_answers_for_the_list_and_refuses_the_rest() {
    let bench = Bench::new();
    let policy = bench.policy(list(&["localhost", "*.listed.invalid"], &[443, 80]));
    let said = bench.run(
        policy,
        &[
            "curl|http_connect|https://unlisted.invalid",
            "curl|http_connect|https://listed.invalid",
            "curl|http_connect|https://a.listed.invalid:444",
            // Listed, but never a public address.
            "curl|http_connect|https://localhost",
            "curl|http_code|http://unlisted.invalid/",
            "bare-proxy|a.listed.invalid:443",
            "proxy6",
            // It passes the list, and then there is no such host.
            "curl|http_connect|https://a.listed.invalid",
        ],
    );
    assert_eq!(
        said,
        ["403", "403", "403", "403", "403", "407", "done", "502"]
    );
}

#[test]
fn nothing_leads_around_the_proxy() {
    let bench = Bench::new();
    let (v4, seen4) = server(Ipv4Addr::LOCALHOST.into());
    let (v6, seen6) = server(Ipv6Addr::LOCALHOST.into());
    let datagrams = UdpSocket::bind("127.0.0.1:0").unwrap();
    let udp = datagrams.local_addr().unwrap();
    // The servers do hear others.
    for address in [v4, v6] {
        TcpStream::connect(address).unwrap();
    }
    // It stays open, so the program inside cannot get its port: see the end of this test.
    let outside = UdpSocket::bind("127.0.0.1:0").unwrap();
    outside.send_to(b"outside", udp).unwrap();
    datagrams
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    assert_eq!(datagrams.recv_from(&mut [0; 16]).unwrap().0, 7);
    let steps = [
        format!("tcp|{v4}"),
        format!("tcp|{v6}"),
        format!("udp|0|{udp}"),
        "tcp|192.0.2.1:443".to_owned(),
        "tcp|[2001:db8::1]:443".to_owned(),
        format!("child|tcp^{v4}!tcp^192.0.2.1:443"),
    ];
    let steps: Vec<&str> = steps.iter().map(String::as_str).collect();
    for network in [list(&["*.listed.invalid"], &[443]), json!({"mode": "deny"})] {
        let said = bench.run(bench.policy(network), &steps);
        assert_eq!(said[..3], ["silent"; 3], "{said:?}");
        assert!(NO_CONNECTION.contains(&said[3].as_str()), "{said:?}");
        assert!(NO_CONNECTION.contains(&said[4].as_str()), "{said:?}");
        // The child says its part before its parent says that it is done.
        assert_eq!(said[5], "silent", "{said:?}");
        assert!(NO_CONNECTION.contains(&said[6].as_str()), "{said:?}");
        assert_eq!(said[7], "done", "{said:?}");
    }
    assert_eq!(
        (seen4.load(Ordering::SeqCst), seen6.load(Ordering::SeqCst)),
        (1, 1)
    );
    datagrams.set_nonblocking(true).unwrap();
    let from_inside = || {
        let mut got = [0; 256];
        let mut ports = Vec::new();
        while let Ok((length, from)) = datagrams.recv_from(&mut got) {
            // Other programs may send something to a port that was theirs before.
            if &got[..length] == FROM_INSIDE {
                ports.push(from.port());
            }
        }
        ports
    };
    assert_eq!(from_inside(), [0; 0], "a datagram got out");

    // A known limit: for a while Windows lets a datagram pass between two ports of this computer that a program
    // outside just used. It must not reach further than that pair, and a system that closes it is fine too.
    let used = outside.local_addr().unwrap().port();
    drop(outside);
    let steps = [format!("udp|{used}|{udp}"), format!("udp|0|{udp}")];
    let steps: Vec<&str> = steps.iter().map(String::as_str).collect();
    bench.run(bench.policy(json!({"mode": "deny"})), &steps);
    let ports = from_inside();
    eprintln!(
        "from a port that was used outside: {} datagrams",
        ports.len()
    );
    assert!(
        ports.iter().all(|port| *port == used),
        "{ports:?}, not only {used}"
    );
}

fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
    let until = Instant::now() + Duration::from_secs(60);
    while !done() {
        // discipline-allow: test-wall-clock the bound of a poll, not a deadline under test
        assert!(Instant::now() < until, "waited too long for {what}");
        // discipline-allow: test-fixed-sleep one step of a bounded poll
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn containers_of(pid: u32) -> usize {
    let packages = Path::new(&std::env::var_os("LOCALAPPDATA").unwrap()).join("Packages");
    let start = format!("goat2.sandbox.{pid}.");
    let names = std::fs::read_dir(packages).unwrap().flatten();
    names
        .filter(|entry| entry.file_name().to_string_lossy().starts_with(&start))
        .count()
}

#[test]
fn others_cannot_use_the_proxy_and_a_running_container_is_left_alone() {
    let bench = Bench::new();
    let policy = bench.policy(list(&["*.listed.invalid"], &[443]));
    let steps = ["write|started", "env|HTTPS_PROXY", "wait-for|go"];
    let mut child = bench.start(policy.clone(), &steps);
    let mut lines = std::io::BufRead::lines(std::io::BufReader::new(child.stdout.take().unwrap()));
    let url = lines
        .by_ref()
        .map_while(Result::ok)
        .find_map(|line| line.strip_prefix("=> http://").map(str::to_owned))
        .expect("the program names its proxy");
    let port: u16 = url.rsplit(':').next().unwrap().parse().unwrap();
    for ip in [
        IpAddr::from(Ipv4Addr::LOCALHOST),
        Ipv6Addr::LOCALHOST.into(),
    ] {
        let tried = TcpStream::connect_timeout(&(ip, port).into(), Duration::from_millis(500));
        assert!(
            tried.is_err(),
            "a program outside reached the proxy on {ip}"
        );
    }
    // Neither can another container, and it does not take this one for a leftover.
    let said = bench.run(policy, &[&format!("tcp|127.0.0.1:{port}")]);
    assert_eq!(said, ["silent"]);
    assert_eq!(containers_of(child.id()), 1);
    std::fs::write(bench.ws.join("go"), "").unwrap();
    lines.for_each(drop);
    assert!(child.wait().unwrap().success());
    assert_eq!(containers_of(child.id()), 0);
}

#[test]
fn everything_ends_with_the_launcher_and_the_next_launch_cleans_up() {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
    };

    let bench = Bench::new();
    let policy = bench.policy(list(&["*.listed.invalid"], &[443]));
    let mut child = bench.start(policy.clone(), &["child|write^grandchild!wait-for^never"]);
    wait_for("the grandchild", || bench.ws.join("grandchild").exists());
    let inside: Vec<OwnedHandle> = processes_named("inside.exe", &bench.program)
        .into_iter()
        // SAFETY: plain call. The handle is owned at once.
        .map(|pid| unsafe {
            OwnedHandle::from_raw_handle(OpenProcess(PROCESS_SYNCHRONIZE, 0, pid))
        })
        .collect();
    assert_eq!(inside.len(), 2, "the program and its child");
    let launcher = child.id();
    child.kill().unwrap();
    child.wait().unwrap();
    for process in &inside {
        // SAFETY: a live handle.
        let ended = unsafe { WaitForSingleObject(process.as_raw_handle(), 20_000) };
        assert_eq!(ended, 0, "a process outlived the launcher");
    }
    // The first try can come while Windows still lets go of the container's folder.
    wait_for("the left container to go", || {
        bench.run(policy.clone(), &["write|again"]);
        containers_of(launcher) == 0
    });
}

/// The processes that run "program", which has a folder of its own.
fn processes_named(name: &str, program: &Path) -> Vec<u32> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
    };

    let program = std::fs::canonicalize(program).unwrap();
    let mut found = Vec::new();
    // SAFETY: a snapshot that is closed below, and structures of the sizes that are given.
    unsafe {
        let all = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        assert_ne!(all, INVALID_HANDLE_VALUE);
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        let mut more = Process32FirstW(all, &mut entry);
        while more != 0 {
            let length = entry
                .szExeFile
                .iter()
                .position(|unit| *unit == 0)
                .unwrap_or(0);
            if String::from_utf16_lossy(&entry.szExeFile[..length]).eq_ignore_ascii_case(name) {
                let process =
                    OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, entry.th32ProcessID);
                let mut image = [0u16; 1024];
                let mut size = image.len() as u32;
                if QueryFullProcessImageNameW(process, 0, image.as_mut_ptr(), &mut size) != 0 {
                    let image = String::from_utf16_lossy(&image[..size as usize]);
                    if std::fs::canonicalize(image).is_ok_and(|image| image == program) {
                        found.push(entry.th32ProcessID);
                    }
                }
                CloseHandle(process);
            }
            more = Process32NextW(all, &mut entry);
        }
        CloseHandle(all);
    }
    found
}

fn git(folder: &Path, args: &[&str]) {
    let done = Command::new("git")
        .arg("-C")
        .arg(folder)
        .args(args)
        .output()
        .unwrap();
    assert!(done.status.success(), "{done:?}");
}

#[test]
fn control_files_stay_and_the_workspace_can_be_written() {
    let bench = Bench::new();
    git(&bench.ws, &["init", "-q"]);
    std::fs::write(bench.ws.join("file"), "old").unwrap();
    std::fs::write(bench.ws.join(".git/hooks/pre-commit"), "old").unwrap();
    let policy = bench.policy(list(&["*.listed.invalid"], &[443]));
    let steps = [
        "write|file",
        "write|new",
        "rename|new|newer",
        "remove|newer",
        "read|.git/config",
        "write|.git/config",
        "append|.git/config",
        "write|.git/hooks/pre-commit",
        "write|.git/hooks/post-commit",
        "remove|.git/hooks/pre-commit",
        "write|planted",
        "rename|planted|.git/config",
        "rename|planted|.git/hooks/post-commit",
        "rename|.git/hooks|.git/old",
        "rename|.git|old",
        "write|.claude/settings.json",
        "rename|.claude|old",
        "write|.goat2/x",
        "write|.cursor/x",
    ];
    let wanted: Vec<&str> = std::iter::repeat_n("done", 5)
        .chain([DENIED; 5])
        .chain(["done"])
        .chain([DENIED; 8])
        .collect();
    assert_eq!(bench.run(policy.clone(), &steps), wanted);

    // Git replaces its config by a new file, and it still works on the repository.
    git(&bench.ws, &["config", "user.name", "somebody"]);
    git(&bench.ws, &["status"]);
    // The user can change everything, and brings a file whose permissions came from the workspace.
    std::fs::write(bench.ws.join(".git/hooks/pre-commit"), "mine").unwrap();
    std::fs::write(bench.ws.join("carried"), "mine").unwrap();
    std::fs::rename(
        bench.ws.join("carried"),
        bench.ws.join(".git/hooks/post-merge"),
    )
    .unwrap();
    std::fs::write(bench.ws.join(".claude/settings.json"), "{}").unwrap();
    let again = [
        "append|.git/config",
        "append|.git/hooks/pre-commit",
        "append|.git/hooks/post-merge",
        "append|.claude/settings.json",
        "read|.git/hooks/post-merge",
        "append|file",
    ];
    let said = bench.run(policy.clone(), &again);
    assert_eq!(said, [DENIED, DENIED, DENIED, DENIED, "done", "done"]);

    // A launch that may only read the same folder can read all of it and write nothing.
    let mut reader = policy;
    reader["write_paths"] = json!([]);
    reader["read_paths"]
        .as_array_mut()
        .unwrap()
        .push(json!(bench.ws));
    let said = bench.run(
        reader,
        &[
            "read|.git/config",
            "read|file",
            "append|file",
            "write|other",
        ],
    );
    assert_eq!(said, ["done", "done", DENIED, DENIED]);
}

/// Run icacls, which takes SIDs and speaks the language of the computer.
fn icacls(path: &Path, args: &[&str]) {
    let done = Command::new("icacls.exe")
        .arg(path)
        .args(args)
        .output()
        .unwrap();
    assert!(done.status.success(), "{done:?}");
}

const ALL_CONTAINERS: &str = "*S-1-15-2-1:(OI)(CI)";

#[test]
fn a_launch_is_refused_where_every_container_can_get_around_it() {
    let grant =
        |path: &Path, rights: &str| icacls(path, &["/grant", &format!("{ALL_CONTAINERS}{rights}")]);
    let refused = |bench: &Bench| {
        let said = refusal(&bench.policy(json!({"mode": "deny"})), &bench.program);
        assert!(said.contains("let every container change it"), "{said}");
    };
    // The workspace, the folder it lies in, and a folder on the way to a repository's git folder.
    for rights in ["M", "F", "(WD)", "(DE)", "(DC)"] {
        let bench = Bench::new();
        grant(&bench.ws, rights);
        refused(&bench);
    }
    let bench = Bench::new();
    grant(bench.ws.parent().unwrap(), "(AD)");
    refused(&bench);
    let bench = Bench::new();
    let inner = bench.ws.join("meta");
    std::fs::create_dir(&inner).unwrap();
    git(
        &bench.ws,
        &["init", "-q", "--separate-git-dir", "meta/repo.git"],
    );
    icacls(&inner, &["/grant", "*S-1-15-2-1:(DE)"]);
    refused(&bench);

    // What is only inside a protected folder is closed with it.
    let bench = Bench::new();
    let policy = bench.policy(json!({"mode": "deny"}));
    git(&bench.ws, &["init", "-q"]);
    grant(&bench.ws.join(".git/hooks"), "F");
    let steps = [
        "write|.git/hooks/post-commit",
        "rename|.git/hooks|.git/x",
        "rename|.git|x",
        "write|file",
    ];
    assert_eq!(
        bench.run(policy.clone(), &steps),
        [DENIED, DENIED, DENIED, "done"]
    );

    let hidden = bench.ws.with_file_name("hidden");
    std::fs::create_dir(&hidden).unwrap();
    let mut masked = policy;
    masked["masked_paths"] = json!([hidden]);
    assert_eq!(bench.run(masked.clone(), &["write|file"]), ["done"]);
    grant(&hidden, "RX");
    assert!(refusal(&masked, &bench.program).contains("open it to every container"));
}

/// Give a file or folder exactly the list that "sddl" describes.
fn set_list(path: &Path, sddl: &str) {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW;
    use windows_sys::Win32::Security::{DACL_SECURITY_INFORMATION, SetFileSecurityW};

    let wide = |text: &std::ffi::OsStr| text.encode_wide().chain([0]).collect::<Vec<u16>>();
    let (name, text) = (wide(path.as_os_str()), wide(sddl.as_ref()));
    let mut descriptor = std::ptr::null_mut();
    // SAFETY: NUL-terminated texts and an out pointer. The descriptor is freed once.
    unsafe {
        let read = ConvertStringSecurityDescriptorToSecurityDescriptorW(
            text.as_ptr(),
            1,
            &mut descriptor,
            std::ptr::null_mut(),
        );
        assert_ne!(read, 0, "{}", std::io::Error::last_os_error());
        let set = SetFileSecurityW(name.as_ptr(), DACL_SECURITY_INFORMATION, descriptor);
        assert_ne!(set, 0, "{}", std::io::Error::last_os_error());
        LocalFree(descriptor);
    }
}

/// Everybody outside has full access, containers may read, and more under a condition that always holds.
const OPEN_IF: &str =
    "D:P(A;OICI;FA;;;WD)(A;OICI;0x1200a9;;;AC)(XA;OICI;FA;;;AC;(!(Member_of {SID(BG)})))";
/// The same with an entry of the type that directories of users have.
const OPEN_OBJECT: &str =
    "D:P(A;OICI;FA;;;WD)(OA;OICI;FA;bf967a86-0de6-11d0-a285-00aa003049e2;;AC)";

#[test]
fn entries_of_other_types_open_nothing_that_is_protected() {
    let deny = || json!({"mode": "deny"});
    let bench = Bench::new();
    git(&bench.ws, &["init", "-q"]);
    // As if a program had made them in the workspace and the user moved them here.
    let settings = bench.ws.join(".claude/skill");
    let hook = bench.ws.join(".git/hooks/post-commit");
    std::fs::create_dir_all(&settings).unwrap();
    std::fs::write(settings.join("SKILL.md"), "").unwrap();
    std::fs::write(&hook, "").unwrap();
    for path in [&settings, &settings.join("SKILL.md"), &hook] {
        set_list(path, OPEN_IF);
    }
    let steps = [
        "append|.claude/skill/SKILL.md",
        "write|.claude/skill/new",
        "append|.git/hooks/post-commit",
        "read|.git/hooks/post-commit",
    ];
    assert_eq!(
        bench.run(bench.policy(deny()), &steps),
        [DENIED, DENIED, DENIED, "done"]
    );
    set_list(&hook, OPEN_OBJECT);
    assert!(refusal(&bench.policy(deny()), &bench.program).contains("unusual type"));

    for list in [OPEN_IF, OPEN_OBJECT] {
        let bench = Bench::new();
        set_list(&bench.ws, list);
        let said = refusal(&bench.policy(deny()), &bench.program);
        assert!(said.contains("let every container change it"), "{said}");
        let left = std::fs::read_dir(&bench.ws).unwrap().count();
        assert_eq!(left, 0, "a refused launch made something");
    }
}

#[test]
fn what_a_launch_may_only_read_is_not_open_to_every_container() {
    let bench = Bench::new();
    let outside = bench.ws.with_file_name("outside");
    std::fs::create_dir(&outside).unwrap();
    let mut policy = bench.policy(json!({"mode": "deny"}));
    policy["read_paths"]
        .as_array_mut()
        .unwrap()
        .push(json!(outside));
    assert_eq!(bench.run(policy.clone(), &["write|../outside/x"]), [DENIED]);
    // Who can change the folder above can put another one in its place.
    let above = bench.ws.with_file_name("above");
    std::fs::create_dir_all(above.join("read")).unwrap();
    icacls(&above, &["/grant", "*S-1-15-2-1:(DC)"]);
    let mut below = policy.clone();
    below["read_paths"][1] = json!(above.join("read"));
    assert!(refusal(&below, &bench.program).contains("let every container change it"));
    icacls(&outside, &["/grant", &format!("{ALL_CONTAINERS}M")]);
    assert!(refusal(&policy, &bench.program).contains("let every container change it"));

    // The git folder that a linked worktree shares lies outside, and no path of the policy names it.
    for open in ["main", "main/.git", "main/.git/hooks", "main/.git/config"] {
        let bench = Bench::new();
        let root = bench.ws.parent().unwrap();
        let main = root.join("main");
        std::fs::create_dir(&main).unwrap();
        git(&main, &["init", "-q"]);
        std::fs::create_dir_all(main.join(".git/hooks")).unwrap();
        let own = main.join(".git/worktrees/ws");
        std::fs::create_dir_all(&own).unwrap();
        std::fs::write(own.join("commondir"), "../..\n").unwrap();
        std::fs::write(own.join("HEAD"), "ref: refs/heads/x\n").unwrap();
        std::fs::write(bench.ws.join(".git"), "gitdir: ../main/.git/worktrees/ws\n").unwrap();
        let policy = bench.policy(json!({"mode": "deny"}));
        assert_eq!(bench.run(policy.clone(), &["write|file"]), ["done"]);
        icacls(&root.join(open), &["/grant", "*S-1-15-2-1:(WD)"]);
        let said = refusal(&policy, &bench.program);
        assert!(
            said.contains("let every container change it"),
            "{open}: {said}"
        );
    }
}

#[test]
fn a_launch_leaves_a_workspace_inside_its_settings_folder_to_the_other() {
    let bench = Bench::new();
    let inner = Bench {
        _root: tempfile::tempdir().unwrap(),
        program: bench.program.clone(),
        ws: bench.ws.join(".claude/worktrees/one"),
    };
    std::fs::create_dir_all(&inner.ws).unwrap();
    std::fs::write(inner.ws.join("file"), "old").unwrap();
    let deny = || json!({"mode": "deny"});
    let steps = ["write|started", "wait-for|go", "append|file", "write|later"];
    let child = inner.start(inner.policy(deny()), &steps);
    wait_for("the inner launch", || inner.ws.join("started").exists());
    let steps = [
        "append|.claude/worktrees/one/file",
        "write|.claude/x",
        "write|file",
    ];
    assert_eq!(
        bench.run(bench.policy(deny()), &steps),
        [DENIED, DENIED, "done"]
    );
    std::fs::write(inner.ws.join("go"), "").unwrap();
    assert_eq!(answers(&child.wait_with_output().unwrap()), ["done"; 3]);

    // The marks of such a workspace keep nothing open to anybody but its own launches.
    icacls(&inner.ws, &["/grant", &format!("{ALL_CONTAINERS}F")]);
    let steps = [
        "append|.claude/worktrees/one/file",
        "write|.claude/worktrees/one/new",
    ];
    assert_eq!(bench.run(bench.policy(deny()), &steps), [DENIED, DENIED]);
    assert_eq!(inner.run(inner.policy(deny()), &["append|file"]), ["done"]);
}

/// Windows and its tools want denies first. Sorting the list anew could change who has access.
#[test]
fn a_list_that_cannot_keep_its_order_is_left_alone() {
    let bench = Bench::new();
    // Guests, and all users.
    icacls(&bench.ws, &["/deny", "*S-1-5-32-546:(OI)(CI)W"]);
    let settings = bench.ws.join(".claude");
    std::fs::create_dir(&settings).unwrap();
    let policy = bench.policy(json!({"mode": "deny"}));
    assert_eq!(bench.run(policy.clone(), &["write|.claude/x"]), [DENIED]);
    icacls(&settings, &["/verify"]);

    let fresh = Bench::new();
    icacls(&fresh.ws, &["/deny", "*S-1-5-32-546:(OI)(CI)W"]);
    let settings = fresh.ws.join(".claude");
    std::fs::create_dir(&settings).unwrap();
    icacls(&settings, &["/grant", "*S-1-5-32-545:(OI)(CI)RX"]);
    let mut policy = policy;
    policy["write_paths"] = json!([fresh.ws]);
    policy["working_dir"] = json!(fresh.ws);
    assert!(refusal(&policy, &fresh.program).contains("cannot be kept"));
    icacls(&settings, &["/verify"]);
}

#[test]
fn a_grant_belongs_to_one_folder() {
    let bench = Bench::new();
    let policy = bench.policy(json!({"mode": "deny"}));
    assert_eq!(bench.run(policy.clone(), &["write|file"]), ["done"]);
    let moved = bench.ws.with_file_name("moved");
    std::fs::rename(&bench.ws, &moved).unwrap();
    std::fs::create_dir(&bench.ws).unwrap();
    let steps = ["write|file", "append|../moved/file", "read|../moved/file"];
    assert_eq!(bench.run(policy.clone(), &steps), ["done", DENIED, DENIED]);

    // Another workspace holds this one. It may write there, and not to what is protected here.
    let mut outer = policy;
    outer["write_paths"] = json!([bench.ws.parent().unwrap().join("moved"), bench.ws]);
    let steps = [
        "append|../moved/file",
        "write|../moved/.claude/x",
        "write|.claude/x",
    ];
    assert_eq!(bench.run(outer, &steps), ["done", DENIED, DENIED]);
}

#[test]
fn the_program_gets_its_arguments_environment_and_exit_code() {
    let bench = Bench::new();
    let policy = bench.policy(list(&["*.listed.invalid"], &[443]));
    let said = bench.run(
        policy.clone(),
        &[
            "env|NO_PROXY",
            "env|GOAT2_TEST_CANARY",
            "env|HTTP_PROXY",
            "env|HTTPS_PROXY",
            "env|ALL_PROXY",
        ],
    );
    assert_eq!(said[..2], ["nothing", "nothing"]);
    assert!(
        said[2].starts_with("http://goat:") && said[2] == said[3] && said[3] == said[4],
        "{said:?}"
    );

    let out = bench
        .start(policy.clone(), &["exit|300"])
        .wait_with_output()
        .unwrap();
    assert_eq!(out.status.code(), Some(300), "{out:?}");
    let cmd = PathBuf::from(std::env::var_os("ComSpec").unwrap());
    let out = launch(&policy, &cmd, &["/d", "/c", "exit", "7"]);
    assert_eq!(out.wait_with_output().unwrap().status.code(), Some(7));

    let strange = r#"a b\ "c\\" d\"#;
    let echo = Path::new(&std::env::var_os("SystemRoot").unwrap())
        .join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    let script = bench.ws.join("say.ps1");
    std::fs::write(&script, "foreach ($arg in $args) { \"=> [$arg]\" }").unwrap();
    let script = script.to_str().unwrap();
    let args = [
        "-NoProfile",
        "-ExecutionPolicy",
        "Bypass",
        "-File",
        script,
        strange,
        "",
        "x",
    ];
    let out = launch(&policy, &echo, &args).wait_with_output().unwrap();
    assert_eq!(
        answers(&out),
        [format!("[{strange}]"), "[]".to_owned(), "[x]".to_owned()]
    );
}

#[test]
fn what_cannot_be_enforced_does_not_start() {
    let bench = Bench::new();
    let policy = bench.policy(list(&["listed.invalid"], &[443]));
    let with = |key: &str, value: Value| {
        let mut policy = policy.clone();
        policy[key] = value;
        refusal(&policy, &bench.program)
    };
    let secret = bench.ws.join("secret");
    std::fs::create_dir(&secret).unwrap();
    assert!(with("masked_paths", json!([secret])).contains("must not see"));
    assert!(with("masked_paths", json!([bench.ws.parent().unwrap()])).contains("must not see"));
    let home = PathBuf::from(std::env::var_os("USERPROFILE").unwrap());
    assert!(with("read_paths", json!([home])).contains("must not see"));
    assert!(with("read_paths", json!(["/usr/bin"])).contains("not a path on a drive"));
    assert!(with("network", json!({"mode": "loopback_only"})).contains("windows_network"));
    assert!(
        with("network", json!({"mode": "proxy_only", "proxy_port": 8080}))
            .contains("windows_network")
    );
    let shell = json!({"rules": [{"program": "curl", "decision": "deny"}]});
    assert!(with("shell", shell).contains("shell_policy"));
    assert!(
        with("read_paths", json!([])).contains("read_paths"),
        "a program nobody may read"
    );

    // A git folder as a write path, and a protected name that is a link.
    let bare = bench.ws.join("bare.git");
    std::fs::create_dir(&bare).unwrap();
    git(&bare, &["init", "-q", "--bare"]);
    assert!(with("write_paths", json!([bare])).contains("cannot write to a git folder"));
    let fresh = Bench::new();
    let junction = fresh.ws.join(".claude");
    let made = Command::new("cmd.exe")
        .args(["/c", "mklink", "/J"])
        .arg(&junction)
        .arg(&secret)
        .output()
        .unwrap();
    assert!(made.status.success(), "{made:?}");
    let linked = fresh.policy(json!({"mode": "deny"}));
    assert!(refusal(&linked, &fresh.program).contains("link"));
    std::fs::remove_dir(&junction).unwrap();

    let batch = bench.ws.join("run.cmd");
    std::fs::write(&batch, "").unwrap();
    for program in [
        batch.as_path(),
        Path::new("cmd.exe"),
        &bench.ws.join("none.exe"),
    ] {
        assert!(
            refusal(&policy, program).contains("full path of an .exe"),
            "{program:?}"
        );
    }
}

/// Needs the internet, so only on request: GOAT2_LIVE_EGRESS=1.
#[test]
fn a_listed_host_answers_and_only_through_the_proxy() {
    if std::env::var_os("GOAT2_LIVE_EGRESS").is_none() {
        return;
    }
    assert!(
        std::net::ToSocketAddrs::to_socket_addrs(&("example.com", 80)).is_ok(),
        "no internet here"
    );
    let bench = Bench::new();
    let policy = bench.policy(list(&["example.com"], &[443, 80]));
    let said = bench.run(
        policy,
        &[
            "curl|http_connect|https://example.com/",
            "curl|http_code|https://example.com/",
            "curl|http_code|http://example.com/",
            "curl|http_connect|https://example.org/",
            "lookup|example.com",
            "tcp|1.1.1.1:443",
        ],
    );
    assert_eq!(said, ["200", "200", "200", "403", "unknown", "10013"]);
}
