//! Per-instance provider settings: v1 provider instance `config` (settings.ts per driver) and
//! environment variables (v1 EnvironmentPatch). Which keys each driver honours and their
//! checks, the launch-argument tokenizer (v1 cliArgs.ts), and private files.
//!
//! Paths and environment values never reach the providers frame, goat.jsonl or tracing: the
//! frame lists key and variable names only, and errors name keys, never values.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use goat2_contracts::{ProviderConfigPatch, ProviderEnvironmentPatch};

pub const BINARY_PATH: &str = "binaryPath";
pub const HOME_PATH: &str = "homePath";
pub const SHADOW_HOME_PATH: &str = "shadowHomePath";
pub const LAUNCH_ARGS: &str = "launchArgs";
/// Environment variables per instance.
const MAX_VARIABLES: usize = 32;

/// Config keys a GOAT 2 driver honours today (v1 settings.ts per driver). Others are refused
/// until a driver reads them.
fn allowed_keys(driver: &str) -> &'static [&'static str] {
    match driver {
        "codex" => &[BINARY_PATH, HOME_PATH, SHADOW_HOME_PATH, LAUNCH_ARGS],
        "claudeAgent" => &[BINARY_PATH, HOME_PATH, LAUNCH_ARGS],
        _ => &[BINARY_PATH, LAUNCH_ARGS],
    }
}

fn is_path_key(key: &str) -> bool {
    matches!(key, BINARY_PATH | HOME_PATH | SHADOW_HOME_PATH)
}

/// The instance's config after `patch` (null removes a key, an empty value clears it as v1's
/// form does), checked for this driver. `default_instance`: the instance whose id is the
/// driver kind, which always uses the provider's own home (no `shadowHomePath`).
pub fn apply_config(
    driver: &str,
    default_instance: bool,
    current: &BTreeMap<String, String>,
    patch: &ProviderConfigPatch,
) -> Result<BTreeMap<String, String>, String> {
    let mut next = current.clone();
    for (key, value) in &patch.0 {
        let value = value.as_deref().map(str::trim).filter(|v| !v.is_empty());
        let Some(value) = value else {
            next.remove(key);
            continue;
        };
        if is_path_key(key) {
            let path = normalized_path(value).map_err(|why| format!("config key {key}: {why}"))?;
            next.insert(key.clone(), path);
            continue;
        }
        next.insert(key.clone(), value.to_owned());
    }
    // Every stored key must fit the (possibly changed) driver, not only the patched ones.
    for key in next.keys() {
        if !allowed_keys(driver).contains(&key.as_str()) {
            return Err(format!(
                "config key {key} is not supported for the {driver} provider"
            ));
        }
        if key == SHADOW_HOME_PATH && default_instance {
            return Err(format!(
                "config key {key} is only for an added instance: the default instance uses the provider's own home"
            ));
        }
    }
    Ok(next)
}

/// A checked path setting in normal form: absolute or under ~/, no NUL, no "..", and no
/// trailing "/" or "." (with one the system follows a final symlink, which would get past the
/// real-folder check on a private home).
fn normalized_path(value: &str) -> Result<String, &'static str> {
    use std::path::Component;
    if value.contains('\0') {
        return Err("the path contains a NUL character");
    }
    let path = Path::new(value);
    if path.components().any(|c| c == Component::ParentDir) {
        return Err("the path must not contain ..");
    }
    let normal: PathBuf = path.components().collect();
    let normal = normal
        .to_str()
        .ok_or("the path is not valid UTF-8")?
        .to_owned();
    match expand_home(&normal) {
        Some(path) if path.is_absolute() => Ok(normal),
        Some(_) => Err("the path must be absolute or start with ~/"),
        None => Err("~ cannot be expanded: HOME is not set"),
    }
}

/// `~` or `~/...` under the person's home (v1's settings accept both); other values as is.
pub fn expand_home(value: &str) -> Option<PathBuf> {
    if value == "~" || value.starts_with("~/") {
        let mut path = PathBuf::from(std::env::var_os("HOME")?);
        let rest = value[1..].trim_start_matches('/');
        if !rest.is_empty() {
            path.push(rest);
        }
        Some(path)
    } else {
        Some(PathBuf::from(value))
    }
}

/// Names the host or a driver sets itself: never overridden by a person.
fn reserved(name: &str) -> bool {
    name.starts_with("GOAT2_") || matches!(name, "CODEX_HOME" | "CLAUDE_CONFIG_DIR" | "PATH")
}

/// The instance's variables after `patch` (null removes one).
pub fn apply_environment(
    current: &BTreeMap<String, String>,
    patch: &[ProviderEnvironmentPatch],
) -> Result<BTreeMap<String, String>, String> {
    let mut next = current.clone();
    for change in patch {
        if reserved(&change.name) {
            return Err(format!(
                "environment variable {} is set by GOAT 2 and cannot be changed",
                change.name
            ));
        }
        match &change.value {
            Some(value) => {
                next.insert(change.name.clone(), value.clone());
            }
            None => {
                next.remove(&change.name);
            }
        }
    }
    if next.len() > MAX_VARIABLES {
        return Err(format!(
            "at most {MAX_VARIABLES} environment variables per provider instance"
        ));
    }
    Ok(next)
}

