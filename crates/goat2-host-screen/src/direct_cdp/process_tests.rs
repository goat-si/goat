use super::*;
#[cfg(any(target_os = "linux", windows))]
use serde_json::json;

#[cfg(windows)]
#[path = "startup_windows_tests.rs"]
mod startup_windows;

fn spec(executable: PathBuf) -> LaunchSpec {
    LaunchSpec {
        executable,
        proxy_url: "socks5://127.0.0.1:9".to_owned(),
        by_pipe: false,
        sandbox: true,
        language: None,
    }
}

#[test]
fn the_language_reaches_the_command_line_only_when_one_is_known() {
    let langs = |language: Option<&str>| -> Vec<String> {
        let spec = LaunchSpec {
            language: language.map(str::to_owned),
            ..spec("chrome".into())
        };
        launch_args(&spec, Path::new("/p"))
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .filter(|a| a.contains("lang"))
            .collect()
    };
    assert_eq!(
        langs(Some("ko-KR")),
        ["--lang=ko-KR", "--accept-lang=ko-KR,ko"]
    );
    assert_eq!(langs(Some("de")), ["--lang=de", "--accept-lang=de"]);
    assert!(langs(None).is_empty());
}

#[test]
fn launch_args_force_the_proxy_and_turn_local_dns_off() {
    let strings = |spec: &LaunchSpec| -> Vec<String> {
        launch_args(spec, Path::new("/p"))
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect()
    };
    let args = strings(&spec(PathBuf::from("chrome")));
    for wanted in [
        "--remote-debugging-port=0",
        "--remote-debugging-address=127.0.0.1",
        "--user-data-dir=/p",
        "--disable-breakpad",
        "--disable-popup-blocking",
        "--proxy-server=socks5://127.0.0.1:9",
        "--proxy-bypass-list=<-loopback>",
        "--force-webrtc-ip-handling-policy=disable_non_proxied_udp",
        "--host-resolver-rules=MAP * ~NOTFOUND , EXCLUDE 127.0.0.1",
    ] {
        assert!(args.iter().any(|a| a == wanted), "{wanted}");
    }
    // Popups are adopted as guarded tabs (popup.rs), so the browser may create them.
    assert!(!args.iter().any(|a| a == "--block-new-web-contents"));
    assert!(!args.iter().any(|a| a == "--no-sandbox"));
    let mut unsandboxed = spec(PathBuf::from("chrome"));
    unsandboxed.sandbox = false;
    assert!(strings(&unsandboxed).iter().any(|a| a == "--no-sandbox"));
}

#[test]
fn headless_pages_get_a_webgl_backend_and_a_desktop_window() {
    for (os, angle) in [
        ("macos", "--use-angle=metal"),
        ("linux", "--use-angle=swiftshader"),
        ("windows", "--use-angle=swiftshader"),
    ] {
        let args = webgl_args(os);
        for wanted in ["--use-gl=angle", angle, "--enable-unsafe-swiftshader"] {
            assert!(args.contains(&wanted), "{os}: {wanted}");
        }
    }
    let args = launch_args(&spec("chrome".into()), Path::new("/p"));
    let has = |wanted: &str| args.iter().any(|a| a == wanted);
    assert!(!has("--disable-gpu"));
    assert!(has("--hide-scrollbars"));
    assert!(has("--window-size=1440,900"));
    for wanted in webgl_args(std::env::consts::OS) {
        assert!(has(wanted), "{wanted}");
    }
}

/// Clears a canvas to orange through each WebGL version and reads one pixel back.
const DRAW_WEBGL: &str = "JSON.stringify(['webgl', 'webgl2'].map((kind) => { \
    const gl = document.createElement('canvas').getContext(kind); \
    if (!gl) return null; \
    gl.clearColor(1, 0.5, 0, 1); \
    gl.clear(gl.COLOR_BUFFER_BIT); \
    const pixel = new Uint8Array(4); \
    gl.readPixels(0, 0, 1, 1, gl.RGBA, gl.UNSIGNED_BYTE, pixel); \
    return [...pixel]; }))";

