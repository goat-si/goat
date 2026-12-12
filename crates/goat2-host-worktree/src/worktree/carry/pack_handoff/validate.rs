//! Checks on the carried commits, run on the source before packing and again on the destination
//! before anything is checked out (the destination trusts nothing in the pack): every path a
//! carried commit adds or changes against [`SensitivePathPolicy`], and every symlink of the trees
//! that get checked out against escaping the worktree.

use std::collections::HashMap;
use std::path::Path;

use super::{HandoffError, HandoffRefusal, MAX_HANDOFF_COMMITS, invalid, run_git};
use crate::worktree::carry::materialize::parse_diff;
use crate::worktree::git::{Git, GitOptions};

/// Symlinks followed through one another before a target counts as escaping (Linux's limit).
const MAX_LINK_HOPS: usize = 40;
const MAX_LINK_TARGET_BYTES: usize = 4096;
const MAX_SYMLINKS: usize = 20_000;

const SECRET_DIRS: &[&str] = &[
    ".ssh",
    ".gnupg",
    ".aws",
    ".kube",
    ".docker",
    ".azure",
    ".password-store",
    ".1password",
    "keychains",
    "keyrings",
    "wallet",
    ".git",
    "git~1",
    ".vault-token",
];
const SECRET_CONFIG_DIRS: &[&str] = &[
    "gh", "gcloud", "git", "op", "stripe", "hub", "netlify", "vercel", "sops", "age",
];
const SECRET_FILES: &[&str] = &[".netrc", "_netrc", ".git-credentials", ".npmrc", ".pypirc"];
const SECRET_PREFIXES: &[&str] = &["id_rsa", "id_dsa", "id_ecdsa", "id_ed25519", "id_xmss"];
const SECRET_EXTENSIONS: &[&str] = &[
    "pem",
    "key",
    "p12",
    "pfx",
    "jks",
    "keystore",
    "kdbx",
    "ppk",
    "keychain",
    "keychain-db",
    "agekey",
];
const ENV_TEMPLATES: &[&str] = &[".env.example", ".env.sample", ".env.template"];
const CREDENTIAL_SUFFIXES: &[&[&str]] = &[
    &[".codex", "auth.json"],
    &[".claude", ".credentials.json"],
    &[".gemini", "oauth_creds.json"],
    &[".local", "share", "opencode", "auth.json"],
];

/// Repository paths a handoff refuses to move to another machine: credential and key stores,
/// private keys and certificates, token files, and `.env` / `.env.*` files other than the
/// example, sample and template ones. It applies the host's file access denylist (the strict
/// purpose of `goat2-host-assets` `files/policy.rs`) to repository-relative paths, segment by
/// segment, after NTFS stream suffixes and trailing dots or spaces are stripped and case folded.
#[derive(Debug, Clone, Default)]
pub struct SensitivePathPolicy {
    _strict: (),
}

impl SensitivePathPolicy {
    pub fn blocks(&self, path: &str) -> bool {
        let parts: Vec<String> = path
            .split(['/', '\\'])
            .filter(|s| !s.is_empty())
            .map(normalize_segment)
            .collect();
        let credential = CREDENTIAL_SUFFIXES.iter().any(|suffix| {
            parts.len() >= suffix.len()
                && parts[parts.len() - suffix.len()..]
                    .iter()
                    .map(String::as_str)
                    .eq(suffix.iter().copied())
        }) || parts.windows(3).any(|w| {
            w[0] == ".gemini"
                && w[1].starts_with("antigravity")
                && matches!(
                    w[2].as_str(),
                    "antigravity-oauth-token" | "jetski-standalone-oauth-token"
                )
        });
        credential
            || parts.iter().enumerate().any(|(i, seg)| {
                SECRET_DIRS.contains(&seg.as_str())
                    || (seg == ".config"
                        && parts
                            .get(i + 1)
                            .is_some_and(|next| SECRET_CONFIG_DIRS.contains(&next.as_str())))
                    || SECRET_FILES.contains(&seg.as_str())
                    || SECRET_PREFIXES.iter().any(|p| seg.starts_with(p))
                    || Path::new(seg)
                        .extension()
                        .and_then(|e| e.to_str())
                        .is_some_and(|e| SECRET_EXTENSIONS.contains(&e))
                    || ((seg == ".env" || seg.starts_with(".env."))
                        && !ENV_TEMPLATES.contains(&seg.as_str()))
            })
    }
}

