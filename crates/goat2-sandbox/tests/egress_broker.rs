//! The launcher's network helper against the real kernel: host lists through the built-in proxy on macOS
//! and Linux, and named loopback ports from a private network namespace on Linux.
#![cfg(any(target_os = "linux", target_os = "macos"))]

use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use serde_json::json;

#[path = "support/launcher.rs"]
mod launcher;
use launcher::{base_policy, run, text};
#[cfg(target_os = "linux")]
#[path = "support/userns.rs"]
mod userns;

const NAMESPACE_STAGE: &str = "linux_network_namespace";

/// On Linux without user namespaces the launch must be refused for that reason, before the program runs.
fn started(out: &std::process::Output) -> bool {
    #[cfg(target_os = "linux")]
    if !userns::namespaces_work() {
        assert!(!out.status.success() && out.stdout.is_empty(), "{out:?}");
        assert!(text(&out.stderr).contains(NAMESPACE_STAGE), "{out:?}");
        return false;
    }
    let _ = NAMESPACE_STAGE;
    assert!(out.status.success(), "{out:?}");
    true
}

/// A server on this machine that says "reply" to everyone and counts them.
fn greeter(ip: IpAddr, reply: &'static str) -> Option<(u16, Arc<AtomicUsize>)> {
    let listener = TcpListener::bind(SocketAddr::new(ip, 0)).ok()?;
    let port = listener.local_addr().unwrap().port();
    let seen = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&seen);
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            count.fetch_add(1, Ordering::SeqCst);
            let _ = writeln!(&stream, "{reply}");
        }
    });
    Some((port, seen))
}

fn allowlist(hosts: &[&str], ports: &[u16]) -> serde_json::Value {
    base_policy(json!({"mode": "allowlist", "hosts": hosts, "ports": ports}))
}

#[test]
fn a_host_list_opens_only_the_proxy_and_the_proxy_refuses_the_rest() {
    let (direct, seen) = greeter(Ipv4Addr::LOCALHOST.into(), "direct").unwrap();
    let policy = allowlist(&["localhost", "*.listed.invalid"], &[443, 80]);
    let script = format!(
        "for u in https://unlisted.invalid https://localhost https://listed.invalid https://a.listed.invalid:444; do \
           curl -s -o /dev/null -m 10 -w '%{{http_connect}} ' $u; done; \
         curl -s -o /dev/null -m 10 -w '%{{http_code}} ' http://unlisted.invalid/; \
         curl -s -o /dev/null -m 10 -w '%{{http_code}} ' http://localhost/; \
         curl -s --noproxy '*' -m 3 http://127.0.0.1:{direct}/ || printf blocked"
    );
    let out = run(&policy, &["--", "/bin/sh", "-c", &script]);
    if !started(&out) {
        return;
    }
    // localhost is listed, but its address is never public.
    assert_eq!(
        text(&out.stdout),
        "403 403 403 403 403 403 blocked",
        "{out:?}"
    );
    assert_eq!(
        seen.load(Ordering::SeqCst),
        0,
        "the program reached a local server directly"
    );
}

#[test]
fn the_helper_is_invisible_to_the_program_and_leaves_with_it() {
    let policy = allowlist(&["listed.invalid"], &[443]);
    let begun = Instant::now();
    let out = run(
        &policy,
        &[
            "--",
            "/bin/sh",
            "-c",
            "perl -e 'print waitpid(-1, 1), \" $ENV{https_proxy} $ENV{HTTPS_PROXY}\"'",
        ],
    );
    if !started(&out) {
        return;
    }
    // output() returns only when nobody holds the program's stdout any more.
    assert!(
        begun.elapsed() < Duration::from_secs(8),
        "{:?}",
        begun.elapsed()
    );
    let said = text(&out.stdout);
    let words: Vec<&str> = said.split(' ').collect();
    assert_eq!(
        words[0], "-1",
        "an unknown child would hang programs that wait for all of them: {said}"
    );
    assert!(
        words[1].starts_with("http://goat:") && words[1] == words[2],
        "{said}"
    );
    #[cfg(target_os = "macos")]
    {
        let port: u16 = words[1].rsplit(':').next().unwrap().parse().unwrap();
        let gone = (0..60).any(|_| {
            // discipline-allow: test-fixed-sleep one step of a bounded poll for the proxy's end
            std::thread::sleep(Duration::from_millis(50));
            TcpStream::connect(("127.0.0.1", port)).is_err()
        });
        assert!(gone, "the proxy outlived the program");
    }
    #[cfg(target_os = "linux")]
    let _ = TcpStream::connect(("127.0.0.1", 1));
}

