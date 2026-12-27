//! Per-instance Codex homes: a port of v1 `apps/server/src/provider/Drivers/CodexHomeLayout.ts`
//! (goat origin/dev 916b5ccc), with the path rule of `CodexManagedHome.ts`.
//!
//! The default instance uses the person's shared Codex home (`~/.codex` or the one their settings
//! name). Every other instance gets an "auth overlay": a private folder the host owns, in which
//! every entry of the shared home is linked (Unix symlinks; on Windows symlink -> NTFS junction for
//! folders and symlink -> NTFS hard link -> atomic owner-only copy for files, and SQLite databases
//! are opened in the shared home instead) except the
//! account's own files (`auth.json`, `auth.lock`, `auth.json.lock`, `models_cache.json`) and a few
//! local ones (`log`, `memories`, `tmp`). The second account so keeps the person's config, MCP
//! servers, skills, plugins and sessions, and a native thread resumes under either instance (the
//! continuation key is the shared home).

use std::ffi::OsString;
use std::io;
use std::path::{Component, Path, PathBuf};

mod databases;
mod overlay;
mod overlay_manifest;
mod overlay_ops;
#[cfg(test)]
mod overlay_tests;

pub use overlay::materialize_overlay_simulated;
pub use overlay_manifest::OVERLAY_MANIFEST_NAME;
pub use overlay_ops::FallbackMode;

/// v1 `CodexHomeLayout`. Its Debug shows no paths (home paths are never logged or shown).
#[derive(Clone, PartialEq, Eq)]
pub enum HomeLayout {
    /// The shared home itself. `effective` is set only when settings named the shared home
    /// (then CODEX_HOME is set to it); `None` leaves Codex's own default.
    Direct {
        shared: PathBuf,
        effective: Option<PathBuf>,
    },
    /// A private overlay over the shared home.
    AuthOverlay { shared: PathBuf, effective: PathBuf },
}

impl std::fmt::Debug for HomeLayout {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            HomeLayout::Direct { effective, .. } => f
                .debug_struct("Direct")
                .field("shared", &"<set>")
                .field("effective", &effective.as_ref().map(|_| "<set>"))
                .finish(),
            HomeLayout::AuthOverlay { .. } => f
                .debug_struct("AuthOverlay")
                .field("shared", &"<set>")
                .field("effective", &"<set>")
                .finish(),
        }
    }
}

/// v1 `BUNDLED_MARKETPLACE`: Codex accepts bundled plugins only from under CODEX_HOME.
const BUNDLED_MARKETPLACE: &str = "openai-bundled";

/// v1 `CodexShadowHomeError`. The paths are kept for callers, but neither Display nor Debug
/// shows them (home paths are never logged or shown; v1's messages name them).
#[derive(thiserror::Error)]
pub enum HomeLayoutError {
    #[error("filesystem operation '{operation}' failed ({})", reason(source))]
    FileSystem {
        operation: &'static str,
        path: PathBuf,
        target: Option<PathBuf>,
        #[source]
        source: io::Error,
    },
    #[error("the instance home must differ from the shared home")]
    PathConflict { shared: PathBuf, effective: PathBuf },
    #[error("'{entry}' already exists in the instance home and is not a symlink")]
    EntryConflict { entry: String, link: PathBuf },
    #[error("the private entry '{entry}' must be a real file, not a symlink")]
    PrivateEntrySymlink { entry: String, path: PathBuf },
    #[error("the private entry '{entry}' must not be hard-linked to the shared home")]
    PrivateEntryShared { entry: String, path: PathBuf },
    /// Windows allows neither kind of folder link here (see overlay_ops `create_junction`).
    #[error(
        "Windows did not allow a link to the shared folder '{entry}' ({}). Keep the shared Codex home and this account's home on a local NTFS drive, or turn on Developer Mode in Windows Settings, then check this account again",
        reason(source)
    )]
    DirectoryLinkRefused {
        entry: String,
        link: PathBuf,
        #[source]
        source: io::Error,
    },
    /// See databases `release_links`.
    #[error(
        "a Codex that an earlier version of GOAT started for this account is still running and uses '{entry}'. Close it, also in GOAT's terminals, then check this account again"
    )]
    DatabaseInUse { entry: String, path: PathBuf },
    #[error("symlinks are not supported on this platform yet")]
    Unsupported,
}

