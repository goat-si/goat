//! Request validation and the fetch-to-file and upload exchanges (Go `http_tunnel.go`).

use super::*;

pub(crate) const FORBIDDEN_REQUEST_HEADERS: [&str; 9] = [
    "host",
    "origin",
    "cookie",
    "transfer-encoding",
    "content-length",
    "connection",
    "upgrade",
    "proxy-connection",
    "te",
];

pub(crate) fn is_valid_header_token(name: &str) -> bool {
    !name.is_empty()
        && name.bytes().all(|c| {
            c.is_ascii_alphanumeric()
                || matches!(
                    c,
                    b'!' | b'#'
                        | b'$'
                        | b'%'
                        | b'&'
                        | b'\''
                        | b'*'
                        | b'+'
                        | b'-'
                        | b'.'
                        | b'^'
                        | b'_'
                        | b'`'
                        | b'|'
                        | b'~'
                )
        })
}

/// A relative request path: starts with one `/`, no control characters, no fragment, a valid origin-form target.
pub fn validate_http_path(path: &str) -> Result<(), PoolError> {
    if !path.starts_with('/') || path.starts_with("//") {
        return Err(PoolError::Invalid("invalid HTTP path".into()));
    }
    if path.bytes().any(|c| c < 0x20 || c == 0x7f) || path.contains('#') {
        return Err(PoolError::Invalid(
            "HTTP path contains control characters".into(),
        ));
    }
    let uri: hyper::Uri = path
        .parse()
        .map_err(|_| PoolError::Invalid("invalid HTTP path".into()))?;
    if uri.scheme().is_some() || uri.authority().is_some() {
        return Err(PoolError::Invalid("HTTP path must be relative".into()));
    }
    Ok(())
}

/// Parses the request headers JSON object (`{"name": "value"}`), refusing invalid names, forbidden headers and control
/// characters.
pub fn parse_headers_json(headers_json: &str) -> Result<HeaderMap, PoolError> {
    let mut out = HeaderMap::new();
    let trimmed = headers_json.trim();
    if trimmed.is_empty() {
        return Ok(out);
    }
    if trimmed.len() > MAX_HEADERS_JSON_BYTES {
        return Err(PoolError::Invalid(format!(
            "headers JSON exceeds {MAX_HEADERS_JSON_BYTES} bytes"
        )));
    }
    let raw: BTreeMap<String, String> = serde_json::from_str(trimmed)
        .map_err(|e| PoolError::Invalid(format!("invalid headers JSON: {e}")))?;
    if raw.len() > MAX_REQUEST_HEADERS {
        return Err(PoolError::Invalid(format!(
            "more than {MAX_REQUEST_HEADERS} request headers"
        )));
    }
    for (k, v) in raw {
        if !is_valid_header_token(&k) {
            return Err(PoolError::Invalid(format!(
                "invalid HTTP header name {k:?}"
            )));
        }
        if FORBIDDEN_REQUEST_HEADERS.contains(&k.to_ascii_lowercase().as_str()) {
            return Err(PoolError::Invalid(format!("forbidden HTTP header {k:?}")));
        }
        if v.contains(['\r', '\n', '\0']) {
            return Err(PoolError::Invalid(format!(
                "HTTP header {k:?} contains control characters"
            )));
        }
        let name = HeaderName::from_bytes(k.as_bytes())
            .map_err(|_| PoolError::Invalid(format!("invalid HTTP header name {k:?}")))?;
        let value = HeaderValue::from_bytes(v.as_bytes())
            .map_err(|_| PoolError::Invalid(format!("invalid HTTP header value for {k:?}")))?;
        out.try_insert(name, value)
            .map_err(|_| PoolError::Invalid("too many request headers".into()))?;
    }
    Ok(out)
}

