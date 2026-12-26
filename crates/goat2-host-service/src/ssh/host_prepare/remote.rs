//! Remote commands: probe, upload, install, health, activation, Pen join and provider diagnosis.

use super::*;

/// Runs one remote command: an ssh exit 255 becomes a transport error, built here with the join
/// code redacted before the text is bounded (GOAT 1 #3262, review R2). A leading UTF-8 byte order
/// mark (Windows PowerShell may write one) is dropped so the first KEY=VALUE line still parses.
pub(super) async fn exec_on<T: SshTransport + ?Sized>(
    transport: &T,
    host: &str,
    remote_cmd: &str,
    timeout_duration: Duration,
    join_code: Option<&str>,
) -> Result<SshExecOutput, SshTransportError> {
    let mut out = transport.exec(host, remote_cmd, timeout_duration).await?;
    if let Some(rest) = out.stdout.strip_prefix('\u{feff}') {
        out.stdout = rest.to_owned();
    }
    match classify_ssh_exec_failure(out.exit_code, &out.stderr, join_code) {
        Some(err) => Err(err),
        None => Ok(out),
    }
}

pub(super) fn classify_ssh_exec_failure(
    exit_code: i32,
    stderr: &str,
    join_code: Option<&str>,
) -> Option<SshTransportError> {
    if exit_code != 255 {
        return None;
    }
    let detail = command_output_detail(&without_ssh_client_notices(stderr), join_code);
    if is_ssh_auth_failure(stderr) {
        return Some(SshTransportError::AuthFailed(format!(
            "non-interactive SSH key authentication failed (configure SSH keys/agent or ~/.ssh/config): {detail}"
        )));
    }
    Some(SshTransportError::Unreachable(if detail.is_empty() {
        "ssh exited with status 255".into()
    } else {
        detail
    }))
}

pub(super) fn classify_scp_failure(exit_code: i32, stderr: &str) -> SshTransportError {
    // scp copies local files and never carries the join code; its stderr is redacted and bounded.
    let detail = command_output_detail(&without_ssh_client_notices(stderr), None);
    if is_ssh_auth_failure(stderr) {
        return SshTransportError::AuthFailed(format!(
            "non-interactive SCP key authentication failed (configure SSH keys/agent or ~/.ssh/config): {detail}"
        ));
    }
    if is_ssh_unreachable(stderr) {
        return SshTransportError::Unreachable(detail);
    }
    SshTransportError::Io(if detail.is_empty() {
        format!("scp exited with status {exit_code}")
    } else {
        format!("scp exited with status {exit_code}: {detail}")
    })
}

/// The probe. With a port, whether /health answers there; with none (#5677), whether the installed launcher's
/// `status` finds the data folder's host answering as itself: the host then listens on a port the OS picked, and a
/// fixed port could only reach nothing or another server.
pub(super) fn build_probe_command(data_dir: &str, port: Option<u16>) -> String {
    let data_dir_expr = shell_quote_remote_path(data_dir);
    let health_probe = match port {
        Some(port) => format!(
            "if command -v curl >/dev/null 2>&1; then\n\
  CODE=$(curl -sS -o /dev/null -w '%{{http_code}}' --max-time 3 \"http://127.0.0.1:{port}/health\" 2>/dev/null || printf 000)\n\
  [ \"$CODE\" = \"200\" ] && HEALTH=\"yes\"\n\
elif command -v wget >/dev/null 2>&1; then\n\
  wget -q -T 3 -O /dev/null \"http://127.0.0.1:{port}/health\" 2>/dev/null && HEALTH=\"yes\" || true\n\
elif command -v python3 >/dev/null 2>&1; then\n\
  python3 -c 'import urllib.request,sys; r=urllib.request.urlopen(sys.argv[1],timeout=3); sys.exit(0 if r.status==200 else 1)' \"http://127.0.0.1:{port}/health\" 2>/dev/null && HEALTH=\"yes\" || true\n\
elif [ -n \"$BIN\" ]; then\n\
  \"$BIN\" status --data-dir {data_dir_expr} >/dev/null 2>&1 && HEALTH=\"yes\" || true\n\
fi\n"
        ),
        None => format!(
            "if [ -n \"$BIN\" ] && \"$BIN\" status --data-dir {data_dir_expr} >/dev/null 2>&1; then\n\
  HEALTH=\"yes\"\n\
fi\n"
        ),
    };
    format!(
        "OS=$(uname -s 2>/dev/null || printf unknown)\n\
ARCH=$(uname -m 2>/dev/null || printf unknown)\n\
BIN=\"\"\n\
if [ -x \"$HOME/.local/bin/goat2-host\" ]; then\n\
  BIN=\"$HOME/.local/bin/goat2-host\"\n\
elif command -v goat2-host >/dev/null 2>&1; then\n\
  BIN=$(command -v goat2-host)\n\
fi\n\
VER=\"\"\n\
if [ -n \"$BIN\" ]; then\n\
  VER=$(\"$BIN\" version 2>/dev/null | head -n 1 | tr -d '\\r') || VER=\"\"\n\
fi\n\
HEALTH=\"no\"\n\
{health_probe}WRITABLE=\"no\"\n\
if mkdir -p \"$HOME/.local/share/goat2-host\" \"$HOME/.local/bin\" 2>/dev/null && [ -w \"$HOME/.local/share/goat2-host\" ] && [ -w \"$HOME/.local/bin\" ]; then\n\
  WRITABLE=\"yes\"\n\
fi\n\
printf 'OS=%s\\nARCH=%s\\nBIN=%s\\nVERSION=%s\\nHEALTHY=%s\\nWRITABLE=%s\\n' \"$OS\" \"$ARCH\" \"$BIN\" \"$VER\" \"$HEALTH\" \"$WRITABLE\""
    )
}

