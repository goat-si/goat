//! Pi's generated GOAT MCP extension, lifted from v1 commit 916b5ccc1b2.
//!
//! The adjacent TypeScript file is the evaluated `PI_GOAT_MCP_EXTENSION_SOURCE`,
//! including the registry-derived read targets and all interpolated instructions.

use goat2_engine_api::{ExternalMcpTransport, ResolvedExternalMcpServer};
use serde_json::{Value, json};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

pub const PI_GOAT_MCP_EXTENSION_FILENAME: &str = "pi-goat-mcp-extension.ts";
pub const PI_GOAT_MCP_EXTENSION_SOURCE: &str = include_str!("pi-goat-mcp-extension.ts");

static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

/// Materialize the embedded source in `cache_dir`, returning its absolute or
/// relative path according to the supplied directory. Concurrent writers use
/// separate same-directory staging files, so readers never see a partial file.
pub fn materialize_pi_goat_mcp_extension(cache_dir: &Path) -> io::Result<PathBuf> {
    fs::create_dir_all(cache_dir)?;
    let dest = cache_dir.join(PI_GOAT_MCP_EXTENSION_FILENAME);
    match fs::read(&dest) {
        Ok(existing) if existing == PI_GOAT_MCP_EXTENSION_SOURCE.as_bytes() => return Ok(dest),
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }

    // create_new avoids collisions with other processes and stale staging files.
    let (staging, mut file) = loop {
        let serial = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
        let path = cache_dir.join(format!(
            ".{PI_GOAT_MCP_EXTENSION_FILENAME}.{}.{}.tmp",
            std::process::id(),
            serial
        ));
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => break (StagingFile(path), file),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    };
    file.write_all(PI_GOAT_MCP_EXTENSION_SOURCE.as_bytes())?;
    drop(file);
    fs::rename(&staging.0, &dest)?;
    Ok(dest)
}

// Remove only our own staging file on a failed write or rename.
struct StagingFile(PathBuf);

impl Drop for StagingFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// The per-session file the extension rereads at the start of every turn to decide whether Pi
/// may start native subagents (`GOAT_SUBAGENT_GATE`, v1 `turnGates.ts` `subagentsPath`): `on`
/// opens them, anything else (or an unreadable file) closes them. Writes `off` when the session's
/// `native_subagent_limit` is `Some(0)` and `on` otherwise. The file is private to this user and
/// removed when the session ends (v1 `makeTempFileScoped`).
pub(crate) struct SubagentGate(PathBuf);

