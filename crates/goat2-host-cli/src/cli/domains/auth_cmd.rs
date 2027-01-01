//! CLI subcommand handler for `goat2 auth client ...` (lane N16).
//!
//! Manages persistent external MCP client bearer tokens stored in
//! `<data_dir>/client-tokens.json`.
//!
//! - `create` refuses to run inside a GOAT thread shell (matching GOAT v1
//!   `cliCredential.ts`) and displays the raw bearer token once without redacting
//!   the newly issued token itself.
//! - `list`, `revoke`, and every error path redact strictly through both
//!   `crate::secrets::redact` and `crate::auth::client_tokens::redact_client_tokens*`.

use std::ffi::OsString;
use std::path::Path;

use serde_json::{Value, json};

use crate::auth::client_tokens::{
    ClientTokenError, ClientTokenMode, ClientTokenStore, CreateClientTokenRequest,
    CreatedClientToken, redact_client_tokens, redact_client_tokens_value,
};
use crate::cli::args::{AuthClientCommand, AuthCommand, CliCommand};
use crate::cli::{CliOutcome, CliOutput, EXIT_OK, output};

/// Environment variables that indicate this shell is running inside a GOAT thread.
///
/// Checked in priority order via presence (`env::var_os(name).is_some()`), so even an
/// empty value counts as present (matching GOAT v1 `cliCredential.ts`).
pub const THREAD_CREDENTIAL_ENV_VARS: &[&str] = &[
    "GOAT_ACP_MCP_AUTHORIZATION",
    "GOAT_ACP_MCP_ENDPOINT",
    "GOAT_ACP_MCP_CALL",
    "GOAT_MCP_BEARER_TOKEN",
    "GOAT_MCP_URL",
    "GOAT_THREAD_ID",
    "T3CODE_THREAD_ID",
];

/// Returns the highest-priority GOAT thread credential environment variable present in `lookup`.
pub fn detect_thread_env_var(lookup: impl Fn(&str) -> Option<OsString>) -> Option<&'static str> {
    THREAD_CREDENTIAL_ENV_VARS
        .iter()
        .copied()
        .find(|name| lookup(name).is_some())
}

fn lookup_process_env(name: &str) -> Option<OsString> {
    std::env::var_os(name)
}

/// Executes a parsed `auth` subcommand using the current process environment and renders
/// its final [`CliOutput`].
pub fn execute_output(data_dir: &Path, command: &AuthCommand, json_mode: bool) -> CliOutput {
    execute_with_env(data_dir, command, json_mode, lookup_process_env)
}

/// Executes a parsed `auth` subcommand with an injectable environment lookup (for tests).
pub fn execute_with_env(
    data_dir: &Path,
    command: &AuthCommand,
    json_mode: bool,
    env_lookup: impl Fn(&str) -> Option<OsString>,
) -> CliOutput {
    match command {
        AuthCommand::Client(client_cmd) => match client_cmd {
            AuthClientCommand::Create {
                label,
                mode,
                scopes,
                ttl_secs,
                token_only,
            } => execute_client_create(
                data_dir,
                command,
                CreateParams {
                    label,
                    mode: *mode,
                    scopes: scopes.as_deref(),
                    ttl_secs: *ttl_secs,
                    token_only: *token_only,
                },
                json_mode,
                env_lookup,
            ),
            AuthClientCommand::List => execute_client_list(data_dir, command, json_mode),
            AuthClientCommand::Revoke { id } => {
                execute_client_revoke(data_dir, command, id, json_mode)
            }
        },
    }
}

struct CreateParams<'a> {
    label: &'a str,
    mode: Option<ClientTokenMode>,
    scopes: Option<&'a [String]>,
    ttl_secs: Option<u64>,
    token_only: bool,
}

