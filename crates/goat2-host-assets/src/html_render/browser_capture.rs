//! One isolated CDP capture, adapted from v1's htmlRender/headlessChrome.ts.
//! The caller owns the profile directory and must supply a public-only SOCKS5 proxy.

use std::{collections::HashMap, path::Path, process::Stdio, time::Duration};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::Serialize;
use serde_json::{Value, json};
#[cfg(unix)]
use tokio::process::Command;
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader},
    time::timeout,
};

use super::preview::Appearance;

const PAGE_ORIGIN: &str = "http://t3-page.localhost";
const PAGE_URL: &str = "http://t3-page.localhost/page.html";
const SETTLE: &str = "document.fonts.ready.then(() => new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(() => resolve(true)))))";
const MEASURE: &str = "(() => { const root = document.documentElement; return root.scrollHeight > root.clientHeight ? root.scrollHeight : root.getBoundingClientRect().height; })()";
const MAX_CONSOLE_MESSAGES: usize = 20;
const MAX_CONSOLE_TEXT_UNITS: usize = 500;
const MAX_CAPTURE_HEIGHT: u32 = 4000;

#[derive(Debug, thiserror::Error)]
#[error("Headless Chrome could not render the page: {0}.")]
pub struct BrowserCaptureError(pub String);

const ROOT_ERROR: &str = "GOAT server is running as root; Chrome's sandbox cannot start. Run GOAT as a nonroot user. Otherwise set `GOAT_SERVER_BROWSER_SANDBOX=0` in the GOAT server's environment and restart the server; this disables Chrome's sandbox. `goat browser setup` cannot fix root sandboxing";
const SANDBOX_ERROR: &str = "This host blocks the sandbox GOAT's browser runs in (AppArmor on Ubuntu 23.10+). Install an AppArmor profile at /etc/apparmor.d/goat-chrome-headless-shell containing:\nabi <abi/4.0>,\ninclude <tunables/global>\nprofile goat-chrome-headless-shell /**/tools/chrome-headless-shell/*/*/chrome-headless-shell flags=(unconfined) {\n  userns,\n  include if exists <local/goat-chrome-headless-shell>\n  include if exists <local/t3-chrome-headless-shell>\n}\nThen run `sudo apparmor_parser -r /etc/apparmor.d/goat-chrome-headless-shell` and try again. If using a system browser, its executable needs a matching AppArmor profile";

impl BrowserCaptureError {
    pub fn is_setup_error(&self) -> bool {
        self.0 == ROOT_ERROR || self.0 == SANDBOX_ERROR
    }
}

