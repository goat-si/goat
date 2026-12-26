//! Lazy start and idle reclaim for opted-in stdio MCP servers (PERF-P0-09,
//! docs/design/devlog/2026-12-08-perf-p0-09-mcp-lazy-spawn.md).
//!
//! The provider CLI launches GOAT-configured MCP servers itself, so the host rewrites each opted-in stdio launch to
//! `goat2-acp-mcp-bridge lazy-stdio ... -- <command> <args>` with the same environment: the proxy starts the server on
//! the session's first real call and stops it after the idle window. One proxy per session and server; nothing is
//! shared between sessions.

use goat2_engine_api::{ExternalMcpTransport, ResolvedExternalMcpServer};
use hmac::Mac;
use rand::RngCore;
use std::{
    io::{self, Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};

/// The bridge subcommand that runs the proxy.
pub const LAZY_STDIO_SUBCOMMAND: &str = "lazy-stdio";
/// Folder under the host data dir that holds schema cache records.
pub const LAZY_CACHE_DIR: &str = "cache/mcp-lazy";
/// Folders of single starts below the data dir. A server behind the Vault fence gets one with a new name in each session.
pub const PRIVATE_STARTS_DIR: &str = "cache/private-starts";
/// Folder under the host data dir that holds the digest key of the records. The Vault fence hides it
/// (goat2-sandbox `FENCE_SECRET_NAMES`).
const KEY_DIR: &str = "keys";
const KEY_FILE: &str = "mcp-lazy.key";
/// Where the key was before, beside the records.
const OLD_KEY_FILE: &str = "key";
const KEY_LEN: usize = 32;

/// Where and how opted-in stdio servers are wrapped for one session.
#[derive(Debug, Clone)]
pub struct LazyStdioLaunch {
    /// Absolute path of `goat2-acp-mcp-bridge`.
    pub bridge: PathBuf,
    pub cache_dir: PathBuf,
    /// [PRIVATE_STARTS_DIR] of this host.
    pub private_starts: PathBuf,
    /// Secret key for cache record names, from [load_or_create_cache_key].
    pub cache_key: [u8; KEY_LEN],
    pub idle: Duration,
    /// The engine driver this session runs (servers answer each client separately).
    pub driver_kind: String,
    /// The session's working folder (the provider starts servers there).
    pub cwd: String,
}

/// Whether the engine keeps the tools of MCP servers out of the prompt itself and searches them. A short list would only
/// add a step there.
pub fn defers_mcp_tools(driver_kind: &str) -> bool {
    matches!(driver_kind, "claudeAgent" | "grok" | "mhc")
}

/// Rewrites every opted-in stdio server in `servers` to the lazy-stdio proxy; returns how many were wrapped.
/// HTTP servers and servers not named in `opted_in` keep their launch unchanged.
pub fn wrap_lazy_stdio(
    servers: &mut [ResolvedExternalMcpServer],
    opted_in: &[String],
    launch: &LazyStdioLaunch,
) -> usize {
    let (Some(bridge), Some(_)) = (launch.bridge.to_str(), launch.cache_dir.to_str()) else {
        return 0;
    };
    let mut wrapped = 0;
    for server in servers.iter_mut() {
        if !opted_in.iter().any(|name| name == &server.name) {
            continue;
        }
        let ExternalMcpTransport::Stdio { command, args, env } = &mut server.transport else {
            continue;
        };
        let digest = cache_digest(launch, &server.name, command, args, env.iter());
        let cache_file = launch.cache_dir.join(format!("{digest}.json"));
        let spool_file = launch.cache_dir.join("mcp-events.jsonl");
        let (Some(cache_file), Some(spool_file)) = (cache_file.to_str(), spool_file.to_str())
        else {
            continue;
        };
        let mut new_args = vec![
            LAZY_STDIO_SUBCOMMAND.to_owned(),
            "--idle-secs".to_owned(),
            launch.idle.as_secs().max(1).to_string(),
            "--cache".to_owned(),
            cache_file.to_owned(),
            "--server-name".to_owned(),
            server.name.clone(),
            "--events-spool".to_owned(),
            spool_file.to_owned(),
        ];
        if !defers_mcp_tools(&launch.driver_kind) {
            new_args.push("--short-lists".to_owned());
        }
        new_args.push("--".to_owned());
        new_args.push(std::mem::replace(command, bridge.to_owned()));
        new_args.append(args);
        *args = new_args;
        wrapped += 1;
    }
    wrapped
}

/// Keyed digest of everything that can change what a server answers: driver, working folder, server name, command,
/// arguments and the environment (names and values). The key keeps secret values from being guessable from the
/// file name; no value is stored anywhere.
fn cache_digest<'a>(
    launch: &LazyStdioLaunch,
    name: &str,
    command: &str,
    args: &[String],
    env: impl Iterator<Item = (&'a String, &'a String)>,
) -> String {
    let mut mac = crate::hmac_key::hmac_sha256(&launch.cache_key);
    let mut field = |bytes: &[u8]| {
        mac.update(&(bytes.len() as u64).to_le_bytes());
        mac.update(bytes);
    };
    field(b"goat2-mcp-lazy-v1");
    field(launch.driver_kind.as_bytes());
    field(launch.cwd.as_bytes());
    field(name.as_bytes());
    field(command.as_bytes());
    field(&(args.len() as u64).to_le_bytes());
    for arg in args {
        // The name of this folder is new each time and says nothing about the server.
        if Path::new(arg).starts_with(&launch.private_starts) {
            field(b"private start");
        } else {
            field(arg.as_bytes());
        }
    }
    for (key, value) in env {
        field(key.as_bytes());
        field(value.as_bytes());
    }
    mac.finalize()
        .into_bytes()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Reads the cache digest key of the host with this data dir, creating a random one (0600) when missing. Also makes
/// the folder of the records. A key that lies beside them is removed and not taken over, because every program that
/// reads the records could read it too. The records go first: with their names and the key, someone could test guesses for
/// the secrets of a server. They are made again.
pub fn load_or_create_cache_key(data_dir: &Path) -> io::Result<[u8; KEY_LEN]> {
    let records = data_dir.join(LAZY_CACHE_DIR);
    create_private_dir(&records)?;
    let old_key = records.join(OLD_KEY_FILE);
    if old_key.symlink_metadata().is_ok() {
        remove_records(&records);
        if let Err(err) = std::fs::remove_file(&old_key) {
            tracing::warn!(error = %err.kind(), "the old MCP lazy cache key could not be removed");
        }
    }
    let dir = &data_dir.join(KEY_DIR);
    create_private_dir(dir)?;
    let path = dir.join(KEY_FILE);
    if let Some(key) = read_key(&path)? {
        return Ok(key);
    }
    let mut key = [0u8; KEY_LEN];
    rand::rng().fill_bytes(&mut key);
    // Written whole into a private temporary file, then published with a hard link (fails if the key exists), so
    // a concurrent reader never sees a partial key.
    let tmp = dir.join(format!(
        ".{KEY_FILE}.{}.{:x}.tmp",
        std::process::id(),
        rand::rng().next_u64()
    ));
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let written = opts.open(&tmp).and_then(|mut file| {
        file.write_all(&key)?;
        file.sync_all()
    });
    let published = written.and_then(|()| std::fs::hard_link(&tmp, &path));
    let _ = std::fs::remove_file(&tmp);
    match published {
        Ok(()) => Ok(key),
        // Another session created it first: use that one.
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
            read_key(&path)?.ok_or_else(|| io::Error::other("MCP lazy cache key is unreadable"))
        }
        Err(err) => Err(err),
    }
}