/// The KEY=VALUE lines of a probe's output (POSIX or Windows), trimmed.
pub(super) fn probe_fields(stdout: &str) -> HashMap<&str, &str> {
    let mut kv: HashMap<&str, &str> = HashMap::new();
    for line in stdout.lines() {
        let trimmed = line.trim();
        if let Some((k, v)) = trimmed.split_once('=') {
            kv.insert(k.trim(), v.trim());
        }
    }
    kv
}

pub(super) fn parse_probe_output(
    stdout: &str,
    join_code: Option<&str>,
) -> Result<ProbeInfo, String> {
    let kv = probe_fields(stdout);

    let raw_os = kv.get("OS").copied().unwrap_or_default();
    let os = match raw_os {
        "Linux" | "linux" => "linux",
        "Darwin" | "darwin" => "darwin",
        other => {
            return Err(format!(
                "unsupported remote OS: {}",
                if other.is_empty() {
                    "unknown".to_owned()
                } else {
                    command_output_text(other, join_code, MAX_VERSION_BYTES)
                }
            ));
        }
    };

    let raw_arch = kv.get("ARCH").copied().unwrap_or_default();
    let arch = match raw_arch {
        "x86_64" | "amd64" | "x64" => "x64",
        "arm64" | "aarch64" => "arm64",
        other => {
            return Err(format!(
                "unsupported remote architecture: {}",
                if other.is_empty() {
                    "unknown".to_owned()
                } else {
                    command_output_text(other, join_code, MAX_VERSION_BYTES)
                }
            ));
        }
    };
    Ok(probe_info(&kv, os, arch, join_code))
}

/// The installation half of a probe (binary, version, health, writable), for an OS and arch already accepted.
pub(super) fn probe_info(
    kv: &HashMap<&str, &str>,
    os: &str,
    arch: &str,
    join_code: Option<&str>,
) -> ProbeInfo {
    let installed_bin = kv
        .get("BIN")
        .copied()
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let installed_version = kv
        .get("VERSION")
        .copied()
        .and_then(|v| parse_host_version(v, join_code));
    let healthy = matches!(kv.get("HEALTHY").copied(), Some("yes" | "true" | "1"));
    let writable = matches!(kv.get("WRITABLE").copied(), Some("yes" | "true" | "1"));

    ProbeInfo {
        os: os.to_owned(),
        arch: arch.to_owned(),
        installed_bin,
        installed_version,
        healthy,
        writable,
    }
}

/// The host version a command printed, redacted (join code included) before it is cut to
/// [MAX_VERSION_BYTES]: results keep it.
pub(super) fn parse_host_version(raw: &str, join_code: Option<&str>) -> Option<String> {
    parse_host_version_text(raw).map(|v| command_output_text(&v, join_code, MAX_VERSION_BYTES))
}

pub(super) fn parse_host_version_text(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.starts_with('{')
        && let Ok(val) = serde_json::from_str::<serde_json::Value>(trimmed)
        && let Some(ver) = val
            .get("version")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
    {
        return Some(ver.to_owned());
    }
    if let Some(rest) = trimmed.strip_prefix("goat2-host ") {
        return rest
            .split_whitespace()
            .next()
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
    }
    trimmed
        .split_whitespace()
        .next()
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

pub(super) fn validate_posix_staging_dir(dir: &str) -> Result<(), String> {
    if dir.is_empty()
        || dir.len() > 512
        || !dir.starts_with('/')
        || dir.ends_with('/')
        || dir
            .bytes()
            .any(|b| b.is_ascii_control() || b.is_ascii_whitespace())
    {
        return Err("remote staging directory path from mktemp is invalid".into());
    }
    let Some((parent, base)) = dir.rsplit_once('/') else {
        return Err("remote staging directory path from mktemp is invalid".into());
    };
    // Require a non-root, canonical parent directory without traversal or shell/RCP metacharacters.
    if parent.is_empty()
        || !parent.starts_with('/')
        || parent[1..].split('/').any(|seg| {
            seg.is_empty()
                || seg == "."
                || seg == ".."
                || seg.bytes().any(|b| {
                    matches!(
                        b,
                        b'$' | b'`'
                            | b';'
                            | b'|'
                            | b'&'
                            | b'*'
                            | b'?'
                            | b'['
                            | b']'
                            | b'\\'
                            | b':'
                            | b'\''
                            | b'"'
                            | b'<'
                            | b'>'
                            | b'('
                            | b')'
                            | b'{'
                            | b'}'
                            | b'~'
                    )
                })
        })
    {
        return Err("remote staging directory parent path from mktemp is invalid".into());
    }
    let Some(suffix) = base.strip_prefix("goat2-prepare.") else {
        return Err("remote staging directory basename from mktemp is invalid".into());
    };
    if suffix.len() < 8
        || suffix.len() > 64
        || !suffix
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return Err("remote staging directory basename from mktemp is invalid".into());
    }
    Ok(())
}