/// Response headers as a JSON object of lowercase names to comma-joined values (keys sorted).
pub fn encode_response_headers(headers: &HeaderMap) -> String {
    let mut flat: BTreeMap<String, String> = BTreeMap::new();
    for name in headers.keys() {
        let joined = headers
            .get_all(name)
            .iter()
            .map(|v| String::from_utf8_lossy(v.as_bytes()).into_owned())
            .collect::<Vec<_>>()
            .join(", ");
        flat.insert(name.as_str().to_ascii_lowercase(), joined);
    }
    serde_json::to_string(&flat).unwrap_or_else(|_| "{}".into())
}

pub(crate) fn validate_file_path(path: &Path, label: &str) -> Result<(), PoolError> {
    let s = path.to_string_lossy();
    if s.trim().is_empty() || s.contains(['\r', '\n', '\0']) {
        return Err(PoolError::Invalid(format!("invalid {label}")));
    }
    Ok(())
}

/// 0 means the default; otherwise 1..=300000 ms.
pub fn normalize_timeout_ms(timeout_ms: u64) -> Result<Duration, PoolError> {
    match timeout_ms {
        0 => Ok(Duration::from_millis(DEFAULT_HTTP_TIMEOUT_MS)),
        1..=MAX_HTTP_TIMEOUT_MS => Ok(Duration::from_millis(timeout_ms)),
        _ => Err(PoolError::Invalid(format!(
            "timeoutMs must be 1..{MAX_HTTP_TIMEOUT_MS}"
        ))),
    }
}

pub(crate) fn is_strong_etag(header: &str) -> bool {
    let t = header.trim();
    t.len() >= 2 && t.starts_with('"') && t.ends_with('"') && !t.contains(['\r', '\n', '\0'])
}

/// The ETag sidecar of a sink: `<sink>.etag` (the layout the app's media and voice caches already hold).
pub fn etag_sidecar_path(sink: &Path) -> PathBuf {
    let mut s = sink.as_os_str().to_owned();
    s.push(".etag");
    PathBuf::from(s)
}

pub(crate) fn parse_content_range_start(header: &str) -> Option<u64> {
    let t = header.trim();
    if !t.get(..6).is_some_and(|p| p.eq_ignore_ascii_case("bytes ")) {
        return None;
    }
    let rest = t[6..].trim();
    let slash = rest.find('/').filter(|&i| i > 0)?;
    let span = rest[..slash].trim();
    let dash = span.find('-').filter(|&i| i > 0)?;
    span[..dash].trim().parse::<u64>().ok()
}

pub(crate) fn temp_name(prefix: &str) -> String {
    let mut b = [0u8; 8];
    let _ = crate::pen::identity::fill_random(&mut b);
    let hex: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!("{prefix}{hex}")
}

/// A temp file in `dir` that is removed on drop unless committed.
pub(crate) struct TempFile {
    path: PathBuf,
    file: Option<tokio::fs::File>,
    committed: bool,
}

