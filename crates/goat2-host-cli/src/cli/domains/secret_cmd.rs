//! CLI subcommand handler for `goat2 secret ...`.
//!
//! Operates on an isolated CLI-managed `FileSecretStore` under `<data_dir>/secrets/cli`
//! so CLI secrets never collide with host-internal MCP or secret-request entries in
//! `<data_dir>/secrets`. Never reads, echoes, or prints secret values.

use std::io::Read;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::cli::CliOutcome;
use crate::cli::args::{SecretCommand, SecretValueSource};
use crate::secrets::{FileSecretStore, SecretStore};

/// Maximum accepted secret value size in bytes (64 KiB).
const MAX_SECRET_BYTES: usize = 64 * 1024;
/// Maximum accepted secret name length in bytes/ASCII characters.
const MAX_SECRET_NAME_LEN: usize = 128;

/// Dedicated subdirectory for CLI-managed user secrets, isolated from host-internal
/// `<data_dir>/secrets` entries (`mcp_server_*`, `secret-request-*`).
pub(crate) fn cli_secrets_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("secrets").join("cli")
}

/// Validates a CLI secret store name before touching the filesystem.
///
/// Accepts 1..=128 ASCII characters from `[A-Za-z0-9._-]`, rejecting empty names,
/// surrounding whitespace, control characters, path separators, NUL bytes, `.`, `..`,
/// and host-internal reserved prefixes (`mcp_server_`, `secret-request-`).
pub fn validate_secret_name(name: &str) -> Result<(), CliOutcome> {
    let lower = name.to_ascii_lowercase();
    if lower.starts_with("mcp_server_") || lower.starts_with("secret-request-") {
        return Err(CliOutcome::error(
            "reserved_secret_name",
            "secret name uses a reserved host-internal prefix",
        ));
    }
    if name.is_empty()
        || name.len() > MAX_SECRET_NAME_LEN
        || name.trim() != name
        || name == "."
        || name.contains("..")
        || name.contains(['/', '\\', '\0'])
        || name.chars().any(char::is_control)
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return Err(CliOutcome::error(
            "invalid_secret_name",
            "secret name must be 1 to 128 characters of [A-Za-z0-9._-] without '..' or path separators",
        ));
    }
    Ok(())
}

/// Executes a parsed `secret` subcommand using `std::io::stdin()` for stdin reads.
pub async fn execute(data_dir: &Path, command: &SecretCommand) -> CliOutcome {
    execute_with_reader(data_dir, command, std::io::stdin()).await
}

/// Executes a parsed `secret` subcommand using the provided `reader` for stdin reads.
pub async fn execute_with_reader<R: Read>(
    data_dir: &Path,
    command: &SecretCommand,
    reader: R,
) -> CliOutcome {
    match command {
        SecretCommand::List => execute_list(data_dir),
        SecretCommand::Set { name, source } => execute_set(data_dir, name, source, reader),
        SecretCommand::Delete { name } => execute_delete(data_dir, name),
        SecretCommand::Discover { provider, vault } => {
            execute_discover(data_dir, provider, vault.as_deref(), person_here()).await
        }
    }
}

/// goat2 secret discover: the items of a 1Password account as references, for a person only.
/// Titles are private, so nothing is listed in a GOAT thread's shell or without a terminal.
/// --json changes the form of the output and not who may see it.
pub(crate) async fn execute_discover(
    data_dir: &Path,
    provider: &str,
    vault: Option<&str>,
    person: bool,
) -> CliOutcome {
    if !person {
        return CliOutcome::error(
            "interactive_terminal_required",
            "goat2 secret discover lists private item titles, so it runs only for a person in their own terminal",
        );
    }
    let accounts = crate::secrets::ProviderAccounts::new(data_dir);
    match accounts.items(provider, vault).await {
        Ok(items) => match serde_json::to_value(items) {
            Ok(value) => CliOutcome::Applied(value),
            Err(_) => CliOutcome::error("one_password_failed", "the list could not be shown"),
        },
        Err(error) => CliOutcome::error("one_password_failed", error.to_string()),
    }
}

fn person_here() -> bool {
    use std::io::IsTerminal as _;
    crate::connect::person_at_terminal(
        false,
        std::io::stdin().is_terminal(),
        std::io::stderr().is_terminal(),
        |name: &str| std::env::var_os(name),
    )
}

fn execute_list(data_dir: &Path) -> CliOutcome {
    let secrets_dir = cli_secrets_dir(data_dir);
    if !secrets_dir.exists() {
        return CliOutcome::Applied(json!({ "secrets": [] }));
    }

    let store = match FileSecretStore::open(&secrets_dir) {
        Ok(store) => store,
        Err(err) => {
            return CliOutcome::error(
                "secret_store_error",
                format!("failed to open secret store ({})", err.kind()),
            );
        }
    };

    let mut names = match store.names() {
        Ok(names) => names,
        Err(err) => {
            return CliOutcome::error(
                "secret_store_error",
                format!("failed to list secrets ({})", err.kind()),
            );
        }
    };
    names.sort();

    let entries: Vec<Value> = names
        .into_iter()
        .map(|name| json!({ "name": name, "set": true }))
        .collect();
    CliOutcome::Applied(json!({ "secrets": entries }))
}

