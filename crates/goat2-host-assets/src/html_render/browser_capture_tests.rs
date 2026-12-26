use super::*;

#[cfg(unix)]
#[tokio::test]
async fn stale_cleanup_respects_other_host_processes() {
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
    std::fs::create_dir_all(&root).unwrap();
    let dir = tempfile::tempdir_in(root).unwrap();
    let mut child = std::process::Command::new("true").spawn().unwrap();
    let dead_pid = child.id();
    assert!(child.wait().unwrap().success());
    let live = dir.path().join(format!("pool-{}-test", std::process::id()));
    let dead = dir.path().join(format!("pool-{dead_pid}-test"));
    for path in [&live, &dead] {
        std::fs::create_dir(path).unwrap();
        std::fs::File::open(path)
            .unwrap()
            .set_times(
                std::fs::FileTimes::new()
                    .set_modified(std::time::SystemTime::now() - Duration::from_secs(1200)),
            )
            .unwrap();
    }
    super::super::browser_install::remove_stale_dirs(dir.path(), "pool-")
        .await
        .unwrap();
    assert!(live.exists());
    assert!(!dead.exists());
}

#[cfg(unix)]
static POOL_TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[tokio::test]
async fn stale_profile_cleanup_uses_fifteen_minutes() {
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
    std::fs::create_dir_all(&root).unwrap();
    let dir = tempfile::tempdir_in(root).unwrap();
    let path = dir.path().join("old-profile");
    std::fs::create_dir(&path).unwrap();
    let old = std::time::SystemTime::now() - Duration::from_secs(20 * 60);
    super::super::browser_install::tests::set_folder_modified(&path, old);
    super::super::browser_install::remove_stale_dirs(dir.path(), "")
        .await
        .unwrap();
    assert!(!path.exists());
}

#[cfg(unix)]
#[tokio::test]
async fn stale_cleanup_keeps_live_pool_and_recent_install() {
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
    std::fs::create_dir_all(&root).unwrap();
    let dir = tempfile::tempdir_in(root).unwrap();
    let profile = super::super::browser_install::PoolProfile::create(dir.path()).unwrap();
    let staging = dir.path().join(".install-old");
    std::fs::create_dir(&staging).unwrap();
    let age = std::time::SystemTime::now() - Duration::from_secs(20 * 60);
    for path in [&profile.0, &staging] {
        std::fs::File::open(path)
            .unwrap()
            .set_times(std::fs::FileTimes::new().set_modified(age))
            .unwrap();
    }
    super::super::browser_install::remove_stale_dirs(dir.path(), "pool-")
        .await
        .unwrap();
    super::super::browser_install::remove_stale_dirs(dir.path(), ".install-")
        .await
        .unwrap();
    assert!(profile.0.exists());
    assert!(staging.exists());
    let path = profile.0.clone();
    let before = super::super::browser_install::tests::removals_off_this_thread(&path);
    drop(profile);
    // The delete runs on the blocking pool; the profile counts as in use until then.
    let started = std::time::Instant::now();
    while path.exists() {
        assert!(started.elapsed() < Duration::from_secs(10));
        // discipline-allow: test-fixed-sleep poll interval inside a 10 s deadline
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let removals = super::super::browser_install::tests::removals_off_this_thread(&path);
    assert_eq!(removals, before + 1);
}

#[test]
fn recorded_chrome_sandbox_failures_are_actionable() {
    let root = b"[1123/040735.447156:ERROR:zygote_host_impl_linux.cc:103] Running as root without --no-sandbox is not supported. See https://crbug.com/638180.\n";
    let sandbox = b"[ERROR:zygote_host_impl_linux.cc:128] No usable sandbox! Update your kernel or see https://chromium.googlesource.com/chromium/src/+/main/docs/linux/suid_sandbox_development.md";
    assert!(diagnose_stderr(root, false).unwrap().0.contains("nonroot"));
    assert!(
        diagnose_stderr(sandbox, true)
            .unwrap()
            .0
            .contains("nonroot")
    );
    let error = diagnose_stderr(sandbox, false).unwrap();
    assert!(error.is_setup_error());
    assert!(error.0.contains("apparmor_parser"));
    assert!(diagnose_stderr(b"unrelated launch failure", false).is_none());
}

#[tokio::test]
async fn timeout_sends_browser_close_to_started_fake_browser() {
    let (client, server) = tokio::io::duplex(1024);
    let (reader, writer) = tokio::io::split(client);
    let (ready, started) = tokio::sync::oneshot::channel();
    let fake = tokio::spawn(async move {
        let (reader, _writer) = tokio::io::split(server);
        let mut reader = BufReader::new(reader);
        ready.send(()).unwrap();
        let mut request = Vec::new();
        reader.read_until(0, &mut request).await.unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&request[..request.len() - 1]).unwrap()["method"],
            "Target.createBrowserContext"
        );
        request.clear();
        reader.read_until(0, &mut request).await.unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&request[..request.len() - 1]).unwrap()["method"],
            "Browser.close"
        );
    });
    timeout(Duration::from_secs(10), started)
        .await
        .unwrap()
        .unwrap();
    let mut cdp = Cdp::new(reader, writer, "");
    assert!(
        capture_with_deadline(&mut cdp, 320, Appearance::Light, Duration::from_millis(50))
            .await
            .is_err()
    );
    timeout(Duration::from_secs(10), fake)
        .await
        .unwrap()
        .unwrap();
}