pub(super) async fn create_remote_staging_dir<T: SshTransport + ?Sized>(
    transport: &T,
    host: &str,
    cmd_timeout: Duration,
    join_code: Option<&str>,
) -> Result<String, String> {
    let cmd = "umask 077 && tmp=\"${TMPDIR:-/tmp}\"; while [ \"$tmp\" != \"${tmp%/}\" ]; do tmp=\"${tmp%/}\"; done; [ -n \"$tmp\" ] || tmp=/tmp; mktemp -d \"$tmp/goat2-prepare.XXXXXXXX\"";
    let out = exec_on(transport, host, cmd, cmd_timeout, join_code)
        .await
        .map_err(|e| format!("failed to create remote staging directory: {e}"))?;
    if out.exit_code != 0 {
        return Err(format_exec_failure("remote mktemp", &out, join_code));
    }
    let dir = out
        .stdout
        .lines()
        .last()
        .map(str::trim)
        .unwrap_or_default()
        .to_owned();
    validate_posix_staging_dir(&dir)?;
    Ok(dir)
}

pub(super) async fn upload_script_content<T: SshTransport + ?Sized>(
    transport: &T,
    host: &str,
    script_content: &str,
    remote_script_path: &str,
    transfer_timeout: Duration,
) -> Result<(), String> {
    let temp = LocalTempFile::create_with_contents(script_content)?;
    transport
        .upload_own_file(host, temp.path(), remote_script_path, transfer_timeout)
        .await
        .map_err(|e| format!("failed to upload installer script: {e}"))
}

pub(super) fn build_remote_sha256_command(remote_artifact_path: &str) -> String {
    let quoted = shell_quote(remote_artifact_path);
    format!(
        "if command -v sha256sum >/dev/null 2>&1; then \
           sha256sum < {quoted} | cut -d ' ' -f 1; \
         elif command -v shasum >/dev/null 2>&1; then \
           shasum -a 256 < {quoted} | cut -d ' ' -f 1; \
         else \
           printf 'sha256sum or shasum is required\\n' >&2; exit 127; \
         fi"
    )
}

/// Whether the file at `remote_path` has the digest `expected` there too, or what went wrong.
pub(super) async fn is_uploaded_as<T: SshTransport + ?Sized>(
    transport: &T,
    platform: Platform,
    validated: &ValidatedRequest,
    remote_path: &str,
    expected: &str,
    limit: Duration,
) -> Result<(), String> {
    let command = platform.sha256_command(remote_path);
    let join_code = validated.join_code.as_deref();
    let asked = match &command {
        Ok(command) => exec_on(transport, &validated.host, command, limit, join_code).await,
        Err(msg) => Err(SshTransportError::Io(msg.clone())),
    };
    let answer = asked.map_err(|err| format!("remote SHA-256 verification failed: {err}"))?;
    if answer.exit_code != 0 {
        return Err(format_exec_failure(
            "remote SHA-256 computation",
            &answer,
            join_code,
        ));
    }
    let found = parse_remote_sha256(&answer.stdout)?;
    if found == expected {
        Ok(())
    } else {
        Err(format!(
            "remote SHA-256 mismatch: expected {expected}, got {found}"
        ))
    }
}

pub(super) fn parse_remote_sha256(stdout: &str) -> Result<String, String> {
    let token = stdout
        .split_whitespace()
        .next()
        .ok_or_else(|| "remote SHA-256 command returned empty output".to_owned())?;
    validate_sha256_hex(token)
        .map_err(|_| "remote SHA-256 command returned an invalid digest".to_owned())
}

pub(super) fn build_install_command(
    remote_script_path: &str,
    staged_artifact: Option<&(ArtifactKind, String, String)>,
    validated: &ValidatedRequest,
    upgrade: bool,
) -> String {
    let mut parts = vec!["sh".to_owned(), shell_quote(remote_script_path)];

    if let Some((kind, remote_path, sha256)) = staged_artifact {
        match kind {
            ArtifactKind::Archive => {
                parts.push("--archive".to_owned());
                parts.push(shell_quote(remote_path));
            }
            ArtifactKind::Binary => {
                parts.push("--binary".to_owned());
                parts.push(shell_quote(remote_path));
            }
        }
        parts.push("--sha256".to_owned());
        parts.push(shell_quote(sha256));
    } else if let Some(ref base_url) = validated.base_url {
        parts.push("--base-url".to_owned());
        parts.push(shell_quote(base_url));
        if let Some(ref sha256) = validated.sha256 {
            parts.push("--sha256".to_owned());
            parts.push(shell_quote(sha256));
        }
    }

    if let Some(ref version) = validated.version {
        parts.push("--version".to_owned());
        parts.push(shell_quote(version));
    }

    parts.push("--data-dir".to_owned());
    parts.push(shell_quote_remote_path(&validated.data_dir));

    if upgrade {
        // The running service is switched by Stage 5b; see host_prepare_upgrade.rs.
        parts.push("--no-service".to_owned());
    }

    if let Some(ref join_code) = validated.join_code {
        parts.push("--join".to_owned());
        parts.push(shell_quote(join_code));
    }

    parts.push("--yes".to_owned());
    // An installer that exits 0 must leave a goat2-host that runs: otherwise the install failed
    // (#5517: versions/ was left empty and the run went on to wait 60 s for a health check that
    // could never pass), and its own output is the reason the error shows.
    format!(
        "{} && {{ {INSTALLED_HOST_CHECK} exit {NOT_INSTALLED_EXIT}; fi; }}",
        parts.join(" "),
    )
}