/// Starts the installed browser and evaluates `expression` in its first page; None without a browser.
async fn evaluate_in_a_real_page(
    expression: &str,
    language: Option<&str>,
) -> Option<serde_json::Value> {
    let Some(executable) = resolve_browser(None, None) else {
        eprintln!("NOT RUN: no Chromium on this machine");
        return None;
    };
    let spec = LaunchSpec {
        sandbox: !sandbox_disabled(&|key| std::env::var_os(key)),
        language: language.map(str::to_owned),
        ..spec(executable)
    };
    let deadline = Instant::now() + Duration::from_secs(60);
    let launched = BrowserProcess::launch_guarded(&spec, deadline, WsInstanceGuard::new());
    let (process, connection, _events) = launched.await.unwrap();
    let call = |session: Option<String>, method: &'static str, params: serde_json::Value| {
        let connection = &connection;
        async move {
            connection
                .call(session.as_deref(), method, params, deadline)
                .await
        }
    };
    let targets = call(None, "Target.getTargets", serde_json::json!({}))
        .await
        .unwrap();
    let page = targets["targetInfos"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["type"] == "page")
        .unwrap();
    let attach = serde_json::json!({"targetId": page["targetId"], "flatten": true});
    let attached = call(None, "Target.attachToTarget", attach).await.unwrap();
    let session = attached["sessionId"].as_str().map(str::to_owned);
    let evaluate = serde_json::json!({"expression": expression});
    let answer = call(session, "Runtime.evaluate", evaluate).await.unwrap();
    process.shutdown().await;
    Some(answer["result"]["value"].clone())
}

#[tokio::test]
async fn a_real_headless_page_has_the_language_it_was_started_with() {
    for (language, accepted) in [("ko-KR", "ko-KR,ko"), ("de", "de")] {
        let shown = evaluate_in_a_real_page("navigator.languages.join()", Some(language)).await;
        let Some(shown) = shown else { return };
        assert_eq!(shown, accepted);
    }
}

#[tokio::test]
async fn a_real_headless_page_draws_webgl_and_webgl2() {
    let Some(drawn) = evaluate_in_a_real_page(DRAW_WEBGL, None).await else {
        return;
    };
    let pixels: serde_json::Value = serde_json::from_str(drawn.as_str().unwrap()).unwrap();
    for (kind, pixel) in ["webgl", "webgl2"].iter().zip(pixels.as_array().unwrap()) {
        let pixel: Vec<i64> = pixel
            .as_array()
            .unwrap_or_else(|| panic!("no {kind} context"))
            .iter()
            .filter_map(|c| c.as_i64())
            .collect();
        assert_eq!(
            (pixel[0], pixel[2], pixel[3]),
            (255, 0, 255),
            "{kind}: {pixel:?}"
        );
        assert!((127..=128).contains(&pixel[1]), "{kind}: {pixel:?}");
    }
}

/// An agent behind the Vault fence can connect to every port of this computer but GOAT's own.
#[cfg(unix)]
mod with_a_fence {
    use super::*;
    use goat2_engine_api::vault_fence::{FenceDecision, FixedFence, fence_for_this_thread};
    use std::os::unix::fs::PermissionsExt;

    fn fence() -> FixedFence {
        FixedFence::new(FenceDecision::Plain)
    }

    #[test]
    fn the_browser_listens_on_no_port() {
        assert!(!wants_pipe());
        let _seen = fence_for_this_thread(fence().shared());
        assert!(wants_pipe());
        let spec = LaunchSpec {
            by_pipe: true,
            ..spec("chrome".into())
        };
        let args = launch_args(&spec, Path::new("/p"));
        assert!(args.contains(&"--remote-debugging-pipe".into()));
        let has_port = |arg: &std::ffi::OsString| arg.to_string_lossy().contains("debugging-port");
        assert!(!args.iter().any(has_port));
        let without = launch_args(&super::spec("chrome".into()), Path::new("/p"));
        assert_eq!(args[1..], without[2..]);
    }

