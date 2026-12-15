//! Literal service.env values, adapted from serviceLauncher.ts:104-131 @ 916b5ccc1b2.
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

fn protected(key: &str) -> bool {
    let key = key.to_ascii_uppercase();
    matches!(
        key.as_str(),
        "PATH"
            | "HOME"
            | "GOAT2_HOST_OWNER"
            | "GOAT2_SERVICE_UNIT"
            | "GOAT2_APP_OWNER_ID"
            | "GOAT2_SHELL_ENV"
            | "GOAT2_DATA_DIR"
            | "GOAT2_HOME"
            | "USERPROFILE"
            | "HOMEDRIVE"
            | "HOMEPATH"
            | "GOAT_HOME"
            | "GOAT_BOOT_SERVICE_UNIT"
            | "GOAT_SERVICE_LAUNCHER_CONTEXT"
    )
}

/// Remove the service marker before normal argument parsing, rejecting ambiguous invocations.
pub fn take_service_unit(args: &mut Vec<String>) -> Result<Option<String>, String> {
    if args.first().map(String::as_str) != Some("serve") {
        return Ok(None);
    }
    let mut marker = None;
    let mut i = 1;
    while i < args.len() {
        if args[i] == "--service-unit" {
            if marker.is_some()
                || i + 1 >= args.len()
                || args[i + 1].is_empty()
                || args[i + 1].starts_with("--")
            {
                return Err("--service-unit requires one nonempty value".into());
            }
            marker = Some(args.remove(i + 1));
            args.remove(i);
        } else if matches!(args[i].as_str(), "--data-dir" | "--port") {
            i += 2;
        } else {
            i += 1;
        }
    }
    Ok(marker)
}

/// macOS allocator settings the launchers give `goat2-host` (the launchd job and the desktop's
/// host spawn). libmalloc reads them once when the process starts: space-efficient mode trades
/// some allocator speed for a smaller resident set in a long-lived daemon, and with the nano zone
/// off small allocations are packed by the scalable zone instead of per-CPU magazines.
pub const HOST_MALLOC_ENV: &[(&str, &str)] =
    &[("MallocSpaceEfficient", "1"), ("MallocNanoZone", "0")];

/// Comma-separated names of the [HOST_MALLOC_ENV] keys a launcher added (and not a person), so
/// the host can drop exactly those before it starts any child.
pub const HOST_MALLOC_MARKER: &str = "GOAT2_HOST_MALLOC_ENV";

/// The [HOST_MALLOC_ENV] names a marker value lists; anything else in it is ignored.
pub fn marked_malloc_keys(marker: &str) -> Vec<&'static str> {
    HOST_MALLOC_ENV
        .iter()
        .map(|(key, _)| *key)
        .filter(|key| marker.split(',').any(|name| name.trim() == *key))
        .collect()
}

/// Remove the allocator settings a launcher added (they already took effect) and the marker, so
/// agents, terminals and helpers inherit the environment the person had. A value the person set
/// is not in the marker and stays.
///
/// Call only before starting threads; POSIX process environment mutation is not thread safe.
pub fn take_host_malloc_env() {
    let Some(marker) = std::env::var_os(HOST_MALLOC_MARKER) else {
        return;
    };
    for key in marked_malloc_keys(&marker.to_string_lossy()) {
        // SAFETY: main calls this first, before any runtime, child or other thread exists.
        unsafe { std::env::remove_var(key) };
    }
    // SAFETY: as above.
    unsafe { std::env::remove_var(HOST_MALLOC_MARKER) };
}

#[cfg(test)]
mod service_unit_tests {
    use super::{marked_malloc_keys, take_service_unit};