fn diagnose_stderr(stderr: &[u8], root: bool) -> Option<BrowserCaptureError> {
    let text = String::from_utf8_lossy(stderr);
    if text.contains("Running as root without --no-sandbox")
        || (root && text.contains("No usable sandbox"))
    {
        Some(BrowserCaptureError(ROOT_ERROR.into()))
    } else if text.contains("No usable sandbox") {
        Some(BrowserCaptureError(SANDBOX_ERROR.into()))
    } else {
        None
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ConsoleMessage {
    pub level: String,
    pub text: String,
}

#[derive(Debug)]
pub struct BrowserCapture {
    pub png: String,
    pub content_height: u32,
    pub captured_height: u32,
    pub console_messages: Vec<ConsoleMessage>,
    pub console_message_count: usize,
}

/// Capture a page. `profile_directory` must be an empty, private directory dedicated to this
/// invocation. `no_sandbox` must only be enabled where the caller has selected that policy.
/// Dropping the future kills the child; on normal completion and timeout it is also reaped.
#[cfg(unix)]
pub async fn capture_html_screenshot(
    executable: &Path,
    html: &str,
    width: u32,
    appearance: Appearance,
    proxy_port: u16,
    profile_directory: &Path,
    no_sandbox: bool,
) -> Result<BrowserCapture, BrowserCaptureError> {
    if width == 0 || proxy_port == 0 {
        return Err(BrowserCaptureError("invalid width or proxy port".into()));
    }
    let mut entries = tokio::fs::read_dir(profile_directory)
        .await
        .map_err(|_| BrowserCaptureError("the browser profile is not accessible".into()))?;
    if entries
        .next_entry()
        .await
        .map_err(|_| BrowserCaptureError("the browser profile is not accessible".into()))?
        .is_some()
    {
        return Err(BrowserCaptureError(
            "the browser profile must be empty".into(),
        ));
    }
    // Chrome's --remote-debugging-pipe reads CDP on fd 3 and writes on fd 4. std places only
    // fds 0-2 when it uses posix_spawn, and a pre_exec dup2 would make it fork instead (on macOS a
    // fork can abort the child: goat2_engine_api::process::lower_spawned_priority). So the pipes go
    // in as stdin and stdout, and /bin/sh moves them onto 3 and 4, puts /dev/null on 0 and 1 and
    // execs the browser (`$0`) in the same process.
    // /bin/sh, not the spawn, would fail to run a missing browser: refuse it here as the spawn did.
    let runnable = std::fs::metadata(executable).is_ok_and(|m| {
        use std::os::unix::fs::PermissionsExt;
        m.is_file() && m.permissions().mode() & 0o111 != 0
    });
    if !runnable {
        return Err(BrowserCaptureError(
            "the browser could not be started".into(),
        ));
    }
    let mut command = Command::new("/bin/sh");
    command
        .args(["-c", r#"exec "$0" "$@" 3<&0 4>&1 0</dev/null 1>/dev/null"#])
        .arg(executable);
    command.args([
        "--headless=new",
        "--remote-debugging-pipe",
        "--no-first-run",
        "--no-default-browser-check",
        "--disable-gpu",
        "--hide-scrollbars",
        "--mute-audio",
        "--block-new-web-contents",
        "--proxy-bypass-list=<-loopback>",
        "--force-webrtc-ip-handling-policy=disable_non_proxied_udp",
    ]);
    command.arg(format!("--proxy-server=socks5://127.0.0.1:{proxy_port}"));
    command.arg(format!("--user-data-dir={}", profile_directory.display()));
    if no_sandbox {
        command.arg("--no-sandbox");
    }
    // Blocking copies of the child ends (above fd 4, so never on the numbers they move to).
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    let pipe_error = || BrowserCaptureError("could not create the browser pipes".into());
    let (input, child_input) = tokio::net::unix::pipe::pipe().map_err(|_| pipe_error())?;
    let (child_output, output) = tokio::net::unix::pipe::pipe().map_err(|_| pipe_error())?;
    fn child_fd(fd: i32) -> std::io::Result<OwnedFd> {
        // SAFETY: fcntl duplicates a valid pipe fd; ownership of the new fd is unique.
        let copy = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 5) };
        if copy < 0 {
            return Err(std::io::Error::last_os_error());
        }
        let owned = unsafe { OwnedFd::from_raw_fd(copy) };
        // Chrome expects blocking pipe endpoints. The parent ends remain nonblocking.
        let flags = unsafe { libc::fcntl(copy, libc::F_GETFL) };
        if flags < 0 || unsafe { libc::fcntl(copy, libc::F_SETFL, flags & !libc::O_NONBLOCK) } < 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(owned)
    }
    let child_input_fd = child_fd(child_input.as_raw_fd()).map_err(|_| pipe_error())?;
    let child_output_fd = child_fd(child_output.as_raw_fd()).map_err(|_| pipe_error())?;
    drop(child_input);
    drop(child_output);
    let mut child = command
        .arg("about:blank")
        .stdin(Stdio::from(child_input_fd))
        .stdout(Stdio::from(child_output_fd))
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| BrowserCaptureError("the browser could not be started".into()))?;

    // The command owns the child ends; release the parent's copies now.
    drop(command);
    let mut stderr = child.stderr.take().expect("stderr was piped");
    let stderr_task = tokio::spawn(async move {
        let mut tail = Vec::new();
        let mut chunk = [0u8; 4096];
        while let Ok(n) = stderr.read(&mut chunk).await {
            if n == 0 {
                break;
            }
            tail.extend_from_slice(&chunk[..n]);
            if tail.len() > 16 * 1024 {
                tail.drain(..tail.len() - 16 * 1024);
            }
        }
        tail
    });
    let mut cdp = Cdp::new(output, input, html);
    let result = capture_with_deadline(&mut cdp, width, appearance, Duration::from_secs(20)).await;
    if timeout(Duration::from_secs(2), child.wait()).await.is_err() {
        let _ = child.kill().await;
        let _ = child.wait().await;
    }
    let mut stderr_task = stderr_task;
    let stderr = match timeout(Duration::from_millis(200), &mut stderr_task).await {
        Ok(Ok(bytes)) => bytes,
        _ => {
            stderr_task.abort();
            Vec::new()
        }
    };
    result
        .map_err(|error| diagnose_stderr(&stderr, unsafe { libc::geteuid() == 0 }).unwrap_or(error))
}

#[cfg(not(unix))]
pub async fn capture_html_screenshot(
    _executable: &Path,
    _html: &str,
    _width: u32,
    _appearance: Appearance,
    _proxy_port: u16,
    _profile_directory: &Path,
    _no_sandbox: bool,
) -> Result<BrowserCapture, BrowserCaptureError> {
    Err(BrowserCaptureError(
        "private browser pipes are unsupported on this platform".into(),
    ))
}

const MAX_CDP_MESSAGE: usize = 64 * 1024 * 1024;
type Reader = BufReader<Box<dyn AsyncRead + Unpin + Send>>;
type Writer = Box<dyn AsyncWrite + Unpin + Send>;

struct Cdp<'a> {
    reader: Reader,
    writer: Writer,
    html: &'a str,
    next_id: u64,
    session: String,
    main_frame: String,
    loaded: bool,
    console: Vec<ConsoleMessage>,
    omitted: usize,
    background: HashMap<u64, String>,
}