impl TempFile {
    pub(crate) async fn create(dir: &Path, prefix: &str) -> Result<Self, PoolError> {
        for _ in 0..8 {
            let path = dir.join(temp_name(prefix));
            match tokio::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
                .await
            {
                Ok(file) => {
                    return Ok(Self {
                        path,
                        file: Some(file),
                        committed: false,
                    });
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(PoolError::Io(format!("create sink temp file: {e}"))),
            }
        }
        Err(PoolError::Io(
            "create sink temp file: name collision".into(),
        ))
    }

    pub(crate) async fn write(&mut self, data: &[u8], what: &str) -> Result<(), PoolError> {
        let file = self
            .file
            .as_mut()
            .ok_or_else(|| PoolError::Io(format!("{what}: temp file already committed")))?;
        file.write_all(data)
            .await
            .map_err(|e| PoolError::Io(format!("{what}: {e}")))
    }

    pub(crate) async fn commit(mut self, to: &Path) -> Result<(), PoolError> {
        if let Some(mut f) = self.file.take() {
            f.flush()
                .await
                .map_err(|e| PoolError::Io(format!("close sink temp file: {e}")))?;
        }
        tokio::fs::rename(&self.path, to)
            .await
            .map_err(|e| PoolError::Io(format!("commit sink file: {e}")))?;
        self.committed = true;
        Ok(())
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        if !self.committed {
            self.file.take();
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

pub(crate) async fn write_etag_sidecar(sink: &Path, etag: &str) -> Result<(), PoolError> {
    let dir = sink.parent().unwrap_or(Path::new("."));
    let mut tmp = TempFile::create(dir, ".pen-etag-").await?;
    tmp.write(etag.trim().as_bytes(), "write etag sidecar")
        .await?;
    tmp.commit(&etag_sidecar_path(sink)).await
}

pub(crate) async fn read_etag_sidecar(sink: &Path) -> Option<String> {
    let raw = tokio::fs::read_to_string(etag_sidecar_path(sink))
        .await
        .ok()?;
    let t = raw.trim().to_owned();
    is_strong_etag(&t).then_some(t)
}

/// One GET or HEAD written to a file (Go `FetchToSinkResume`).
#[derive(Debug, Clone)]
pub struct FetchToSink {
    pub method: Method,
    pub path: String,
    pub headers_json: String,
    pub sink_path: PathBuf,
    /// 0: the default (128 MiB); at most 256 MiB.
    pub max_bytes: u64,
    /// Idle-progress timeout: resets whenever bytes arrive (0: 30 s; at most 120 s).
    pub timeout_ms: u64,
    /// Keep a partial body with a strong ETag (and its sidecar) for a later Range resume.
    pub keep_partial: bool,
    /// Append a 206 answer to the existing sink after checking its ETag and Content-Range start.
    pub append_on_206: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FetchResult {
    pub status: u16,
    pub headers_json: String,
    pub content_type: String,
    pub bytes_written: u64,
}

/// One POST, PUT or PATCH (Go `UploadFile` / `UploadBytes`).
#[derive(Debug, Clone)]
pub struct Upload {
    pub method: Method,
    pub path: String,
    pub headers_json: String,
    pub body: UploadBody,
    /// Whole-exchange timeout (0: 30 s; at most 120 s).
    pub timeout_ms: u64,
}

#[derive(Debug, Clone)]
pub enum UploadBody {
    Bytes(Bytes),
    File(PathBuf),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UploadResult {
    pub status: u16,
    pub headers_json: String,
    pub content_type: String,
    pub body: String,
}

pub(crate) fn content_type(h: &HeaderMap) -> String {
    h.get(header::CONTENT_TYPE)
        .map(|v| String::from_utf8_lossy(v.as_bytes()).into_owned())
        .unwrap_or_default()
}

impl HttpPool {
    /// A streaming GET or HEAD written atomically to `f.sink_path` (Go `FetchToSinkResume`): 2xx bodies through a
    /// `.pen-fetch-*` temp file and a rename; a non-2xx GET's first 64 KiB the same way, so the caller can read a
    /// structured error; HEAD writes nothing. The idle timeout resets on every chunk; the whole transfer is capped at
    /// 30 minutes; neither is retried.
    pub async fn fetch_to_sink(
        &self,
        target: &PoolTarget,
        owner: Option<OwnerTag>,
        f: &FetchToSink,
        cancel: &Cancel,
    ) -> Result<FetchResult, PoolError> {
        if f.method != Method::GET && f.method != Method::HEAD {
            return Err(PoolError::Invalid(
                "fetchToSink method must be GET or HEAD".into(),
            ));
        }
        validate_http_path(&f.path)?;
        let headers = parse_headers_json(&f.headers_json)?;
        validate_file_path(&f.sink_path, "sinkPath")?;
        if f.max_bytes > HARD_MAX_RESPONSE_BYTES {
            return Err(PoolError::Invalid(format!(
                "maxBytes must be 0..{HARD_MAX_RESPONSE_BYTES}"
            )));
        }
        let limit = if f.max_bytes == 0 {
            DEFAULT_MAX_RESPONSE_BYTES
        } else {
            f.max_bytes
        };
        let idle = normalize_timeout_ms(f.timeout_ms)?;
        let op = cancel.child();
        let req = PoolRequest {
            method: f.method.clone(),
            path: f.path.clone(),
            headers,
            body: RequestBody::Empty,
        };
        let work = async {
            let resp =
                match tokio::time::timeout(idle, self.request(target, owner, &req, &op)).await {
                    Ok(r) => r?,
                    Err(_) => {
                        op.cancel();
                        return Err(PoolError::Timeout);
                    }
                };
            fetch_body_to_sink(resp, f, limit, idle, &op).await
        };
        tokio::select! {
            r = work => r,
            _ = tokio::time::sleep(MAX_HTTP_TRANSFER) => {
                op.cancel();
                Err(PoolError::Timeout)
            }
        }
    }

    /// A POST, PUT or PATCH with a bounded body; the response body (at most 8 MiB) comes back as text. An upload whose
    /// write was attempted is never repeated.
    pub async fn upload(
        &self,
        target: &PoolTarget,
        owner: Option<OwnerTag>,
        u: &Upload,
        cancel: &Cancel,
    ) -> Result<UploadResult, PoolError> {
        self.upload_with_progress(target, owner, u, None, cancel)
            .await
    }

    /// Like [Self::upload], reporting throttled `(bytes_sent, total_bytes)` progress while the body streams.
    pub async fn upload_with_progress(
        &self,
        target: &PoolTarget,
        owner: Option<OwnerTag>,
        u: &Upload,
        on_progress: Option<UploadProgressCallback>,
        cancel: &Cancel,
    ) -> Result<UploadResult, PoolError> {
        if u.method != Method::POST && u.method != Method::PUT && u.method != Method::PATCH {
            return Err(PoolError::Invalid(
                "upload method must be POST, PUT, or PATCH".into(),
            ));
        }
        validate_http_path(&u.path)?;
        let headers = parse_headers_json(&u.headers_json)?;
        let timeout = normalize_timeout_ms(u.timeout_ms)?;
        let body = match &u.body {
            UploadBody::Bytes(b) => {
                if b.len() as u64 > MAX_UPLOAD_REQUEST_BYTES {
                    return Err(PoolError::TooLarge(format!(
                        "upload payload exceeds {MAX_UPLOAD_REQUEST_BYTES} bytes"
                    )));
                }
                if b.is_empty() {
                    RequestBody::Empty
                } else {
                    RequestBody::Bytes(b.clone())
                }
            }
            UploadBody::File(path) => {
                validate_file_path(path, "sourcePath")?;
                // Open with O_NONBLOCK (Unix) and fstat the opened FD in one blocking call so a
                // FIFO cannot stall a worker thread and a path swap cannot race stat vs open.
                let path = path.clone();
                let (file, len) = tokio::task::spawn_blocking(move || -> Result<_, PoolError> {
                    let mut opts = std::fs::OpenOptions::new();
                    opts.read(true);
                    #[cfg(any(
                        target_os = "macos",
                        target_os = "ios",
                        target_os = "freebsd",
                        target_os = "openbsd",
                        target_os = "netbsd",
                        target_os = "dragonfly"
                    ))]
                    {
                        use std::os::unix::fs::OpenOptionsExt;
                        opts.custom_flags(0x0004); // O_NONBLOCK
                    }
                    #[cfg(all(
                        any(target_os = "linux", target_os = "android"),
                        not(any(
                            target_arch = "mips",
                            target_arch = "mips64",
                            target_arch = "sparc",
                            target_arch = "sparc64"
                        ))
                    ))]
                    {
                        use std::os::unix::fs::OpenOptionsExt;
                        opts.custom_flags(0o4000); // O_NONBLOCK
                    }
                    let file = opts
                        .open(&path)
                        .map_err(|e| PoolError::Io(format!("open upload source: {e}")))?;
                    let meta = file
                        .metadata()
                        .map_err(|e| PoolError::Io(format!("stat upload source: {e}")))?;
                    if !meta.is_file() {
                        return Err(PoolError::Invalid(
                            "upload source must be a regular file".into(),
                        ));
                    }
                    if meta.len() > MAX_UPLOAD_REQUEST_BYTES {
                        return Err(PoolError::TooLarge(format!(
                            "upload source exceeds {MAX_UPLOAD_REQUEST_BYTES} bytes"
                        )));
                    }
                    Ok((file, meta.len()))
                })
                .await
                .map_err(|e| PoolError::Io(format!("open upload source task failed: {e}")))??;
                RequestBody::File {
                    file: Arc::new(file),
                    len,
                }
            }
        };
        let req = PoolRequest {
            method: u.method.clone(),
            path: u.path.clone(),
            headers,
            body,
        };
        let op = cancel.child();
        let work = async {
            let mut resp = self
                .request_with_progress(target, owner, &req, on_progress, &op)
                .await?;
            let mut data = Vec::new();
            while let Some(chunk) = resp.body.chunk().await {
                let chunk =
                    chunk.map_err(|e| PoolError::Http(format!("upload response body: {e}")))?;
                data.extend_from_slice(&chunk);
                if data.len() as u64 > MAX_UPLOAD_RESPONSE_BYTES {
                    return Err(PoolError::TooLarge(format!(
                        "upload response exceeds {MAX_UPLOAD_RESPONSE_BYTES} bytes"
                    )));
                }
            }
            Ok(UploadResult {
                status: resp.status.as_u16(),
                headers_json: encode_response_headers(&resp.headers),
                content_type: content_type(&resp.headers),
                body: String::from_utf8_lossy(&data).into_owned(),
            })
        };
        match tokio::time::timeout(timeout, work).await {
            Ok(r) => r,
            Err(_) => {
                op.cancel();
                Err(PoolError::Timeout)
            }
        }
    }
}