/// Exit code of an install whose installer exited 0 but left no goat2-host that runs.
pub(super) const NOT_INSTALLED_EXIT: i32 = 70;

/// The launcher the installer links, ~/.local/bin/goat2-host (never another goat2-host on PATH, which
/// an installer that failed would leave as it was), must answer `version`; else the install exits
/// [NOT_INSTALLED_EXIT] naming what is missing (the caller closes the `if` after that exit).
const INSTALLED_HOST_CHECK: &str = "BIN=\"$HOME/.local/bin/goat2-host\"; \
if [ ! -x \"$BIN\" ] || ! \"$BIN\" version >/dev/null 2>&1; then \
printf 'goat2 install: the installer exited 0 but no goat2-host that runs is installed (~/.local/bin/goat2-host is missing or does not start)\\n' >&2;";

pub(super) fn build_service_command(subcommand: &str, data_dir: &str) -> String {
    let data_dir_expr = shell_quote_remote_path(data_dir);
    format!(
        "HOST_BIN=\"$HOME/.local/bin/goat2-host\"\n\
if [ ! -x \"$HOST_BIN\" ]; then HOST_BIN=$(command -v goat2-host 2>/dev/null || true); fi\n\
[ -n \"$HOST_BIN\" ] || {{ printf 'goat2-host binary not found\\n' >&2; exit 127; }}\n\
\"$HOST_BIN\" service {subcommand} --data-dir {data_dir_expr}"
    )
}

pub(super) fn build_health_check_command(port: u16) -> String {
    // HEALTH_BODY is the running server's /health (its version is the binary that runs); VERSION is
    // the launcher's (the installed version). An upgrade is done only when the two agree.
    format!(
        "CODE=\"000\"\n\
BODY=\"\"\n\
if command -v curl >/dev/null 2>&1; then\n\
  OUT=$(curl -sS -w '\\n%{{http_code}}' --max-time 3 \"http://127.0.0.1:{port}/health\" 2>/dev/null) || OUT=\"\"\n\
  CODE=$(printf '%s\\n' \"$OUT\" | tail -n 1)\n\
  BODY=$(printf '%s\\n' \"$OUT\" | sed '$d')\n\
  [ -n \"$CODE\" ] || CODE=\"000\"\n\
elif command -v wget >/dev/null 2>&1; then\n\
  BODY=$(wget -q -T 3 -O - \"http://127.0.0.1:{port}/health\" 2>/dev/null) && CODE=\"200\" || CODE=\"000\"\n\
elif command -v python3 >/dev/null 2>&1; then\n\
  OUT=$(python3 -c 'import urllib.request,sys; r=urllib.request.urlopen(sys.argv[1],timeout=3); print(r.status); print(r.read().decode(\"utf-8\",\"replace\").replace(\"\\n\",\" \"))' \"http://127.0.0.1:{port}/health\" 2>/dev/null) || OUT=000\n\
  CODE=$(printf '%s\\n' \"$OUT\" | head -n 1)\n\
  BODY=$(printf '%s\\n' \"$OUT\" | sed '1d')\n\
fi\n\
printf 'HTTP_STATUS=%s\\n' \"$CODE\"\n\
if [ ! -x \"$HOME/.local/bin/goat2-host\" ] && ! command -v goat2-host >/dev/null 2>&1; then\n\
  printf 'INSTALLED=no\\n'\n\
fi\n\
if [ \"$CODE\" = \"200\" ]; then\n\
  printf 'HEALTH_BODY=%s\\n' \"$(printf '%s' \"$BODY\" | tr -d '\\r\\n')\"\n\
  BIN=\"\"\n\
  if [ -x \"$HOME/.local/bin/goat2-host\" ]; then\n\
    BIN=\"$HOME/.local/bin/goat2-host\"\n\
  elif command -v goat2-host >/dev/null 2>&1; then\n\
    BIN=$(command -v goat2-host)\n\
  fi\n\
  if [ -n \"$BIN\" ]; then\n\
    VER=$(\"$BIN\" version 2>/dev/null | head -n 1 | tr -d '\\r') || VER=\"\"\n\
    printf 'VERSION=%s\\n' \"$VER\"\n\
  fi\n\
fi"
    )
}

/// The health check with no port (#5677): the host listens on a port the OS picked, so the installed launcher's
/// `status --data-dir` answers (host_process.rs `status`: exit 0 and `running` only when the server its host.json
/// names answers /health as itself, same pid and instance). Its exit code and one-line JSON go to
/// [parse_health_output], which reads only `running`, `version` and `reason`; VERSION is the launcher's.
pub(super) fn build_host_status_health_command(data_dir: &str) -> String {
    let data_dir_expr = shell_quote_remote_path(data_dir);
    format!(
        "BIN=\"\"\n\
if [ -x \"$HOME/.local/bin/goat2-host\" ]; then\n\
  BIN=\"$HOME/.local/bin/goat2-host\"\n\
elif command -v goat2-host >/dev/null 2>&1; then\n\
  BIN=$(command -v goat2-host)\n\
fi\n\
if [ -z \"$BIN\" ]; then\n\
  printf 'HOST_STATUS_EXIT=127\\nINSTALLED=no\\n'\n\
  exit 0\n\
fi\n\
CODE=0\n\
OUT=$(\"$BIN\" status --data-dir {data_dir_expr} 2>/dev/null) || CODE=$?\n\
printf 'HOST_STATUS_EXIT=%s\\n' \"$CODE\"\n\
printf 'HOST_STATUS_JSON=%s\\n' \"$(printf '%s' \"$OUT\" | tr -d '\\r\\n')\"\n\
VER=$(\"$BIN\" version 2>/dev/null | head -n 1 | tr -d '\\r') || VER=\"\"\n\
printf 'VERSION=%s\\n' \"$VER\""
    )
}