async fn capture_with_deadline(
    cdp: &mut Cdp<'_>,
    width: u32,
    appearance: Appearance,
    deadline: Duration,
) -> Result<BrowserCapture, BrowserCaptureError> {
    let result = timeout(deadline, cdp.capture(width, appearance))
        .await
        .unwrap_or_else(|_| {
            Err(BrowserCaptureError(
                "the page did not finish loading within 20 seconds".into(),
            ))
        });
    // v1 headlessChrome.ts:383-394: close on every exit, even timeout or CDP failure.
    let _ = timeout(
        Duration::from_secs(2),
        cdp.post("Browser.close", json!({}), false),
    )
    .await;
    result
}

impl<'a> Cdp<'a> {
    fn new(
        reader: impl AsyncRead + Unpin + Send + 'static,
        writer: impl AsyncWrite + Unpin + Send + 'static,
        html: &'a str,
    ) -> Self {
        Self {
            reader: BufReader::new(Box::new(reader)),
            writer: Box::new(writer),
            html,
            next_id: 0,
            session: String::new(),
            main_frame: String::new(),
            loaded: false,
            console: Vec::new(),
            omitted: 0,
            background: HashMap::new(),
        }
    }

    async fn post(
        &mut self,
        method: &str,
        params: Value,
        session: bool,
    ) -> Result<u64, BrowserCaptureError> {
        self.next_id += 1;
        let id = self.next_id;
        let mut message = json!({"id": id, "method": method, "params": params});
        if session {
            message["sessionId"] = json!(self.session);
        }
        let mut bytes = message.to_string().into_bytes();
        bytes.push(0);
        self.writer
            .write_all(&bytes)
            .await
            .map_err(|_| BrowserCaptureError("the browser connection failed".into()))?;
        Ok(id)
    }

    async fn command(
        &mut self,
        method: &str,
        params: Value,
        session: bool,
    ) -> Result<Value, BrowserCaptureError> {
        let id = self.post(method, params, session).await?;
        loop {
            if let Some((reply_id, result)) = self.receive().await? {
                if reply_id == id {
                    return result;
                }
                if let Some(method) = self.background.remove(&reply_id) {
                    result.map_err(|_| BrowserCaptureError(format!("{method} failed")))?;
                } else {
                    return Err(BrowserCaptureError("unexpected browser response".into()));
                }
            }
        }
    }