/// The kind of a system error and its number, which names no path. Windows errors often have no kind.
fn reason(source: &io::Error) -> String {
    match source.raw_os_error() {
        Some(code) => format!("{}, os error {code}", source.kind()),
        None => source.kind().to_string(),
    }
}

impl std::fmt::Debug for HomeLayoutError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "HomeLayoutError({self})")
    }
}

/// What a materialization noticed but did not treat as an error (v1 logs these).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Materialized {
    /// v1: a local `thread-writer-locks` that still holds a lock may guard a live writer; it is kept
    /// and shared on a later setup.
    pub kept_local_thread_writer_locks: bool,
}

/// v1 `resolveCodexHomeLayout` with the host's resolved paths: `shared_home` is the shared home settings
/// name (v1 `homePath`; `None` = `<user_home>/.codex`), `private_home` the instance's own folder (v1
/// `shadowHomePath`; `None` for the default instance). Paths are made absolute as v1's
/// `path.resolve`, except that a `..` follows symlinks as the Codex CLI does ([absolute]).
pub fn resolve(
    shared_home: Option<&Path>,
    private_home: Option<&Path>,
    user_home: &Path,
) -> HomeLayout {
    let shared = absolute(&shared_home.map_or_else(|| user_home.join(".codex"), Path::to_path_buf));
    match private_home {
        None => HomeLayout::Direct {
            effective: shared_home.map(|_| shared.clone()),
            shared,
        },
        Some(private) => HomeLayout::AuthOverlay {
            effective: absolute(private),
            shared,
        },
    }
}

impl HomeLayout {
    /// The shared home.
    pub fn shared(&self) -> &Path {
        match self {
            HomeLayout::Direct { shared, .. } | HomeLayout::AuthOverlay { shared, .. } => shared,
        }
    }

    /// The CODEX_HOME to set, if any.
    pub fn codex_home(&self) -> Option<&Path> {
        match self {
            HomeLayout::Direct { effective, .. } => effective.as_deref(),
            HomeLayout::AuthOverlay { effective, .. } => Some(effective),
        }
    }

    /// v1 `continuationKey`: native threads continue across instances of one shared home.
    pub fn continuation_key(&self) -> String {
        format!("codex:home:{}", self.shared().display())
    }

    /// The folder an overlay's Codex keeps its databases in by default. SQLite follows a symlink to the
    /// real database on Unix, but on Windows it keeps the log beside the name it was given, so there
    /// both accounts open the databases in the shared home. An account that already has databases of
    /// its own goes on with them. `None` leaves Codex's own default, its CODEX_HOME.
    pub(crate) fn database_home(&self) -> Option<&Path> {
        #[cfg(windows)]
        if let HomeLayout::AuthOverlay { shared, effective } = self {
            return Some(match databases::keeps_own(shared, effective) {
                true => effective,
                false => shared,
            });
        }
        None
    }

    /// Adds the homes Codex runs with to `env`, after everything else and once the home is laid out:
    /// CODEX_HOME, and CODEX_SQLITE_HOME for the [Self::database_home]. A folder the person chose stays:
    /// their CODEX_SQLITE_HOME is kept, and Codex itself prefers `sqlite_home` in config.toml. Naming
    /// CODEX_HOME itself is no choice but Codex's default.
    pub fn push_env(&self, env: &mut Vec<(OsString, OsString)>) {
        const SQLITE_HOME: &str = "CODEX_SQLITE_HOME";
        if let Some(home) = self.codex_home() {
            env.push(("CODEX_HOME".into(), home.as_os_str().to_owned()));
        }
        let Some(databases) = self.database_home() else {
            return;
        };
        let chosen = env
            .iter()
            .rev()
            .find(|(key, _)| key.eq_ignore_ascii_case(SQLITE_HOME))
            .map(|(_, value)| value.clone())
            .or_else(|| std::env::var_os(SQLITE_HOME));
        let is_default = |folder: &OsString| {
            folder.is_empty()
                || self
                    .codex_home()
                    .is_some_and(|home| overlay_ops::paths_equal_platform(Path::new(folder), home))
        };
        if chosen.as_ref().is_none_or(is_default) {
            env.push((SQLITE_HOME.into(), databases.as_os_str().to_owned()));
        }
    }

