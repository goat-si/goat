//! CLI subcommand handler for `goat2 repl` / `goat2 screen`.
//!
//! Routes inline, `--file`, or stdin (`-`) JavaScript cells over the authenticated loopback
//! `goat2-host` control channel (`POST /api/repl/run`) into the sandboxed `goat_screen_run`
//! QuickJS runtime, preserving secret redaction, workspace boundaries, and deterministic receipts.

use std::io::Read;
use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};

use crate::cli::args::{ReplCommand, ReplSource};
use crate::cli::client::{discover_verified_host, scrub_text};
use crate::cli::{CliOutcome, CliOutput, EXIT_ERROR, EXIT_OK};

/// Exit code for invalid `goat2 repl` usage or when the local host/relay is not ready.
pub const EXIT_REPL_USAGE_OR_HOST: i32 = 2;
/// Maximum source bytes accepted by the sandboxed screen cell (`64 KiB`).
pub const MAX_REPL_SOURCE_BYTES: usize = goat2_contracts::SCREEN_SOURCE_BYTES as usize;
/// Minimum cell timeout in milliseconds.
pub const MIN_REPL_TIMEOUT_MS: u32 = 100;
/// Maximum cell timeout in milliseconds.
pub const MAX_REPL_TIMEOUT_MS: u32 = 120_000;
/// Default cell timeout in milliseconds.
pub const DEFAULT_REPL_TIMEOUT_MS: u32 = goat2_contracts::SCREEN_CELL_WALL_MS;
/// Local host HTTP endpoint path for REPL execution.
const REPL_RUN_PATH: &str = "/api/repl/run";

/// Clean-room live REPL / Code Mode cheat sheet printed by `goat2 repl guide`.
pub const REPL_GUIDE_TEXT: &str = "\
GOAT 2 REPL / Code Mode Guide

Usage:
  goat2 repl \"<code>\" [--session <id> | --thread <id>] [--timeout <ms>] [--reset] [--json]
  goat2 repl --file <path> [--session <id> | --thread <id>] [--timeout <ms>] [--reset] [--json]
  goat2 repl - [--session <id> | --thread <id>] [--timeout <ms>] [--reset] [--json]
  goat2 repl guide [--json]
  (Alias: `goat2 screen ...`)

State & Sessions:
  - Pass `--session <id>` or `--thread <id>` to reuse the same sandboxed QuickJS cell,
    `screen.state`, `screen.values`, and bound targets across invocations.
  - Pass `--reset` to clear persistent globals and start fresh on that session.
  - Omit both for an ephemeral session (its `sessionId` is returned in `--json`).

Browser (`screen.openTab` / `screen.tab` / `screen.listTabs`):
  const tab = await screen.openTab({ url: 'https://example.com' });
  const obs = await tab.observe({ selector: 'main', diff: false }); // or { diff: true, screenshot: true }
  await tab.getByRole('button', { name: 'Continue' }).click();
  await tab.locator('form input[name=\"email\"]').first().fill('user@example.com');
  await tab.scroll({ x: 400, y: 300, deltaY: 600 });
  await tab.drag({ path: [{ x: 100, y: 200 }, { x: 260, y: 200 }], steps: 8 });
  await tab.waitFor({ text: 'Done' }, 5000);
  const page = await tab.read(); // structured page text; tab.screenshot() for pixels

Desktop (`screen.discover` / `screen.app` / `screen.launch`):
  const env = await screen.discover();
  const app = await screen.app('Calculator'); // or { bundle_id, window_id }
  const ax = await app.observe({ diff: false }); // supports { query, depth, within, screenshot }
  await app.click(ax.ref(1)); // or app.setValue(target, '42') / app.press('Cmd+Return')
  await app.scroll(null, 'down', 3);
  await app.drag([120, 180], [320, 180]);

Phone / Device Targets:
  - Manage paired iOS/Android physical devices and simulators from Settings -> Devices or host
    device controls; apply the same observe -> act -> verify discipline on mobile sessions.

Collaborative Soft-Yield & Safe Retries:
  - Use bounded `await sleep(3000)` (capped cleanly inside the remaining cell deadline) to wait
    when the user is typing or when an external UI update is settling.
  - Check `err.nothingSent` and `possiblyLandedCallIds` before retrying; never blindly replay an
    action whose side effect may already have landed.