    async fn receive(
        &mut self,
    ) -> Result<Option<(u64, Result<Value, BrowserCaptureError>)>, BrowserCaptureError> {
        let mut bytes = Vec::new();
        loop {
            let available = self
                .reader
                .fill_buf()
                .await
                .map_err(|_| BrowserCaptureError("the browser connection failed".into()))?;
            if available.is_empty() {
                return Err(BrowserCaptureError("the browser disconnected".into()));
            }
            let end = available.iter().position(|byte| *byte == 0);
            let count = end.unwrap_or(available.len());
            if bytes.len().saturating_add(count) > MAX_CDP_MESSAGE {
                return Err(BrowserCaptureError("browser response too large".into()));
            }
            bytes.extend_from_slice(&available[..count]);
            self.reader.consume(count + usize::from(end.is_some()));
            if end.is_some() {
                break;
            }
        }
        let message: Value = serde_json::from_slice(&bytes)
            .map_err(|_| BrowserCaptureError("invalid browser response".into()))?;
        if let Some(id) = message.get("id").and_then(Value::as_u64) {
            let result = if message.get("error").is_some() {
                Err(BrowserCaptureError("browser command failed".into()))
            } else {
                Ok(message.get("result").cloned().unwrap_or(Value::Null))
            };
            return Ok(Some((id, result)));
        }
        if message.get("sessionId").and_then(Value::as_str) != Some(self.session.as_str()) {
            return Ok(None);
        }
        let method = message.get("method").and_then(Value::as_str).unwrap_or("");
        let params = &message["params"];
        match method {
            "Fetch.requestPaused" => {
                let request_id = required_str(params, "requestId")?;
                let url = params
                    .pointer("/request/url")
                    .and_then(Value::as_str)
                    .ok_or_else(|| BrowserCaptureError("invalid paused request".into()))?;
                let action = request_action(
                    url,
                    params.get("resourceType").and_then(Value::as_str),
                    params.get("frameId").and_then(Value::as_str),
                    &self.main_frame,
                );
                let (command, args) = match action {
                    RequestAction::Fulfill => (
                        "Fetch.fulfillRequest",
                        json!({"requestId":request_id,"responseCode":200,"responseHeaders":[{"name":"Content-Type","value":"text/html; charset=utf-8"}],"body":STANDARD.encode(self.html)}),
                    ),
                    RequestAction::Continue => {
                        ("Fetch.continueRequest", json!({"requestId":request_id}))
                    }
                    RequestAction::Deny => (
                        "Fetch.failRequest",
                        json!({"requestId":request_id,"errorReason":"AccessDenied"}),
                    ),
                };
                let id = self.post(command, args, true).await?;
                self.background.insert(id, command.into());
            }
            "Page.loadEventFired" => self.loaded = true,
            "Page.frameNavigated" => {
                let frame = &params["frame"];
                if frame.get("id").and_then(Value::as_str) == Some(self.main_frame.as_str()) {
                    let url = frame.get("url").and_then(Value::as_str).unwrap_or("");
                    if url != "about:blank" && url.split('#').next() != Some(PAGE_URL) {
                        return Err(BrowserCaptureError(
                            "the main frame left the preview page".into(),
                        ));
                    }
                }
            }
            _ => {
                if let Some(message) = console_message(method, params) {
                    if self.console.len() < MAX_CONSOLE_MESSAGES {
                        self.console.push(message);
                    } else {
                        self.omitted += 1;
                    }
                }
            }
        }
        Ok(None)
    }

