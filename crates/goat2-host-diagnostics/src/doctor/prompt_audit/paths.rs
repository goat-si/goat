//! Local relative path extraction and root-confined regular-file helpers for prompt auditing.

use std::collections::BTreeSet;
use std::path::{Component, Path};

/// Instruction files larger than this are skipped by content scanning to keep audits bounded.
const MAX_SCAN_BYTES: u64 = 2 * 1024 * 1024;

const FILE_EXTENSIONS: &[&str] = &[
    "sh",
    "bash",
    "zsh",
    "fish",
    "ps1",
    "bat",
    "cmd",
    "md",
    "mdx",
    "txt",
    "rst",
    "rs",
    "ts",
    "tsx",
    "js",
    "jsx",
    "mjs",
    "cjs",
    "py",
    "rb",
    "go",
    "java",
    "kt",
    "kts",
    "swift",
    "c",
    "cc",
    "cpp",
    "h",
    "hpp",
    "json",
    "jsonc",
    "toml",
    "yaml",
    "yml",
    "xml",
    "html",
    "css",
    "scss",
    "sql",
    "lock",
    "cfg",
    "conf",
    "ini",
    "proto",
    "graphql",
    "mk",
    "gradle",
    "plist",
    "dockerfile",
];

const WORKSPACE_PREFIXES: &[&str] = &[
    "scripts/",
    "docs/",
    "crates/",
    "apps/",
    "packages/",
    "src/",
    "tests/",
    "bin/",
    "tools/",
    "config/",
    ".github/",
    ".agents/",
    ".claude/",
    ".codex/",
];

const EXTENSIONLESS_NAMES: &[&str] = &[
    "Makefile",
    "Dockerfile",
    "Justfile",
    "Procfile",
    "LICENSE",
    "README",
];

const DOMAIN_TLDS: &[&str] = &[
    "com", "org", "net", "io", "dev", "ai", "co", "app", "edu", "gov", "gg", "me", "xyz",
];

const IGNORED_PATH_ROOTS: &[&str] = &["target/", "node_modules/", ".git/"];

/// Checks that `path` is a regular file strictly inside `root` with no symlink components between
/// `root` and `path` (prevents symlinked `.claude/` parents from reading or writing outside root).
pub fn is_confined_regular_file(root: &Path, path: &Path) -> bool {
    let Ok(canon_root) = root.canonicalize() else {
        return false;
    };
    let rel = match path.strip_prefix(root) {
        Ok(rel) => rel,
        Err(_) => match path.strip_prefix(&canon_root) {
            Ok(rel) => rel,
            Err(_) => return false,
        },
    };
    let mut cur = canon_root.clone();
    let mut components = rel.components().peekable();
    if components.peek().is_none() {
        return false;
    }
    while let Some(comp) = components.next() {
        let Component::Normal(part) = comp else {
            return false;
        };
        cur.push(part);
        let Ok(meta) = std::fs::symlink_metadata(&cur) else {
            return false;
        };
        let ft = meta.file_type();
        if ft.is_symlink() {
            return false;
        }
        if components.peek().is_none() {
            if !ft.is_file() {
                return false;
            }
        } else if !ft.is_dir() {
            return false;
        }
    }
    path.canonicalize()
        .is_ok_and(|canon| canon.starts_with(&canon_root))
}

/// Reads a bounded, root-confined regular UTF-8 file and returns `(content, blake3_hex)`.
pub(crate) fn read_confined_regular_text(root: &Path, path: &Path) -> Option<(String, String)> {
    if !is_confined_regular_file(root, path) {
        return None;
    }
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !meta.file_type().is_file() || meta.len() > MAX_SCAN_BYTES {
        return None;
    }
    let text = std::fs::read_to_string(path).ok()?;
    let hash = blake3::hash(text.as_bytes()).to_hex().to_string();
    Some((text, hash))
}

pub(crate) fn path_exists_in_workspace(
    rel: &str,
    file_dir: &Path,
    cwd: &Path,
    project_root: Option<&Path>,
) -> bool {
    let rel_path = Path::new(rel);
    if file_dir.join(rel_path).exists() || cwd.join(rel_path).exists() {
        return true;
    }
    project_root.is_some_and(|root| root.join(rel_path).exists())
}

