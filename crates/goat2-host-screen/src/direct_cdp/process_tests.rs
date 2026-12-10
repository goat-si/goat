use super::*;
use serde_json::json;

fn spec(mode: LaunchMode, executable: PathBuf) -> LaunchSpec {
    LaunchSpec {
        executable,
        proxy_url: "socks5://127.0.0.1:9".to_owned(),
        sandbox: true,
        mode,
    }
}

#[test]
fn launch_args_force_the_proxy_and_turn_local_dns_off() {
    let args = launch_args(
        &spec(LaunchMode::Pipe, PathBuf::from("chrome")),
        Path::new("/p"),
    );
    let args: Vec<String> = args
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    for wanted in [
        "--remote-debugging-pipe",
        "--user-data-dir=/p",
        "--proxy-server=socks5://127.0.0.1:9",
        "--proxy-bypass-list=<-loopback>",
        "--force-webrtc-ip-handling-policy=disable_non_proxied_udp",
        "--host-resolver-rules=MAP * ~NOTFOUND , EXCLUDE 127.0.0.1",
    ] {
        assert!(args.iter().any(|a| a == wanted), "{wanted}");
    }
    assert!(!args.iter().any(|a| a == "--no-sandbox"));
    assert!(
        !args
            .iter()
            .any(|a| a.starts_with("--remote-debugging-port"))
    );
    let mut port = spec(LaunchMode::Port, PathBuf::from("chrome"));
    port.sandbox = false;
    let args: Vec<String> = launch_args(&port, Path::new("/p"))
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    assert!(args.iter().any(|a| a == "--remote-debugging-port=0"));
    assert!(args.iter().any(|a| a == "--no-sandbox"));
}

#[test]
fn devtools_lines_must_name_a_loopback_browser_endpoint() {
    assert_eq!(
        parse_devtools_ws_url(
            "DevTools listening on ws://127.0.0.1:40123/devtools/browser/ab-cd\n"
        )
        .as_deref(),
        Some("ws://127.0.0.1:40123/devtools/browser/ab-cd")
    );
    for line in [
        "DevTools listening on ws://10.1.2.3:40123/devtools/browser/x",
        "DevTools listening on ws://example.com:1/devtools/browser/x",
        "DevTools listening on wss://127.0.0.1:1/devtools/browser/x",
        "DevTools listening on ws://127.0.0.1:1/devtools/page/x",
        "[1210/0:ERROR] something else",
    ] {
        assert_eq!(parse_devtools_ws_url(line), None, "{line}");
    }
}

#[test]
fn sandbox_switches_match_the_helper() {
    let off = |key: &str| (key == "GOAT2_BROWSER_HELPER_SANDBOX").then(|| "0".into());
    let other = |key: &str| (key == "GOAT_SERVER_BROWSER_SANDBOX").then(|| "0".into());
    let on = |key: &str| (key == "GOAT2_BROWSER_HELPER_SANDBOX").then(|| "1".into());
    assert!(sandbox_disabled(&off));
    assert!(sandbox_disabled(&other));
    assert!(!sandbox_disabled(&on));
    assert!(!sandbox_disabled(&|_| None));
}

#[test]
fn an_explicit_executable_that_is_missing_resolves_to_nothing() {
    assert_eq!(
        resolve_browser(Some(Path::new("/nonexistent/goat2-chrome")), None),
        None
    );
}

/// Live processes whose process group is `pgid` (Linux /proc; stat fields only, never cmdlines).
#[cfg(target_os = "linux")]
fn group_members(pgid: u32) -> usize {
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return 0;
    };
    entries
        .flatten()
        .filter_map(|entry| std::fs::read_to_string(entry.path().join("stat")).ok())
        .filter(|stat| {
            // Fields after the last ')': state ppid pgrp ...
            let Some(rest) = stat.rsplit_once(')').map(|(_, r)| r) else {
                return false;
            };
            let fields: Vec<&str> = rest.split_whitespace().collect();
            fields.get(2).and_then(|f| f.parse::<u32>().ok()) == Some(pgid)
                && fields.first() != Some(&"Z")
        })
        .count()
}

/// Real browser smoke: both launch modes answer Browser.getVersion and leave zero processes
/// behind after shutdown and after a plain drop. Skips (with a note) where no browser exists.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn real_browser_launches_answers_and_leaves_no_orphans() {
    let Some(executable) = resolve_browser(None, None) else {
        eprintln!("NOT RUN: no Chromium on this machine");
        return;
    };
    for mode in [LaunchMode::Pipe, LaunchMode::Port] {
        for graceful in [true, false] {
            let deadline = Instant::now() + Duration::from_secs(30);
            let (process, connection, _events) =
                BrowserProcess::launch(&spec(mode, executable.clone()), deadline)
                    .await
                    .unwrap_or_else(|e| panic!("{mode:?}: {e}"));
            let version = connection
                .call(None, "Browser.getVersion", json!({}), deadline)
                .await
                .unwrap();
            assert!(version["product"].as_str().is_some());
            let pgid = process.pid().unwrap();
            let profile = process.profile_dir.clone();
            assert!(group_members(pgid) >= 1);
            if graceful {
                process.shutdown().await;
            } else {
                drop(process);
            }
            // SIGKILL is immediate, but children are reaped by init asynchronously.
            let until = std::time::Instant::now() + Duration::from_secs(10);
            while group_members(pgid) > 0 && std::time::Instant::now() < until {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            assert_eq!(group_members(pgid), 0, "{mode:?} graceful={graceful}");
            if graceful {
                assert!(!profile.exists());
            }
            tokio::time::timeout(Duration::from_secs(5), connection.closed())
                .await
                .unwrap();
        }
    }
}