    async fn capture(
        &mut self,
        width: u32,
        appearance: Appearance,
    ) -> Result<BrowserCapture, BrowserCaptureError> {
        let context = self
            .command("Target.createBrowserContext", json!({}), false)
            .await?;
        let context_id = required_str(&context, "browserContextId")?;
        let target = self
            .command(
                "Target.createTarget",
                json!({"url":"about:blank","browserContextId":context_id}),
                false,
            )
            .await?;
        self.main_frame = required_str(&target, "targetId")?.to_owned();
        let attached = self
            .command(
                "Target.attachToTarget",
                json!({"targetId":self.main_frame,"flatten":true}),
                false,
            )
            .await?;
        self.session = required_str(&attached, "sessionId")?.to_owned();
        for method in ["Page.enable", "Runtime.enable", "Log.enable"] {
            self.command(method, json!({}), true).await?;
        }
        let color = match appearance {
            Appearance::Dark => "dark",
            Appearance::Light => "light",
        };
        self.command(
            "Emulation.setEmulatedMedia",
            json!({"features":[{"name":"prefers-color-scheme","value":color}]}),
            true,
        )
        .await?;
        self.command("Page.addScriptToEvaluateOnNewDocument", json!({"source":"delete window.RTCPeerConnection; delete window.webkitRTCPeerConnection;", "runImmediately":true}), true).await?;
        self.command("Fetch.enable", json!({"patterns":[{"urlPattern":format!("{PAGE_ORIGIN}/*")},{"urlPattern":"file://*"},{"urlPattern":"*","resourceType":"Document"}]}), true).await?;
        self.command(
            "Emulation.setDeviceMetricsOverride",
            json!({"width":width,"height":800,"deviceScaleFactor":1,"mobile":false}),
            true,
        )
        .await?;
        self.loaded = false;
        let nav = self
            .command("Page.navigate", json!({"url":PAGE_URL}), true)
            .await?;
        if nav.get("errorText").is_some() {
            return Err(BrowserCaptureError("the page could not be opened".into()));
        }
        while !self.loaded {
            if let Some((id, result)) = self.receive().await? {
                if let Some(method) = self.background.remove(&id) {
                    result.map_err(|_| BrowserCaptureError(format!("{method} failed")))?;
                } else {
                    return Err(BrowserCaptureError("unexpected browser response".into()));
                }
            }
        }
        let settled = self
            .command(
                "Runtime.evaluate",
                json!({"expression":SETTLE,"awaitPromise":true}),
                true,
            )
            .await?;
        if settled.get("exceptionDetails").is_some() {
            return Err(BrowserCaptureError("the page could not settle".into()));
        }
        let measure = self
            .command(
                "Runtime.evaluate",
                json!({"expression":MEASURE,"returnByValue":true}),
                true,
            )
            .await?;
        let value = measure
            .pointer("/result/value")
            .and_then(Value::as_f64)
            .filter(|n| n.is_finite() && *n >= 0.0 && *n <= u32::MAX as f64)
            .ok_or_else(|| BrowserCaptureError("the page height could not be measured".into()))?;
        let content_height = value.ceil() as u32;
        let captured_height = content_height.clamp(1, MAX_CAPTURE_HEIGHT);
        let screenshot = self.command("Page.captureScreenshot", json!({"format":"png","captureBeyondViewport":true,"clip":{"x":0,"y":0,"width":width,"height":captured_height,"scale":1}}), true).await?;
        let png = required_str(&screenshot, "data")?.to_owned();
        while !self.background.is_empty() {
            if let Some((id, result)) = self.receive().await? {
                if let Some(method) = self.background.remove(&id) {
                    result.map_err(|_| BrowserCaptureError(format!("{method} failed")))?;
                } else {
                    return Err(BrowserCaptureError("unexpected browser response".into()));
                }
            }
        }
        let console_message_count = self.console.len() + self.omitted;
        Ok(BrowserCapture {
            png,
            content_height,
            captured_height,
            console_messages: std::mem::take(&mut self.console),
            console_message_count,
        })
    }
}

fn required_str<'a>(value: &'a Value, key: &str) -> Result<&'a str, BrowserCaptureError> {
    value
        .get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| BrowserCaptureError(format!("invalid browser response: {key}")))
}

#[derive(Debug, PartialEq, Eq)]
enum RequestAction {
    Fulfill,
    Continue,
    Deny,
}

fn request_action(
    url: &str,
    resource: Option<&str>,
    frame: Option<&str>,
    main: &str,
) -> RequestAction {
    let url = url.split('#').next().unwrap_or(url);
    if url == PAGE_URL {
        return RequestAction::Fulfill;
    }
    if url.to_ascii_lowercase().starts_with("file:") {
        return RequestAction::Deny;
    }
    if resource == Some("Document")
        && frame.is_some()
        && frame != Some(main)
        && !url.starts_with(&format!("{PAGE_ORIGIN}/"))
    {
        RequestAction::Continue
    } else {
        RequestAction::Deny
    }
}

fn clip_text(text: &str) -> String {
    let mut units = 0;
    let mut end = 0;
    for (i, ch) in text.char_indices() {
        if units + ch.len_utf16() > MAX_CONSOLE_TEXT_UNITS {
            return format!("{}…", &text[..end]);
        }
        units += ch.len_utf16();
        end = i + ch.len_utf8();
    }
    text.to_owned()
}