/// One path segment as Windows and macOS file systems may see it: no NTFS `:stream` suffix, no
/// trailing dots or spaces, lower case.
fn normalize_segment(raw: &str) -> String {
    let without_stream = raw.split(':').next().unwrap_or("");
    without_stream.trim_end_matches(['.', ' ']).to_lowercase()
}

/// Every path a commit in `snapshot`'s history since `prerequisites` adds or changes (against
/// each of its parents, so merges and history that later deletes a file count too) is allowed by
/// `policy`; gitlinks are refused. The range holds at most [`MAX_HANDOFF_COMMITS`] commits.
pub(super) async fn check_range(
    git: &Git,
    cwd: &Path,
    snapshot: &str,
    prerequisites: &[String],
    policy: &SensitivePathPolicy,
) -> Result<(), HandoffError> {
    let max = format!("--max-count={}", MAX_HANDOFF_COMMITS + 1);
    let mut args = vec!["rev-list", max.as_str(), snapshot, "--not"];
    args.extend(prerequisites.iter().map(String::as_str));
    let commits = run_git(git, cwd, &args, GitOptions::default())
        .await?
        .stdout;
    let count = commits.lines().count();
    if count > MAX_HANDOFF_COMMITS {
        return Err(HandoffError::new(
            HandoffRefusal::PackTooLarge,
            format!(
                "A handoff carries at most {MAX_HANDOFF_COMMITS} commits; push the history first."
            ),
        ));
    }
    if count == 0 {
        return Err(invalid("The handoff carries no commit."));
    }
    let diff = run_git(
        git,
        cwd,
        &[
            "diff-tree",
            "--stdin",
            "--no-commit-id",
            "-r",
            "-z",
            "-m",
            "--root",
            "--no-renames",
            "--no-ext-diff",
            "--no-abbrev",
        ],
        GitOptions {
            stdin: Some(commits),
            raw_stdout: true,
            ..Default::default()
        },
    )
    .await?;
    for entry in parse_diff(cwd, &diff.stdout_bytes)? {
        if entry.mode != "000000" && policy.blocks(&entry.path) {
            return Err(HandoffError::new(
                HandoffRefusal::SensitivePathBlocked,
                format!(
                    "{} looks like a credential or secret file; it does not leave this machine.",
                    entry.path
                ),
            ));
        }
    }
    Ok(())
}

/// No symlink in the trees of `commits` resolves outside the worktree or into a `.git` folder,
/// following links through other links of the same tree the way the file system would.
pub(super) async fn check_symlinks(
    git: &Git,
    cwd: &Path,
    commits: &[&str],
) -> Result<(), HandoffError> {
    for commit in commits {
        let listing = run_git(
            git,
            cwd,
            &["ls-tree", "-r", "-z", "--full-tree", commit],
            GitOptions {
                raw_stdout: true,
                ..Default::default()
            },
        )
        .await?;
        let mut links: Vec<(String, String)> = Vec::new();
        for record in listing
            .stdout_bytes
            .split(|b| *b == 0)
            .filter(|r| !r.is_empty())
        {
            let record = std::str::from_utf8(record)
                .map_err(|_| invalid("Non-UTF-8 path in a carried tree."))?;
            let (meta, path) = record
                .split_once('\t')
                .ok_or_else(|| invalid("Invalid tree entry."))?;
            if let Some(oid) = meta.strip_prefix("120000 blob ") {
                links.push((path.to_owned(), oid.to_owned()));
            }
        }
        if links.is_empty() {
            continue;
        }
        if links.len() > MAX_SYMLINKS {
            return Err(invalid("A carried tree holds too many symlinks."));
        }
        let targets = read_blobs(git, cwd, &links).await?;
        let map: HashMap<&str, &[u8]> = links
            .iter()
            .map(|(path, _)| path.as_str())
            .zip(targets.iter().map(Vec::as_slice))
            .collect();
        for (path, _) in &links {
            if escapes(&map, path) {
                return Err(HandoffError::new(
                    HandoffRefusal::SymlinkEscape,
                    format!("Symlink {path} points outside the worktree."),
                ));
            }
        }
    }
    Ok(())
}