    /// The shell becomes the browser, which gets its arguments as they are and both pipes at their places.
    #[tokio::test]
    async fn the_browser_gets_its_pipes_and_talks_over_them() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("a browser");
        // It answers only a call that came in on 3, with what it got on 0.
        let text = format!(
            "#!/bin/sh\nprintf '%s\\n' \"$$\" \"$@\" > '{}/args'\n\
             call=$(dd bs=1 count=9 <&3 2>/dev/null)\n\
             if [ \"$call\" = '{{\"id\":1,\"' ] && [ -z \"$(cat)\" ]; then\n\
             printf '{{\"id\":1,\"result\":{{}}}}\\0' >&4\nfi\nexec sleep 60\n",
            dir.path().display()
        );
        goat2_engine_api::spawn_guard::create_locked(|| {
            std::fs::write(&program, text).unwrap();
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        });
        let spec = LaunchSpec {
            by_pipe: true,
            ..spec(program)
        };
        let deadline = Instant::now() + Duration::from_secs(60);
        let launched = BrowserProcess::launch_guarded(&spec, deadline, WsInstanceGuard::new());
        let (process, connection, _events) = launched.await.unwrap();
        assert!(!connection.is_closed());
        let args = std::fs::read_to_string(dir.path().join("args")).unwrap();
        let args: Vec<&str> = args.lines().collect();
        assert_eq!(args[0], process.pid.unwrap().to_string());
        assert_eq!(args[1], "--remote-debugging-pipe");
        assert_eq!(args[args.len() - 1], "about:blank");
        process.shutdown().await;
    }

    /// Whoever starts a browser with a port while a fence is there made a mistake, or the fence went on in between.
    #[tokio::test]
    async fn no_browser_with_a_port_stays() {
        // In a process of its own, because it ends the browsers of every other test here too.
        const ALONE: &str = "SCREEN_TEST_ALONE";
        if std::env::var_os(ALONE).is_none() {
            let name = "direct_cdp::process::tests::with_a_fence::no_browser_with_a_port_stays";
            let mut alone = tokio::process::Command::new(std::env::current_exe().unwrap());
            alone.args(["--exact", name]).env(ALONE, "1");
            let output = alone.kill_on_drop(true).output().await.unwrap();
            let said = String::from_utf8_lossy(&output.stdout);
            assert!(
                output.status.success() && said.contains("1 passed"),
                "{said}"
            );
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("browser");
        goat2_engine_api::spawn_guard::create_locked(|| {
            std::fs::write(&program, "#!/bin/sh\nexec sleep 60\n").unwrap();
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        });
        let start = || async {
            let deadline = Instant::now() + Duration::from_secs(60);
            let started = std::time::Instant::now();
            let guard = WsInstanceGuard::new();
            let spec = spec(program.clone());
            let launched = BrowserProcess::launch_guarded(&spec, deadline, guard);
            (launched.await.map(drop).unwrap_err(), started.elapsed())
        };
        // The one that is ready when the fence goes on ends, and its launch with it.
        let ends = async {
            while with_a_port().is_empty() {
                tokio::time::sleep(Duration::from_millis(10)).await; // discipline-allow: test-fixed-sleep bounded by the launch beside it
            }
            end_browsers_with_a_port();
        };
        let ((error, took), ()) = tokio::join!(start(), ends);
        assert!(matches!(error, LaunchError::Exited), "{error}");
        assert!(took < Duration::from_secs(50));
        assert!(with_a_port().is_empty());
        let _seen = fence_for_this_thread(fence().shared());
        let (error, _) = start().await;
        assert!(matches!(error, LaunchError::Spawn), "{error}");
        assert!(with_a_port().is_empty());
    }

    #[tokio::test]
    async fn a_real_browser_opens_no_port() {
        let _seen = fence_for_this_thread(fence().shared());
        let Some(executable) = resolve_browser(None, None) else {
            eprintln!("NOT RUN: no Chromium on this machine");
            return;
        };
        let spec = LaunchSpec {
            by_pipe: true,
            sandbox: !sandbox_disabled(&|key| std::env::var_os(key)),
            ..spec(executable)
        };
        let deadline = Instant::now() + Duration::from_secs(60);
        let launched = BrowserProcess::launch_guarded(&spec, deadline, WsInstanceGuard::new());
        let (process, connection, _events) = launched.await.unwrap();
        let targets = connection.call(None, "Target.getTargets", serde_json::json!({}), deadline);
        assert!(targets.await.unwrap()["targetInfos"].is_array());
        assert!(!process.profile_path().join("DevToolsActivePort").exists());
        process.shutdown().await;
    }

    #[test]
    fn a_browser_that_agents_can_change_is_not_used() {
        let dir = tempfile::tempdir().unwrap();
        let browser = dir.path().join("chrome");
        std::fs::write(&browser, "").unwrap();
        std::fs::set_permissions(&browser, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(resolve_browser(Some(&browser), None), Some(browser.clone()));
        let mut fence = fence();
        fence.writable = dir.path().to_path_buf();
        let _seen = fence_for_this_thread(fence.shared());
        assert_eq!(resolve_browser(Some(&browser), None), None);
    }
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

/// Real browser smoke: the browser answers Browser.getVersion and leave zero processes
/// behind after shutdown and after a plain drop. Skips (with a note) where no browser exists.
/// The sandbox follows the host's switch ([sandbox_disabled]), as the direct port's launches do:
/// a machine whose kernel refuses Chromium's sandbox (Ubuntu 23.10+ AppArmor user-namespace rule,
/// the lidge CI runners) sets GOAT2_BROWSER_HELPER_SANDBOX=0 there and here alike.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn real_browser_launches_answers_and_leaves_no_orphans() {
    let Some(executable) = resolve_browser(None, None) else {
        eprintln!("NOT RUN: no Chromium on this machine");
        return;
    };
    let host_spec = LaunchSpec {
        sandbox: !sandbox_disabled(&|key| std::env::var_os(key)),
        ..spec(executable)
    };
    {
        for graceful in [true, false] {
            let deadline = Instant::now() + Duration::from_secs(30);
            let (process, connection, _events) = BrowserProcess::launch(&host_spec, deadline)
                .await
                .unwrap_or_else(|e| panic!("{e}"));
            let version = connection
                .call(None, "Browser.getVersion", json!({}), deadline)
                .await
                .unwrap();
            assert!(version["product"].as_str().is_some());
            let pgid = process.pid().unwrap();
            let profile = process.profile_path().to_path_buf();
            assert!(group_members(pgid) >= 1);
            if graceful {
                process.shutdown().await;
            } else {
                drop(process);
            }
            // SIGKILL is immediate, but children are reaped by init asynchronously.
            let mut tick = tokio::time::interval(Duration::from_millis(50));
            for _ in 0..200 {
                if group_members(pgid) == 0 {
                    break;
                }
                tick.tick().await;
            }
            assert_eq!(group_members(pgid), 0, "graceful={graceful}");
            if graceful {
                assert!(!profile.exists());
            }
            tokio::time::timeout(Duration::from_secs(5), connection.closed())
                .await
                .unwrap();
        }
    }
}

/// Live processes whose command line names `profile` (its unique `goat2-cdp-<hex>` folder name):
/// the browser and every renderer, GPU and utility process it started. Windows has no process
/// group to read, so this asks CIM and prints only the count, never a command line.
#[cfg(windows)]
fn processes_using_profile(profile: &Path) -> usize {
    let marker = profile
        .file_name()
        .and_then(|name| name.to_str())
        .expect("profile folder name");
    assert!(
        marker.starts_with("goat2-cdp-")
            && marker
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-'),
        "unexpected profile folder name"
    );
    let script = format!(
        // The query's own command line holds the marker too: $PID leaves it out. A process that
        // has ended stays listed (with no threads) while anything, CIM included, holds a handle to
        // it: only processes with threads still run.
        "@(Get-CimInstance Win32_Process | Where-Object {{ $_.ProcessId -ne $PID -and $_.ThreadCount -gt 0 -and $_.CommandLine -and $_.CommandLine.Contains('{marker}') }}).Count"
    );
    let output = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .output()
        .expect("powershell runs");
    assert!(output.status.success(), "process count query failed");
    String::from_utf8_lossy(&output.stdout)
        .trim()
        .parse()
        .expect("a process count")
}

/// For a failure message: each process naming `profile` as `<pid> <--type or browser> <threads>`
/// (the type value only, never the command line).
#[cfg(windows)]
fn profile_process_kinds(profile: &Path) -> String {
    let marker = profile.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let script = format!(
        "Get-CimInstance Win32_Process | Where-Object {{ $_.ProcessId -ne $PID -and $_.CommandLine -and $_.CommandLine.Contains('{marker}') }} | ForEach-Object {{ $t = if ($_.CommandLine -match '--type=([a-z-]+)') {{ $Matches[1] }} else {{ 'browser' }}; \"$($_.ProcessId) $t threads=$($_.ThreadCount)\" }}"
    );
    std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .output()
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .trim()
                .replace("\r\n", "; ")
        })
        .unwrap_or_default()
}