fn console_message(method: &str, params: &Value) -> Option<ConsoleMessage> {
    let (level, text) = match method {
        "Runtime.consoleAPICalled" => {
            let level = match params.get("type")?.as_str()? {
                "log" | "debug" | "dir" | "dirxml" | "table" | "trace" => "log",
                "info" => "info",
                "warning" => "warning",
                "error" | "assert" => "error",
                _ => return None,
            };
            let text = params
                .get("args")?
                .as_array()?
                .iter()
                .map(|arg| {
                    if let Some(s) = arg.get("value").and_then(Value::as_str) {
                        s.to_owned()
                    } else if let Some(s) = arg.get("description").and_then(Value::as_str) {
                        s.to_owned()
                    } else if let Some(value) = arg.get("value") {
                        value.to_string()
                    } else {
                        arg.get("type")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_owned()
                    }
                })
                .collect::<Vec<_>>()
                .join(" ");
            (level, text)
        }
        "Runtime.exceptionThrown" => {
            let details = params.get("exceptionDetails")?;
            (
                "error",
                details
                    .pointer("/exception/description")
                    .and_then(Value::as_str)
                    .or_else(|| details.get("text").and_then(Value::as_str))?
                    .to_owned(),
            )
        }
        "Log.entryAdded" => {
            let entry = params.get("entry")?;
            let level = entry.get("level")?.as_str()?;
            if level != "warning" && level != "error" {
                return None;
            }
            let mut text = entry.get("text")?.as_str()?.to_owned();
            if let Some(url) = entry.get("url").and_then(Value::as_str) {
                text.push(' ');
                text.push_str(url);
            }
            (level, text)
        }
        _ => return None,
    };
    Some(ConsoleMessage {
        level: level.into(),
        text: clip_text(&text.replace(PAGE_URL, "page.html")),
    })
}

#[cfg(test)]
mod tests {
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
        assert!(
            message.text.trim_end_matches('…').encode_utf16().count() <= MAX_CONSOLE_TEXT_UNITS
        );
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

    /// The browser gets the CDP pipes on fds 3 (requests) and 4 (replies) and /dev/null on 0
    /// and 1, placed by /bin/sh instead of a pre_exec hook; a missing browser still reads as one
    /// that could not be started.
    #[tokio::test]
    async fn browser_gets_cdp_pipes_on_3_and_4_and_null_stdio() {
        use std::os::unix::fs::PermissionsExt;
        let scratch = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
        std::fs::create_dir_all(&scratch).unwrap();
        let (dir, profile) = (
            tempfile::tempdir_in(&scratch).unwrap(),
            tempfile::tempdir_in(&scratch).unwrap(),
        );
        let (report, browser) = (dir.path().join("report"), dir.path().join("fake-browser"));
        let script = format!(
            "#!/bin/sh\n[ -p /dev/fd/3 ] && [ -p /dev/fd/4 ] && [ -c /dev/fd/0 ] && [ -c /dev/fd/1 ] \
             && echo pipes-ok > '{r}'\ndd bs=4096 count=1 <&3 >> '{r}' 2>/dev/null\n",
            r = report.display()
        );
        std::fs::write(&browser, script).unwrap();
        std::fs::set_permissions(&browser, std::fs::Permissions::from_mode(0o755)).unwrap();
        let start = |executable: std::path::PathBuf| {
            let profile = profile.path().to_path_buf();
            async move {
                let at = Appearance::Light;
                capture_html_screenshot(&executable, "", 320, at, 9, &profile, false).await
            }
        };
        let error = start(browser).await.unwrap_err();
        let seen = std::fs::read_to_string(&report).unwrap();
        assert!(seen.starts_with("pipes-ok\n"), "{seen:?} {error}");
        assert!(seen.contains("Target.createBrowserContext"), "{seen:?}");
        let missing = start(dir.path().join("no-such-browser")).await.unwrap_err();
        assert!(
            missing.to_string().contains("could not be started"),
            "{missing}"
        );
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
            async fn send(
                writer: &mut tokio::io::WriteHalf<tokio::io::DuplexStream>,
                value: Value,
            ) {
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
}