    /// v1 `codexHomeLaunchArgs`: an overlay points the bundled marketplace at its own `.tmp` link,
    /// because the shared config names the original home. These go before the person's own launch
    /// arguments so an explicit source still wins.
    pub fn launch_args(&self) -> Vec<OsString> {
        let HomeLayout::AuthOverlay { effective, .. } = self else {
            return Vec::new();
        };
        let source = effective
            .join(".tmp")
            .join("bundled-marketplaces")
            .join(BUNDLED_MARKETPLACE);
        let quoted = serde_json::to_string(&source.to_string_lossy()).unwrap_or_default();
        vec![
            "-c".into(),
            format!("marketplaces.{BUNDLED_MARKETPLACE}.source={quoted}").into(),
        ]
    }

    /// v1 `materializeCodexShadowHome`: lay the overlay out (idempotent). A direct layout needs
    /// nothing.
    pub fn materialize(&self) -> Result<Materialized, HomeLayoutError> {
        let HomeLayout::AuthOverlay { shared, effective } = self else {
            return Ok(Materialized::default());
        };
        if overlay_ops::paths_equal_platform(shared, effective) {
            return Err(HomeLayoutError::PathConflict {
                shared: shared.clone(),
                effective: effective.clone(),
            });
        }
        overlay::materialize_overlay(shared, effective)
    }
}

/// What [Redactor] puts in place of the private home.
pub const REDACTED: &str = "<instance home>";
/// What [Redactor] puts in place of opaque session secrets (such as external MCP secrets).
pub const REDACTED_SECRET: &str = "[redacted]";

/// Replaces an instance's private home (and any attached session secrets) in outward text
/// (errors, Codex's stderr, RPC messages, probe messages, events): home paths and secrets are
/// never logged or shown. Both the path as given and its canonical form are replaced.
#[derive(Clone, Default)]
pub struct Redactor {
    /// Private home path spellings alone (returned by [Self::needles] for `OutputRedaction`).
    needles: Vec<String>,
    /// All `(needle, replacement)` pairs (home paths + extra secrets), sorted longest-first for
    /// single-pass replacement so replacement text is never re-scanned and shorter substrings
    /// never fragment longer secrets.
    replacements: Vec<(String, &'static str)>,
}

impl Redactor {
    /// For an instance overlay; nothing to redact for the shared home.
    pub fn for_layout(layout: Option<&HomeLayout>) -> Self {
        let Some(HomeLayout::AuthOverlay { effective, .. }) = layout else {
            return Self::default();
        };
        let mut needles = vec![effective.display().to_string()];
        if let Ok(canonical) = effective.canonicalize() {
            needles.push(canonical.display().to_string());
        }
        needles.retain(|n| !n.is_empty());
        needles.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
        needles.dedup();
        let replacements = needles.iter().map(|n| (n.clone(), REDACTED)).collect();
        Self {
            needles,
            replacements,
        }
    }

    /// Adds opaque exact-match secrets (such as redactable external MCP server secrets) to be
    /// replaced with `"[redacted]"` in both [Self::apply] and [Self::diagnostic].
    pub fn with_extra_secrets(mut self, secrets: impl IntoIterator<Item = String>) -> Self {
        for secret in secrets {
            if !secret.is_empty() {
                self.replacements.push((secret, REDACTED_SECRET));
            }
        }
        self.replacements
            .sort_by(|(a, _), (b, _)| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
        self.replacements.dedup_by(|a, b| a.0 == b.0);
        self
    }

    /// `text` with the private home replaced by `"<instance home>"` and any extra secrets
    /// replaced by `"[redacted]"` in a single longest-first pass.
    pub fn apply(&self, text: &str) -> String {
        if self.replacements.is_empty() || text.is_empty() {
            return text.to_string();
        }
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        'scan: while !rest.is_empty() {
            for (needle, replacement) in &self.replacements {
                if rest.starts_with(needle.as_str()) {
                    out.push_str(replacement);
                    rest = &rest[needle.len()..];
                    continue 'scan;
                }
            }
            let c = rest.chars().next().expect("non-empty");
            out.push(c);
            rest = &rest[c.len_utf8()..];
        }
        out
    }