/// Windows real browser: shutdown and a plain drop both end every process of the tree (the
/// kill-on-close job, not only the browser process) and remove the profile folder. Skips (with a
/// note) where no browser exists.
#[cfg(windows)]
#[tokio::test]
async fn windows_real_browser_leaves_no_orphans_or_profile() {
    let Some(executable) = resolve_browser(None, None) else {
        eprintln!("NOT RUN: no Chromium on this machine");
        return;
    };
    for graceful in [true, false] {
        let deadline = Instant::now() + Duration::from_secs(30);
        let (process, connection, _events) =
            BrowserProcess::launch(&spec(executable.clone()), deadline)
                .await
                .unwrap_or_else(|e| panic!("{e}"));
        // A page makes the browser start a renderer (a second process in the tree).
        connection
            .call(
                None,
                "Target.createTarget",
                json!({"url": "about:blank"}),
                deadline,
            )
            .await
            .unwrap();
        let profile = process.profile_path().to_path_buf();
        let mut started = 0;
        // Each count is one CIM query (about a second), so these polls stay short.
        let mut tick = tokio::time::interval(Duration::from_millis(100));
        for _ in 0..30 {
            started = processes_using_profile(&profile);
            if started >= 2 {
                break;
            }
            tick.tick().await;
        }
        assert!(started >= 2, "browser tree did not start: {started}");
        if graceful {
            process.shutdown().await;
        } else {
            drop(process);
        }
        let mut left = usize::MAX;
        let mut profile_left = true;
        for _ in 0..30 {
            left = processes_using_profile(&profile);
            profile_left = profile.exists();
            if left == 0 && !profile_left {
                break;
            }
            tick.tick().await;
        }
        assert_eq!(
            left,
            0,
            "graceful={graceful}: {}",
            profile_process_kinds(&profile)
        );
        assert!(
            !profile_left,
            "profile left, graceful={graceful}: {}",
            profile_process_kinds(&profile)
        );
        tokio::time::timeout(Duration::from_secs(5), connection.closed())
            .await
            .unwrap();
    }
}
