//! The DevTools protocol session that loads a page, settles it and captures it.

use super::*;

#[cfg(any(unix, test))]
impl Cdp {
    pub(super) fn new(
        reader: impl AsyncRead + Unpin + Send + 'static,
        writer: impl AsyncWrite + Unpin + Send + 'static,
        html: &str,
    ) -> Self {
        Self {
            reader: BufReader::new(Box::new(reader)),
            writer: Box::new(writer),
            html: html.to_owned(),
            next_id: 0,
            session: String::new(),
            main_frame: String::new(),
            loaded: false,
            console: Vec::new(),
            omitted: 0,
            background: HashMap::new(),
        }
    }

    #[cfg(unix)]
    pub(super) fn reset(&mut self, html: &str) {
        self.html = html.to_owned();
        self.session.clear();
        self.main_frame.clear();
        self.loaded = false;
        self.console.clear();
        self.omitted = 0;
        self.background.clear();
    }

    pub(super) async fn post(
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

    pub(super) async fn command(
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

    pub(super) async fn receive(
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
                        json!({"requestId":request_id,"responseCode":200,"responseHeaders":[{"name":"Content-Type","value":"text/html; charset=utf-8"}],"body":STANDARD.encode(&self.html)}),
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

    #[cfg(test)]
    pub(super) async fn capture(
        &mut self,
        width: u32,
        appearance: Appearance,
    ) -> Result<BrowserCapture, BrowserCaptureError> {
        let context = self
            .command("Target.createBrowserContext", json!({}), false)
            .await?;
        let context_id = required_str(&context, "browserContextId")?;
        self.capture_in_context(width, appearance, context_id).await
    }

    pub(super) async fn capture_in_context(
        &mut self,
        width: u32,
        appearance: Appearance,
        context_id: &str,
    ) -> Result<BrowserCapture, BrowserCaptureError> {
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

#[cfg(any(unix, test))]
pub(super) fn required_str<'a>(
    value: &'a Value,
    key: &str,
) -> Result<&'a str, BrowserCaptureError> {
    value
        .get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| BrowserCaptureError(format!("invalid browser response: {key}")))
}

#[cfg(any(unix, test))]
#[derive(Debug, PartialEq, Eq)]
pub(super) enum RequestAction {
    Fulfill,
    Continue,
    Deny,
}

#[cfg(any(unix, test))]
pub(super) fn request_action(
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

#[cfg(any(unix, test))]
pub(super) fn clip_text(text: &str) -> String {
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

#[cfg(any(unix, test))]
pub(super) fn console_message(method: &str, params: &Value) -> Option<ConsoleMessage> {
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