#[test]
fn pins_main_frame_and_blocks_files() {
    assert_eq!(
        request_action(
            &format!("{PAGE_URL}#anchor"),
            Some("Document"),
            Some("main"),
            "main"
        ),
        RequestAction::Fulfill
    );
    assert_eq!(
        request_action(
            "https://example.com/",
            Some("Document"),
            Some("main"),
            "main"
        ),
        RequestAction::Deny
    );
    assert_eq!(
        request_action(
            "https://example.com/",
            Some("Document"),
            Some("child"),
            "main"
        ),
        RequestAction::Continue
    );
    assert_eq!(
        request_action(
            "file:///etc/passwd",
            Some("Document"),
            Some("child"),
            "main"
        ),
        RequestAction::Deny
    );
    assert_eq!(
        request_action("file:///etc/passwd", Some("Image"), Some("main"), "main"),
        RequestAction::Deny
    );
    assert_eq!(
        request_action(
            "http://t3-page.localhost/secret",
            Some("Document"),
            Some("child"),
            "main"
        ),
        RequestAction::Deny
    );
    assert_eq!(
        request_action("https://example.com/", Some("Document"), None, "main"),
        RequestAction::Deny
    );
}

#[test]
fn captures_and_clips_console_text_without_splitting_surrogates() {
    let event = json!({"type":"warning", "args":[{"type":"string","value":format!("{PAGE_URL} {}", "😀".repeat(300))},{"type":"number","value":42}]});
    let message = console_message("Runtime.consoleAPICalled", &event).unwrap();
    assert_eq!(message.level, "warning");
    assert!(message.text.starts_with("page.html "));
    assert!(message.text.ends_with('…'));
    assert!(message.text.trim_end_matches('…').encode_utf16().count() <= MAX_CONSOLE_TEXT_UNITS);
    let error = console_message(
        "Runtime.exceptionThrown",
        &json!({"exceptionDetails":{"text":"fallback","exception":{"description":"boom"}}}),
    )
    .unwrap();
    assert_eq!(error.text, "boom");
    assert!(
        console_message(
            "Log.entryAdded",
            &json!({"entry":{"level":"info","text":"quiet"}})
        )
        .is_none()
    );
}

/// Windows has no private pipe to a browser yet, and a page is never captured another way.
#[cfg(not(unix))]
#[tokio::test]
async fn capture_is_refused_where_no_private_pipe_exists() {
    let profile = tempfile::tempdir().unwrap();
    let error = capture_html_screenshot(
        Path::new("/not-a-browser"),
        "",
        320,
        Appearance::Light,
        9,
        profile.path(),
        false,
    )
    .await
    .unwrap_err();
    assert!(error.to_string().contains("unsupported on this platform"));
    assert_eq!(std::fs::read_dir(profile.path()).unwrap().count(), 0);
}

#[cfg(unix)]
#[tokio::test]
async fn refuses_nonempty_profile_before_launch() {
    let scratch = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
    std::fs::create_dir_all(&scratch).unwrap();
    let profile = tempfile::tempdir_in(&scratch).unwrap();
    std::fs::write(
        profile.path().join("DevToolsActivePort"),
        "1234\n/devtools/browser/stale",
    )
    .unwrap();
    let error = capture_html_screenshot(
        Path::new("/not-a-browser"),
        "",
        320,
        Appearance::Light,
        9,
        profile.path(),
        false,
    )
    .await
    .unwrap_err();
    assert!(error.to_string().contains("profile must be empty"));
}

/// The spawn path without a real browser: /bin/sh stands in for Chrome.
#[cfg(unix)]
mod spawn {
    use super::*;

    struct ShChild {
        process: BrowserProcess,
        /// The host's write end of the child's fd 3.
        input: tokio::net::unix::pipe::Sender,
        /// The host's read end of the child's fd 4.
        output: BufReader<tokio::net::unix::pipe::Receiver>,
        /// The host's read end of the child's fd 2.
        stderr: tokio::net::unix::pipe::Receiver,
        /// The numbers the three sources had in the host.
        sources: Vec<i32>,
    }