    /// Diagnostic text (a failure, exit or refusal reason, an error): the private home and extra
    /// secrets replaced, and credential-shaped tokens removed by the single ruleset's diagnostic
    /// profile (goat2-secret-redaction, packages/secret-redaction/rules.json).
    pub fn diagnostic(&self, text: &str) -> String {
        goat2_secret_redaction::redact_diagnostic(&self.apply(text))
    }

    /// Whether `text` names the private home or an extra secret.
    pub fn mentions(&self, text: &str) -> bool {
        self.replacements
            .iter()
            .any(|(n, _)| text.contains(n.as_str()))
    }

    /// The private home's spellings (for the chunk-aware command-output redaction).
    pub fn needles(&self) -> &[String] {
        &self.needles
    }

    /// A serde value (a TurnItem with its commands, paths, prompts and summaries) with the
    /// private home and extra secrets replaced in every string and object key. Untouched unless
    /// it mentions one.
    pub fn value<T: serde::Serialize + serde::de::DeserializeOwned>(&self, value: T) -> T {
        if self.replacements.is_empty() {
            return value;
        }
        let Ok(mut json) = serde_json::to_value(&value) else {
            return value;
        };
        if !self.json_mentions(&json) {
            return value;
        }
        self.redact_json(&mut json);
        match serde_json::from_value(json) {
            Ok(redacted) => redacted,
            Err(_) => {
                // A serde round trip of a value just serialized; tests cover every item kind.
                debug_assert!(false, "redacted value no longer decodes");
                value
            }
        }
    }

    fn json_mentions(&self, json: &serde_json::Value) -> bool {
        match json {
            serde_json::Value::String(s) => self.mentions(s),
            serde_json::Value::Array(a) => a.iter().any(|v| self.json_mentions(v)),
            serde_json::Value::Object(o) => o
                .iter()
                .any(|(k, v)| self.mentions(k) || self.json_mentions(v)),
            _ => false,
        }
    }

    fn redact_json(&self, json: &mut serde_json::Value) {
        match json {
            serde_json::Value::String(s) => *s = self.apply(s),
            serde_json::Value::Array(a) => a.iter_mut().for_each(|v| self.redact_json(v)),
            serde_json::Value::Object(o) => {
                let entries = std::mem::take(o);
                for (k, mut v) in entries {
                    self.redact_json(&mut v);
                    o.insert(self.apply(&k), v);
                }
            }
            _ => {}
        }
    }
}

/// Absolute against the working directory, with `.` folded. A path without `..` keeps its
/// spelling (v1 `path.resolve`; symlinks are not followed, the folder is the same). A `..`
/// follows the filesystem as the Codex CLI does (it canonicalizes CODEX_HOME): the longest
/// existing prefix is canonicalized and only the part that does not exist yet is folded
/// lexically, so `/x/link/../account` with `/x/link -> /y/sub` is `/y/account` (GOAT 1 #3261,
/// where lexical folding read a different account than the person's own `codex`). Unix only:
/// Windows canonical paths take the `\\?\` form, so there `..` stays lexical.
fn absolute(path: &Path) -> PathBuf {
    let joined = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().unwrap_or_default().join(path)
    };
    let components: Vec<Component> = joined.components().collect();
    if cfg!(unix) && components.contains(&Component::ParentDir) {
        for split in (1..=components.len()).rev() {
            let prefix: PathBuf = components[..split].iter().collect();
            if let Ok(real) = std::fs::canonicalize(&prefix) {
                return fold(real, &components[split..]);
            }
        }
    }
    fold(PathBuf::new(), &components)
}

/// Appends `components` to `out`, folding `.` and `..` lexically.
fn fold(mut out: PathBuf, components: &[Component]) -> PathBuf {
    for component in components {
        match component {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}