/// As far as possible. What is left must not keep the old key in place.
fn remove_records(dir: &Path) {
    let entries = std::fs::read_dir(dir).into_iter().flatten().flatten();
    for path in entries.map(|entry| entry.path()) {
        if path.extension().is_some_and(|ext| ext == "json") {
            let _ = std::fs::remove_file(&path);
        }
    }
}

fn read_key(path: &Path) -> io::Result<Option<[u8; KEY_LEN]>> {
    let mut file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err),
    };
    let mut buf = Vec::new();
    Read::by_ref(&mut file)
        .take(KEY_LEN as u64 + 1)
        .read_to_end(&mut buf)?;
    let key: [u8; KEY_LEN] = buf
        .try_into()
        .map_err(|_| io::Error::other("MCP lazy cache key has the wrong length"))?;
    Ok(Some(key))
}

fn create_private_dir(dir: &Path) -> io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn stdio(name: &str, secret: &str) -> ResolvedExternalMcpServer {
        ResolvedExternalMcpServer {
            name: name.to_owned(),
            provider_name: format!("{name}_goat"),
            transport: ExternalMcpTransport::Stdio {
                command: "node".to_owned(),
                args: vec!["server.js".to_owned(), "--flag".to_owned()],
                env: BTreeMap::from([("API_TOKEN".to_owned(), secret.to_owned())]),
            },
        }
    }

    fn launch(dir: &Path) -> LazyStdioLaunch {
        LazyStdioLaunch {
            bridge: PathBuf::from("/opt/goat/bin/goat2-acp-mcp-bridge"),
            cache_dir: dir.to_path_buf(),
            private_starts: PathBuf::from("/data").join(PRIVATE_STARTS_DIR),
            cache_key: [7; KEY_LEN],
            idle: Duration::from_secs(120),
            driver_kind: "codex".to_owned(),
            cwd: "/work/a".to_owned(),
        }
    }

    fn args_of(server: &ResolvedExternalMcpServer) -> (&str, &[String], &BTreeMap<String, String>) {
        match &server.transport {
            ExternalMcpTransport::Stdio { command, args, env } => (command, args, env),
            ExternalMcpTransport::Http { .. } => panic!("stdio expected"),
        }
    }

    #[test]
    fn wraps_only_opted_in_stdio_servers_and_keeps_the_environment() {
        let dir = tempfile::tempdir().unwrap();
        let mut servers = vec![
            stdio("lazy", "token-value-1234"),
            stdio("eager", "token-value-1234"),
            ResolvedExternalMcpServer {
                name: "web".to_owned(),
                provider_name: "web_goat".to_owned(),
                transport: ExternalMcpTransport::Http {
                    url: "https://example.invalid/mcp".to_owned(),
                    headers: BTreeMap::new(),
                },
            },
        ];
        let opted = vec!["lazy".to_owned(), "web".to_owned()];
        assert_eq!(
            wrap_lazy_stdio(&mut servers, &opted, &launch(dir.path())),
            1
        );
        let (command, args, env) = args_of(&servers[0]);
        assert_eq!(command, "/opt/goat/bin/goat2-acp-mcp-bridge");
        assert_eq!(&args[..3], ["lazy-stdio", "--idle-secs", "120"]);
        assert_eq!(args[3], "--cache");
        assert!(args[4].starts_with(dir.path().to_str().unwrap()) && args[4].ends_with(".json"));
        assert_eq!(&args[5..7], ["--server-name", "lazy"]);
        assert_eq!(args[7], "--events-spool");
        assert!(args[8].ends_with("mcp-events.jsonl"));
        assert_eq!(
            &args[9..],
            ["--short-lists", "--", "node", "server.js", "--flag"]
        );
        assert_eq!(env["API_TOKEN"], "token-value-1234");
        assert!(
            !args.iter().any(|a| a.contains("token-value")),
            "no secret in the launch"
        );
        assert_eq!(args_of(&servers[1]).0, "node", "not opted in: unchanged");
        assert!(matches!(
            servers[2].transport,
            ExternalMcpTransport::Http { .. }
        ));
    }

    #[test]
    fn engines_that_search_tools_themselves_get_full_lists() {
        let dir = tempfile::tempdir().unwrap();
        for (driver, short) in [
            ("codex", true),
            ("cursor", true),
            ("claudeAgent", false),
            ("grok", false),
            ("mhc", false),
        ] {
            let mut servers = vec![ResolvedExternalMcpServer {
                name: "lazy".to_owned(),
                provider_name: "lazy_goat".to_owned(),
                transport: ExternalMcpTransport::Stdio {
                    command: "node".to_owned(),
                    args: vec![],
                    env: BTreeMap::new(),
                },
            }];
            let launch = LazyStdioLaunch {
                driver_kind: driver.to_owned(),
                ..launch(dir.path())
            };
            assert_eq!(
                wrap_lazy_stdio(&mut servers, &["lazy".to_owned()], &launch),
                1
            );
            let (_, args, _) = args_of(&servers[0]);
            assert_eq!(args.iter().any(|a| a == "--short-lists"), short, "{driver}");
        }
    }

    /// Without this no session behind the Vault fence would find what the last one learned.
    #[test]
    fn the_folder_of_a_single_start_does_not_change_the_cache_name() {
        let dir = tempfile::tempdir().unwrap();
        let name = |policy: &str| {
            let mut server = stdio("lazy", "secret-one-1234");
            if let ExternalMcpTransport::Stdio { args, .. } = &mut server.transport {
                args.insert(0, policy.to_owned());
            }
            let mut servers = vec![server];
            wrap_lazy_stdio(&mut servers, &["lazy".to_owned()], &launch(dir.path()));
            args_of(&servers[0]).1[4].clone()
        };
        let first = name("/data/cache/private-starts/1/policy.json");
        assert_eq!(first, name("/data/cache/private-starts/2/policy.json"));
        assert_ne!(first, name("/data/cache/other/1/policy.json"));
    }

    #[test]
    fn cache_name_changes_with_secret_cwd_driver_and_key() {
        let dir = tempfile::tempdir().unwrap();
        let name = |server: ResolvedExternalMcpServer, launch: &LazyStdioLaunch| {
            let mut servers = vec![server];
            wrap_lazy_stdio(&mut servers, &["lazy".to_owned()], launch);
            args_of(&servers[0]).1[4].clone()
        };
        let base = launch(dir.path());
        let a = name(stdio("lazy", "secret-one-1234"), &base);
        assert_eq!(a, name(stdio("lazy", "secret-one-1234"), &base), "stable");
        assert_ne!(
            a,
            name(stdio("lazy", "secret-two-1234"), &base),
            "rotated secret"
        );
        let mut other = base.clone();
        other.cwd = "/work/b".to_owned();
        assert_ne!(
            a,
            name(stdio("lazy", "secret-one-1234"), &other),
            "other folder"
        );
        let mut other = base.clone();
        other.driver_kind = "claude".to_owned();
        assert_ne!(
            a,
            name(stdio("lazy", "secret-one-1234"), &other),
            "other provider"
        );
        let mut other = base.clone();
        other.cache_key = [8; KEY_LEN];
        assert_ne!(
            a,
            name(stdio("lazy", "secret-one-1234"), &other),
            "other host key"
        );
    }

    #[test]
    fn cache_key_is_created_once_with_private_permissions() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join(LAZY_CACHE_DIR);
        let keys = dir.path().join("keys");
        std::fs::create_dir_all(&cache).unwrap();
        std::fs::write(cache.join("key"), [9; KEY_LEN]).unwrap();
        std::fs::write(cache.join("0a1b.json"), "{}").unwrap();
        std::fs::create_dir(cache.join("folder.json")).unwrap();
        let first = load_or_create_cache_key(dir.path()).unwrap();
        assert_ne!(
            first, [9; KEY_LEN],
            "a key that agents could read is not used"
        );
        let left: Vec<_> = (std::fs::read_dir(&cache).unwrap())
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(left, ["folder.json"]);
        std::fs::write(cache.join("2c3d.json"), "{}").unwrap();
        assert_eq!(first, load_or_create_cache_key(dir.path()).unwrap());
        assert!(cache.join("2c3d.json").exists(), "a record of the new key");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&keys.join("mcp-lazy.key")), 0o600);
            assert_eq!(mode(&keys), 0o700);
        }
        std::fs::write(keys.join("mcp-lazy.key"), b"short").unwrap();
        assert!(
            load_or_create_cache_key(dir.path()).is_err(),
            "a damaged key is an error"
        );
    }
}