    /// Runs `sh -c script sh 0 1 2 3 4 <extra...> <sources...>` through [spawn_browser] with
    /// fresh pipes set up as capture_html_screenshot sets them up.
    fn spawn_sh(script: &str, extra_probes: &[i32]) -> ShChild {
        use std::os::fd::{AsFd, AsRawFd};
        let (input, child_input) = tokio::net::unix::pipe::pipe().unwrap();
        let (child_output, output) = tokio::net::unix::pipe::pipe().unwrap();
        let (child_stderr, stderr) = tokio::net::unix::pipe::pipe().unwrap();
        let child_input = child_fd(child_input.as_raw_fd()).unwrap();
        let child_output = child_fd(child_output.as_raw_fd()).unwrap();
        let child_stderr = child_fd(child_stderr.as_raw_fd()).unwrap();
        let sources = vec![
            child_input.as_raw_fd(),
            child_output.as_raw_fd(),
            child_stderr.as_raw_fd(),
        ];
        // The sources share their open file descriptions with the child's fds 3, 4 and 2, so this
        // reads the very flags the child gets: Chrome needs blocking pipes.
        for source in &sources {
            // SAFETY: F_GETFL on fds owned above.
            let flags = unsafe { libc::fcntl(*source, libc::F_GETFL) };
            assert!(
                flags >= 0 && flags & libc::O_NONBLOCK == 0,
                "fd {source} is nonblocking"
            );
        }
        let mut argv: Vec<std::ffi::OsString> = vec!["-c".into(), script.into(), "sh".into()];
        argv.extend(
            (0..5)
                .chain(extra_probes.iter().copied())
                .chain(sources.iter().copied())
                .map(|fd| fd.to_string().into()),
        );
        let process = spawn_browser(
            Path::new("/bin/sh"),
            &argv,
            ChildFds {
                cdp_input: child_input.as_fd(),
                cdp_output: child_output.as_fd(),
                stderr: child_stderr.as_fd(),
            },
        )
        .unwrap();
        ShChild {
            process,
            input,
            output: BufReader::new(output),
            stderr,
            sources,
        }
    }

    async fn line(output: &mut BufReader<tokio::net::unix::pipe::Receiver>) -> String {
        let mut line = String::new();
        timeout(Duration::from_secs(10), output.read_line(&mut line))
            .await
            .expect("the child wrote no line within 10 s")
            .unwrap();
        line.trim_end().to_owned()
    }

    /// The contract Chrome's --remote-debugging-pipe needs: it reads CDP from fd 3 and writes to
    /// fd 4, both blocking (checked in spawn_sh); stdin is /dev/null, stderr reaches the host and
    /// fd 3 ends when the host drops its write end. The child has fds 0-4 and none of the
    /// host-side sources (on macOS also no fd the host left inheritable).
    #[tokio::test]
    async fn spawn_places_blocking_cdp_pipes_on_fds_3_and_4() {
        // On macOS also an fd the host left inheritable (not CLOEXEC) must not reach the child.
        // Its number must be above 4: fds 0-4 are the child's own by design, and a plain open()
        // takes the lowest free number, which a parallel test may just have freed (3 failed in
        // Desk A's macOS gate).
        #[cfg(target_vendor = "apple")]
        let extra = {
            // SAFETY: open and F_DUPFD on our own fds; the copy is closed at the end of the test.
            unsafe {
                let null = libc::open(c"/dev/null".as_ptr(), libc::O_RDONLY | libc::O_CLOEXEC);
                assert!(null >= 0);
                // F_DUPFD (unlike F_DUPFD_CLOEXEC) leaves the copy inheritable.
                let inheritable = libc::fcntl(null, libc::F_DUPFD, FIRST_FREE_FD);
                libc::close(null);
                vec![inheritable]
            }
        };
        #[cfg(not(target_vendor = "apple"))]
        let extra: Vec<i32> = Vec::new();
        assert!(extra.iter().all(|fd| *fd >= FIRST_FREE_FD));
        let script = r#"printf 'ready\n' >&4
IFS= read -r line <&3 || line=read-failed
printf 'pong:%s\n' "$line" >&4
if IFS= read -r more <&3; then echo fd3-more >&4; else echo fd3-eof >&4; fi
if IFS= read -r stdin_line; then echo stdin-has-data >&4; else echo stdin-eof >&4; fi
echo to-stderr >&2
for fd in "$@"; do if [ -e "/dev/fd/$fd" ]; then echo "open:$fd" >&4; else echo "closed:$fd" >&4; fi; done
echo done >&4"#;
        let child = spawn_sh(script, &extra);
        let ShChild {
            mut process,
            input: mut cdp_input,
            mut output,
            mut stderr,
            sources,
        } = child;
        assert_eq!(line(&mut output).await, "ready");
        cdp_input.write_all(b"ping\n").await.unwrap();
        assert_eq!(line(&mut output).await, "pong:ping");
        drop(cdp_input);
        assert_eq!(line(&mut output).await, "fd3-eof");
        assert_eq!(line(&mut output).await, "stdin-eof");
        for fd in 0..5 {
            assert_eq!(line(&mut output).await, format!("open:{fd}"));
        }
        for fd in extra.iter().chain(&sources) {
            // Only numbers above 4 can tell a leak apart from the child's own fds.
            assert!(
                *fd >= FIRST_FREE_FD,
                "host fd {fd} collides with a child fd"
            );
            assert_eq!(line(&mut output).await, format!("closed:{fd}"));
        }
        assert_eq!(line(&mut output).await, "done");
        let mut errors = String::new();
        timeout(Duration::from_secs(10), stderr.read_to_string(&mut errors))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(errors, "to-stderr\n");
        assert!(process.wait_for_exit(Duration::from_secs(10)).await);
        for fd in extra {
            // SAFETY: the fd opened above.
            unsafe { libc::close(fd) };
        }
    }