    #[test]
    fn malloc_marker_names_only_known_allocator_keys() {
        assert_eq!(
            marked_malloc_keys("MallocSpaceEfficient,MallocNanoZone"),
            ["MallocSpaceEfficient", "MallocNanoZone"]
        );
        assert_eq!(marked_malloc_keys(" MallocNanoZone "), ["MallocNanoZone"]);
        assert!(marked_malloc_keys("").is_empty());
        // A marker can never make the host drop an unrelated variable.
        assert!(marked_malloc_keys("PATH,HOME,mallocnanozone").is_empty());
    }

    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn consumes_only_a_single_serve_marker() {
        let mut input = args(&["serve", "--data-dir", "/tmp/data", "--service-unit", "job"]);
        assert_eq!(
            take_service_unit(&mut input).unwrap().as_deref(),
            Some("job")
        );
        assert_eq!(input, args(&["serve", "--data-dir", "/tmp/data"]));
        assert!(take_service_unit(&mut args(&["serve", "--service-unit"])).is_err());
        assert!(
            take_service_unit(&mut args(&[
                "serve",
                "--service-unit",
                "a",
                "--service-unit",
                "b"
            ]))
            .is_err()
        );
        let mut input = args(&["status", "--service-unit", "job"]);
        assert_eq!(take_service_unit(&mut input).unwrap(), None);
    }
}

/// Resolve the unit's data directory before reading service.env and building HostConfig.
pub fn startup_data_dir(
    args: &[String],
    inherited: Option<std::ffi::OsString>,
    home: Option<std::path::PathBuf>,
) -> Result<std::path::PathBuf, String> {
    let mut dir = inherited.map(std::path::PathBuf::from);
    let mut it = args.iter().skip(1);
    while let Some(arg) = it.next() {
        if arg == "--data-dir" {
            dir = Some(it.next().ok_or("--data-dir needs a value")?.into());
        } else if arg == "--port" {
            it.next().ok_or("--port needs a value")?;
        }
    }
    let dir = dir
        .or_else(|| home.map(|h| h.join(".goat2")))
        .ok_or("no HOME for data directory")?;
    std::path::absolute(&dir).map_err(|e| format!("data dir: {e}"))
}

/// Read again at each service start. Values are never logged.
pub fn read(dir: &Path) -> Result<(BTreeMap<String, String>, BTreeSet<String>), String> {
    let path = dir.join("service.env");
    let contents = match std::fs::read_to_string(&path) {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Default::default()),
        Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
    };
    let mut values = BTreeMap::new();
    let mut ignored = BTreeSet::new();
    let mut lines = contents.lines();
    while let Some(line) = lines.next() {
        let line = line.trim_start();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line.strip_prefix("export ").unwrap_or(line);
        let Some((key, raw)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let mut chars = key.chars();
        if !chars
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
            || !chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
        {
            continue;
        }
        let raw = raw.trim_start();
        let quote = raw.chars().next().filter(|c| matches!(c, '\'' | '"' | '`'));
        let matched = quote.is_some_and(|q| {
            raw[q.len_utf8()..].contains(q) || lines.clone().any(|line| line.contains(q))
        });
        let value = if let Some(quote) = quote.filter(|_| matched) {
            let mut rest = &raw[quote.len_utf8()..];
            let mut out = String::new();
            loop {
                if let Some(i) = rest.find(quote) {
                    out.push_str(&rest[..i]);
                    break;
                }
                out.push_str(rest);
                if let Some(next) = lines.next() {
                    out.push('\n');
                    rest = next;
                } else {
                    break;
                }
            }
            if quote == '"' {
                out.replace("\\n", "\n")
            } else {
                out
            }
        } else if quote.is_some() {
            raw.trim_end().to_owned()
        } else {
            raw.split('#')
                .next()
                .unwrap_or_default()
                .trim_end()
                .to_owned()
        };
        if protected(key) {
            ignored.insert(key.to_owned());
        } else {
            values.insert(key.to_owned(), value);
        }
    }
    Ok((values, ignored))
}

fn apply_with(
    dir: &Path,
    mut set: impl FnMut(&str, &str),
    mut log_ignored: impl FnMut(&str),
) -> Result<(), String> {
    let (values, ignored) = read(dir)?;
    for name in ignored {
        log_ignored(&name);
    }
    for (key, value) in values {
        if value.contains('\0') {
            return Err(format!("service.env value for {key} contains NUL"));
        }
        set(&key, &value);
    }
    Ok(())
}