fn execute_client_create(
    data_dir: &Path,
    command: &AuthCommand,
    params: CreateParams<'_>,
    json_mode: bool,
    env_lookup: impl Fn(&str) -> Option<OsString>,
) -> CliOutput {
    if let Some(var) = detect_thread_env_var(env_lookup) {
        let message = format!(
            "goat2 auth client create mints a GOAT credential, and this shell holds a GOAT thread credential ({var}). Run it from your own terminal."
        );
        return format_auth_error(
            CliOutcome::error("in_thread_refused", message),
            command,
            json_mode,
        );
    }

    let store = ClientTokenStore::new(data_dir);
    let created = match store.create(CreateClientTokenRequest {
        label: params.label.to_owned(),
        mode: params.mode,
        scopes: params.scopes.map(<[String]>::to_vec),
        ttl_secs: params.ttl_secs,
    }) {
        Ok(created) => created,
        Err(err) => return format_auth_error(map_store_error(err), command, json_mode),
    };

    render_created_output(&created, params.token_only, json_mode)
}

fn execute_client_list(data_dir: &Path, command: &AuthCommand, json_mode: bool) -> CliOutput {
    let store = ClientTokenStore::new(data_dir);
    let tokens = match store.list() {
        Ok(tokens) => tokens,
        Err(err) => return format_auth_error(map_store_error(err), command, json_mode),
    };

    if json_mode {
        let mut payload = json!({
            "status": "ok",
            "tokens": tokens,
        });
        redact_value_strict(&mut payload);
        return serialize_json_ok(&payload);
    }

    if tokens.is_empty() {
        return CliOutput {
            stdout: "No active client tokens.".to_owned(),
            stderr: String::new(),
            exit_code: EXIT_OK,
        };
    }

    let blocks: Vec<String> = tokens
        .iter()
        .map(|token| {
            let scopes = token.scopes.join(" ");
            let last_used = token.last_used_at.as_deref().unwrap_or("never");
            let expires = token.expires_at.as_deref().unwrap_or("never");
            [
                token.id.clone(),
                format!("  label: {}", token.label),
                format!("  mode: {}", mode_in_words(token.mode)),
                format!("  scopes: {scopes}"),
                format!("  created: {}", token.created_at),
                format!("  last used: {last_used}"),
                format!("  expires: {expires}"),
            ]
            .join("\n")
        })
        .collect();

    CliOutput {
        stdout: scrub_text_strict(&blocks.join("\n\n")),
        stderr: String::new(),
        exit_code: EXIT_OK,
    }
}

fn mode_in_words(mode: ClientTokenMode) -> String {
    match mode {
        ClientTokenMode::AsideConnection => {
            format!("{mode} (Aside on this computer loses GOAT's tools when you revoke it)")
        }
        ClientTokenMode::Unknown => format!("{mode} (from a newer GOAT, allows nothing here)"),
        _ => mode.to_string(),
    }
}

fn execute_client_revoke(
    data_dir: &Path,
    command: &AuthCommand,
    id: &str,
    json_mode: bool,
) -> CliOutput {
    let store = ClientTokenStore::new(data_dir);
    let revoked = match store.revoke(id) {
        Ok(revoked) => revoked,
        Err(err) => return format_auth_error(map_store_error(err), command, json_mode),
    };

    if json_mode {
        let mut payload = json!({
            "status": "ok",
            "id": id,
            "revoked": revoked,
        });
        redact_value_strict(&mut payload);
        return serialize_json_ok(&payload);
    }

    let raw = if revoked {
        format!("Revoked client token {id}.")
    } else {
        format!("No active client token found for {id}.")
    };
    CliOutput {
        stdout: scrub_text_strict(&raw),
        stderr: String::new(),
        exit_code: EXIT_OK,
    }
}

fn render_created_output(
    created: &CreatedClientToken,
    token_only: bool,
    json_mode: bool,
) -> CliOutput {
    if token_only {
        return CliOutput {
            stdout: created.token.clone(),
            stderr: String::new(),
            exit_code: EXIT_OK,
        };
    }

    let safe_label = scrub_text_strict(&created.summary.label);
    if json_mode {
        let payload = json!({
            "status": "ok",
            "id": created.summary.id,
            "sessionId": created.summary.id,
            "token": created.token,
            "method": "bearer-access-token",
            "mode": created.summary.mode,
            "scopes": created.summary.scopes,
            "subject": "mcp-client",
            "label": safe_label,
            "client": {
                "label": safe_label,
                "deviceType": "bot",
            },
            "createdAt": created.summary.created_at,
            "expiresAt": created.summary.expires_at,
            "lastUsedAt": created.summary.last_used_at,
        });
        return serialize_json_ok(&payload);
    }

    let scopes = created.summary.scopes.join(" ");
    let expires_at = created.summary.expires_at.as_deref().unwrap_or("never");
    let lines = [
        format!("Issued bearer access token {}.", created.summary.id),
        format!("Mode: {}", created.summary.mode),
        format!("Scopes: {scopes}"),
        format!("Token: {}", created.token),
        "Subject: mcp-client".to_owned(),
        format!("Client: {safe_label} | bot"),
        format!("Created at: {}", created.summary.created_at),
        format!("Expires at: {expires_at}"),
    ];
    CliOutput {
        stdout: lines.join("\n"),
        stderr: String::new(),
        exit_code: EXIT_OK,
    }
}

