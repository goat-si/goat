use super::*;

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

#[tokio::test]
async fn refuses_nonempty_profile_before_launch() {
    let scratch = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
    std::fs::create_dir_all(&scratch).unwrap();
    let profile = tempfile::tempdir_in(scratch).unwrap();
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

/// Set GOAT2_TEST_CHROME to run this against a real Chrome/Chromium executable.
#[tokio::test]
async fn real_browser_capture_when_configured() {
    let chrome = std::env::var_os("GOAT2_TEST_CHROME")
        .map(std::path::PathBuf::from)
        .or_else(super::super::browser_install::system_browser);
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
    let profile = tempfile::tempdir_in(scratch).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let proxy = super::super::public_proxy::PublicProxy::start()
        .await
        .unwrap();
    let html = format!(
        r#"<!doctype html><style>html,body{{margin:0;height:1234px;background:#181818;color:#ececec;font:16px sans-serif}}main{{padding:32px}}img{{width:1px;height:1px}}</style><main><h1>HTML preview</h1><p>Browser capture and network isolation test.</p></main><img src="http://127.0.0.1:{port}/secret"><script>console.log('rendered',matchMedia('(prefers-color-scheme: dark)').matches,typeof RTCPeerConnection)</script>"#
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
    assert!(
        timeout(Duration::from_millis(300), listener.accept())
            .await
            .is_err(),
        "private server received a request"
    );
    proxy.shutdown().await;
}