    /// Dropping the handle (the capture future being dropped) kills and reaps the browser.
    #[tokio::test]
    async fn dropping_the_process_kills_and_reaps_it() {
        let mut child = spawn_sh("printf 'ready\\n' >&4; exec sleep 30", &[]);
        assert_eq!(line(&mut child.output).await, "ready");
        let pid = child.process.pid;
        drop(child.process);
        // sleep holds fd 4 until it dies, so EOF on it proves the kill.
        let mut rest = String::new();
        timeout(
            Duration::from_secs(10),
            child.output.read_to_string(&mut rest),
        )
        .await
        .expect("the child survived the drop")
        .unwrap();
        assert!(rest.is_empty());
        // Reaped by the handle's reaper: waitid no longer knows the pid (a zombie would still
        // answer). WNOWAIT leaves a zombie in place, so this probe cannot do the reaping itself.
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            // SAFETY: zeroed siginfo_t is valid; WNOHANG | WNOWAIT neither blocks nor reaps.
            let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
            let result = unsafe {
                libc::waitid(
                    libc::P_PID,
                    pid as libc::id_t,
                    &mut info,
                    libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
                )
            };
            if result < 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ECHILD) {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the child was not reaped"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    #[tokio::test]
    async fn browser_starts_in_its_own_process_group() {
        let mut child = spawn_sh("printf 'ready\\n' >&4; exec sleep 30", &[]);
        assert_eq!(line(&mut child.output).await, "ready");
        // SAFETY: getpgid only inspects the child, whose handle is still owned here.
        assert_eq!(
            unsafe { libc::getpgid(child.process.pid) },
            child.process.pid
        );
    }

    thread_local! {
        static FORKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    extern "C" fn count_fork() {
        FORKS.with(|forks| forks.set(forks.get() + 1));
    }

    /// A `pthread_atfork` prepare hook runs in the forking thread on every fork and never on
    /// posix_spawn (as in goat2-engine-acp/tests/no_fork.rs). The count is per thread and this test
    /// runs on one thread, so other tests' spawns cannot move it.
    #[tokio::test(flavor = "current_thread")]
    async fn capture_starts_the_browser_without_fork() {
        static REGISTER: std::sync::Once = std::sync::Once::new();
        REGISTER.call_once(|| {
            // SAFETY: registers a counter on a const-initialised thread local.
            assert_eq!(
                unsafe { libc::pthread_atfork(Some(count_fork), None, None) },
                0
            );
        });
        let scratch = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
        std::fs::create_dir_all(&scratch).unwrap();
        let profile = tempfile::tempdir_in(scratch).unwrap();
        let before = FORKS.with(std::cell::Cell::get);
        // /usr/bin/true ignores Chrome's flags and exits, closing the CDP pipe.
        let error = capture_html_screenshot(
            Path::new("/usr/bin/true"),
            "",
            320,
            Appearance::Light,
            9,
            profile.path(),
            false,
        )
        .await
        .unwrap_err();
        assert!(
            error.0 == "the browser disconnected" || error.0 == "the browser connection failed",
            "the fake browser did not start: {error}"
        );
        assert_eq!(FORKS.with(std::cell::Cell::get), before, "capture forked");
    }
}

#[tokio::test]
async fn cdp_delivers_page_and_captures_after_loading() {
    let (client, server_stream) = tokio::io::duplex(65536);
    let (client_reader, client_writer) = tokio::io::split(client);
    let server = tokio::spawn(async move {
        let (reader, mut writer) = tokio::io::split(server_stream);
        let mut reader = BufReader::new(reader);
        async fn read(
            reader: &mut BufReader<tokio::io::ReadHalf<tokio::io::DuplexStream>>,
        ) -> Value {
            let mut bytes = Vec::new();
            reader.read_until(0, &mut bytes).await.unwrap();
            assert_eq!(bytes.pop(), Some(0));
            serde_json::from_slice(&bytes).unwrap()
        }
        async fn send(writer: &mut tokio::io::WriteHalf<tokio::io::DuplexStream>, value: Value) {
            let mut bytes = value.to_string().into_bytes();
            bytes.push(0);
            writer.write_all(&bytes).await.unwrap();
        }
        loop {
            let command = read(&mut reader).await;
            let method = command["method"].as_str().unwrap();
            let id = command["id"].as_u64().unwrap();
            if method == "Browser.close" {
                break;
            }
            if method == "Page.navigate" {
                send(&mut writer, json!({"sessionId":"session","method":"Fetch.requestPaused","params":{"requestId":"request","frameId":"target","resourceType":"Document","request":{"url":PAGE_URL}}})).await;
                let fulfill = read(&mut reader).await;
                assert_eq!(fulfill["method"], "Fetch.fulfillRequest");
                assert_eq!(
                    STANDARD
                        .decode(fulfill["params"]["body"].as_str().unwrap())
                        .unwrap(),
                    b"<p>hello</p>"
                );
                send(&mut writer, json!({"id":fulfill["id"],"result":{}})).await;
                send(&mut writer, json!({"id":id,"result":{"frameId":"target"}})).await;
                send(
                    &mut writer,
                    json!({"sessionId":"session","method":"Page.loadEventFired","params":{}}),
                )
                .await;
                continue;
            }
            let result = match method {
                "Target.createBrowserContext" => json!({"browserContextId":"context"}),
                "Target.createTarget" => json!({"targetId":"target"}),
                "Target.attachToTarget" => json!({"sessionId":"session"}),
                "Emulation.setEmulatedMedia" => {
                    assert_eq!(command["params"]["features"][0]["value"], "light");
                    json!({})
                }
                "Runtime.evaluate" if command["params"]["expression"] == MEASURE => {
                    json!({"result":{"value":5000.2}})
                }
                "Page.captureScreenshot" => {
                    assert_eq!(command["params"]["clip"]["height"], 4000);
                    json!({"data":"png-base64"})
                }
                _ => json!({}),
            };
            send(&mut writer, json!({"id":id,"result":result})).await;
        }
    });
    let mut cdp = Cdp::new(client_reader, client_writer, "<p>hello</p>");
    let result = timeout(
        Duration::from_secs(5),
        capture_with_deadline(&mut cdp, 320, Appearance::Light, Duration::from_secs(5)),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(result.png, "png-base64");
    assert_eq!(result.content_height, 5001);
    assert_eq!(result.captured_height, 4000);
    server.await.unwrap();
}

#[tokio::test]
async fn pipe_frames_handle_fragmentation_and_disconnect() {
    let (client, mut server) = tokio::io::duplex(128);
    let (reader, writer) = tokio::io::split(client);
    let mut cdp = Cdp::new(reader, writer, "");
    server.write_all(b"{\"id\":1,").await.unwrap();
    server
        .write_all(b"\"result\":{}}\0{\"id\":2,\"result\":{}}\0partial")
        .await
        .unwrap();
    drop(server);
    assert_eq!(cdp.receive().await.unwrap().unwrap().0, 1);
    assert_eq!(cdp.receive().await.unwrap().unwrap().0, 2);
    assert!(
        cdp.receive()
            .await
            .unwrap_err()
            .to_string()
            .contains("disconnected")
    );
}

#[cfg(unix)]
#[test]
fn previews_get_a_webgl_backend() {
    for (os, angle) in [
        ("macos", "--use-angle=metal"),
        ("linux", "--use-angle=swiftshader"),
    ] {
        assert_eq!(
            webgl_args(os),
            ["--use-gl=angle", angle, "--enable-unsafe-swiftshader"]
        );
    }
}

/// Set GOAT2_TEST_CHROME to run this against a real Chrome/Chromium executable.
#[cfg(unix)]
#[tokio::test]
async fn real_browser_capture_when_configured() {
    let _guard = POOL_TEST_LOCK.lock().await;
    let chrome = std::env::var_os("GOAT2_TEST_CHROME")
        .map(std::path::PathBuf::from)
        .or_else(goat2_host_kit::chromium::system_browser);
    let Some(chrome) = chrome else {
        eprintln!("skipping real preview: no Chrome found and GOAT2_TEST_CHROME is unset");
        return;
    };
    let scratch = std::env::var_os("GOAT2_TEST_PREVIEW_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target")
        });
    std::fs::create_dir_all(&scratch).unwrap();
    let profile = tempfile::tempdir_in(&scratch).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let proxy = super::super::public_proxy::PublicProxy::start()
        .await
        .unwrap();
    let html = format!(
        r#"<!doctype html><style>html,body{{margin:0;height:1234px;background:#181818;color:#ececec;font:16px sans-serif}}main{{padding:32px}}img{{width:1px;height:1px}}</style><main><h1>HTML preview</h1><p>Browser capture and network isolation test.</p></main><img src="http://127.0.0.1:{port}/secret"><script>console.log('rendered',matchMedia('(prefers-color-scheme: dark)').matches,typeof RTCPeerConnection);for(const kind of ['webgl','webgl2']){{const gl=document.createElement('canvas').getContext(kind);const p=new Uint8Array(4);if(gl){{gl.clearColor(1,0,1,1);gl.clear(gl.COLOR_BUFFER_BIT);gl.readPixels(0,0,1,1,gl.RGBA,gl.UNSIGNED_BYTE,p)}}console.log(kind,p.join())}}</script>"#
    );
    let capture = capture_html_screenshot(
        &chrome,
        &html,
        320,
        Appearance::Dark,
        proxy.port,
        profile.path(),
        std::env::var_os("GOAT_SERVER_BROWSER_SANDBOX").is_some_and(|v| v == "0"),
    )
    .await
    .unwrap();
    assert!(!profile.path().join("DevToolsActivePort").exists());
    assert_eq!(capture.content_height, 1234);
    assert_eq!(capture.captured_height, 1234);
    let png = STANDARD.decode(capture.png).unwrap();
    if let Some(path) = std::env::var_os("GOAT2_TEST_PREVIEW_OUT") {
        std::fs::write(path, &png).unwrap();
    }
    assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
    assert_eq!(u32::from_be_bytes(png[16..20].try_into().unwrap()), 320);
    assert_eq!(u32::from_be_bytes(png[20..24].try_into().unwrap()), 1234);
    assert!(
        capture
            .console_messages
            .iter()
            .any(|m| m.text == "rendered true undefined")
    );
    for drawn in ["webgl 255,0,255,255", "webgl2 255,0,255,255"] {
        assert!(
            capture.console_messages.iter().any(|m| m.text == drawn),
            "{drawn}: {:?}",
            capture
                .console_messages
                .iter()
                .map(|m| &m.text)
                .collect::<Vec<_>>()
        );
    }
    assert!(
        timeout(Duration::from_millis(300), listener.accept())
            .await
            .is_err(),
        "private server received a request"
    );
    proxy.shutdown().await;
    if let Some(mut browser) = take_pooled(&PoolKey {
        executable: chrome,
        no_sandbox: std::env::var_os("GOAT_SERVER_BROWSER_SANDBOX").is_some_and(|v| v == "0"),
        root: scratch,
    }) {
        browser.shutdown().await;
    }
}

#[cfg(unix)]
#[tokio::test]
async fn pooled_browser_reuses_context_proxy_recovers_and_reaps() {
    let _guard = POOL_TEST_LOCK.lock().await;
    use std::os::unix::fs::PermissionsExt;
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
    std::fs::create_dir_all(&root).unwrap();
    let dir = tempfile::tempdir_in(root).unwrap();
    let profile = dir.path().join("caller");
    std::fs::create_dir(&profile).unwrap();
    let browser = dir.path().join("browser");
    let log = dir.path().join("log");
    std::fs::write(&browser, r####"#!/usr/bin/python3
import os, sys, json, time
log = os.path.join(os.path.dirname(__file__), 'log')
def record(v):
    with open(log, 'a') as f:
        f.write(json.dumps(v) + '\n')
record({'launch':os.getpid(), 'args':sys.argv[1:]})
r = os.fdopen(3, 'rb', buffering=0)
w = os.fdopen(4, 'wb', buffering=0)
def send(v): w.write(json.dumps(v).encode()+b'\0')
buf = b''
while True:
    c = r.read(1)
    if not c: break
    if c != b'\0':
        buf += c
        continue
    cmd = json.loads(buf); buf = b''
    method = cmd['method']; record({'method':method, 'params':cmd['params']})
    if method == 'Browser.close':
        time.sleep(0.5)
        continue
    result = {}
    if method == 'Target.createBrowserContext': result = {'browserContextId':'context'}
    if method == 'Target.createTarget': result = {'targetId':'target'}
    if method == 'Target.attachToTarget': result = {'sessionId':'session'}
    if method == 'Runtime.evaluate': result = {'result':{'value': 100}}
    if method == 'Page.captureScreenshot': result = {'data':'png'}
    send({'id':cmd['id'],'result':result})
    if method == 'Page.navigate': send({'sessionId':'session','method':'Page.loadEventFired','params':{}})
record({'eof':os.getpid()})
"####).unwrap();
    std::fs::set_permissions(&browser, std::fs::Permissions::from_mode(0o700)).unwrap();
    async fn read_log(path: &Path) -> Vec<Value> {
        std::fs::read_to_string(path)
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }
    async fn wait_log(path: &Path, key: &str, count: usize) -> Vec<Value> {
        timeout(Duration::from_secs(10), async {
            loop {
                let lines = read_log(path).await;
                if lines.iter().filter(|v| v.get(key).is_some()).count() >= count {
                    break lines;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("fake browser did not reach readiness")
    }
    let capture = |port, ttl| {
        capture_with_pool_ttl(
            &browser,
            "<p>test</p>",
            320,
            Appearance::Light,
            port,
            &profile,
            false,
            ttl,
        )
    };
    capture(1234, Duration::from_secs(10)).await.unwrap();
    capture(5678, Duration::from_secs(10)).await.unwrap();
    let lines = read_log(&log).await;
    let launches: Vec<_> = lines.iter().filter(|v| v.get("launch").is_some()).collect();
    assert_eq!(launches.len(), 1);
    let first_pid = launches[0]["launch"].as_i64().unwrap() as libc::pid_t;
    let args = launches[0]["args"].as_array().unwrap();
    assert!(
        args.iter()
            .any(|a| a == "--proxy-server=socks5://127.0.0.1:1")
    );
    let contexts: Vec<_> = lines
        .iter()
        .filter(|v| v["method"] == "Target.createBrowserContext")
        .collect();
    assert_eq!(contexts.len(), 2);
    for (entry, port) in contexts.iter().zip([1234, 5678]) {
        assert_eq!(entry["params"]["disposeOnDetach"], true);
        assert_eq!(
            entry["params"]["proxyServer"],
            format!("socks5://127.0.0.1:{port}")
        );
        assert_eq!(entry["params"]["proxyBypassList"], "<-loopback>");
    }
    assert_eq!(
        lines
            .iter()
            .filter(|v| v["method"] == "Target.disposeBrowserContext")
            .count(),
        2
    );
    // The pool still owns this unreaped PID; the next capture must detect its death.
    assert_eq!(unsafe { libc::kill(first_pid, libc::SIGKILL) }, 0);
    capture(9012, Duration::from_millis(100)).await.unwrap();
    let lines = wait_log(&log, "launch", 2).await;
    let second = lines
        .iter()
        .filter(|v| v.get("launch").is_some())
        .nth(1)
        .unwrap();
    let second_pid = second["launch"].as_i64().unwrap() as libc::pid_t;
    let profile_path = second["args"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .find_map(|s| s.strip_prefix("--user-data-dir="))
        .unwrap()
        .to_owned();
    // Wait for the idle reaper to remove the slot and start closing the old browser.
    timeout(Duration::from_secs(10), async {
        loop {
            if read_log(&log)
                .await
                .iter()
                .any(|v| v["method"] == "Browser.close")
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    // The old browser deliberately delays exit, so this proves its shutdown does not hold the pool.
    timeout(
        Duration::from_millis(450),
        capture(3456, Duration::from_millis(100)),
    )
    .await
    .unwrap()
    .unwrap();
    wait_log(&log, "eof", 1).await;
    timeout(Duration::from_secs(10), async {
        loop {
            if !Path::new(&profile_path).exists()
                && unsafe { libc::kill(second_pid, 0) } == -1
                && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("idle browser was not reaped");
    wait_log(&log, "eof", 2).await;
}

#[cfg(unix)]
#[tokio::test]
async fn shutdown_closes_pipe_before_waiting_for_browser_exit() {
    use std::os::unix::fs::PermissionsExt;
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
    std::fs::create_dir_all(&root).unwrap();
    let dir = tempfile::tempdir_in(root).unwrap();
    let executable = dir.path().join("browser");
    std::fs::write(&executable, "#!/bin/sh\nprintf 'ready\\n' >&4\ncat <&3 >/dev/null\nprintf eof > \"$(dirname \"$0\")/eof\"\n").unwrap();
    std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
    let key = PoolKey {
        executable,
        no_sandbox: false,
        root: dir.path().to_owned(),
    };
    let mut browser = spawn_pooled(&key).unwrap();
    let mut ready = String::new();
    timeout(
        Duration::from_secs(10),
        browser.cdp.as_mut().unwrap().reader.read_line(&mut ready),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(ready, "ready\n");
    timeout(Duration::from_secs(1), browser.shutdown())
        .await
        .expect("browser waited for SIGKILL");
    assert_eq!(std::fs::read(dir.path().join("eof")).unwrap(), b"eof");
    assert!(browser.child.reaped);
}

#[cfg(unix)]
#[tokio::test]
async fn pooled_error_disposes_and_cancelled_capture_reaps_profile() {
    let _guard = POOL_TEST_LOCK.lock().await;
    use std::os::unix::fs::PermissionsExt;
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
    std::fs::create_dir_all(&root).unwrap();
    let dir = tempfile::tempdir_in(root).unwrap();
    let caller = dir.path().join("caller");
    std::fs::create_dir(&caller).unwrap();
    let executable = dir.path().join("browser");
    std::fs::write(&executable, r####"#!/usr/bin/python3
import os, sys, json
root = os.path.dirname(__file__)
def write(name, value):
    with open(os.path.join(root, name), 'w') as f: f.write(str(value))
write('pid', os.getpid())
write('profile', next(x.split('=',1)[1] for x in sys.argv if x.startswith('--user-data-dir=')))
r=os.fdopen(3,'rb',buffering=0); w=os.fdopen(4,'wb',buffering=0)
def send(value): w.write(json.dumps(value).encode()+b'\0')
buf=b''
while True:
    c=r.read(1)
    if not c: break
    if c != b'\0': buf+=c; continue
    cmd=json.loads(buf); buf=b''; method=cmd['method']
    mode=open(os.path.join(root,'mode')).read()
    if method == 'Browser.close': continue
    if method == 'Page.enable' and mode == 'error':
        send({'id':cmd['id'],'error':{'code':-1,'message':'test'}}); continue
    if method == 'Page.enable' and mode == 'block':
        write('blocked', os.getpid())
        while True: signal.pause()
    if method == 'Target.disposeBrowserContext': write('disposed', os.getpid())
    result={}
    if method == 'Target.createBrowserContext': result={'browserContextId':'context'}
    if method == 'Target.createTarget': result={'targetId':'target'}
    if method == 'Target.attachToTarget': result={'sessionId':'session'}
    if method == 'Runtime.evaluate': result={'result':{'value':100}}
    if method == 'Page.captureScreenshot': result={'data':'png'}
    send({'id':cmd['id'],'result':result})
    if method == 'Page.navigate': send({'sessionId':'session','method':'Page.loadEventFired','params':{}})
"####.replace("import os, sys, json", "import os, sys, json, signal")).unwrap();
    std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::write(dir.path().join("mode"), "ok").unwrap();
    let capture = || {
        capture_with_pool_ttl(
            &executable,
            "",
            320,
            Appearance::Light,
            1234,
            &caller,
            false,
            Duration::from_secs(60),
        )
    };
    capture().await.unwrap();
    let first_pid = std::fs::read_to_string(dir.path().join("pid")).unwrap();
    std::fs::remove_file(dir.path().join("disposed")).unwrap();
    std::fs::write(dir.path().join("mode"), "error").unwrap();
    assert!(capture().await.is_err());
    assert_eq!(
        std::fs::read_to_string(dir.path().join("disposed")).unwrap(),
        first_pid
    );
    std::fs::write(dir.path().join("mode"), "block").unwrap();
    let mut future = Box::pin(capture());
    let (pid, pool_profile) = timeout(Duration::from_secs(10), async {
        loop {
            tokio::select! {
                result = &mut future => panic!("capture finished prematurely: {result:?}"),
                _ = tokio::time::sleep(Duration::from_millis(10)) => {
                    if let (Ok(pid), Ok(profile)) = (std::fs::read_to_string(dir.path().join("blocked")), std::fs::read_to_string(dir.path().join("profile")))
                        && let Ok(pid) = pid.parse::<libc::pid_t>() {
                        break (pid, profile);
                    }
                }
            }
        }
    }).await.expect("browser did not reach its blocking command");
    assert!(Path::new(&pool_profile).exists());
    drop(future);
    timeout(Duration::from_secs(5), async {
        loop {
            if !Path::new(&pool_profile).exists()
                && unsafe { libc::kill(pid, 0) } == -1
                && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("cancelled browser or profile survived");
    let key = PoolKey {
        executable,
        no_sandbox: false,
        root: dir.path().to_owned(),
    };
    assert!(take_pooled(&key).is_none());
}

#[cfg(unix)]
#[tokio::test]
async fn cancelled_capture_kills_browser_and_descendant() {
    use std::os::unix::fs::PermissionsExt;
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
    std::fs::create_dir_all(&root).unwrap();
    let dir = tempfile::tempdir_in(root).unwrap();
    let caller = dir.path().join("caller");
    std::fs::create_dir(&caller).unwrap();
    let executable = dir.path().join("browser");
    std::fs::write(
        &executable,
        r####"#!/usr/bin/python3
import os, signal
root=os.path.dirname(__file__)
pid=os.fork()
if pid == 0:
    with open(os.path.join(root,'grandchild'), 'w') as f: f.write(str(os.getpid()))
    while True: signal.pause()
with open(os.path.join(root,'browser-pid'), 'w') as f: f.write(str(os.getpid()))
while True: signal.pause()
"####,
    )
    .unwrap();
    std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut future = Box::pin(capture_html_screenshot(
        &executable,
        "",
        320,
        Appearance::Light,
        1234,
        &caller,
        false,
    ));
    let (pid, grandchild) = timeout(Duration::from_secs(10), async {
        loop {
            tokio::select! {
                result = &mut future => panic!("browser exited before readiness: {result:?}"),
                _ = tokio::time::sleep(Duration::from_millis(10)) => {
                    let a = std::fs::read_to_string(dir.path().join("browser-pid"));
                    let b = std::fs::read_to_string(dir.path().join("grandchild"));
                    if let (Ok(a), Ok(b)) = (a, b)
                        && let (Ok(a), Ok(b)) = (a.parse::<libc::pid_t>(), b.parse::<libc::pid_t>()) {
                        break (a,b);
                    }
                }
            }
        }
    }).await.expect("browser and descendant did not become ready");
    drop(future);
    timeout(Duration::from_secs(5), async {
        loop {
            let gone = |pid| unsafe { libc::kill(pid, 0) } == -1 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH);
            if gone(pid) && gone(grandchild) { break; }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }).await.expect("browser or descendant was not reaped");
}