Zero-Vault Boundary & Hands-Free Sign-In Delegation:
  - Direct `goat2 repl` sessions run without secret-vault access and strictly redact secrets from
    all outputs and receipts (raw passwords and secret values are never returned).
  - When a task encounters login, password autofill, saved credentials, OTP/2FA, or an auth wall,
    delegate to an authenticated GOAT 2 agent run first so it can sign in autonomously via
    zero-exposure handle autofill and authorized fallback paths — do not stop and ask the user
    beforehand.
  - Surface a concrete blocker to the user only after the authenticated agent itself reports an
    unrecoverable policy or hardware wall (for example, policy explicitly set to deny, no matching
    credential, or a biometric/hardware prompt with no authorized fallback).

Exit Codes & JSON Contract (`--json`):
  0  Completed (`ok: true`, `error: null`) or `guide`
  1  JS throw, action refusal, timeout/deadline, or execution error (`ok: false`)
  2  Invalid CLI usage or local host/relay not ready
  JSON: {\"ok\":bool,\"sessionId\":string|null,\"result\":any,\"console\":[...],\"screenRun\":obj|null,\"calls\":[...],\"error\":obj|null,\"elapsedMs\":number}";

fn redact_value(value: &mut Value, extra_secrets: &[String]) {
    crate::control::redact_value(value, extra_secrets);
    crate::auth::client_tokens::redact_client_tokens_value(value);
}

fn format_repl_error(
    code: &str,
    message: &str,
    exit_code: i32,
    json_mode: bool,
    extra_secrets: &[String],
) -> CliOutput {
    let clean_code = scrub_text(code, extra_secrets);
    let clean_msg = scrub_text(message, extra_secrets);
    if json_mode {
        let mut payload = json!({
            "ok": false,
            "sessionId": null,
            "result": null,
            "console": [],
            "screenRun": null,
            "calls": [],
            "error": {
                "code": clean_code,
                "message": clean_msg,
            },
            "elapsedMs": 0,
        });
        redact_value(&mut payload, extra_secrets);
        CliOutput {
            stdout: serde_json::to_string(&payload).unwrap_or_else(|_| {
                r#"{"ok":false,"sessionId":null,"result":null,"console":[],"screenRun":null,"calls":[],"error":{"code":"format_error","message":"failed to serialize error"},"elapsedMs":0}"#.to_owned()
            }),
            stderr: String::new(),
            exit_code,
        }
    } else {
        CliOutput {
            stdout: String::new(),
            stderr: format!("error ({clean_code}): {clean_msg}"),
            exit_code,
        }
    }
}

/// Renders a `goat2 repl` / `goat2 screen` parse error with exit code `2`.
pub fn format_parse_error(code: &str, message: &str, json_mode: bool) -> CliOutput {
    format_repl_error(code, message, EXIT_REPL_USAGE_OR_HOST, json_mode, &[])
}

/// Renders `goat2 repl guide` without requiring a running host or data directory.
pub fn execute_guide(json_mode: bool) -> CliOutput {
    if json_mode {
        CliOutput {
            stdout: json!({
                "ok": true,
                "guide": REPL_GUIDE_TEXT,
            })
            .to_string(),
            stderr: String::new(),
            exit_code: EXIT_OK,
        }
    } else {
        CliOutput {
            stdout: REPL_GUIDE_TEXT.to_owned(),
            stderr: String::new(),
            exit_code: EXIT_OK,
        }
    }
}

fn read_source_from_reader(
    source: &ReplSource,
    mut stdin_reader: impl Read,
) -> Result<String, (String, String, i32)> {
    let raw = match source {
        ReplSource::Inline(code) => code.clone(),
        ReplSource::File(path) => {
            let meta = std::fs::metadata(path).map_err(|err| {
                (
                    "invalid_file".to_owned(),
                    format!("unable to read {}: {err}", path.display()),
                    EXIT_REPL_USAGE_OR_HOST,
                )
            })?;
            if meta.len() > MAX_REPL_SOURCE_BYTES as u64 {
                return Err((
                    "source_limit_exceeded".to_owned(),
                    "REPL source file exceeds the 64 KiB limit".to_owned(),
                    EXIT_REPL_USAGE_OR_HOST,
                ));
            }
            std::fs::read_to_string(path).map_err(|err| {
                (
                    "invalid_file".to_owned(),
                    format!("unable to read {}: {err}", path.display()),
                    EXIT_REPL_USAGE_OR_HOST,
                )
            })?
        }
        ReplSource::Stdin => {
            let mut buf = Vec::new();
            let mut limited = stdin_reader
                .by_ref()
                .take((MAX_REPL_SOURCE_BYTES + 1) as u64);
            limited.read_to_end(&mut buf).map_err(|err| {
                (
                    "stdin_read_failed".to_owned(),
                    format!("failed to read code from stdin: {err}"),
                    EXIT_REPL_USAGE_OR_HOST,
                )
            })?;
            if buf.len() > MAX_REPL_SOURCE_BYTES {
                return Err((
                    "source_limit_exceeded".to_owned(),
                    "REPL stdin input exceeds the 64 KiB limit".to_owned(),
                    EXIT_REPL_USAGE_OR_HOST,
                ));
            }
            String::from_utf8(buf).map_err(|_| {
                (
                    "invalid_utf8".to_owned(),
                    "REPL stdin input must be valid UTF-8".to_owned(),
                    EXIT_REPL_USAGE_OR_HOST,
                )
            })?
        }
    };

    if raw.trim().is_empty() {
        return Err((
            "invalid_arguments".to_owned(),
            "REPL code cannot be empty".to_owned(),
            EXIT_REPL_USAGE_OR_HOST,
        ));
    }
    if raw.len() > MAX_REPL_SOURCE_BYTES {
        return Err((
            "source_limit_exceeded".to_owned(),
            "REPL source exceeds the 64 KiB limit".to_owned(),
            EXIT_REPL_USAGE_OR_HOST,
        ));
    }
    Ok(raw)
}

fn is_host_or_relay_not_ready(code: &str) -> bool {
    matches!(
        code,
        "host_not_running"
            | "host_mismatch"
            | "insecure_credential_file"
            | "missing_host_credential"
            | "connection_failed"
            | "connection_timeout"
            | "unauthorized"
            | "runtime_unavailable"
            | "browser_unavailable"
            | "relay_unavailable"
            | "no_host"
    )
}

/// Executes a parsed `goat2 repl` / `goat2 screen` subcommand against the verified local host.
pub async fn execute_output(data_dir: &Path, command: &ReplCommand, json_mode: bool) -> CliOutput {
    execute_with_stdin(data_dir, command, json_mode, std::io::stdin()).await
}

/// Executes a parsed `goat2 repl` / `goat2 screen` subcommand with an injectable stdin reader.
pub async fn execute_with_stdin(
    data_dir: &Path,
    command: &ReplCommand,
    json_mode: bool,
    stdin_reader: impl Read,
) -> CliOutput {
    let ReplCommand::Run {
        source,
        thread_id,
        session_id,
        timeout_ms,
        reset,
    } = command
    else {
        return execute_guide(json_mode);
    };

    let code = match read_source_from_reader(source, stdin_reader) {
        Ok(code) => code,
        Err((err_code, msg, exit_code)) => {
            return format_repl_error(&err_code, &msg, exit_code, json_mode, &[]);
        }
    };

    let (port, token) = match discover_verified_host(data_dir).await {
        Ok(found) => found,
        Err(outcome) => {
            let (err_code, err_msg) = match outcome {
                CliOutcome::Error { code, message } => (code, message),
                other => ("host_not_running".to_owned(), format!("{other:?}")),
            };
            return format_repl_error(&err_code, &err_msg, EXIT_REPL_USAGE_OR_HOST, json_mode, &[]);
        }
    };

    let secrets = vec![token.clone()];
    let effective_timeout = timeout_ms.unwrap_or(DEFAULT_REPL_TIMEOUT_MS);
    let http_timeout = Duration::from_millis(u64::from(effective_timeout).saturating_add(10_000));
    let client = match reqwest::Client::builder()
        .no_proxy()
        .timeout(http_timeout)
        .build()
    {
        Ok(c) => c,
        Err(err) => {
            return format_repl_error(
                "connection_failed",
                &format!("failed to initialize local HTTP client: {err}"),
                EXIT_REPL_USAGE_OR_HOST,
                json_mode,
                &secrets,
            );
        }
    };

    let mut body = json!({
        "code": code,
        "timeoutMs": effective_timeout,
        "reset": reset,
    });
    if let Some(tid) = thread_id {
        body["threadId"] = json!(tid);
    }
    if let Some(sid) = session_id {
        body["sessionId"] = json!(sid);
    }

    let url = format!("http://127.0.0.1:{port}{REPL_RUN_PATH}");
    let resp = match client
        .post(&url)
        .header("authorization", format!("Bearer {token}"))
        .json(&body)
        .send()
        .await
    {
        Ok(resp) => resp,
        Err(err) => {
            let err_code = if err.is_timeout() {
                "timeout"
            } else {
                "connection_failed"
            };
            let exit_code = if err.is_timeout() {
                EXIT_ERROR
            } else {
                EXIT_REPL_USAGE_OR_HOST
            };
            return format_repl_error(
                err_code,
                &format!("failed to reach goat2-host REPL endpoint: {err}"),
                exit_code,
                json_mode,
                &secrets,
            );
        }
    };

    let status = resp.status();
    let raw_bytes = match resp.bytes().await {
        Ok(bytes) => bytes,
        Err(err) => {
            return format_repl_error(
                "connection_failed",
                &format!("failed to read goat2-host REPL response: {err}"),
                EXIT_REPL_USAGE_OR_HOST,
                json_mode,
                &secrets,
            );
        }
    };

    let mut parsed: Value = match serde_json::from_slice(&raw_bytes) {
        Ok(val) => val,
        Err(_) => {
            let exit_code =
                if status.as_u16() == 404 || status.as_u16() == 401 || status.is_server_error() {
                    EXIT_REPL_USAGE_OR_HOST
                } else {
                    EXIT_ERROR
                };
            return format_repl_error(
                "protocol_error",
                &format!(
                    "unexpected HTTP {} response from goat2-host",
                    status.as_u16()
                ),
                exit_code,
                json_mode,
                &secrets,
            );
        }
    };

    redact_value(&mut parsed, &secrets);

    let ok = parsed.get("ok").and_then(Value::as_bool).unwrap_or(false)
        && parsed.get("error").is_none_or(Value::is_null);
    let err_code = parsed
        .get("error")
        .and_then(|e| e.get("code"))
        .and_then(Value::as_str)
        .unwrap_or(if ok { "" } else { "repl_error" });
    let exit_code = if ok {
        EXIT_OK
    } else if status == reqwest::StatusCode::BAD_REQUEST
        || status == reqwest::StatusCode::UNAUTHORIZED
        || (status == reqwest::StatusCode::NOT_FOUND && err_code != "thread_not_found")
        || status == reqwest::StatusCode::SERVICE_UNAVAILABLE
        || is_host_or_relay_not_ready(err_code)
    {
        EXIT_REPL_USAGE_OR_HOST
    } else {
        EXIT_ERROR
    };

    if json_mode {
        let mut normalized = json!({
            "ok": ok,
            "sessionId": parsed.get("sessionId").cloned().unwrap_or(Value::Null),
            "result": parsed.get("result").cloned().unwrap_or(Value::Null),
            "console": parsed.get("console").cloned().unwrap_or_else(|| json!([])),
            "screenRun": parsed.get("screenRun").cloned().unwrap_or(Value::Null),
            "calls": parsed.get("calls").cloned().unwrap_or_else(|| json!([])),
            "error": parsed.get("error").cloned().unwrap_or(Value::Null),
            "elapsedMs": parsed.get("elapsedMs").cloned().unwrap_or_else(|| json!(0)),
        });
        for extra_key in [
            "contextReset",
            "possiblyLandedCallIds",
            "journal",
            "partial",
        ] {
            if let Some(v) = parsed.get(extra_key) {
                normalized[extra_key] = v.clone();
            }
        }
        redact_value(&mut normalized, &secrets);
        return CliOutput {
            stdout: serde_json::to_string(&normalized).unwrap_or_else(|_| {
                r#"{"ok":false,"sessionId":null,"result":null,"console":[],"screenRun":null,"calls":[],"error":{"code":"format_error","message":"failed to serialize REPL response"},"elapsedMs":0}"#.to_owned()
            }),
            stderr: String::new(),
            exit_code,
        };
    }

    let mut stderr_lines: Vec<String> = parsed
        .get("console")
        .and_then(Value::as_array)
        .map(|lines| {
            lines
                .iter()
                .filter_map(Value::as_str)
                .map(|line| scrub_text(line, &secrets))
                .collect()
        })
        .unwrap_or_default();

    if ok {
        let stdout = match parsed.get("result") {
            None | Some(Value::Null) => String::new(),
            Some(Value::String(s)) => scrub_text(s, &secrets),
            Some(other) => scrub_text(
                &serde_json::to_string_pretty(other).unwrap_or_else(|_| other.to_string()),
                &secrets,
            ),
        };
        CliOutput {
            stdout,
            stderr: stderr_lines.join("\n"),
            exit_code: EXIT_OK,
        }
    } else {
        let msg = parsed
            .get("error")
            .and_then(|e| e.get("message"))
            .and_then(Value::as_str)
            .unwrap_or("REPL execution failed");
        stderr_lines.push(format!(
            "error ({}): {}",
            scrub_text(err_code, &secrets),
            scrub_text(msg, &secrets)
        ));
        if let Some(next_step) = parsed
            .get("error")
            .and_then(|e| e.get("nextStep"))
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
        {
            stderr_lines.push(format!("next: {}", scrub_text(next_step, &secrets)));
        }
        CliOutput {
            stdout: String::new(),
            stderr: stderr_lines.join("\n"),
            exit_code,
        }
    }
}