/// Most bytes of the reason `goat2-host status` gives for a host that does not answer.
const MAX_STATUS_REASON_BYTES: usize = 256;

pub(super) fn parse_health_output(stdout: &str, join_code: Option<&str>) -> HealthReading {
    let mut reading = HealthReading::default();
    let mut status_exit: Option<i64> = None;
    let mut status: Option<serde_json::Value> = None;
    for line in stdout.lines() {
        let trimmed = line.trim();
        if trimmed == "200" {
            reading.healthy = true;
        } else if let Some((k, v)) = trimmed.split_once('=') {
            match k.trim() {
                "HTTP_STATUS" if v.trim() == "200" => {
                    reading.healthy = true;
                }
                "INSTALLED" if v.trim() == "no" => {
                    reading.missing = true;
                }
                "HOST_STATUS_EXIT" => status_exit = v.trim().parse().ok(),
                "HOST_STATUS_JSON" => status = serde_json::from_str(v.trim()).ok(),
                "VERSION" => {
                    reading.installed = parse_host_version(v, join_code);
                }
                "HEALTH_BODY" => {
                    // Only the body's own top-level version; a body without one (an older build)
                    // names no running version.
                    reading.running = serde_json::from_str::<serde_json::Value>(v.trim())
                        .ok()
                        .and_then(|body| body.get("version")?.as_str().map(str::to_owned))
                        .and_then(|ver| parse_host_version(&ver, join_code));
                }
                _ => {}
            }
        }
    }
    if let Some(code) = status_exit {
        let status = status.unwrap_or_default();
        let text = |key: &str| status.get(key).and_then(serde_json::Value::as_str);
        reading.healthy =
            code == 0 && status.get("running") == Some(&serde_json::Value::Bool(true));
        if reading.healthy {
            // host.json's version: the binary that runs. A legacy record without one names none.
            reading.running = text("version").and_then(|v| parse_host_version(v, join_code));
        } else if !reading.missing {
            reading.not_ready = Some(match text("reason").filter(|r| !r.trim().is_empty()) {
                Some(reason) => command_output_text(reason, join_code, MAX_STATUS_REASON_BYTES),
                None if code == 0 => "goat2-host status did not report a running host".to_owned(),
                None => format!("goat2-host status exited {code}"),
            });
        }
    }
    reading
}

/// The shortest SSH budget one health check gets. An attempt started as the wait runs out still
/// gets time to connect: a 100 ms budget always timed out first, and its "timed out after 0s"
/// replaced the reason the earlier checks gave (#5517). The worst case adds this past the wait,
/// within [SshHostPrepareConfig::worst_case_release_upgrade]'s last attempt.
pub(super) const MIN_HEALTH_ATTEMPT: Duration = Duration::from_secs(5);

/// Waits for /health. With `require_installed` (an upgrade) a server still running another version
/// than the installed launcher's, or one where either version is missing (a legacy /health), is not
/// ready yet. Returns the running version, else the launcher's. A host with no goat2-host installed
/// at all fails at once: nothing there can become healthy.
pub(super) async fn wait_for_remote_health<T: SshTransport + ?Sized>(
    transport: &T,
    host: &str,
    health_cmd: &str,
    config: &SshHostPrepareConfig,
    join_code: Option<&str>,
    require_installed: bool,
) -> Result<Option<String>, String> {
    let deadline = Instant::now() + config.health_wait_timeout;
    let mut last_reason = String::from("health endpoint did not return HTTP 200");

    loop {
        let now = Instant::now();
        let remaining = deadline.saturating_duration_since(now);
        let attempt_timeout = config
            .command_timeout
            .min(remaining.max(MIN_HEALTH_ATTEMPT));

        match exec_on(transport, host, health_cmd, attempt_timeout, join_code).await {
            Ok(out) if out.exit_code == 0 => {
                let reading = parse_health_output(&out.stdout, join_code);
                if reading.missing && !reading.healthy {
                    return Err(
                        "goat2-host is not installed on the host (no ~/.local/bin/goat2-host and none on PATH), so it cannot become healthy; the install step left nothing to start".to_owned(),
                    );
                }
                // An upgrade is proved only by both versions, equal.
                let stale = match (&reading.running, &reading.installed) {
                    _ if !require_installed => None,
                    (Some(running), Some(installed)) if running != installed => Some(format!(
                        "the host still runs {running}, not the installed {installed}"
                    )),
                    (Some(_), Some(_)) => None,
                    (None, _) => Some("the host does not report the version it runs".to_owned()),
                    (Some(_), None) => {
                        Some("the installed goat2-host does not report its version".to_owned())
                    }
                };
                if reading.healthy && stale.is_none() {
                    return Ok(reading.running.or(reading.installed));
                }
                let trimmed = out.stdout.trim();
                if let Some(stale) = stale.filter(|_| reading.healthy) {
                    last_reason = stale;
                } else if let Some(why) = reading.not_ready {
                    // Only the status reason: the status record also names the host's pid, port and folder.
                    last_reason = format!("no host answers for the data folder yet ({why})");
                } else if !trimmed.is_empty() {
                    last_reason = format!(
                        "health endpoint not ready ({})",
                        command_output_detail(trimmed, join_code)
                    );
                }
            }
            Ok(out) => {
                last_reason = format_exec_failure("remote health check", &out, join_code);
            }
            Err(err) => {
                last_reason = err.to_string();
            }
        }

        let now = Instant::now();
        if now >= deadline {
            break;
        }
        let sleep_for = config
            .health_poll_interval
            .min(deadline.saturating_duration_since(now));
        if sleep_for.is_zero() {
            break;
        }
        sleep(sleep_for).await;
    }

    Err(format!(
        "remote host failed to become healthy within {}: {last_reason}",
        timeout_label(config.health_wait_timeout)
    ))
}