pub(crate) async fn next_chunk(
    body: &mut PooledBody,
    idle: Duration,
    op: &Cancel,
) -> Result<Option<Bytes>, PoolError> {
    match tokio::time::timeout(idle, body.chunk()).await {
        Err(_) => {
            op.cancel();
            Err(PoolError::Timeout)
        }
        Ok(None) => Ok(None),
        Ok(Some(Ok(b))) => Ok(Some(b)),
        Ok(Some(Err(e))) => {
            if op.is_canceled() {
                Err(PoolError::Canceled)
            } else {
                Err(PoolError::Http(format!("http fetch body: {e}")))
            }
        }
    }
}

pub(crate) async fn fetch_body_to_sink(
    mut resp: PooledResponse,
    f: &FetchToSink,
    limit: u64,
    idle: Duration,
    op: &Cancel,
) -> Result<FetchResult, PoolError> {
    let headers_json = encode_response_headers(&resp.headers);
    let ctype = content_type(&resp.headers);
    let status = resp.status.as_u16();
    let result = |written: u64| FetchResult {
        status,
        headers_json: headers_json.clone(),
        content_type: ctype.clone(),
        bytes_written: written,
    };
    let sink = f.sink_path.as_path();
    let dir = sink.parent().unwrap_or(Path::new("."));

    if f.method == Method::HEAD {
        return Ok(result(0));
    }

    if !(200..300).contains(&status) {
        // Bounded error bodies (up to 64 KiB) go to the sink so callers can surface structured errors.
        let err_limit = MAX_ERROR_RESPONSE_BYTES.min(limit) as usize;
        let mut buf = Vec::new();
        while buf.len() < err_limit {
            match next_chunk(&mut resp.body, idle, op).await? {
                None => break,
                Some(c) => buf.extend_from_slice(&c),
            }
        }
        buf.truncate(err_limit);
        if buf.is_empty() || f.append_on_206 {
            return Ok(result(0));
        }
        tokio::fs::create_dir_all(dir)
            .await
            .map_err(|e| PoolError::Io(format!("create sink directory: {e}")))?;
        let mut tmp = TempFile::create(dir, ".pen-fetch-").await?;
        tmp.write(&buf, "write error sink temp file").await?;
        tmp.commit(sink).await?;
        return Ok(result(buf.len() as u64));
    }

    tokio::fs::create_dir_all(dir)
        .await
        .map_err(|e| PoolError::Io(format!("create sink directory: {e}")))?;
    let etag = resp
        .headers
        .get(header::ETAG)
        .map(|v| String::from_utf8_lossy(v.as_bytes()).trim().to_owned())
        .unwrap_or_default();

    if f.append_on_206 && status == 206 {
        let existing = match tokio::fs::metadata(sink).await {
            Ok(m) => m.len(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => 0,
            Err(e) => return Err(PoolError::Io(format!("stat resume sink: {e}"))),
        };
        let saved = read_etag_sidecar(sink).await;
        if saved.as_deref() != Some(etag.as_str()) || !is_strong_etag(&etag) {
            let _ = tokio::fs::remove_file(sink).await;
            let _ = tokio::fs::remove_file(etag_sidecar_path(sink)).await;
            return Err(PoolError::Resume("resume validator mismatch".into()));
        }
        let range = resp
            .headers
            .get(header::CONTENT_RANGE)
            .map(|v| String::from_utf8_lossy(v.as_bytes()).into_owned())
            .unwrap_or_default();
        if parse_content_range_start(&range) != Some(existing) {
            return Err(PoolError::Resume(format!(
                "content-range offset mismatch (sink size {existing})"
            )));
        }
        let remaining = limit.checked_sub(existing).ok_or_else(|| {
            PoolError::TooLarge(format!("response exceeds maxBytes limit ({limit})"))
        })?;
        let mut file = tokio::fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(sink)
            .await
            .map_err(|e| PoolError::Io(format!("open resume sink file: {e}")))?;
        let mut written = 0u64;
        loop {
            let chunk = next_chunk(&mut resp.body, idle, op).await?;
            let Some(c) = chunk else { break };
            written += c.len() as u64;
            if written > remaining {
                drop(file);
                if let Ok(fh) = std::fs::OpenOptions::new().write(true).open(sink) {
                    let _ = fh.set_len(existing);
                }
                return Err(PoolError::TooLarge(format!(
                    "response exceeds maxBytes limit ({limit})"
                )));
            }
            file.write_all(&c)
                .await
                .map_err(|e| PoolError::Io(format!("write resume sink file: {e}")))?;
        }
        file.flush()
            .await
            .map_err(|e| PoolError::Io(format!("close resume sink file: {e}")))?;
        return Ok(result(written));
    }

    let mut tmp = TempFile::create(dir, ".pen-fetch-").await?;
    let mut written = 0u64;
    loop {
        let chunk = match next_chunk(&mut resp.body, idle, op).await {
            Ok(c) => c,
            Err(err) => {
                // A partial body with a strong validator is kept for a Range resume; any other partial is dropped.
                if f.keep_partial && written > 0 && written <= limit && is_strong_etag(&etag) {
                    if tmp.commit(sink).await.is_ok()
                        && write_etag_sidecar(sink, &etag).await.is_err()
                    {
                        let _ = tokio::fs::remove_file(sink).await;
                        let _ = tokio::fs::remove_file(etag_sidecar_path(sink)).await;
                    }
                } else if f.keep_partial {
                    let _ = tokio::fs::remove_file(sink).await;
                    let _ = tokio::fs::remove_file(etag_sidecar_path(sink)).await;
                }
                return Err(err);
            }
        };
        let Some(c) = chunk else { break };
        written += c.len() as u64;
        if written > limit {
            return Err(PoolError::TooLarge(format!(
                "response exceeds maxBytes limit ({limit})"
            )));
        }
        tmp.write(&c, "write sink temp file").await?;
    }
    tmp.commit(sink).await?;
    let _ = tokio::fs::remove_file(etag_sidecar_path(sink)).await;
    Ok(result(written))
}
