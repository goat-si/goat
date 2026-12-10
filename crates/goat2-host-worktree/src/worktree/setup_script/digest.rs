//! Setup script digests: the enforcement switches, SHA-256 of a script and the local files its
//! command names, and the digest errors.

use super::*;

/// File storing SHA-256 approved setup script digests under `<data_dir>`.
pub const APPROVED_SETUP_SCRIPTS_FILE: &str = "approved-setup-scripts.json";
/// Environment variable controlling fail-closed SHA-256 enforcement for worktree setup scripts.
///
/// A new worktree thread's preparation enforces by default: an unapproved or changed setup
/// script is refused with an approval card (Approve & Run / Skip / Cancel). Set to `"0"` or
/// `"false"` to opt out. Surfaces without that card (restore) enforce only when set to `"1"`
/// or `"true"`.
pub const ENFORCE_SETUP_SCRIPT_DIGEST_ENV: &str = "GOAT2_ENFORCE_SETUP_SCRIPT_DIGEST";
/// Environment variable controlling the fail-closed SHA-256 gate for the repository's
/// `post-checkout` hook during `git worktree add`.
///
/// Where the gate applies, a hook that is unapproved or changed since its approval (in
/// `approved-setup-scripts.json`) is refused. A new worktree thread's preparation gates by
/// default (with an approval card); `"0"`/`"false"` opts out. Surfaces without that card
/// (restore, PR checkout, agent worktree handoff) gate only when set to `"1"` or `"true"`;
/// otherwise they run the hook unchecked, approved or not.
pub const ENFORCE_WORKTREE_HOOK_DIGEST_ENV: &str = "GOAT2_ENFORCE_WORKTREE_HOOK_DIGEST";
pub(super) const APPROVED_SETUP_SCRIPTS_VERSION: u32 = 1;

/// Process-wide mutex serializing read-modify-write updates to `approved-setup-scripts.json` so
/// concurrent approvals/revocations never clobber one another.
pub(super) static APPROVAL_STORE_LOCK: Mutex<()> = Mutex::new(());

/// `Some(true)` for `"1"`/`"true"`, `Some(false)` for `"0"`/`"false"`, `None` when unset or
/// anything else (the surface's default applies).
pub(super) fn enforcement_env(name: &str) -> Option<bool> {
    let value = std::env::var(name).ok()?;
    let trimmed = value.trim();
    if trimmed == "1" || trimmed.eq_ignore_ascii_case("true") {
        Some(true)
    } else if trimmed == "0" || trimmed.eq_ignore_ascii_case("false") {
        Some(false)
    } else {
        None
    }
}

/// Whether a new worktree thread's preparation verifies its setup script digest: on by default
/// (the refusal offers the person an approval card), off only with
/// `GOAT2_ENFORCE_SETUP_SCRIPT_DIGEST=0` (or `false`).
pub fn setup_script_digest_enforcement_env_enabled() -> bool {
    enforcement_env(ENFORCE_SETUP_SCRIPT_DIGEST_ENV).unwrap_or(true)
}

/// Whether a surface without an approval card (restore) verifies its setup script digest: only
/// when `GOAT2_ENFORCE_SETUP_SCRIPT_DIGEST` is explicitly `"1"` or `"true"`.
pub fn setup_script_digest_enforcement_env_opted_in() -> bool {
    enforcement_env(ENFORCE_SETUP_SCRIPT_DIGEST_ENV) == Some(true)
}

/// Whether a new worktree thread's preparation refuses an unapproved `post-checkout` hook: on by
/// default (the refusal offers the person an approval card), off only with
/// `GOAT2_ENFORCE_WORKTREE_HOOK_DIGEST=0` (or `false`). Where it gates, an approved hook that
/// changed is refused too.
pub fn worktree_hook_digest_enforcement_env_enabled() -> bool {
    enforcement_env(ENFORCE_WORKTREE_HOOK_DIGEST_ENV).unwrap_or(true)
}

/// Whether a surface without an approval card (restore, PR checkout, agent worktree handoff)
/// refuses an unapproved hook: only when `GOAT2_ENFORCE_WORKTREE_HOOK_DIGEST` is `"1"`/`"true"`,
/// so repositories with standard `post-checkout` hooks (Git LFS, Husky) keep working there.
pub fn worktree_hook_digest_enforcement_env_opted_in() -> bool {
    enforcement_env(ENFORCE_WORKTREE_HOOK_DIGEST_ENV) == Some(true)
}