/// Reads (and removes) an activation's receipt, waiting up to `wait_secs` for its exit code, with
/// its output (redacted and bounded); None when this platform keeps none or it cannot be read.
pub(super) async fn read_activation_result<T: SshTransport + ?Sized>(
    transport: &T,
    host: &str,
    platform: Platform,
    run_id: &str,
    wait_secs: u64,
    config: &SshHostPrepareConfig,
    join_code: Option<&str>,
) -> Option<(upgrade::ActivationResult, String)> {
    let cmd = platform
        .activation_result_command(run_id, wait_secs)?
        .ok()?;
    let out = exec_on(transport, host, &cmd, config.command_timeout, join_code)
        .await
        .ok()?;
    if out.exit_code != 0 {
        return None;
    }
    let result = upgrade::parse_activation_result(&out.stdout)?;
    Some((result, command_output_detail(&out.stderr, join_code)))
}

/// Proves an activation whose SSH session closed (the restarted host may have ended its Pen 2
/// route, or the session timed out): Ok only for a receipt with exit code 0. A failed, unfinished,
/// missing or unreadable receipt, or a platform that keeps none, is an error naming it,
/// with what the health wait saw.
#[allow(clippy::too_many_arguments)] // reason: one call site; the proof needs the session, its drop and the health result
pub(super) async fn prove_detached_activation<T: SshTransport + ?Sized>(
    transport: &T,
    host: &str,
    platform: Platform,
    run_id: &str,
    drop: &str,
    health: &Result<Option<String>, String>,
    config: &SshHostPrepareConfig,
    join_code: Option<&str>,
) -> Result<(), String> {
    let seen = match health {
        Ok(Some(version)) => format!("the host now answers running {version}"),
        Ok(None) => "the host now answers".to_owned(),
        Err(msg) => msg.clone(),
    };
    if platform.activation_result_command(run_id, 0).is_none() {
        return Err(format!(
            "the SSH session closed during the service activation ({drop}) and this platform keeps no record of its result, so the outcome is unknown ({seen}); check goat2-host service status on the host"
        ));
    }
    let wait_secs = config
        .command_timeout
        .saturating_sub(Duration::from_secs(2))
        .as_secs()
        .min(15);
    let mut read = None;
    for _ in 0..2 {
        read = read_activation_result(
            transport, host, platform, run_id, wait_secs, config, join_code,
        )
        .await;
        if read.is_some() {
            break;
        }
    }
    let detail = |d: &str| {
        if d.is_empty() {
            String::new()
        } else {
            format!(": {d}")
        }
    };
    match read {
        Some((upgrade::ActivationResult::Exited(0), _)) => Ok(()),
        Some((upgrade::ActivationResult::Exited(code), out)) => Err(format!(
            "remote service activation failed (exit {code}) after the SSH session closed ({drop}){}",
            detail(&out)
        )),
        Some((upgrade::ActivationResult::Running, out)) => Err(format!(
            "the service activation has not finished after the SSH session closed ({drop}); {seen}{}",
            detail(&out)
        )),
        Some((upgrade::ActivationResult::Gone, _)) => Err(format!(
            "the service activation left no result after the SSH session closed ({drop}); it may never have started; {seen}"
        )),
        None => Err(format!(
            "the service activation's result could not be read after the SSH session closed ({drop}); {seen}"
        )),
    }
}

