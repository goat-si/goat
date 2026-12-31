//! Pi's generated GOAT MCP extension, lifted from v1 commit 916b5ccc1b2.
//!
//! The adjacent TypeScript files are the evaluated `PI_GOAT_MCP_EXTENSION_SOURCE`, including the
//! registry-derived read targets, and the prompt text it imports.

use goat2_engine_api::private_fs::{create_private_dir_all, create_private_file};
use goat2_engine_api::{ExternalMcpTransport, ResolvedExternalMcpServer};
use serde_json::{Value, json};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Once;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

pub const PI_GOAT_MCP_EXTENSION_FILENAME: &str = "pi-goat-mcp-extension.ts";
pub const PI_GOAT_MCP_EXTENSION_SOURCE: &str = include_str!("pi-goat-mcp-extension.ts");
const PROMPTS_FILENAME: &str = "pi-goat-mcp-prompts.ts";
const PROMPTS_SOURCE: &str = include_str!("pi-goat-mcp-prompts.ts");

static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

/// Materialize the embedded sources in `cache_dir`, returning the extension's absolute or
/// relative path according to the supplied directory. The file it imports is written first.
pub fn materialize_pi_goat_mcp_extension(cache_dir: &Path) -> io::Result<PathBuf> {
    fs::create_dir_all(cache_dir)?;
    materialize(cache_dir, PROMPTS_FILENAME, PROMPTS_SOURCE)?;
    materialize(
        cache_dir,
        PI_GOAT_MCP_EXTENSION_FILENAME,
        PI_GOAT_MCP_EXTENSION_SOURCE,
    )
}