/// The contents of each listed blob, in order, through one `cat-file --batch`.
async fn read_blobs(
    git: &Git,
    cwd: &Path,
    links: &[(String, String)],
) -> Result<Vec<Vec<u8>>, HandoffError> {
    let stdin: String = links.iter().map(|(_, oid)| format!("{oid}\n")).collect();
    let out = run_git(
        git,
        cwd,
        &["cat-file", "--batch"],
        GitOptions {
            stdin: Some(stdin),
            raw_stdout: true,
            ..Default::default()
        },
    )
    .await?;
    let mut rest = out.stdout_bytes.as_slice();
    let mut blobs = Vec::with_capacity(links.len());
    for (path, oid) in links {
        let bad = || invalid(format!("Cannot read the target of symlink {path}."));
        let end = rest.iter().position(|b| *b == b'\n').ok_or_else(bad)?;
        let header = std::str::from_utf8(&rest[..end]).map_err(|_| bad())?;
        let mut fields = header.split(' ');
        let (Some(got), Some("blob"), Some(size), None) =
            (fields.next(), fields.next(), fields.next(), fields.next())
        else {
            return Err(bad());
        };
        let size: usize = size.parse().map_err(|_| bad())?;
        if got != oid || size > MAX_LINK_TARGET_BYTES || rest.len() < end + 1 + size + 1 {
            return Err(bad());
        }
        blobs.push(rest[end + 1..end + 1 + size].to_vec());
        rest = &rest[end + 1 + size + 1..];
    }
    Ok(blobs)
}

/// Whether the symlink at `link` resolves (lexically, through the tree's other symlinks) to a
/// place outside the root or into a `.git` folder. Absolute, drive-relative and malformed
/// targets, and chains longer than [`MAX_LINK_HOPS`], count as escaping.
fn escapes(links: &HashMap<&str, &[u8]>, link: &str) -> bool {
    let mut dir: Vec<String> = link.split('/').map(str::to_owned).collect();
    dir.pop();
    let mut hops = 0usize;
    resolve(links, dir, link, &mut hops).is_none()
}

#[cfg(test)]
pub(super) fn escapes_for_test(links: &HashMap<&str, &[u8]>, link: &str) -> bool {
    escapes(links, link)
}

fn resolve(
    links: &HashMap<&str, &[u8]>,
    mut at: Vec<String>,
    link: &str,
    hops: &mut usize,
) -> Option<Vec<String>> {
    *hops += 1;
    if *hops > MAX_LINK_HOPS {
        return None;
    }
    let target = std::str::from_utf8(links.get(link)?).ok()?;
    let bytes = target.as_bytes();
    if target.is_empty()
        || target.contains('\0')
        || bytes[0] == b'/'
        || bytes[0] == b'\\'
        || (bytes.len() >= 2 && bytes[1] == b':')
    {
        return None;
    }
    for part in target.split(['/', '\\']) {
        match part {
            "" | "." => {}
            ".." => {
                at.pop()?;
            }
            name => {
                if normalize_segment(name) == ".git" || normalize_segment(name) == "git~1" {
                    return None;
                }
                at.push(name.to_owned());
                let joined = at.join("/");
                if links.contains_key(joined.as_str()) {
                    at.pop();
                    at = resolve(links, at, &joined, hops)?;
                }
            }
        }
    }
    Some(at)
}
