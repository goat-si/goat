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
        profile_mode: ProfileMode::Ephemeral,
        virtual_screen: false,
        #[cfg(target_os = "linux")]
        xvfb_path: None,
    }
}

fn args_of(spec: &LaunchSpec) -> Vec<String> {
    let args = launch_args(spec, Path::new("/p"));
    args.iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect()
}

/// The browser of this machine, with its sandbox as the host's switch says ([sandbox_disabled]).
fn installed_browser() -> Option<LaunchSpec> {
    let Some(executable) = resolve_browser(None, None) else {
        eprintln!("NOT RUN: no Chromium on this machine");
        return None;
    };
    Some(LaunchSpec {
        sandbox: !sandbox_disabled(&|key| std::env::var_os(key)),
        ..spec(executable)
    })
}

#[test]
fn the_language_reaches_the_command_line_only_when_one_is_known() {
    let langs = |language: Option<&str>| -> Vec<String> {
        let spec = LaunchSpec {
            language: language.map(str::to_owned),
            ..spec("chrome".into())
        };
        let args = args_of(&spec).into_iter();
        args.filter(|a| a.contains("lang")).collect()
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
    let args = args_of(&spec("chrome".into()));
    for wanted in [
        "--remote-debugging-port=0",
        "--remote-debugging-address=127.0.0.1",
        "--user-data-dir=/p",
        "--disable-breakpad",
        "--disable-popup-blocking",
        "--headless=new",
        "--disable-features=Translate,MediaRouter,OptimizationHints,msSingleSignOnOSForPrimaryAccountIsShared",
        "--proxy-server=socks5://127.0.0.1:9",
        "--proxy-bypass-list=<-loopback>",
        "--force-webrtc-ip-handling-policy=disable_non_proxied_udp",
        "--host-resolver-rules=MAP * ~NOTFOUND , EXCLUDE 127.0.0.1",
    ] {
        assert!(args.iter().any(|a| a == wanted), "{wanted}");
    }
    assert_eq!(keychain_args("macos"), ["--use-mock-keychain"]);
    assert_eq!(keychain_args("linux"), ["--password-store=basic"]);
    assert!(keychain_args("windows").is_empty());
    for wanted in keychain_args(std::env::consts::OS) {
        assert!(args.iter().any(|a| a == wanted), "{wanted}");
    }
    // Popups are adopted as guarded tabs (popup.rs), so the browser may create them.
    assert!(!args.iter().any(|a| a == "--block-new-web-contents"));
    assert!(!args.iter().any(|a| a == "--no-sandbox"));
    let mut unsandboxed = spec("chrome".into());
    unsandboxed.sandbox = false;
    assert!(args_of(&unsandboxed).iter().any(|a| a == "--no-sandbox"));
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
    let args = args_of(&spec("chrome".into()));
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
    let spec = LaunchSpec {
        language: language.map(str::to_owned),
        ..installed_browser()?
    };
    let deadline = Instant::now() + Duration::from_secs(60);
    let launched = BrowserProcess::launch(&spec, deadline).await;
    let (process, connection, _events) = launched.unwrap();
    let call = async |session: Option<&str>, method: &str, params: serde_json::Value| {
        let answer = connection.call(session, method, params, deadline);
        answer.await.unwrap()
    };
    let targets = call(None, "Target.getTargets", serde_json::json!({})).await;
    let mut targets = targets["targetInfos"].as_array().unwrap().iter();
    let page = targets.find(|t| t["type"] == "page").unwrap();
    let attach = serde_json::json!({"targetId": page["targetId"], "flatten": true});
    let attached = call(None, "Target.attachToTarget", attach).await;
    let evaluate = serde_json::json!({"expression": expression});
    let answer = call(attached["sessionId"].as_str(), "Runtime.evaluate", evaluate).await;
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
        let exact = (pixel[0], pixel[2], pixel[3]);
        assert_eq!(exact, (255, 0, 255), "{kind}: {pixel:?}");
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

    fn program(path: PathBuf, script: &str) -> PathBuf {
        goat2_engine_api::spawn_guard::create_locked(|| {
            std::fs::write(&path, script).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        });
        path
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
        // It answers only a call that came in on 3, with what it got on 0.
        let text = format!(
            "#!/bin/sh\nprintf '%s\\n' \"$$\" \"$@\" > '{}/args'\n\
             call=$(dd bs=1 count=9 <&3 2>/dev/null)\n\
             if [ \"$call\" = '{{\"id\":1,\"' ] && [ -z \"$(cat)\" ]; then\n\
             printf '{{\"id\":1,\"result\":{{}}}}\\0' >&4\nfi\nexec sleep 60\n",
            dir.path().display()
        );
        let spec = LaunchSpec {
            by_pipe: true,
            ..spec(program(dir.path().join("a browser"), &text))
        };
        let deadline = Instant::now() + Duration::from_secs(60);
        let launched = BrowserProcess::launch(&spec, deadline).await;
        let (process, connection, _events) = launched.unwrap();
        assert!(!connection.is_closed());
        let args = std::fs::read_to_string(dir.path().join("args")).unwrap();
        let args: Vec<&str> = args.lines().collect();
        assert_eq!(args[0], process.pid.unwrap().to_string());
        assert_eq!(args[1], "--remote-debugging-pipe");
        assert_eq!(args[args.len() - 1], "about:blank");
        process.shutdown().await;
    }

    #[tokio::test]
    async fn an_agent_is_told_why_the_browser_ended() {
        use crate::direct_cdp::{DirectCdpConfig, DirectCdpTabPort, test_support};
        assert_eq!(
            fixed_folders("bin:/usr/bin::/a/../b:/bin".as_ref()),
            "/usr/bin:/bin"
        );
        let dir = tempfile::tempdir().unwrap();
        let place = dir.path().display();
        let script = format!(
            "#!/bin/sh\npwd > '{place}/started-in'\necho 'error while loading shared libraries: libx.so' >&2\nexit 127\n"
        );
        let program = program(dir.path().join("browser"), &script);
        for fenced in [false, true] {
            let _seen = fenced.then(|| fence_for_this_thread(fence().shared()));
            let config = DirectCdpConfig::for_host(Some(program.clone()), None);
            let open = serde_json::json!({"op": "open", "url": "https://example.com/"});
            let outcome = test_support::send(&DirectCdpTabPort::new(config), open).await;
            assert_eq!(test_support::refusal(outcome), "browser_needs_libraries");
            let started_in = std::fs::read_to_string(dir.path().join("started-in")).unwrap();
            assert!(started_in.contains("goat2-cdp-"), "{started_in}");
        }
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
        let program = program(dir.path().join("browser"), "#!/bin/sh\nexec sleep 60\n");
        let start = || async {
            let deadline = Instant::now() + Duration::from_secs(60);
            let started = std::time::Instant::now();
            let spec = spec(program.clone());
            let launched = BrowserProcess::launch(&spec, deadline);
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
        assert!(matches!(error, LaunchError::Exited(None)), "{error}");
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
        let Some(mut spec) = installed_browser() else {
            return;
        };
        spec.by_pipe = true;
        let deadline = Instant::now() + Duration::from_secs(60);
        let launched = BrowserProcess::launch(&spec, deadline).await;
        let (process, connection, _events) = launched.unwrap();
        let targets = connection.call(None, "Target.getTargets", serde_json::json!({}), deadline);
        assert!(targets.await.unwrap()["targetInfos"].is_array());
        assert!(!process.profile_path().join("DevToolsActivePort").exists());
        process.shutdown().await;
    }

    #[test]
    fn a_browser_that_agents_can_change_is_not_used() {
        let dir = tempfile::tempdir().unwrap();
        let platform = goat2_host_kit::chromium::current_shell_platform().unwrap();
        let browser = goat2_host_kit::chromium::pinned_shell(dir.path(), platform);
        std::fs::create_dir_all(browser.parent().unwrap()).unwrap();
        let browser = program(browser, "");
        assert_eq!(resolve_browser(Some(&browser), None), Some(browser.clone()));
        let cached = |managed| resolve_from(None, Some(dir.path()), managed);
        assert_eq!(cached(true), Some(browser.clone()));
        let managed_off = cached(false);
        assert_ne!(managed_off, Some(browser.clone()));
        let mut fence = fence();
        fence.writable = dir.path().to_path_buf();
        let _seen = fence_for_this_thread(fence.shared());
        assert_eq!(resolve_browser(Some(&browser), None), None);
    }
}

#[test]
fn devtools_lines_must_name_a_loopback_browser_endpoint() {
    let url = "ws://127.0.0.1:40123/devtools/browser/ab-cd";
    let line = format!("DevTools listening on {url}\n");
    assert_eq!(parse_devtools_ws_url(&line).as_deref(), Some(url));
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
    for (name, value, disabled) in [
        ("GOAT2_BROWSER_HELPER_SANDBOX", "0", true),
        ("GOAT_SERVER_BROWSER_SANDBOX", "0", true),
        ("GOAT2_BROWSER_HELPER_SANDBOX", "1", false),
        ("OTHER", "0", false),
    ] {
        let get = |key: &str| (key == name).then(|| value.into());
        assert_eq!(sandbox_disabled(&get), disabled, "{name}={value}");
    }
}

#[test]
fn a_failed_start_names_its_cause_and_the_packages_to_install() {
    use LaunchProblem::*;
    let blocked = "[1:FATAL:zygote_host_impl_linux.cc:144] No usable sandbox! If you are";
    let as_root = "[1:ERROR:zygote_host_impl_linux.cc:103] Running as root without --no-sandbox is";
    let lib = "chrome: error while loading shared libraries: libnss3.so: cannot open shared";
    for (said, root, apparmor, problem, step) in [
        (blocked, false, true, Some(AppArmor), "apparmor_parser"),
        (blocked, false, false, Some(NoUserNamespaces), "containers"),
        (blocked, true, true, Some(Root), "nonroot"),
        (as_root, false, false, Some(Root), "nonroot"),
        (lib, false, true, Some(MissingLibraries), "browser status"),
        ("DevTools listening on ws://x", true, true, None, ""),
    ] {
        assert_eq!(LaunchProblem::find(said, root, apparmor), problem, "{said}");
        let told = problem.and_then(|problem| LaunchProblem::step(problem.words().0));
        assert!(told.unwrap_or_default().contains(step), "{told:?}");
    }
    let ldd = "\tlibcups.so.2 => not found\n\tlibc.so.6 => /lib/libc.so.6 (0x1)\n\tlibnss3.so => not found\n\t/tmp/x => not found\n";
    let missing = diagnostics::not_found(ldd);
    assert_eq!(missing, ["libcups.so.2", "libnss3.so"]);
    let dpkg = tempfile::tempdir().unwrap();
    let help = || diagnostics::library_help(&missing, dpkg.path());
    assert!(help().ends_with("apt-get install libcups2 libnss3"));
    std::fs::write(dpkg.path().join("libssl3t64.list"), "").unwrap();
    assert!(help().ends_with("apt-get install libcups2t64 libnss3"));
    assert!(diagnostics::library_help(&[], dpkg.path()).contains("could not name"));
    let other = diagnostics::library_help(&missing, Path::new("/nonexistent"));
    assert!(other.contains("libcups.so.2, libnss3.so") && !other.contains("apt-get"));
}

#[test]
fn only_the_end_of_what_a_browser_says_is_kept() {
    let mut said = String::new();
    for line in ["first".to_owned(), "é".repeat(20_000), "last".to_owned()] {
        diagnostics::remember(&mut said, &line);
    }
    assert!(said.len() <= 16 * 1024 && !said.contains("first") && said.ends_with("é\nlast\n"));
}

#[test]
fn an_explicit_executable_that_is_missing_resolves_to_nothing() {
    let missing = Path::new("/nonexistent/goat2-chrome");
    assert_eq!(resolve_browser(Some(missing), None), None);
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
            let fields = stat.rsplit(')').next().unwrap_or_default();
            let fields: Vec<&str> = fields.split_whitespace().collect();
            fields.len() > 2 && fields[2] == pgid.to_string() && fields[0] != "Z"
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
    let Some(host_spec) = installed_browser() else {
        return;
    };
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

#[test]
fn persistent_profile_rejects_symlinks_non_0700_and_invalid_names() {
    use super::super::profile_lock::{
        ProfileSecurityError, persistent_profile_path, prepare_profile_dirs,
        write_disable_printing_preference,
    };
    let root = tempfile::tempdir().unwrap();
    for bad in [
        "",
        "../escape",
        ".hidden",
        "-lead",
        "a/b",
        "a\\b",
        &"a".repeat(65),
    ] {
        assert_eq!(
            persistent_profile_path(root.path(), bad),
            Err(ProfileSecurityError::InvalidName),
            "bad name: {bad}"
        );
    }
    let valid = persistent_profile_path(root.path(), "work_profile-1").unwrap();
    assert_eq!(
        valid,
        root.path().join("browser-profiles").join("work_profile-1")
    );
    let crashpad = prepare_profile_dirs(&valid, true).unwrap();
    assert_eq!(crashpad, valid.join("crashpad"));
    assert!(valid.is_dir() && crashpad.is_dir());

    // Preferences merge preserves sibling settings and sets printing.enabled = false.
    let prefs_dir = valid.join("Default");
    std::fs::create_dir_all(&prefs_dir).unwrap();
    std::fs::write(
        prefs_dir.join("Preferences"),
        r#"{"profile":{"name":"kept"},"printing":{"foo":1,"enabled":true}}"#,
    )
    .unwrap();
    write_disable_printing_preference(&valid).unwrap();
    let merged: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(prefs_dir.join("Preferences")).unwrap())
            .unwrap();
    assert_eq!(merged["profile"]["name"], "kept");
    assert_eq!(merged["printing"]["foo"], 1);
    assert_eq!(merged["printing"]["enabled"], false);

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&valid).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(
            std::fs::metadata(&crashpad).unwrap().permissions().mode() & 0o777,
            0o700
        );

        // Non-0700 profile dir is rejected without silently chmodding.
        let loose = persistent_profile_path(root.path(), "loose").unwrap();
        std::fs::create_dir_all(&loose).unwrap();
        std::fs::set_permissions(&loose, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(
            prepare_profile_dirs(&loose, true),
            Err(ProfileSecurityError::InsecurePermissions)
        );

        // Symlink profile dir is rejected.
        let real_target = root.path().join("real-target");
        std::fs::create_dir_all(&real_target).unwrap();
        std::fs::set_permissions(&real_target, std::fs::Permissions::from_mode(0o700)).unwrap();
        let sym = persistent_profile_path(root.path(), "symlinked").unwrap();
        std::os::unix::fs::symlink(&real_target, &sym).unwrap();
        assert_eq!(
            prepare_profile_dirs(&sym, true),
            Err(ProfileSecurityError::Symlink)
        );

        // Non-0700 or symlink crashpad subdir is also rejected.
        std::fs::set_permissions(&crashpad, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(
            prepare_profile_dirs(&valid, true),
            Err(ProfileSecurityError::InsecurePermissions)
        );
        std::fs::remove_dir(&crashpad).unwrap();
        std::os::unix::fs::symlink(&real_target, &crashpad).unwrap();
        assert_eq!(
            prepare_profile_dirs(&valid, true),
            Err(ProfileSecurityError::Symlink)
        );
    }
}

#[test]
fn concurrent_flock_profile_lock_is_rejected_until_released() {
    use super::super::profile_lock::{ProfileLock, ProfileLockError, prepare_profile_dirs};
    let root = tempfile::tempdir().unwrap();
    let profile = root.path().join("browser-profiles").join("locked");
    prepare_profile_dirs(&profile, true).unwrap();

    let first = ProfileLock::acquire(&profile, Duration::from_secs(60)).unwrap();
    assert!(matches!(
        ProfileLock::acquire(&profile, Duration::from_secs(60)),
        Err(ProfileLockError::AlreadyHeld { .. })
    ));
    drop(first);
    let second = ProfileLock::acquire(&profile, Duration::from_secs(60)).unwrap();
    drop(second);
}

#[cfg(unix)]
#[test]
fn pid_start_time_mismatch_prevents_reaping_unrelated_process() {
    use super::super::profile_lock::{
        OrphanReapOutcome, ProcessIdentity, process_start_time, reap_verified_orphan,
    };
    let mut cmd = std::process::Command::new("/bin/sh");
    cmd.args(["-c", "exec sleep 60"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut child = goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn()).unwrap();
    let pid = child.id();
    let actual = process_start_time(pid).expect("live child start time");

    let mismatched_time = ProcessIdentity {
        pid,
        start_time: actual.wrapping_add(1),
        boot_id: super::super::profile_lock::current_boot_id(),
    };
    assert_eq!(
        reap_verified_orphan(&mismatched_time, Duration::from_millis(200)),
        OrphanReapOutcome::StartTimeMismatch
    );
    assert!(
        child.try_wait().unwrap().is_none(),
        "unrelated process must stay alive"
    );

    if super::super::profile_lock::current_boot_id().is_some() {
        let mismatched_boot = ProcessIdentity {
            pid,
            start_time: actual,
            boot_id: Some("00000000-0000-0000-0000-000000000000".to_owned()),
        };
        assert_eq!(
            reap_verified_orphan(&mismatched_boot, Duration::from_millis(200)),
            OrphanReapOutcome::BootIdMismatch
        );
        assert!(child.try_wait().unwrap().is_none());
    }

    let exact = ProcessIdentity::for_pid(pid).expect("exact identity");
    assert_eq!(
        reap_verified_orphan(&exact, Duration::from_secs(2)),
        OrphanReapOutcome::Reaped
    );
    let _ = child.wait();
}

#[test]
fn macos_timeout_headed_flags_and_tmutil_verification() {
    assert_eq!(startup_timeout_for("macos", true), Duration::from_secs(60));
    assert_eq!(startup_timeout_for("macos", false), Duration::from_secs(30));
    assert_eq!(startup_timeout_for("linux", true), Duration::from_secs(30));
    assert_eq!(
        startup_timeout_for("windows", true),
        Duration::from_secs(25)
    );

    let headed: Vec<String> = launch_args_for(&spec("chrome".into()), Path::new("/p"), true)
        .into_iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    assert!(!headed.iter().any(|a| a == "--headless=new"));
    for flag in [
        "--ozone-platform=x11",
        "--use-angle=swiftshader-webgl",
        "--force-device-scale-factor=2",
    ] {
        assert!(headed.iter().any(|a| a == flag), "missing {flag}");
    }
    assert_eq!(
        super::super::browser_state::blocking_permission_descriptors().len(),
        11
    );
    let persistent_default = super::super::browser_state::PersistentDefault::new(
        "ctx-default".to_owned(),
        super::super::guard::LoopbackGrants::default(),
    );
    assert!(persistent_default.claim_for_thread("thread-a"));
    assert!(persistent_default.claim_for_thread("thread-a"));
    assert!(!persistent_default.claim_for_thread("thread-b"));

    #[cfg(unix)]
    {
        use super::super::profile_lock::{
            TMUTIL_TIMEOUT, TmutilOutcome, exclude_from_time_machine_with,
        };
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let make_script = |name: &str, body: &str| {
            let p = dir.path().join(name);
            goat2_engine_api::spawn_guard::create_locked(|| {
                std::fs::write(&p, body).unwrap();
                std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
            });
            p
        };
        let ok_tmutil = make_script(
            "tmutil-ok",
            "#!/bin/sh\nif [ \"$1\" = isexcluded ]; then printf '[Excluded]\\t%s\\n' \"$2\"; fi\nexit 0\n",
        );
        assert_eq!(
            exclude_from_time_machine_with(&ok_tmutil, dir.path(), TMUTIL_TIMEOUT),
            TmutilOutcome::Excluded
        );
        let inc_tmutil = make_script(
            "tmutil-inc",
            "#!/bin/sh\nif [ \"$1\" = isexcluded ]; then printf '[Included]\\t%s\\n' \"$2\"; fi\nexit 0\n",
        );
        assert_eq!(
            exclude_from_time_machine_with(&inc_tmutil, dir.path(), TMUTIL_TIMEOUT),
            TmutilOutcome::NotExcluded
        );
        let slow_tmutil = make_script("tmutil-slow", "#!/bin/sh\nexec sleep 10\n");
        assert_eq!(
            exclude_from_time_machine_with(&slow_tmutil, dir.path(), Duration::from_millis(100)),
            TmutilOutcome::TimedOut
        );
    }
}

#[tokio::test]
async fn persistent_profile_retains_state_across_restarts() {
    use crate::direct_cdp::{DirectCdpConfig, DirectCdpTabPort, test_support};
    if resolve_browser(None, None).is_none() {
        eprintln!("NOT RUN: no Chromium on this machine");
        return;
    }
    let data_dir = tempfile::tempdir().unwrap();
    let server = test_support::Server::start(test_support::html(
        r#"<html><body><p id="v">init</p><script>
        if (location.search === '?write') { localStorage.setItem('persistKey', 'goat-retained'); }
        document.getElementById('v').textContent = 'val:' + (localStorage.getItem('persistKey') || 'missing');
        </script></body></html>"#,
    ))
    .await;

    let first_port = DirectCdpTabPort::new(
        DirectCdpConfig::for_host(None, None)
            .with_persistent_profile(data_dir.path().to_path_buf(), "persist-e2e"),
    );
    let tab1 = test_support::open(&first_port, &server.url("/?write")).await;
    assert!(test_support::read_until(&first_port, &tab1, "val:goat-retained").await);
    first_port.shutdown().await;

    let profile_dir = data_dir.path().join("browser-profiles").join("persist-e2e");
    assert!(
        profile_dir.is_dir(),
        "persistent profile must survive shutdown"
    );
    assert!(
        profile_dir.join("crashpad").is_dir(),
        "crashpad dir must exist"
    );

    let second_port = DirectCdpTabPort::new(
        DirectCdpConfig::for_host(None, None)
            .with_persistent_profile(data_dir.path().to_path_buf(), "persist-e2e"),
    );
    let tab2 = test_support::open(&second_port, &server.url("/")).await;
    assert!(test_support::read_until(&second_port, &tab2, "val:goat-retained").await);
    second_port.shutdown().await;
}