#[test]
fn the_status_pipe_closes_although_the_helper_lives_on() {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::process::CommandExt;
    let (reader, low) = std::io::pipe().unwrap();
    // Above 3 and 4, which the launcher's own descriptors take in the child.
    // SAFETY: a new descriptor that belongs to nobody else.
    let writer = unsafe {
        let high = libc::fcntl(low.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 20);
        assert!(high >= 20);
        OwnedFd::from_raw_fd(high)
    };
    // This process must not keep the pipe open itself.
    drop(low);
    let policy = allowlist(&["listed.invalid"], &[443]);
    let mut command = launcher::command(&policy, &["--status-fd", "4", "--", "/bin/sleep", "3"]);
    // SAFETY: dup2 only, on a descriptor the closure keeps open.
    unsafe {
        command.pre_exec(move || {
            if libc::dup2(writer.as_raw_fd(), 4) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = command.spawn().unwrap();
    drop(command);
    let answer = goat2_sandbox::LaunchStatus::new(Some(reader)).wait(Duration::from_secs(20));
    #[cfg(target_os = "linux")]
    if !userns::namespaces_work() {
        assert!(answer.unwrap_err().contains(NAMESPACE_STAGE));
        let _ = child.wait();
        return;
    }
    assert_eq!(answer, Ok(()));
    assert!(child.wait().unwrap().success());
}

#[test]
fn named_local_ports_reach_this_machine_and_no_other_port_does() {
    let (named, _) = greeter(Ipv4Addr::LOCALHOST.into(), "hello-v4").unwrap();
    let (other, other_seen) = greeter(Ipv4Addr::LOCALHOST.into(), "secret").unwrap();
    let named6 = greeter(Ipv6Addr::LOCALHOST.into(), "hello-v6");
    let mut ports = vec![named];
    let mut wanted = String::from("hello-v4 refused refused");
    let mut six = String::new();
    if let Some((port, _)) = &named6 {
        ports.push(*port);
        wanted.push_str(" hello-v6");
        six = format!("; say /dev/tcp/::1/{port}");
    }
    let script = format!(
        "say() {{ (exec 3<>$1 && read -r line <&3 && printf '%s ' \"$line\") 2>/dev/null || printf 'refused '; }}; \
         say /dev/tcp/127.0.0.1/{named}; say /dev/tcp/127.0.0.1/{other}; say /dev/udp/127.0.0.1/{named}{six}"
    );
    let policy = base_policy(json!({"mode": "loopback_only", "allow_local_ports": ports}));
    for path in launch_paths() {
        let mut args = path.to_vec();
        args.extend(["--", "/bin/bash", "-c", &script]);
        let out = run(&policy, &args);
        if started(&out) {
            assert_eq!(text(&out.stdout), wanted, "{path:?} {out:?}");
        }
    }
    assert_eq!(other_seen.load(Ordering::SeqCst), 0);
}

/// Most local servers listen on 127.0.0.1 only, and "localhost" is ::1 first.
#[test]
fn localhost_finds_a_server_on_either_loopback_address() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            // Read the request first: closing with unread bytes would reset the connection.
            let _ = stream.read(&mut [0; 4096]);
            let _ = stream.write_all(b"HTTP/1.0 200 OK\r\nContent-Length: 6\r\n\r\nhello\n");
        }
    });
    let policy = base_policy(json!({"mode": "loopback_only", "allow_local_ports": [port]}));
    // curl tries the next address only when a connection is refused, like most clients.
    let script =
        format!("for host in localhost 127.0.0.1; do curl -s -m 10 http://$host:{port}/; done");
    for path in launch_paths() {
        let mut args = path.to_vec();
        args.extend(["--", "/bin/sh", "-c", &script]);
        let out = run(&policy, &args);
        if started(&out) {
            assert_eq!(text(&out.stdout), "hello\nhello", "{path:?} {out:?}");
        }
    }
}

/// The native path, and Bubblewrap where it is installed.
fn launch_paths() -> Vec<&'static [&'static str]> {
    #[cfg_attr(target_os = "macos", allow(unused_mut))]
    let mut paths: Vec<&'static [&'static str]> = vec![&[]];
    #[cfg(target_os = "linux")]
    if userns::namespaces_work()
        && goat2_sandbox::TRUSTED_BWRAP_PATHS
            .iter()
            .any(|p| std::path::Path::new(p).is_file())
    {
        paths.push(&["--use-bwrap"]);
    }
    if std::env::var_os("GOAT2_REQUIRE_BWRAP").is_some() {
        assert_eq!(
            paths.len(),
            2,
            "GOAT2_REQUIRE_BWRAP is set and Bubblewrap cannot be used here"
        );
    }
    paths
}

/// Needs the internet, so only on request: GOAT2_LIVE_EGRESS=1.
/// The plain requests before the last only wake the way there: some networks lose the first one to each address after a
/// quiet time, also without a sandbox.
#[test]
fn a_listed_host_answers_through_the_proxy() {
    if std::env::var_os("GOAT2_LIVE_EGRESS").is_none() {
        return;
    }
    let policy = allowlist(&["example.com"], &[443, 80]);
    for path in launch_paths() {
        let mut args = path.to_vec();
        args.extend([
            "--",
            "/bin/sh",
            "-c",
            "curl -s -o /dev/null -m 20 -w '%{http_connect}/%{http_code} ' https://example.com/; \
             for try in 1 2 3 4; do curl -s -o /dev/null -m 5 http://example.com/ && break; done; \
             curl -s -o /dev/null -m 20 -w '%{http_code}' http://example.com/",
        ]);
        let out = run(&policy, &args);
        assert!(out.status.success(), "{path:?} {out:?}");
        assert_eq!(text(&out.stdout), "200/200 200", "{path:?} {out:?}");
    }
}