pub(super) fn format_sha256_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub(super) fn is_valid_sha256_hex(digest: &str) -> bool {
    digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Canonical project-root key used to scope approved setup script digests per project.
pub fn project_root_key(project_root: &Path) -> String {
    let real = std::fs::canonicalize(project_root)
        .unwrap_or_else(|_| crate::worktree::directory::normalize(project_root));
    real.to_string_lossy().into_owned()
}

pub(super) fn update_script_base_hash(hasher: &mut Sha256, script: &ProjectScriptSpec) {
    hasher.update(script.name.as_bytes());
    hasher.update(b"\0");
    hasher.update(script.command.as_bytes());
    hasher.update(b"\0");
    if script.is_async() {
        hasher.update(b"async");
    } else {
        hasher.update(b"sync");
    }
}

/// Deterministic SHA-256 hex digest over canonicalized setup script fields
/// (`name`, `command`, and sync/async execution mode).
pub fn compute_script_sha256(script: &ProjectScriptSpec) -> String {
    let mut hasher = Sha256::new();
    update_script_base_hash(&mut hasher, script);
    format_sha256_hex(&hasher.finalize())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ShellToken {
    Word(String),
    Separator,
    Redirect,
}

pub(super) fn tokenize_shell_command(command: &str) -> Vec<ShellToken> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    let mut chars = command.chars().peekable();

    let flush_word = |buf: &mut String, out: &mut Vec<ShellToken>| {
        if !buf.is_empty() {
            out.push(ShellToken::Word(std::mem::take(buf)));
        }
    };

    while let Some(c) = chars.next() {
        if escaped {
            current.push(c);
            escaped = false;
            continue;
        }
        if in_single {
            if c == '\'' {
                in_single = false;
            } else {
                current.push(c);
            }
            continue;
        }
        if in_double {
            match c {
                '"' => in_double = false,
                '\\' => {
                    if let Some(&next) = chars.peek() {
                        if matches!(next, '"' | '\\' | '$' | '`' | '\n') {
                            chars.next();
                            current.push(next);
                        } else {
                            current.push('\\');
                        }
                    } else {
                        current.push('\\');
                    }
                }
                _ => current.push(c),
            }
            continue;
        }
        match c {
            '\\' => escaped = true,
            '\'' => in_single = true,
            '"' => in_double = true,
            '\n' => {
                flush_word(&mut current, &mut tokens);
                tokens.push(ShellToken::Separator);
            }
            c if c.is_ascii_whitespace() => {
                flush_word(&mut current, &mut tokens);
            }
            ';' => {
                flush_word(&mut current, &mut tokens);
                tokens.push(ShellToken::Separator);
            }
            '|' => {
                flush_word(&mut current, &mut tokens);
                if chars.peek() == Some(&'|') {
                    chars.next();
                }
                tokens.push(ShellToken::Separator);
            }
            '&' => {
                flush_word(&mut current, &mut tokens);
                if chars.peek() == Some(&'&') {
                    chars.next();
                    tokens.push(ShellToken::Separator);
                } else if chars.peek() == Some(&'>') {
                    chars.next();
                    if chars.peek() == Some(&'>') {
                        chars.next();
                    }
                    tokens.push(ShellToken::Redirect);
                } else {
                    tokens.push(ShellToken::Separator);
                }
            }
            '>' | '<' => {
                let is_fd_prefix =
                    !current.is_empty() && current.bytes().all(|b| b.is_ascii_digit());
                if is_fd_prefix {
                    current.clear();
                } else {
                    flush_word(&mut current, &mut tokens);
                }
                if chars.peek() == Some(&c) || (c == '>' && chars.peek() == Some(&'&')) {
                    chars.next();
                }
                tokens.push(ShellToken::Redirect);
            }
            _ => current.push(c),
        }
    }
    flush_word(&mut current, &mut tokens);
    tokens
}

pub(super) fn is_env_assignment(word: &str) -> bool {
    let Some((name, _)) = word.split_once('=') else {
        return false;
    };
    !name.is_empty()
        && name.bytes().enumerate().all(|(i, b)| {
            if i == 0 {
                b.is_ascii_alphabetic() || b == b'_'
            } else {
                b.is_ascii_alphanumeric() || b == b'_'
            }
        })
}

pub(super) fn is_script_interpreter(word: &str) -> bool {
    let base = Path::new(word)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(word);
    matches!(
        base,
        "sh" | "bash"
            | "zsh"
            | "dash"
            | "ksh"
            | "fish"
            | "node"
            | "bun"
            | "deno"
            | "tsx"
            | "ts-node"
            | "python"
            | "python3"
            | "ruby"
            | "perl"
            | "php"
            | "pwsh"
            | "source"
            | "."
    )
}

pub(super) fn is_relative_file_candidate(word: &str) -> bool {
    if word.is_empty() || word.starts_with('-') || word.starts_with('/') || word.contains("://") {
        return false;
    }
    // Reject Windows drive-letter absolute paths or NUL bytes.
    if word.contains('\0')
        || (word.len() >= 2
            && word.as_bytes()[0].is_ascii_alphabetic()
            && word.as_bytes()[1] == b':')
    {
        return false;
    }
    true
}

pub(super) fn extract_referenced_script_candidates(command: &str) -> Vec<String> {
    let tokens = tokenize_shell_command(command);
    let mut candidates = Vec::new();
    let mut segment: Vec<(String, bool)> = Vec::new();
    let mut skip_redirect_target = false;

    let mut flush_segment = |seg: &mut Vec<(String, bool)>| {
        if seg.is_empty() {
            return;
        }
        let words: Vec<&str> = seg
            .iter()
            .filter_map(|(w, is_redir)| (!is_redir).then_some(w.as_str()))
            .collect();
        let mut idx = 0;
        while idx < words.len() && is_env_assignment(words[idx]) {
            idx += 1;
        }
        // Unwrap leading `env` / `exec` wrappers.
        while idx < words.len() {
            let base = Path::new(words[idx])
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or(words[idx]);
            if base == "env" {
                idx += 1;
                while idx < words.len() {
                    let w = words[idx];
                    if is_env_assignment(w) {
                        idx += 1;
                    } else if matches!(w, "-u" | "--unset" | "-C" | "--chdir" | "-S") {
                        idx += 2;
                    } else if w.starts_with('-') {
                        idx += 1;
                    } else {
                        break;
                    }
                }
            } else if base == "exec" {
                idx += 1;
            } else {
                break;
            }
        }
        if idx < words.len() {
            let cmd = words[idx];
            if is_relative_file_candidate(cmd) && (cmd.contains('/') || cmd.contains('\\')) {
                candidates.push(cmd.to_owned());
            } else if is_script_interpreter(cmd) {
                let mut arg_idx = idx + 1;
                while arg_idx < words.len() {
                    let w = words[arg_idx];
                    if matches!(w, "-c" | "-e" | "--eval" | "-m" | "--print" | "-p") {
                        // Inline code / module invocation: do not treat the inline argument as a file.
                        break;
                    }
                    if w == "--" {
                        arg_idx += 1;
                        if let Some(&script_arg) = words.get(arg_idx)
                            && is_relative_file_candidate(script_arg)
                        {
                            candidates.push(script_arg.to_owned());
                        }
                        break;
                    }
                    if w.starts_with('-') {
                        arg_idx += 1;
                        continue;
                    }
                    if is_relative_file_candidate(w) {
                        candidates.push(w.to_owned());
                    }
                    break;
                }
            }
        }
        // Also capture any explicit relative `./...` or `../...` path token (non-redirection).
        for &w in &words {
            if (w.starts_with("./") || w.starts_with("../")) && is_relative_file_candidate(w) {
                candidates.push(w.to_owned());
            }
        }
        seg.clear();
    };

    for tok in tokens {
        match tok {
            ShellToken::Separator => {
                skip_redirect_target = false;
                flush_segment(&mut segment);
            }
            ShellToken::Redirect => {
                skip_redirect_target = true;
            }
            ShellToken::Word(word) => {
                segment.push((word, skip_redirect_target));
                skip_redirect_target = false;
            }
        }
    }
    flush_segment(&mut segment);
    candidates
}

/// Deterministic SHA-256 hex digest over setup script metadata AND the exact file bytes of any
/// local relative script files referenced inside `worktree`.
///
/// Rejects symlinks or relative paths that escape `worktree` fail-closed.
pub fn compute_script_sha256_in_worktree(
    script: &ProjectScriptSpec,
    worktree: &Path,
) -> Result<String, ScriptDigestError> {
    let real_worktree =
        std::fs::canonicalize(worktree).map_err(|err| ScriptDigestError::StoreUnreadable {
            detail: format!("could not resolve worktree {}: {err}", worktree.display()),
        })?;

    let mut referenced_files: BTreeMap<String, PathBuf> = BTreeMap::new();
    for raw_rel in extract_referenced_script_candidates(&script.command) {
        let rel = Path::new(&raw_rel);
        let joined = worktree.join(rel);
        let has_parent_dir = rel.components().any(|c| matches!(c, Component::ParentDir));

        match std::fs::symlink_metadata(&joined) {
            Ok(_) => {
                let real_target = std::fs::canonicalize(&joined).map_err(|err| {
                    ScriptDigestError::StoreUnreadable {
                        detail: format!(
                            "could not resolve referenced script \"{raw_rel}\" in {}: {err}",
                            worktree.display()
                        ),
                    }
                })?;
                if !real_target.starts_with(&real_worktree) {
                    return Err(ScriptDigestError::StoreUnreadable {
                        detail: format!(
                            "referenced script \"{raw_rel}\" escapes worktree {}",
                            worktree.display()
                        ),
                    });
                }
                if real_target.is_file() {
                    let key = real_target
                        .strip_prefix(&real_worktree)
                        .unwrap_or(&real_target)
                        .to_string_lossy()
                        .replace('\\', "/");
                    referenced_files.insert(key, real_target);
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                if has_parent_dir {
                    let normalized =
                        crate::worktree::directory::normalize(&real_worktree.join(rel));
                    if !normalized.starts_with(&real_worktree) {
                        return Err(ScriptDigestError::StoreUnreadable {
                            detail: format!(
                                "referenced script \"{raw_rel}\" escapes worktree {}",
                                worktree.display()
                            ),
                        });
                    }
                }
            }
            Err(err) => {
                return Err(ScriptDigestError::StoreUnreadable {
                    detail: format!(
                        "could not inspect referenced script \"{raw_rel}\" in {}: {err}",
                        worktree.display()
                    ),
                });
            }
        }
    }

    let mut hasher = Sha256::new();
    update_script_base_hash(&mut hasher, script);
    for (rel_key, file_path) in referenced_files {
        let bytes =
            std::fs::read(&file_path).map_err(|err| ScriptDigestError::StoreUnreadable {
                detail: format!(
                    "could not read referenced script \"{rel_key}\" ({}): {err}",
                    file_path.display()
                ),
            })?;
        hasher.update(b"\0file:");
        hasher.update(rel_key.as_bytes());
        hasher.update(b"\0");
        hasher.update((bytes.len() as u64).to_le_bytes());
        hasher.update(&bytes);
    }
    Ok(format_sha256_hex(&hasher.finalize()))
}

/// Computes the lowercase hex SHA-256 digest of a hook or script file on disk.
pub fn compute_file_sha256(path: &Path) -> std::io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 8192];
    loop {
        let read = file.read(&mut buf)?;
        if read == 0 {
            break;
        }
        hasher.update(&buf[..read]);
    }
    Ok(format_sha256_hex(&hasher.finalize()))
}

/// Fail-closed errors from setup script and hook SHA-256 verification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScriptDigestError {
    Unapproved {
        script_name: String,
        digest: String,
    },
    DigestMismatch {
        script_name: String,
        expected: String,
        actual: String,
    },
    StoreUnreadable {
        detail: String,
    },
}

impl std::fmt::Display for ScriptDigestError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unapproved {
                script_name,
                digest,
            } => write!(
                f,
                "setup script \"{script_name}\" (sha256:{digest}) is not approved for execution (review it and choose Approve & Run, or save the project's scripts in Project Settings to approve this digest)"
            ),
            Self::DigestMismatch {
                script_name,
                expected,
                actual,
            } => write!(
                f,
                "setup script \"{script_name}\" SHA-256 mismatch (expected {expected}, got {actual}; review the change and choose Approve & Run, or re-save the project's scripts in Project Settings to approve the updated digest)"
            ),
            Self::StoreUnreadable { .. } => write!(
                f,
                "setup script digest verification failed; check the setup script, its referenced files, and the setup script approval store"
            ),
        }
    }
}

impl std::error::Error for ScriptDigestError {}