fn execute_set<R: Read>(
    data_dir: &Path,
    name: &str,
    source: &SecretValueSource,
    reader: R,
) -> CliOutcome {
    if let Err(err) = validate_secret_name(name) {
        return err;
    }

    let bytes = match read_secret_bytes(source, reader) {
        Ok(bytes) => bytes,
        Err(err) => return err,
    };

    // Ensure parent `<data_dir>/secrets` directory is also owner-only (0700).
    if let Err(err) = FileSecretStore::open(data_dir.join("secrets")) {
        return CliOutcome::error(
            "secret_store_error",
            format!("failed to open secret store ({})", err.kind()),
        );
    }

    let store = match FileSecretStore::open(cli_secrets_dir(data_dir)) {
        Ok(store) => store,
        Err(err) => {
            return CliOutcome::error(
                "secret_store_error",
                format!("failed to open secret store ({})", err.kind()),
            );
        }
    };

    if let Err(err) = store.set(name, &bytes) {
        return CliOutcome::error(
            "secret_store_error",
            format!("failed to persist secret ({})", err.kind()),
        );
    }

    CliOutcome::Applied(json!({
        "name": name,
        "set": true,
    }))
}

fn read_secret_bytes<R: Read>(
    source: &SecretValueSource,
    reader: R,
) -> Result<Vec<u8>, CliOutcome> {
    match source {
        SecretValueSource::Stdin => {
            let mut buf = Vec::new();
            reader
                .take((MAX_SECRET_BYTES + 1) as u64)
                .read_to_end(&mut buf)
                .map_err(|err| {
                    CliOutcome::error(
                        "secret_read_error",
                        format!("failed to read secret from stdin ({:?})", err.kind()),
                    )
                })?;

            if buf.len() > MAX_SECRET_BYTES {
                return Err(CliOutcome::error(
                    "secret_too_large",
                    format!("secret value exceeds maximum size of {MAX_SECRET_BYTES} bytes"),
                ));
            }
            if buf.ends_with(b"\r\n") {
                buf.truncate(buf.len() - 2);
            } else if buf.ends_with(b"\n") {
                buf.truncate(buf.len() - 1);
            }
            if buf.is_empty() {
                return Err(CliOutcome::error(
                    "empty_secret",
                    "secret value must not be empty",
                ));
            }
            Ok(buf)
        }
        SecretValueSource::FromEnv(var_name) => {
            if !goat2_contracts::is_valid_env_key(var_name) {
                return Err(CliOutcome::error(
                    "invalid_env_var",
                    "environment variable name must start with a letter or underscore and contain only letters, numbers, or underscores",
                ));
            }
            let value = std::env::var(var_name).ok().filter(|v| !v.is_empty());
            let Some(value) = value else {
                return Err(CliOutcome::error(
                    "missing_env_var",
                    format!("environment variable '{var_name}' is not set or empty"),
                ));
            };
            if value.len() > MAX_SECRET_BYTES {
                return Err(CliOutcome::error(
                    "secret_too_large",
                    format!("secret value exceeds maximum size of {MAX_SECRET_BYTES} bytes"),
                ));
            }
            Ok(value.into_bytes())
        }
    }
}

fn execute_delete(data_dir: &Path, name: &str) -> CliOutcome {
    if let Err(err) = validate_secret_name(name) {
        return err;
    }

    let secrets_dir = cli_secrets_dir(data_dir);
    if !secrets_dir.exists() {
        return CliOutcome::error("secret_not_found", format!("secret '{name}' not found"));
    }

    let store = match FileSecretStore::open(&secrets_dir) {
        Ok(store) => store,
        Err(err) => {
            return CliOutcome::error(
                "secret_store_error",
                format!("failed to open secret store ({})", err.kind()),
            );
        }
    };

    match store.remove_present(name) {
        Ok(true) => CliOutcome::Applied(json!({
            "name": name,
            "deleted": true,
        })),
        Ok(false) => CliOutcome::error("secret_not_found", format!("secret '{name}' not found")),
        Err(err) => CliOutcome::error(
            "secret_store_error",
            format!("failed to delete secret ({})", err.kind()),
        ),
    }
}

#[cfg(test)]
mod discover_tests {
    use super::*;
    use crate::cli::args::{self, CliCommand};

    #[test]
    fn discover_is_parsed_and_needs_a_provider() {
        let parsed = args::parse([
            "--json",
            "secret",
            "discover",
            "--provider",
            "work",
            "--vault=My vault",
        ])
        .unwrap();
        assert_eq!(
            parsed.command,
            CliCommand::Secret(SecretCommand::Discover {
                provider: "work".into(),
                vault: Some("My vault".into()),
            })
        );
        for bad in [
            &["secret", "discover"][..],
            &["secret", "discover", "--provider"],
            &["secret", "discover", "--provider=a", "--provider=b"],
            &["secret", "discover", "work"],
        ] {
            assert!(args::parse(bad.iter().copied()).is_err(), "{bad:?}");
        }
    }

    #[tokio::test]
    async fn only_a_person_gets_past_the_terminal_check() {
        let data = tempfile::tempdir().unwrap();
        let code = |outcome: CliOutcome| match outcome {
            CliOutcome::Error { code, message } => (code, message),
            other => panic!("{other:?}"),
        };
        let refused = code(execute_discover(data.path(), "work", None, false).await);
        assert_eq!(refused.0, "interactive_terminal_required");
        // A person gets on to the account, which this folder does not have.
        let asked = code(execute_discover(data.path(), "work", None, true).await);
        assert_eq!(
            asked,
            (
                "one_password_failed".into(),
                "No 1Password account has this name.".into()
            )
        );
    }

    /// --json is a form of output: it changes nothing about who may see the list.
    #[test]
    fn a_thread_shell_is_no_person_even_in_a_terminal() {
        let person = |marker: Option<&str>| {
            crate::connect::person_at_terminal(false, true, true, |name: &str| {
                (Some(name) == marker).then(|| "1".into())
            })
        };
        assert!(person(None));
        assert!(!person(Some("GOAT_THREAD_ID")));
    }
}