pub(crate) fn extract_path_candidates(line: &str) -> Vec<String> {
    let mut raw_tokens = Vec::new();
    let mut outside_code = String::with_capacity(line.len());

    let mut rest = line;
    while let Some(start) = rest.find('`') {
        outside_code.push_str(&rest[..start]);
        outside_code.push(' ');
        let after = &rest[start + 1..];
        let Some(end) = after.find('`') else {
            outside_code.push_str(after);
            rest = "";
            break;
        };
        let span = &after[..end];
        for token in span.split_whitespace() {
            raw_tokens.push(token.to_owned());
        }
        rest = &after[end + 1..];
    }
    outside_code.push_str(rest);

    let mut plain = String::with_capacity(outside_code.len());
    let mut cursor = outside_code.as_str();
    while let Some(mid) = cursor.find("](") {
        plain.push_str(&cursor[..mid]);
        plain.push(' ');
        let after = &cursor[mid + 2..];
        let Some(close) = after.find(')') else {
            plain.push_str(after);
            cursor = "";
            break;
        };
        let target = after[..close].trim().trim_matches(|c| c == '<' || c == '>');
        if let Some(first) = target.split_whitespace().next() {
            raw_tokens.push(first.to_owned());
        }
        cursor = &after[close + 1..];
    }
    plain.push_str(cursor);

    for token in plain.split_whitespace() {
        raw_tokens.push(token.to_owned());
    }

    let mut unique = BTreeSet::new();
    let mut ordered = Vec::new();
    for raw in raw_tokens {
        if let Some(candidate) = normalize_local_path_candidate(&raw)
            && unique.insert(candidate.clone())
        {
            ordered.push(candidate);
        }
    }
    ordered
}

fn normalize_local_path_candidate(raw: &str) -> Option<String> {
    let stripped = raw.trim_matches(|c: char| {
        matches!(
            c,
            '(' | ')' | '[' | ']' | '{' | '}' | ',' | ';' | '"' | '\'' | '`'
        )
    });
    let stripped = stripped.trim_end_matches(['.', ':']);
    if stripped.is_empty() {
        return None;
    }

    let lower = stripped.to_ascii_lowercase();
    if lower.contains("://")
        || lower.starts_with("http:")
        || lower.starts_with("https:")
        || lower.starts_with("mailto:")
        || lower.starts_with("www.")
        || stripped.starts_with('-')
        || stripped.starts_with('/')
        || stripped.starts_with('\\')
        || stripped.starts_with('~')
        || stripped.contains('@')
    {
        return None;
    }

    let no_anchor = stripped.split('#').next().unwrap_or(stripped);
    let no_line = strip_line_col_suffix(no_anchor);
    if no_line.is_empty() {
        return None;
    }

    if no_line.contains("...")
        || no_line.contains(':')
        || no_line.chars().any(|c| {
            matches!(
                c,
                '<' | '>' | '{' | '}' | '$' | '*' | '?' | '[' | ']' | '|' | '~' | '%' | '\\'
            )
        })
    {
        return None;
    }

    let explicit_dot_slash = no_line.starts_with("./");
    let rel = no_line.strip_prefix("./").unwrap_or(no_line);
    if rel.is_empty()
        || (!explicit_dot_slash && !rel.contains('/'))
        || rel.contains("//")
        || rel.ends_with('/')
        || !rel
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '/'))
    {
        return None;
    }

    if Path::new(rel).components().any(|c| {
        matches!(
            c,
            Component::ParentDir | Component::RootDir | Component::Prefix(_)
        )
    }) {
        return None;
    }
    if IGNORED_PATH_ROOTS.iter().any(|root| rel.starts_with(root)) {
        return None;
    }

    let first_seg = rel.split('/').next().unwrap_or_default();
    if looks_like_domain(first_seg) {
        return None;
    }

    let file_name = rel.rsplit('/').next().unwrap_or_default();
    if file_name.is_empty() || file_name == "." || file_name == ".." {
        return None;
    }

    let has_known_ext = has_recognized_extension(file_name);
    let is_known_workspace_file = WORKSPACE_PREFIXES.iter().any(|p| rel.starts_with(p))
        && (has_known_ext || EXTENSIONLESS_NAMES.contains(&file_name));

    if explicit_dot_slash || has_known_ext || is_known_workspace_file {
        Some(rel.to_owned())
    } else {
        None
    }
}

fn strip_line_col_suffix(s: &str) -> &str {
    let mut cur = s;
    for _ in 0..2 {
        let Some((prefix, tail)) = cur.rsplit_once(':') else {
            break;
        };
        if !tail.is_empty() && tail.chars().all(|c| c.is_ascii_digit()) {
            cur = prefix;
        } else {
            break;
        }
    }
    cur
}

fn looks_like_domain(seg: &str) -> bool {
    if seg.eq_ignore_ascii_case("localhost") {
        return true;
    }
    let Some((_, tld)) = seg.rsplit_once('.') else {
        return false;
    };
    DOMAIN_TLDS
        .iter()
        .any(|known| tld.eq_ignore_ascii_case(known))
}

fn has_recognized_extension(file_name: &str) -> bool {
    let Some((stem, ext)) = file_name.rsplit_once('.') else {
        return false;
    };
    if stem.is_empty() || !ext.starts_with(|c: char| c.is_ascii_alphabetic()) {
        return false;
    }
    FILE_EXTENSIONS
        .iter()
        .any(|known| ext.eq_ignore_ascii_case(known))
}