/// Joins the remote host's Pen node: the one goat2-host supervises at <data dir>/pen
/// (goat2-host-peer pen_node), as install-goat2-server.sh does with GOAT2_PEN_HOME. join starts the node's daemon, and a
/// goat2-pen from before pen/internal/state/sshfiles.go wrote ~/.ssh/goat2-pen whatever its folder was, so a node
/// outside ~/.goat2 (also not reached through a symlink) is given an ssh folder of its own, as goat2-host does.
pub(super) fn build_pen_join_command(join_code: &str, data_dir: &str) -> String {
    let quoted_code = shell_quote(join_code);
    let data = data_dir.trim_end_matches('/');
    let ssh_dir = if data == "~/.goat2" {
        String::new()
    } else {
        format!(
            "data={}\n\
if [ \"$data\" != \"$HOME/.goat2\" ] && [ \"$(cd \"$data\" 2>/dev/null && pwd -P)\" != \"$(cd \"$HOME/.goat2\" 2>/dev/null && pwd -P || echo none)\" ]; then\n\
  export GOAT2_PEN_SSH_DIR=\"$data/pen/ssh\"\n\
fi\n",
            shell_quote_remote_path(data)
        )
    };
    let pen_home = shell_quote_remote_path(&format!("{}/pen", data_dir.trim_end_matches('/')));
    format!(
        "PATH=\"$HOME/.local/bin:$PATH\"\n\
pen=$(command -v goat2-pen 2>/dev/null || true)\n\
if [ -z \"$pen\" ]; then\n\
  printf 'verified Pen 2 (goat2-pen) is not installed on remote host\\n' >&2\n\
  exit 1\n\
fi\n\
probe_code=0\n\
probe=$(\"$pen\" identity --json goat2-installer-probe 2>&1) || probe_code=$?\n\
if [ \"$probe_code\" -ne 2 ] || [ \"$probe\" != 'usage: goat2-pen identity [--json]' ]; then\n\
  printf 'goat2-pen binary could not be verified\\n' >&2\n\
  exit 1\n\
fi\n\
{ssh_dir}GOAT2_PEN_HOME={pen_home} \"$pen\" join {quoted_code}"
    )
}

/// Where provider CLIs are installed beyond a non-interactive SSH shell's PATH (sshd gives macOS
/// /usr/bin:/bin:/usr/sbin:/sbin), as the fleet runtime probe looks for a remote machine
/// (service/runtime_install_probe.rs).
pub(super) const PROVIDER_PATH_PREFIX: &str =
    "$HOME/.local/bin:$HOME/.bun/bin:/usr/local/bin:/opt/homebrew/bin";

/// Each probe (a CLI's --version, an external volume's listing) gets 5 s. GOAT2_PROVIDER_PROBE_SECS (digits only)
/// overrides it for tests, whose freshly written fake CLIs can wait on macOS's first-run scan under CI load (exit 124
/// in ci:full 49013330795).
pub(super) fn build_provider_diagnosis_command() -> String {
    let cli_list = PROVIDER_CLIS.join(" ");
    format!(
        "PATH=\"{PROVIDER_PATH_PREFIX}:$PATH\"\n\
probe_secs=\"${{GOAT2_PROVIDER_PROBE_SECS:-5}}\"\n\
case \"$probe_secs\" in ''|*[!0-9]*) probe_secs=5 ;; esac\n\
check_codex_state() {{\n\
  codex_home=\"${{CODEX_HOME:-$HOME/.codex}}\"\n\
  sqlite_home=\"${{CODEX_SQLITE_HOME:-}}\"\n\
  if [ -z \"$sqlite_home\" ] && [ -f \"$codex_home/config.toml\" ]; then\n\
    sqlite_home=$(awk -v sq=\"'\" '\n\
      /^[[:space:]]*\\[/ {{ exit }}\n\
      /^[[:space:]]*sqlite_home[[:space:]]*=/ {{\n\
        sub(/^[^=]*=[[:space:]]*/, \"\")\n\
        if (substr($0, 1, 1) == \"\\\"\") {{ sub(/^\\\"/, \"\"); sub(/\\\".*$/, \"\"); print; exit }}\n\
        if (substr($0, 1, 1) == sq) {{ sub(sq, \"\"); idx = index($0, sq); if (idx > 0) print substr($0, 1, idx - 1); exit }}\n\
      }}\n\
    ' \"$codex_home/config.toml\" 2>/dev/null || true)\n\
  fi\n\
  for raw_dir in \"$sqlite_home\" \"$codex_home\"; do\n\
    [ -n \"$raw_dir\" ] || continue\n\
    case \"$raw_dir\" in\n\
      '~/'*) dir=\"$HOME/${{raw_dir#~/}}\" ;;\n\
      '~') dir=\"$HOME\" ;;\n\
      *) dir=\"$raw_dir\" ;;\n\
    esac\n\
    case \"$dir\" in\n\
      /Volumes/*)\n\
        vol_rest=\"${{dir#/Volumes/}}\"\n\
        vol_name=\"${{vol_rest%%/*}}\"\n\
        vol_root=\"/Volumes/$vol_name\"\n\
        if [ -n \"$vol_name\" ] && [ ! -d \"$vol_root\" ]; then\n\
          printf 'state volume unavailable: %s (external volume locked or unmounted?)' \"$dir\"\n\
          return 1\n\
        fi\n\
        if [ -n \"$vol_name\" ]; then\n\
          vol_rc=0\n\
          if command -v timeout >/dev/null 2>&1; then\n\
            timeout \"$probe_secs\" ls \"$vol_root\" >/dev/null 2>&1 || vol_rc=$?\n\
          else\n\
            ls \"$vol_root\" >/dev/null 2>&1 &\n\
            ls_pid=$!\n\
            (sleep \"$probe_secs\"; kill \"$ls_pid\" 2>/dev/null) >/dev/null 2>&1 &\n\
            wd_pid=$!\n\
            wait \"$ls_pid\" 2>/dev/null || vol_rc=$?\n\
            kill \"$wd_pid\" 2>/dev/null; wait \"$wd_pid\" 2>/dev/null || true\n\
          fi\n\
          if [ \"$vol_rc\" -ne 0 ]; then\n\
            printf 'state volume inaccessible from SSH session: %s (unlock volume or check macOS Privacy & Security > Removable Volumes / Full Disk Access)' \"$dir\"\n\
            return 1\n\
          fi\n\
        fi\n\
        ;;\n\
    esac\n\
    if [ -e \"$dir\" ]; then\n\
      if [ ! -d \"$dir\" ] || [ ! -r \"$dir\" ] || [ ! -w \"$dir\" ]; then\n\
        printf 'state folder inaccessible: %s (check permissions or macOS Privacy & Security)' \"$dir\"\n\
        return 1\n\
      fi\n\
    fi\n\
  done\n\
  return 0\n\
}}\n\
for cli in {cli_list}; do\n\
  p=$(command -v \"$cli\" 2>/dev/null || true)\n\
  if [ -n \"$p\" ]; then\n\
    rc=0\n\
    if command -v timeout >/dev/null 2>&1; then\n\
      out=$(timeout \"$probe_secs\" \"$p\" --version </dev/null 2>&1) || rc=$?\n\
    else\n\
      out=$(\"$p\" --version </dev/null 2>&1) || rc=$?\n\
    fi\n\
    line=$(printf '%s\\n' \"$out\" | head -n 1 | tr '\\t\\r\\n' '   ')\n\
    clean_p=$(printf '%s' \"$p\" | tr '\\t\\r\\n' '   ')\n\
    if [ \"$rc\" -eq 0 ]; then\n\
      if [ \"$cli\" = \"codex\" ]; then\n\
        state_rc=0\n\
        state_err=$(check_codex_state 2>/dev/null) || state_rc=$?\n\
        if [ \"$state_rc\" -ne 0 ]; then\n\
          clean_err=$(printf '%s' \"$state_err\" | tr '\\t\\r\\n' '   ')\n\
          printf 'PROVIDER\\t%s\\t1\\t%s\\t0\\t%s\\n' \"$cli\" \"$clean_p\" \"$clean_err\"\n\
          continue\n\
        fi\n\
      fi\n\
      printf 'PROVIDER\\t%s\\t1\\t%s\\t1\\t%s\\n' \"$cli\" \"$clean_p\" \"$line\"\n\
    else\n\
      printf 'PROVIDER\\t%s\\t1\\t%s\\t0\\texit %s: %s\\n' \"$cli\" \"$clean_p\" \"$rc\" \"$line\"\n\
    fi\n\
  else\n\
    printf 'PROVIDER\\t%s\\t0\\t\\t0\\tnot installed\\n' \"$cli\"\n\
  fi\n\
done"
    )
}