/// Concurrent writers use separate same-directory staging files, so readers never see a partial
/// file.
fn materialize(cache_dir: &Path, name: &str, source: &str) -> io::Result<PathBuf> {
    let dest = cache_dir.join(name);
    match fs::read(&dest) {
        Ok(existing) if existing == source.as_bytes() => return Ok(dest),
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }

    // create_new avoids collisions with other processes and stale staging files.
    let (staging, mut file) = loop {
        let serial = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
        let path = cache_dir.join(format!(".{name}.{}.{}.tmp", std::process::id(), serial));
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => break (StagingFile(path), file),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    };
    file.write_all(source.as_bytes())?;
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

/// Writes `content` to a new `<cache_dir>/gates/<prefix>-<pid>-<serial><suffix>`. The folder and the file are
/// this user's alone on every platform before the first byte is in it
/// ([goat2_engine_api::private_fs]), and a file that could not be written whole is removed.
fn write_session_file(
    cache_dir: &Path,
    prefix: &str,
    suffix: &str,
    content: &[u8],
) -> io::Result<PathBuf> {
    let dir = cache_dir.join("gates");
    create_private_dir_all(&dir)?;
    loop {
        let serial = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
        let path = dir.join(format!("{prefix}-{}-{serial}{suffix}", std::process::id()));
        let mut file = match create_private_file(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        };
        return match file.write_all(content) {
            Ok(()) => Ok(path),
            Err(error) => {
                drop(file);
                let _ = fs::remove_file(&path);
                Err(error)
            }
        };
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
        let content: &[u8] = if allow_native_subagents {
            b"on"
        } else {
            b"off"
        };
        write_session_file(cache_dir, "subagents", "", content).map(Self)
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

const MHC_MCP_CONFIG_PREFIX: &str = "mhc-mcp";

/// How long an `mhc-mcp-*` file whose host process looks gone is kept before the sweep removes it.
/// The pid in the name can belong to a live host in another PID namespace (a container sharing this
/// home), which this host sees as gone. That host's mhc reads the file when its session attaches
/// MCP (maho-ext-mcp `session_mcp_config`), first right after the launch writes it, so a file this
/// young is never removed; a later re-attach of an older session there can still miss it.
const ORPHANED_MHC_CONFIG_MIN_AGE: Duration = Duration::from_secs(10 * 60);

/// Per-session private JSON file ([write_session_file]) carrying MCP servers to the engine, keeping secrets out
/// of argv and env: host-resolved external servers for Pi's injected extension
/// (`GOAT_EXTERNAL_MCP_SERVERS_FILE`), or mhc's `--mcp-config` file. Removed automatically when
/// the session drops.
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
        Self::write(cache_dir, "external-mcp", &payload).map(Some)
    }

    /// mhc's `--mcp-config` file holding `config` (`mhc::mcp_config`). The first one this
    /// process writes also removes `mhc-mcp-*` files whose host process is gone and that are older
    /// than [ORPHANED_MHC_CONFIG_MIN_AGE]: a host that crashed never dropped them, and each holds a
    /// bearer token.
    pub(crate) fn create_mhc(cache_dir: &Path, config: &Value) -> io::Result<Self> {
        static SWEPT: Once = Once::new();
        SWEPT.call_once(|| remove_orphaned_mhc_configs(&cache_dir.join("gates")));
        Self::write(cache_dir, MHC_MCP_CONFIG_PREFIX, config)
    }

    fn write(cache_dir: &Path, prefix: &str, payload: &impl serde::Serialize) -> io::Result<Self> {
        let bytes = serde_json::to_vec(payload)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        write_session_file(cache_dir, prefix, ".json", &bytes).map(Self)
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

/// Remove `mhc-mcp-<pid>-*` files in `dir` whose owning host process no longer exists and that are
/// older than [ORPHANED_MHC_CONFIG_MIN_AGE]. Files of this process, of any live host (another GOAT
/// host can share the cache) and younger files stay. Off Unix [crate::process::process_exists]
/// cannot tell and answers true, so nothing is removed there.
fn remove_orphaned_mhc_configs(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(owner) = name
            .to_str()
            .and_then(|name| name.strip_prefix(MHC_MCP_CONFIG_PREFIX)?.strip_prefix('-'))
            .and_then(|rest| rest.split('-').next()?.parse::<u32>().ok())
        else {
            continue;
        };
        if owner == std::process::id() || crate::process::process_exists(owner) {
            continue;
        }
        // A file modified in the future (the clock moved back) counts as young.
        let old = entry
            .metadata()
            .and_then(|metadata| metadata.modified())
            .is_ok_and(|modified| {
                modified
                    .elapsed()
                    .is_ok_and(|age| age >= ORPHANED_MHC_CONFIG_MIN_AGE)
            });
        if old {
            let _ = fs::remove_file(entry.path());
        }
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
            "goat_secret_list",
            "goat_secret_locate_peer_vault",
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
            "secret.list",
            "secret.locate_peer_vault",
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

    /// A gone host's file goes only once it is old: the pid in its name can belong to a live host
    /// in another PID namespace, whose fresh file must stay. A file dated in the future (the clock
    /// moved back) counts as fresh.
    #[cfg(unix)]
    #[test]
    fn orphaned_mhc_config_sweep_removes_only_old_files_of_gone_hosts() {
        /// Removes the folder when the test ends, a failed assertion included.
        struct RemoveDir(PathBuf);
        impl Drop for RemoveDir {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        // Above every pid_max (Linux 2^22, macOS 99998), so no process has it.
        const GONE: u32 = 2_147_483_647;
        let dir = std::env::temp_dir().join(format!("goat2-mhc-sweep-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        let _remove_dir = RemoveDir(dir.clone());
        let place = |owner: u32, serial: u32, modified: Option<std::time::SystemTime>| {
            let path = dir.join(format!("{MHC_MCP_CONFIG_PREFIX}-{owner}-{serial}.json"));
            let file = fs::File::create(&path).unwrap();
            if let Some(modified) = modified {
                file.set_modified(modified).unwrap();
            }
            path
        };
        // Long before the safety window, set without reading the clock.
        let long_ago = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(86_400);
        // A day ahead of now, as after the clock moved back.
        let tomorrow = std::time::SystemTime::now() + Duration::from_secs(86_400);
        let fresh_gone = place(GONE, 0, None);
        let old_gone = place(GONE, 1, Some(long_ago));
        let future_gone = place(GONE, 2, Some(tomorrow));
        let old_live = place(std::os::unix::process::parent_id(), 3, Some(long_ago));

        remove_orphaned_mhc_configs(&dir);

        assert!(
            fresh_gone.exists(),
            "a fresh file of a gone pid was removed"
        );
        assert!(!old_gone.exists(), "an old file of a gone pid was kept");
        assert!(
            future_gone.exists(),
            "a future-dated file of a gone pid was removed"
        );
        assert!(old_live.exists(), "an old file of a live host was removed");
    }

    /// The MCP file holds bearer tokens: it and its folder are this user's alone, also when an
    /// older GOAT made the folder open to others.
    #[test]
    fn session_files_and_their_folder_are_private() {
        use goat2_engine_api::private_fs::is_private;
        let cache = std::env::temp_dir().join(format!("goat2-gates-{}", uuid::Uuid::new_v4()));
        let gates = cache.join("gates");
        fs::create_dir_all(&gates).unwrap();
        let config = ExternalMcpConfigFile::write(&cache, "external-mcp", &json!([1])).unwrap();
        let gate = SubagentGate::create(&cache, false).unwrap();
        let private = [&gates, &config.0, &gate.0].map(|path| is_private(path).unwrap());
        let content = (
            fs::read(config.path()).unwrap(),
            fs::read(gate.path()).unwrap(),
        );
        let paths = [config.0.clone(), gate.0.clone()];
        drop((config, gate));
        let left = paths.iter().any(|path| path.exists());
        fs::remove_dir_all(&cache).unwrap();
        assert_eq!(private, [true; 3]);
        assert_eq!(content, (b"[1]".to_vec(), b"off".to_vec()));
        assert!(!left, "a dropped session left its file");
    }
}