impl SubagentGate {
    pub(crate) fn create(cache_dir: &Path, allow_native_subagents: bool) -> io::Result<Self> {
        let dir = cache_dir.join("gates");
        fs::create_dir_all(&dir)?;
        let content: &[u8] = if allow_native_subagents {
            b"on"
        } else {
            b"off"
        };
        loop {
            let serial = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
            let path = dir.join(format!("subagents-{}-{serial}", std::process::id()));
            let mut options = OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
            match options.open(&path) {
                Ok(mut file) => {
                    let gate = Self(path);
                    file.write_all(content)?;
                    return Ok(gate);
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        }
    }

    pub(crate) fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for SubagentGate {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// Per-session private (`0600`) JSON file carrying host-resolved external MCP servers to Pi's
/// injected extension (`GOAT_EXTERNAL_MCP_SERVERS_FILE`), keeping secrets out of argv and env.
/// Removed automatically when the session drops.
pub(crate) struct ExternalMcpConfigFile(PathBuf);

impl ExternalMcpConfigFile {
    pub(crate) fn create(
        cache_dir: &Path,
        servers: &[ResolvedExternalMcpServer],
    ) -> io::Result<Option<Self>> {
        let payload: Vec<Value> = servers
            .iter()
            .filter(|server| !server.is_reserved_goat_name())
            .map(|server| match &server.transport {
                ExternalMcpTransport::Stdio { command, args, env } => json!({
                    "name": server.name,
                    "providerName": server.provider_name,
                    "transport": "stdio",
                    "command": command,
                    "args": args,
                    "env": env,
                }),
                ExternalMcpTransport::Http { url, headers } => json!({
                    "name": server.name,
                    "providerName": server.provider_name,
                    "transport": "http",
                    "url": url,
                    "headers": headers,
                }),
            })
            .collect();
        if payload.is_empty() {
            return Ok(None);
        }
        let dir = cache_dir.join("gates");
        fs::create_dir_all(&dir)?;
        let bytes = serde_json::to_vec(&payload)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        loop {
            let serial = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
            let path = dir.join(format!("external-mcp-{}-{serial}.json", std::process::id()));
            let mut options = OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
            match options.open(&path) {
                Ok(mut file) => {
                    let config = Self(path);
                    file.write_all(&bytes)?;
                    return Ok(Some(config));
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        }
    }

    pub(crate) fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for ExternalMcpConfigFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_goat_call_read_targets() -> Vec<String> {
        let prefix = "const GOAT_CALL_READ_TARGETS = new Set(";
        let line = PI_GOAT_MCP_EXTENSION_SOURCE
            .lines()
            .find(|line| line.starts_with(prefix))
            .expect("GOAT_CALL_READ_TARGETS declaration present");
        let array_json = line
            .strip_prefix(prefix)
            .and_then(|rest| rest.strip_suffix(");"))
            .expect("GOAT_CALL_READ_TARGETS ends with ');'");
        serde_json::from_str(array_json).expect("GOAT_CALL_READ_TARGETS array is valid JSON")
    }

    #[test]
    fn read_target_allowances_are_sorted_unique_and_include_required_targets() {
        let targets = parse_goat_call_read_targets();
        assert!(!targets.is_empty());

        for pair in targets.windows(2) {
            assert!(
                pair[0] < pair[1],
                "GOAT_CALL_READ_TARGETS must be strictly sorted and deduplicated: {:?} vs {:?}",
                pair[0],
                pair[1]
            );
        }

        let required = [
            "appearance.theme_read",
            "bot.list",
            "bot.list_waits",
            "bot.notes_read",
            "bot.read",
            "channel.list",
            "channel.status",
            "environment.settings_schema",
            "goat_appearance_theme_read",
            "goat_bot_list",
            "goat_bot_list_waits",
            "goat_bot_notes_read",
            "goat_bot_read",
            "goat_channel_list",
            "goat_channel_status",
            "goat_environment_settings_schema",
            "goat_machine_placement",
            "goat_machine_status",
            "goat_mcp_server_list",
            "goat_mcp_server_status",
            "goat_memory_source",
            "goat_memory_status",
            "goat_remote_update_status",
            "goat_secret_list",
            "goat_skill_list",
            "goat_task_read",
            "machine.placement",
            "machine.status",
            "mcp_server.list",
            "mcp_server.status",
            "memory.source",
            "memory.status",
            "memory_source",
            "memory_status",
            "remote_update.status",
            "secret.list",
            "skill.list",
            "task.read",
        ];
        for target in required {
            assert!(
                targets.iter().any(|entry| entry == target),
                "missing required read-only target allowance: {target}"
            );
        }

        let forbidden = [
            "bot.wait_until",
            "bot.cancel_wait",
            "goat_bot_wait_until",
            "goat_bot_cancel_wait",
            "bot.create",
            "goat_bot_create",
            "bot.update",
            "goat_bot_update",
            "skill.set_enabled",
            "goat_skill_set_enabled",
            "machine.cordon",
            "goat_machine_cordon",
            "machine.uncordon",
            "goat_machine_uncordon",
            "machine.drain",
            "goat_machine_drain",
            "machine.complete_drain",
            "goat_machine_complete_drain",
        ];
        for target in forbidden {
            assert!(
                !targets.iter().any(|entry| entry == target),
                "write target must never be in GOAT_CALL_READ_TARGETS: {target}"
            );
        }
    }
}