fn format_auth_error(outcome: CliOutcome, command: &AuthCommand, json_mode: bool) -> CliOutput {
    let cli_cmd = CliCommand::Auth(command.clone());
    output::format_outcome(&outcome, Some(&cli_cmd), json_mode)
}

fn map_store_error(err: ClientTokenError) -> CliOutcome {
    let code = match &err {
        ClientTokenError::InvalidLabel(_) => "invalid_label",
        ClientTokenError::InvalidMode(_) => "invalid_mode",
        ClientTokenError::InvalidScope(_) => "invalid_scope",
        ClientTokenError::InvalidTtl(_) => "invalid_ttl",
        ClientTokenError::LimitExceeded(_) => "token_limit_exceeded",
        ClientTokenError::Security(_) => "insecure_token_store",
        ClientTokenError::Io(_) | ClientTokenError::Json(_) => "token_store_error",
    };
    CliOutcome::error(code, err.to_string())
}

fn scrub_text_strict(text: &str) -> String {
    let redacted = crate::secrets::redact::redact_text(text);
    redact_client_tokens(&redacted)
}

fn redact_value_strict(value: &mut Value) {
    crate::control::redact_value(value, &[]);
    redact_client_tokens_value(value);
}

fn serialize_json_ok(payload: &Value) -> CliOutput {
    let rendered = serde_json::to_string(payload).unwrap_or_else(|_| {
        r#"{"status":"error","code":"format_error","message":"failed to serialize output"}"#
            .to_owned()
    });
    CliOutput {
        stdout: rendered,
        stderr: String::new(),
        exit_code: EXIT_OK,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::ffi::OsString;

    use chrono::{DateTime, Utc};
    use serde_json::Value;

    use super::*;
    use crate::auth::client_tokens::{
        CLIENT_TOKEN_PREFIX, DEFAULT_CLIENT_TOKEN_TTL_DAYS, SCOPE_FILESYSTEM_READ,
        SCOPE_ORCHESTRATION_APPROVE, SCOPE_ORCHESTRATION_OPERATE, SCOPE_ORCHESTRATION_READ,
    };
    use crate::cli::args::{ParsedCli, parse};
    use crate::cli::{EXIT_ERROR, client};

    fn parse_slice(args: &[&str]) -> Result<ParsedCli, crate::cli::args::ParseError> {
        parse(args.iter().copied())
    }

    fn no_env(_: &str) -> Option<OsString> {
        None
    }

    #[test]
    fn parses_auth_client_create_flags_and_aliases() {
        let parsed = parse_slice(&["auth", "client", "create", "--label", "Claude Desktop"])
            .expect("basic create parses");
        assert!(!parsed.json);
        assert_eq!(
            parsed.command,
            CliCommand::Auth(AuthCommand::Client(AuthClientCommand::Create {
                label: "Claude Desktop".to_owned(),
                mode: None,
                scopes: None,
                ttl_secs: None,
                token_only: false,
            }))
        );

        let with_aliases = parse_slice(&[
            "auth",
            "client",
            "create",
            "--name=Codex Bot",
            "--runtime-mode-ceiling=auto-accept-edits",
            "--scope",
            "orchestration:read",
            "--scope=orchestration:operate",
            "--scope",
            "orchestration:approve",
            "--ttl",
            "30d",
            "--token-only",
        ])
        .expect("v1 aliases parse");
        assert_eq!(
            with_aliases.command,
            CliCommand::Auth(AuthCommand::Client(AuthClientCommand::Create {
                label: "Codex Bot".to_owned(),
                mode: Some(ClientTokenMode::AutoAcceptEdits),
                scopes: Some(vec![
                    SCOPE_ORCHESTRATION_READ.to_owned(),
                    SCOPE_ORCHESTRATION_OPERATE.to_owned(),
                    SCOPE_ORCHESTRATION_APPROVE.to_owned(),
                ]),
                ttl_secs: Some(30 * 86_400),
                token_only: true,
            }))
        );

        let with_mode_and_json = parse_slice(&[
            "--json",
            "auth",
            "client",
            "create",
            "--label=Reader",
            "--mode",
            "read-only",
            "--ttl=15m",
        ])
        .expect("mode + ttl + json parses");
        assert!(with_mode_and_json.json);
        assert_eq!(
            with_mode_and_json.command,
            CliCommand::Auth(AuthCommand::Client(AuthClientCommand::Create {
                label: "Reader".to_owned(),
                mode: Some(ClientTokenMode::ReadOnly),
                scopes: None,
                ttl_secs: Some(900),
                token_only: false,
            }))
        );

        for (raw_ttl, expected_secs) in [
            ("30s", 30),
            ("15m", 900),
            ("24h", 86_400),
            ("90d", 90 * 86_400),
            ("120", 120),
        ] {
            let parsed = parse_slice(&[
                "auth",
                "client",
                "create",
                "--label",
                "TTL Check",
                "--ttl",
                raw_ttl,
            ])
            .expect("valid ttl parses");
            assert_eq!(
                parsed.command,
                CliCommand::Auth(AuthCommand::Client(AuthClientCommand::Create {
                    label: "TTL Check".to_owned(),
                    mode: None,
                    scopes: None,
                    ttl_secs: Some(expected_secs),
                    token_only: false,
                }))
            );
        }
    }

    #[test]
    fn parses_auth_client_list_and_revoke() {
        let list = parse_slice(&["auth", "client", "list", "--json"]).expect("list parses");
        assert!(list.json);
        assert_eq!(
            list.command,
            CliCommand::Auth(AuthCommand::Client(AuthClientCommand::List))
        );

        let revoke = parse_slice(&["auth", "client", "revoke", "tok-123"]).expect("revoke parses");
        assert!(!revoke.json);
        assert_eq!(
            revoke.command,
            CliCommand::Auth(AuthCommand::Client(AuthClientCommand::Revoke {
                id: "tok-123".to_owned(),
            }))
        );
    }

    #[test]
    fn rejects_invalid_auth_client_arguments() {
        // Missing label / name.
        assert!(parse_slice(&["auth", "client", "create"]).is_err());
        assert!(parse_slice(&["auth", "client", "create", "--label", "   "]).is_err());

        // Ambiguous --label and --name together.
        assert!(parse_slice(&["auth", "client", "create", "--label", "A", "--name", "B"]).is_err());
        assert!(parse_slice(&["auth", "client", "create", "--label", "A", "--name", "A"]).is_err());

        // Invalid mode and conflicting mode aliases.
        assert!(
            parse_slice(&["auth", "client", "create", "--label", "A", "--mode", "yolo"]).is_err()
        );
        assert!(
            parse_slice(&[
                "auth",
                "client",
                "create",
                "--label",
                "A",
                "--mode",
                "auto",
                "--runtime-mode-ceiling",
                "read-only",
            ])
            .is_err()
        );

        // Invalid scope.
        assert!(
            parse_slice(&[
                "auth",
                "client",
                "create",
                "--label",
                "A",
                "--scope",
                "not:a-scope",
            ])
            .is_err()
        );

        // Invalid TTL: 0, negative, malformed, missing unit/number.
        for bad_ttl in [
            "0", "0s", "0d", "-10s", "-5", "+10s", "abc", "10x", "1.5h", "d",
        ] {
            assert!(
                parse_slice(&["auth", "client", "create", "--label", "A", "--ttl", bad_ttl])
                    .is_err(),
                "expected ttl '{bad_ttl}' to be rejected"
            );
        }

        // Combining --token-only with --json is rejected.
        assert!(
            parse_slice(&[
                "auth",
                "client",
                "create",
                "--label",
                "A",
                "--token-only",
                "--json",
            ])
            .is_err()
        );

        // Missing revoke id or extra args.
        assert!(parse_slice(&["auth", "client", "revoke"]).is_err());
        assert!(parse_slice(&["auth", "client", "revoke", "a", "b"]).is_err());
        assert!(parse_slice(&["auth", "client", "list", "extra"]).is_err());
        assert!(parse_slice(&["auth"]).is_err());
        assert!(parse_slice(&["auth", "client"]).is_err());
    }

    #[test]
    fn create_human_token_only_and_json_output() {
        let dir = tempfile::tempdir().unwrap();

        // 1. Human-readable default create.
        let cmd = AuthCommand::Client(AuthClientCommand::Create {
            label: "Claude Desktop".to_owned(),
            mode: None,
            scopes: None,
            ttl_secs: None,
            token_only: false,
        });
        let out = execute_with_env(dir.path(), &cmd, false, no_env);
        assert_eq!(out.exit_code, EXIT_OK);
        assert!(out.stderr.is_empty());

        let lines: Vec<&str> = out.stdout.lines().collect();
        assert_eq!(lines.len(), 8, "stdout:\n{}", out.stdout);
        assert!(lines[0].starts_with("Issued bearer access token "));
        assert!(lines[0].ends_with('.'));
        assert_eq!(lines[1], "Mode: approval-required");
        assert_eq!(lines[2], "Scopes: orchestration:read orchestration:operate");
        let raw_token = lines[3]
            .strip_prefix("Token: ")
            .expect("Token line present");
        assert!(raw_token.starts_with(CLIENT_TOKEN_PREFIX));
        assert_eq!(lines[4], "Subject: mcp-client");
        assert_eq!(lines[5], "Client: Claude Desktop | bot");
        let created_at = lines[6]
            .strip_prefix("Created at: ")
            .expect("Created at line present");
        let expires_at = lines[7]
            .strip_prefix("Expires at: ")
            .expect("Expires at line present");
        let created_dt = DateTime::parse_from_rfc3339(created_at)
            .unwrap()
            .with_timezone(&Utc);
        let expires_dt = DateTime::parse_from_rfc3339(expires_at)
            .unwrap()
            .with_timezone(&Utc);
        assert_eq!(
            (expires_dt - created_dt).num_seconds(),
            (DEFAULT_CLIENT_TOKEN_TTL_DAYS * 86_400) as i64
        );

        let store = ClientTokenStore::new(dir.path());
        assert!(store.verify(raw_token).is_some());

        // 2. --token-only prints ONLY the raw token (bin/goat2.rs adds the trailing newline).
        let token_only_cmd = AuthCommand::Client(AuthClientCommand::Create {
            label: "Script Client".to_owned(),
            mode: Some(ClientTokenMode::ReadOnly),
            scopes: Some(vec![
                SCOPE_ORCHESTRATION_READ.to_owned(),
                SCOPE_FILESYSTEM_READ.to_owned(),
            ]),
            ttl_secs: Some(3600),
            token_only: true,
        });
        let token_only_out = execute_with_env(dir.path(), &token_only_cmd, false, no_env);
        assert_eq!(token_only_out.exit_code, EXIT_OK);
        assert!(token_only_out.stderr.is_empty());
        assert!(token_only_out.stdout.starts_with(CLIENT_TOKEN_PREFIX));
        assert!(!token_only_out.stdout.contains('\n'));
        assert!(store.verify(&token_only_out.stdout).is_some());

        // 3. --json returns structured payload with unredacted token once.
        let json_cmd = AuthCommand::Client(AuthClientCommand::Create {
            label: "JSON Bot".to_owned(),
            mode: None,
            scopes: None,
            ttl_secs: None,
            token_only: false,
        });
        let json_out = execute_with_env(dir.path(), &json_cmd, true, no_env);
        assert_eq!(json_out.exit_code, EXIT_OK);
        assert!(json_out.stderr.is_empty());

        let parsed: Value = serde_json::from_str(&json_out.stdout).expect("valid JSON");
        assert_eq!(parsed["status"], "ok");
        assert_eq!(parsed["id"], parsed["sessionId"]);
        assert_eq!(parsed["method"], "bearer-access-token");
        assert_eq!(parsed["mode"], "approval-required");
        assert_eq!(
            parsed["scopes"],
            json!(["orchestration:read", "orchestration:operate"])
        );
        assert_eq!(parsed["subject"], "mcp-client");
        assert_eq!(parsed["label"], "JSON Bot");
        assert_eq!(parsed["client"]["label"], "JSON Bot");
        assert_eq!(parsed["client"]["deviceType"], "bot");
        assert!(parsed["lastUsedAt"].is_null());
        let json_token = parsed["token"].as_str().expect("token string");
        assert!(json_token.starts_with(CLIENT_TOKEN_PREFIX));
        assert!(store.verify(json_token).is_some());
    }

    #[test]
    fn list_and_revoke_lifecycle_never_exposes_secret_or_hash() {
        let dir = tempfile::tempdir().unwrap();
        let list_cmd = AuthCommand::Client(AuthClientCommand::List);

        // Empty list.
        let empty_human = execute_with_env(dir.path(), &list_cmd, false, no_env);
        assert_eq!(empty_human.exit_code, EXIT_OK);
        assert_eq!(empty_human.stdout, "No active client tokens.");

        let empty_json = execute_with_env(dir.path(), &list_cmd, true, no_env);
        assert_eq!(empty_json.exit_code, EXIT_OK);
        let empty_val: Value = serde_json::from_str(&empty_json.stdout).unwrap();
        assert_eq!(empty_val, json!({ "status": "ok", "tokens": [] }));

        // Create a token.
        let create_cmd = AuthCommand::Client(AuthClientCommand::Create {
            label: "Audit Client".to_owned(),
            mode: Some(ClientTokenMode::ReadOnly),
            scopes: None,
            ttl_secs: Some(7200),
            token_only: false,
        });
        let created_out = execute_with_env(dir.path(), &create_cmd, true, no_env);
        let created_val: Value = serde_json::from_str(&created_out.stdout).unwrap();
        let id = created_val["id"].as_str().unwrap().to_owned();
        let raw_token = created_val["token"].as_str().unwrap().to_owned();

        let store = ClientTokenStore::new(dir.path());
        let disk_raw = std::fs::read_to_string(store.tokens_path()).unwrap();
        let disk_val: Value = serde_json::from_str(&disk_raw).unwrap();
        let salt = disk_val["tokens"][0]["salt"].as_str().unwrap().to_owned();
        let hash = disk_val["tokens"][0]["tokenHash"]
            .as_str()
            .unwrap()
            .to_owned();

        // Mark used so lastUsedAt is populated.
        store.mark_used(&id);

        // Human list.
        let list_human = execute_with_env(dir.path(), &list_cmd, false, no_env);
        assert_eq!(list_human.exit_code, EXIT_OK);
        assert!(list_human.stdout.contains(&id));
        assert!(list_human.stdout.contains("  label: Audit Client"));
        assert!(list_human.stdout.contains("  mode: read-only"));
        assert!(list_human.stdout.contains("  scopes: orchestration:read"));
        assert!(list_human.stdout.contains("  created: "));
        assert!(list_human.stdout.contains("  last used: "));
        assert!(!list_human.stdout.contains("  last used: never"));
        assert!(list_human.stdout.contains("  expires: "));
        assert!(!list_human.stdout.contains(&raw_token));
        assert!(!list_human.stdout.contains(&salt));
        assert!(!list_human.stdout.contains(&hash));

        // JSON list.
        let list_json = execute_with_env(dir.path(), &list_cmd, true, no_env);
        assert_eq!(list_json.exit_code, EXIT_OK);
        assert!(!list_json.stdout.contains(&raw_token));
        assert!(!list_json.stdout.contains(&salt));
        assert!(!list_json.stdout.contains(&hash));
        let list_val: Value = serde_json::from_str(&list_json.stdout).unwrap();
        assert_eq!(list_val["status"], "ok");
        let tokens = list_val["tokens"].as_array().unwrap();
        assert_eq!(tokens.len(), 1);
        assert_eq!(tokens[0]["id"], id);
        assert_eq!(tokens[0]["label"], "Audit Client");
        assert_eq!(tokens[0]["mode"], "read-only");
        assert!(tokens[0]["lastUsedAt"].is_string());
        assert!(tokens[0]["expiresAt"].is_string());

        // First revoke returns exit 0 and revoked: true.
        let revoke_cmd = AuthCommand::Client(AuthClientCommand::Revoke { id: id.clone() });
        let revoke_json = execute_with_env(dir.path(), &revoke_cmd, true, no_env);
        assert_eq!(revoke_json.exit_code, EXIT_OK);
        let revoke_val: Value = serde_json::from_str(&revoke_json.stdout).unwrap();
        assert_eq!(
            revoke_val,
            json!({ "status": "ok", "id": id, "revoked": true })
        );

        // Second revoke returns exit 0 and revoked: false.
        let second_revoke_json = execute_with_env(dir.path(), &revoke_cmd, true, no_env);
        assert_eq!(second_revoke_json.exit_code, EXIT_OK);
        let second_val: Value = serde_json::from_str(&second_revoke_json.stdout).unwrap();
        assert_eq!(
            second_val,
            json!({ "status": "ok", "id": id, "revoked": false })
        );

        let second_revoke_human = execute_with_env(dir.path(), &revoke_cmd, false, no_env);
        assert_eq!(second_revoke_human.exit_code, EXIT_OK);
        assert_eq!(
            second_revoke_human.stdout,
            format!("No active client token found for {id}.")
        );

        // Revoked token no longer appears in list.
        let after_list = execute_with_env(dir.path(), &list_cmd, false, no_env);
        assert_eq!(after_list.exit_code, EXIT_OK);
        assert_eq!(after_list.stdout, "No active client tokens.");
    }

    #[test]
    fn refuses_create_inside_goat_thread_while_allowing_list_and_revoke() {
        let dir = tempfile::tempdir().unwrap();
        let create_cmd = AuthCommand::Client(AuthClientCommand::Create {
            label: "Blocked Inside Thread".to_owned(),
            mode: None,
            scopes: None,
            ttl_secs: None,
            token_only: false,
        });

        for &var in THREAD_CREDENTIAL_ENV_VARS {
            // Test both non-empty and empty string values (presence alone refuses).
            for val in ["present", ""] {
                let mut env_map: HashMap<&str, OsString> = HashMap::new();
                env_map.insert(var, OsString::from(val));

                let human_out = execute_with_env(dir.path(), &create_cmd, false, |name| {
                    env_map.get(name).cloned()
                });
                assert_eq!(human_out.exit_code, EXIT_ERROR, "var={var} val={val:?}");
                assert!(human_out.stdout.is_empty());
                assert!(human_out.stderr.contains("in_thread_refused"));
                assert!(
                    human_out.stderr.contains(&format!(
                        "goat2 auth client create mints a GOAT credential, and this shell holds a GOAT thread credential ({var}). Run it from your own terminal."
                    )),
                    "unexpected stderr: {}",
                    human_out.stderr
                );

                let json_out = execute_with_env(dir.path(), &create_cmd, true, |name| {
                    env_map.get(name).cloned()
                });
                assert_eq!(json_out.exit_code, EXIT_ERROR);
                let parsed: Value = serde_json::from_str(&json_out.stdout).unwrap();
                assert_eq!(parsed["status"], "error");
                assert_eq!(parsed["code"], "in_thread_refused");
                assert!(parsed["message"].as_str().unwrap().contains(var));
            }
        }

        // Priority order check: GOAT_ACP_MCP_AUTHORIZATION beats GOAT_THREAD_ID.
        let priority = detect_thread_env_var(|name| match name {
            "GOAT_THREAD_ID" => Some(OsString::from("t-1")),
            "GOAT_ACP_MCP_AUTHORIZATION" => Some(OsString::from("")),
            _ => None,
        });
        assert_eq!(priority, Some("GOAT_ACP_MCP_AUTHORIZATION"));

        // Confirm no token store was created on disk by any refused attempt.
        let store = ClientTokenStore::new(dir.path());
        assert!(!store.tokens_path().exists());

        // Create one token outside a thread, then verify list and revoke succeed inside a thread.
        let created = execute_with_env(dir.path(), &create_cmd, true, no_env);
        assert_eq!(created.exit_code, EXIT_OK);
        let id = serde_json::from_str::<Value>(&created.stdout).unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned();

        let thread_env = |name: &str| {
            (name == "GOAT_ACP_MCP_AUTHORIZATION").then(|| OsString::from("Bearer secret"))
        };

        let list_out = execute_with_env(
            dir.path(),
            &AuthCommand::Client(AuthClientCommand::List),
            false,
            thread_env,
        );
        assert_eq!(list_out.exit_code, EXIT_OK);
        assert!(list_out.stdout.contains(&id));

        let revoke_out = execute_with_env(
            dir.path(),
            &AuthCommand::Client(AuthClientCommand::Revoke { id: id.clone() }),
            false,
            thread_env,
        );
        assert_eq!(revoke_out.exit_code, EXIT_OK);
        assert_eq!(revoke_out.stdout, format!("Revoked client token {id}."));
    }

    #[test]
    fn redacts_client_tokens_in_errors_and_cli_helpers() {
        let fake_token = "goat_mcp_ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789abcde";
        let outcome = CliOutcome::error("auth_failed", format!("rejected credential {fake_token}"));

        let human = output::format_outcome(&outcome, None, false);
        assert_eq!(human.exit_code, EXIT_ERROR);
        assert!(!human.stderr.contains(fake_token));
        assert!(human.stderr.contains("[REDACTED]"));

        let json_out = output::format_outcome(&outcome, None, true);
        assert_eq!(json_out.exit_code, EXIT_ERROR);
        assert!(!json_out.stdout.contains(fake_token));
        let parsed: Value = serde_json::from_str(&json_out.stdout).unwrap();
        assert_eq!(parsed["status"], "error");
        assert_eq!(parsed["code"], "auth_failed");
        assert!(parsed["message"].as_str().unwrap().contains("[REDACTED]"));

        let scrubbed = client::scrub_text(&format!("leak {fake_token}"), &[]);
        assert!(!scrubbed.contains(fake_token));
        assert!(scrubbed.contains("[REDACTED]"));

        // Passing a raw client token accidentally as revoke <id> never echoes it back.
        let dir = tempfile::tempdir().unwrap();
        let revoke_cmd = AuthCommand::Client(AuthClientCommand::Revoke {
            id: fake_token.to_owned(),
        });
        let revoke_human = execute_with_env(dir.path(), &revoke_cmd, false, no_env);
        assert_eq!(revoke_human.exit_code, EXIT_OK);
        assert!(!revoke_human.stdout.contains(fake_token));
        assert!(revoke_human.stdout.contains("[REDACTED]"));

        let revoke_json = execute_with_env(dir.path(), &revoke_cmd, true, no_env);
        assert_eq!(revoke_json.exit_code, EXIT_OK);
        assert!(!revoke_json.stdout.contains(fake_token));
        assert!(revoke_json.stdout.contains("[REDACTED]"));

        // Explicit --scope without orchestration:operate defaults to read-only.
        let ro_cmd = AuthCommand::Client(AuthClientCommand::Create {
            label: format!("Label with {fake_token}"),
            mode: None,
            scopes: Some(vec![SCOPE_ORCHESTRATION_READ.to_owned()]),
            ttl_secs: Some(600),
            token_only: false,
        });
        let ro_out = execute_with_env(dir.path(), &ro_cmd, true, no_env);
        assert_eq!(ro_out.exit_code, EXIT_OK);
        let ro_val: Value = serde_json::from_str(&ro_out.stdout).unwrap();
        assert_eq!(ro_val["mode"], "read-only");
        assert!(!ro_val["label"].as_str().unwrap().contains(fake_token));
        assert!(ro_val["label"].as_str().unwrap().contains("[REDACTED]"));
        assert!(
            ro_val["token"]
                .as_str()
                .unwrap()
                .starts_with(CLIENT_TOKEN_PREFIX)
        );

        // Incompatible mode + scope fails with exit 1 and invalid_mode.
        let bad_combo = AuthCommand::Client(AuthClientCommand::Create {
            label: "Bad Combo".to_owned(),
            mode: Some(ClientTokenMode::ReadOnly),
            scopes: Some(vec![SCOPE_ORCHESTRATION_OPERATE.to_owned()]),
            ttl_secs: None,
            token_only: false,
        });
        let bad_out = execute_with_env(dir.path(), &bad_combo, true, no_env);
        assert_eq!(bad_out.exit_code, EXIT_ERROR);
        let bad_val: Value = serde_json::from_str(&bad_out.stdout).unwrap();
        assert_eq!(bad_val["status"], "error");
        assert_eq!(bad_val["code"], "invalid_mode");
    }
}