/// Call only before starting threads; POSIX process environment mutation is not thread safe.
pub fn apply(dir: &Path) -> Result<(), String> {
    apply_with(
        dir,
        |key, value| {
            // SAFETY: main calls this before starting any runtime or other threads.
            unsafe {
                std::env::set_var(key, value);
            }
        },
        |name| eprintln!("goat2-host service: ignored protected environment name {name}"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn service_env_goat2_settings_are_read_before_config() {
        if std::env::var_os("GOAT2_TEST_SERVICE_ENV_CONFIG_CHILD").is_none() {
            let status = std::process::Command::new(crate::test_self_exe())
                .args([
                    "--exact",
                    "service::env::tests::service_env_goat2_settings_are_read_before_config",
                    "--test-threads=1",
                ])
                .env("GOAT2_TEST_SERVICE_ENV_CONFIG_CHILD", "1")
                .env_remove("GOAT2_HOST_PORT")
                .env_remove("GOAT2_CODEX_BIN")
                .status()
                .unwrap();
            assert!(status.success());
            return;
        }
        // Built the way startup_data_dir resolves a path: std::path::absolute removes the `..` on Windows
        // and keeps it on Unix.
        let root = std::path::absolute(
            std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../target/service-test-fixtures"),
        )
        .unwrap();
        std::fs::create_dir_all(&root).unwrap();
        let dir = tempfile::tempdir_in(root).unwrap();
        std::fs::write(
            dir.path().join("service.env"),
            "GOAT2_HOST_PORT=4321\nGOAT2_CODEX_BIN=/opt/custom-codex\nGOAT2_DATA_DIR=/foreign\nGOAT2_HOME=/alias\n",
        )
        .unwrap();
        let args = vec![
            "serve".to_owned(),
            "--data-dir".to_owned(),
            dir.path().display().to_string(),
        ];
        let resolved = startup_data_dir(&args, Some("/wrong".into()), None).unwrap();
        assert_eq!(resolved, dir.path());
        assert!(!read(&resolved).unwrap().0.contains_key("GOAT2_HOME"));
        apply(&resolved).unwrap();
        let crate::config::Command::Run { cfg, .. } =
            crate::config::Command::from_env_and_args(args).unwrap()
        else {
            panic!("expected serve")
        };
        assert_eq!(cfg.port, 4321);
        assert_eq!(
            cfg.codex_bin.as_deref(),
            Some(Path::new("/opt/custom-codex"))
        );
        assert_eq!(cfg.data_dir, dir.path());
    }
    #[test]
    fn service_env_literal_protected_missing_errors_and_reread() {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/service-test-fixtures");
        std::fs::create_dir_all(&root).unwrap();
        let dir = tempfile::tempdir_in(root).unwrap();
        assert_eq!(read(dir.path()).unwrap().0.len(), 0);
        let path = dir.path().join("service.env");
        std::fs::write(&path, "# comment\nA=literal $HOME $(echo no) # hi\nB=\"hello # world\"\nC='two words'\nPATH=secret\nhome=secret\nGOAT2_HOST_PORT=1234\nGOAT2_CODEX_BIN=/opt/codex\nGOAT2_SERVICE_UNIT=secret\nGOAT_HOME=secret\nGOAT_BOOT_SERVICE_UNIT=secret\nGOAT_SERVICE_LAUNCHER_CONTEXT=secret\n").unwrap();
        let (v, ignored) = read(dir.path()).unwrap();
        assert_eq!(v["A"], "literal $HOME $(echo no)");
        assert_eq!(v["B"], "hello # world");
        assert_eq!(v["C"], "two words");
        assert_eq!(v["GOAT2_HOST_PORT"], "1234");
        assert_eq!(v["GOAT2_CODEX_BIN"], "/opt/codex");
        assert_eq!(ignored.len(), 6);
        let mut applied = BTreeMap::new();
        let mut logs = Vec::new();
        apply_with(
            dir.path(),
            |key, value| {
                applied.insert(key.to_owned(), value.to_owned());
            },
            |key| logs.push(key.to_owned()),
        )
        .unwrap();
        assert_eq!(applied["A"], "literal $HOME $(echo no)");
        assert_eq!(logs.iter().filter(|name| *name == "PATH").count(), 1);
        assert!(logs.iter().all(|name| !name.contains("secret")));
        std::fs::write(&path, "A=again\n").unwrap();
        apply_with(
            dir.path(),
            |key, value| {
                applied.insert(key.to_owned(), value.to_owned());
            },
            |_| {},
        )
        .unwrap();
        assert_eq!(applied["A"], "again");
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        assert!(read(dir.path()).unwrap_err().contains("cannot read"));
    }
}