/// The characters JS \s matches (what v1's tokenizer splits on); slightly different from
/// char::is_whitespace.
fn is_js_whitespace(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{b}' | '\u{c}' | '\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200a}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202f}'
                | '\u{205f}'
                | '\u{3000}'
                | '\u{feff}'
    )
}

/// v1 `tokenizeCliArgs` (packages/shared/src/cliArgs.ts): words split on whitespace, single
/// and double quotes group; outside quotes a backslash escapes whitespace or a quote, inside
/// double quotes it escapes a double quote, a backslash, a dollar sign or a backtick.
pub fn tokenize_launch_args(input: &str) -> Vec<String> {
    let chars: Vec<char> = input.chars().collect();
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut quoted = false;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if let Some(q) = quote {
            if c == q {
                quote = None;
                quoted = true;
            } else if c == '\\' && q == '"' {
                match chars.get(i + 1) {
                    Some(&next) if matches!(next, '"' | '\\' | '$' | '`') => {
                        current.push(next);
                        i += 1;
                    }
                    _ => current.push(c),
                }
            } else {
                current.push(c);
            }
        } else if c == '\'' || c == '"' {
            quote = Some(c);
            quoted = true;
        } else if is_js_whitespace(c) {
            if !current.is_empty() || quoted {
                tokens.push(std::mem::take(&mut current));
                quoted = false;
            }
        } else if c == '\\' {
            match chars.get(i + 1) {
                Some(&next) if is_js_whitespace(next) || next == '\'' || next == '"' => {
                    current.push(next);
                    i += 1;
                }
                _ => current.push(c),
            }
        } else {
            current.push(c);
        }
        i += 1;
    }
    if !current.is_empty() || quoted {
        tokens.push(current);
    }
    tokens
}

/// Write `value` as JSON to `path`, readable by this user only (0600): a temporary file,
/// synced, renamed over the old one, then the folder synced.
pub fn save_private(path: &Path, value: &impl serde::Serialize) -> std::io::Result<()> {
    use std::io::Write;
    #[cfg(test)]
    save_hook::run(path);
    let tmp = path.with_extension("json.tmp");
    let body = serde_json::to_vec_pretty(value).map_err(std::io::Error::other)?;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&tmp)?;
    #[cfg(unix)]
    {
        // An older temporary file keeps its mode on open: set it explicitly.
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    file.write_all(&body)?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(&tmp, path)?;
    if let Some(dir) = path.parent() {
        std::fs::File::open(dir)?.sync_all()?;
    }
    Ok(())
}

/// Create or check a person-chosen private home (`shadowHomePath`): the last component must be
/// a real folder (never a symlink), created with its parents if missing, and ends up 0700.
/// Errors name no path.
pub fn prepare_custom_home(home: &Path) -> std::io::Result<()> {
    let plain = |dir: &Path| match std::fs::symlink_metadata(dir) {
        Ok(meta) if meta.file_type().is_symlink() || !meta.is_dir() => Err(std::io::Error::other(
            "a provider home folder is a link or not a folder",
        )),
        Ok(_) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    };
    plain(home)?;
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(home)?;
    plain(home)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(home, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launch_args_split_like_v1() {
        assert_eq!(
            tokenize_launch_args(r#"--enable foo -c 'a b' "x\"y" z\ w """#),
            vec!["--enable", "foo", "-c", "a b", "x\"y", "z w", ""]
        );
        assert!(tokenize_launch_args("   ").is_empty());
        // JS whitespace, not Rust's: U+FEFF splits, U+0085 does not.
        assert_eq!(tokenize_launch_args("a\u{feff}b"), vec!["a", "b"]);
        assert_eq!(tokenize_launch_args("a\u{85}b"), vec!["a\u{85}b"]);
    }

    #[test]
    fn path_settings_are_stored_in_normal_form() {
        assert_eq!(normalized_path("/a/link/").unwrap(), "/a/link");
        assert_eq!(normalized_path("/a/link/.").unwrap(), "/a/link");
        assert_eq!(normalized_path("~/x/").unwrap(), "~/x");
        assert!(normalized_path("/a/../b").is_err());
        assert!(normalized_path("relative/x").is_err());
    }
}

/// Tests park a save here (as a disk stalled in fsync would) to check what may run meanwhile.
/// The hook gets the path, so a test parks only saves under its own data dir.
#[cfg(test)]
pub(crate) mod save_hook {
    use std::path::Path;
    use std::sync::Arc;

    type Hook = Arc<dyn Fn(&Path) + Send + Sync>;
    static HOOK: std::sync::Mutex<Option<Hook>> = std::sync::Mutex::new(None);

    pub(crate) fn set(hook: Option<Hook>) {
        *HOOK.lock().unwrap() = hook;
    }

    pub(super) fn run(path: &Path) {
        // Called without holding the slot, so a test can clear it while a save is parked.
        let hook = HOOK.lock().unwrap().clone();
        if let Some(hook) = hook {
            hook(path);
        }
    }
}