pub(super) fn parse_provider_diagnosis_output(
    stdout: &str,
    join_code: Option<&str>,
) -> Vec<ProviderCliDiagnosis> {
    let mut parsed: HashMap<String, ProviderCliDiagnosis> = HashMap::new();

    for line in stdout.lines() {
        let fields: Vec<&str> = line.split('\t').collect();
        if fields.len() < 5 || fields[0] != "PROVIDER" {
            continue;
        }
        let provider = fields[1].trim().to_owned();
        if provider.is_empty() {
            continue;
        }
        let installed = matches!(fields[2].trim(), "1" | "true" | "yes");
        let path_str = fields[3].trim();
        let path = (!path_str.is_empty()).then(|| command_output_detail(path_str, join_code));
        let healthy = matches!(fields[4].trim(), "1" | "true" | "yes");
        let raw_tail = if fields.len() > 5 {
            command_output_detail(&fields[5..].join(" "), join_code)
        } else {
            String::new()
        };

        let (version, detail) = if installed && healthy {
            ((!raw_tail.is_empty()).then_some(raw_tail), None)
        } else if installed {
            (
                None,
                Some(if raw_tail.is_empty() {
                    "version check failed".into()
                } else {
                    raw_tail
                }),
            )
        } else {
            (
                None,
                Some(if raw_tail.is_empty() {
                    "not installed".into()
                } else {
                    raw_tail
                }),
            )
        };

        parsed.insert(
            provider.clone(),
            ProviderCliDiagnosis {
                provider,
                installed,
                version,
                path,
                healthy,
                detail,
            },
        );
    }

    PROVIDER_CLIS
        .iter()
        .map(|&name| {
            parsed.remove(name).unwrap_or_else(|| ProviderCliDiagnosis {
                provider: name.to_owned(),
                installed: false,
                version: None,
                path: None,
                healthy: false,
                detail: Some("not reported".into()),
            })
        })
        .collect()
}

/// The error for a remote command that exited non-zero: its stderr without the local ssh client's notices, else
/// its stdout, through [command_output_detail] (redacted and bounded here, before the text goes anywhere).
pub(super) fn format_exec_failure(
    label: &str,
    out: &SshExecOutput,
    join_code: Option<&str>,
) -> String {
    let stderr = without_ssh_client_notices(&out.stderr);
    let stderr = stderr.trim();
    let output = if stderr.is_empty() {
        out.stdout.trim()
    } else {
        stderr
    };
    let detail = command_output_detail(output, join_code);
    if detail.is_empty() {
        format!("{label} failed (exit {})", out.exit_code)
    } else {
        format!("{label} failed (exit {}): {detail}", out.exit_code)
    }
}
