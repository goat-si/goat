//! Checks on the carried commits, run on the source before packing and again on the destination
//! before anything is checked out (the destination trusts nothing in the pack): every path a
//! carried commit adds or changes against [`SensitivePathPolicy`], every symlink of the trees that
//! get checked out and of the carried commits against escaping the worktree, and (on the source)
//! every carried path against filter drivers the user's git would have run on it.

use std::collections::HashSet;
use std::path::Path;

use super::{HandoffError, HandoffRefusal, MAX_HANDOFF_COMMITS, invalid, run_git};
use crate::worktree::carry::materialize::parse_diff;
use crate::worktree::git::{Git, GitOptions};

const MAX_LINK_TARGET_BYTES: usize = 4096;
const MAX_SYMLINKS: usize = 20_000;
/// A folded path segment that may name the same file as other segments on some file system
/// (non-ASCII, which case folding and Unicode normalization can merge, or an 8.3 short name).
const ALIAS: &str = "\u{0}alias";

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
/// segment, case folded, with and without an NTFS stream suffix and trailing dots or spaces.
#[derive(Debug, Clone, Default)]
pub struct SensitivePathPolicy {
    _strict: (),
}

impl SensitivePathPolicy {
    pub fn blocks(&self, path: &str) -> bool {
        let raw: Vec<&str> = path.split(['/', '\\']).filter(|s| !s.is_empty()).collect();
        // A name with a `:` is a stream of another file on NTFS: check both readings.
        let stripped: Vec<String> = raw.iter().map(|s| normalize_segment(s)).collect();
        let whole: Vec<String> = raw
            .iter()
            .map(|s| s.trim_end_matches(['.', ' ']).to_lowercase())
            .collect();
        Self::blocks_parts(&stripped) || Self::blocks_parts(&whole)
    }

    fn blocks_parts(parts: &[String]) -> bool {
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
                    "antigravity-oauth-token"
                        | "antigravity-oauth-token-unified"
                        | "jetski-standalone-oauth-token"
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

/// [`normalize_segment`], with every segment another name could alias on a case-insensitive,
/// normalization-insensitive or 8.3 file system, or that holds a `\` (a separator on Windows,
/// an ordinary character elsewhere), replaced by [`ALIAS`].
fn fold(raw: &str) -> String {
    let segment = normalize_segment(raw);
    let short_name = segment
        .split_once('~')
        .is_some_and(|(_, rest)| rest.starts_with(|c: char| c.is_ascii_digit()));
    if !segment.is_ascii() || short_name || raw.contains('\\') {
        ALIAS.to_owned()
    } else {
        segment
    }
}

/// The symlinks a carried range touches: those its commits add or change, as (path, blob), and
/// the paths of every symlink on either side of a change (one deleted on the way counts too).
pub(super) struct RangeLinks {
    pub(super) changed: Vec<(String, String)>,
    pub(super) names: Vec<String>,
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
) -> Result<RangeLinks, HandoffError> {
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
    let mut links = RangeLinks {
        changed: Vec::new(),
        names: Vec::new(),
    };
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
        if (entry.mode == "120000" || entry.old_mode == "120000")
            && !links.names.contains(&entry.path)
        {
            links.names.push(entry.path.clone());
        }
        if entry.mode == "120000"
            && !links
                .changed
                .contains(&(entry.path.clone(), entry.oid.clone()))
        {
            links.changed.push((entry.path, entry.oid));
        }
    }
    Ok(links)
}

/// No symlink of the trees of `trees`, nor any the carried range adds or changes, leaves the
/// worktree or reaches a `.git` folder. Targets are resolved lexically from the link's folder and
/// may not pass through another symlink of those trees or of the range (matched with case and
/// NTFS folding, any possibly aliased name counting as a match), so the result does not depend on
/// how the destination's file system compares names or which carried commit is checked out.
pub(super) async fn check_symlinks(
    git: &Git,
    cwd: &Path,
    trees: &[&str],
    range: &RangeLinks,
) -> Result<(), HandoffError> {
    let mut links: Vec<(String, String)> = range.changed.clone();
    for tree in trees {
        let listing = run_git(
            git,
            cwd,
            &["ls-tree", "-r", "-z", "--full-tree", tree],
            GitOptions {
                raw_stdout: true,
                ..Default::default()
            },
        )
        .await?;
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
                let link = (path.to_owned(), oid.to_owned());
                if !links.contains(&link) {
                    links.push(link);
                }
            }
        }
    }
    if links.is_empty() {
        return Ok(());
    }
    if links.len() > MAX_SYMLINKS {
        return Err(invalid("The carried trees hold too many symlinks."));
    }
    let targets = read_blobs(git, cwd, &links).await?;
    let link_paths = LinkPaths::new(
        links
            .iter()
            .map(|(path, _)| path.as_str())
            .chain(range.names.iter().map(String::as_str)),
    );
    for ((path, _), target) in links.iter().zip(&targets) {
        if escapes(&link_paths, path, target) {
            return Err(HandoffError::new(
                HandoffRefusal::SymlinkEscape,
                format!("Symlink {path} points outside the worktree or through another symlink."),
            ));
        }
    }
    Ok(())
}

/// The folded paths of every symlink: exact ones in a set, and those with an aliased segment
/// apart (they match any segment there).
pub(super) struct LinkPaths {
    exact: HashSet<Vec<String>>,
    aliased: Vec<Vec<String>>,
}

impl LinkPaths {
    pub(super) fn new<'a>(paths: impl IntoIterator<Item = &'a str>) -> Self {
        let mut exact = HashSet::new();
        let mut aliased = Vec::new();
        for path in paths {
            let folded: Vec<String> = path.split('/').map(fold).collect();
            if folded.iter().any(|s| s == ALIAS) {
                aliased.push(folded);
            } else {
                exact.insert(folded);
            }
        }
        Self { exact, aliased }
    }

    fn contains(&self, at: &[String]) -> bool {
        self.exact.contains(at)
            || self.aliased.iter().any(|link| {
                link.len() == at.len()
                    && link
                        .iter()
                        .zip(at)
                        .all(|(l, a)| l == ALIAS || a == ALIAS || l == a)
            })
            || (at.iter().any(|a| a == ALIAS)
                && self.exact.iter().any(|link| {
                    link.len() == at.len() && link.iter().zip(at).all(|(l, a)| a == ALIAS || l == a)
                }))
    }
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

/// Whether the symlink at `link` with `target` escapes: an absolute, drive or UNC target, a
/// malformed one, one holding a `\` (a separator only on Windows), `..` above the root, a `.git`,
/// possibly aliased or dots-and-spaces segment, or a segment that is another symlink with more
/// of the target after it.
pub(super) fn escapes(links: &LinkPaths, link: &str, target: &[u8]) -> bool {
    let Ok(target) = std::str::from_utf8(target) else {
        return true;
    };
    let bytes = target.as_bytes();
    if target.is_empty()
        || target.contains('\0')
        || target.contains('\\')
        || bytes[0] == b'/'
        || (bytes.len() >= 2 && bytes[1] == b':')
    {
        return true;
    }
    let mut at: Vec<String> = link.split('/').map(fold).collect();
    at.pop();
    let parts: Vec<&str> = target
        .split('/')
        .filter(|p| !p.is_empty() && *p != ".")
        .collect();
    for (i, part) in parts.iter().enumerate() {
        if *part == ".." {
            if at.pop().is_none() {
                return true;
            }
            continue;
        }
        let segment = fold(part);
        // `...` or `.. `: Windows may read what trims to nothing as a parent or this folder.
        if segment.is_empty() || segment == ".git" || segment == "git~1" || segment == ALIAS {
            return true;
        }
        at.push(segment);
        if i + 1 < parts.len() && links.contains(&at) {
            return true;
        }
    }
    false
}

/// Refuses when a file the capture would take (the index and every untracked file that is not
/// ignored) has a `filter` attribute naming a driver the user's git runs (an encryption or LFS
/// filter): the hardened capture would hash it without that filter, so its content would leave
/// unconverted (plaintext, full LFS content). Runs before the capture, so no such blob is even
/// written on the source. Attributes are read the way the user's git reads them, running nothing.
pub(super) async fn refuse_filtered_paths(
    hardened: &super::hardening::Hardened,
    cwd: &Path,
) -> Result<(), HandoffError> {
    let drivers = super::hardening::user_filter_drivers(&hardened.user, cwd).await?;
    if drivers.is_empty() {
        return Ok(());
    }
    // Both lists below are relative to the checkout's top folder.
    let top = super::single_line(&hardened.run, cwd, &["rev-parse", "--show-toplevel"]).await?;
    let cwd = Path::new(&top);
    let listing = run_git(
        &hardened.run,
        cwd,
        &[
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
        ],
        GitOptions {
            raw_stdout: true,
            ..Default::default()
        },
    )
    .await?;
    if listing.stdout_bytes.is_empty() {
        return Ok(());
    }
    let paths = String::from_utf8(listing.stdout_bytes)
        .map_err(|_| invalid("Non-UTF-8 path in the checkout."))?;
    let attrs = run_git(
        &hardened.user,
        cwd,
        &["check-attr", "-z", "--stdin", "filter"],
        GitOptions {
            stdin: Some(paths),
            raw_stdout: true,
            ..Default::default()
        },
    )
    .await?;
    let fields: Vec<&[u8]> = attrs.stdout_bytes.split(|b| *b == 0).collect();
    for record in fields.chunks(3) {
        let [path, _, value] = record else { continue };
        if let Ok(value) = std::str::from_utf8(value)
            && drivers.iter().any(|d| d == value)
        {
            return Err(HandoffError::new(
                HandoffRefusal::FilteredContent,
                format!(
                    "{} goes through the {value} filter (encryption or large-file storage), which a handoff does not run; push this work instead.",
                    String::from_utf8_lossy(path)
                ),
            ));
        }
    }
    Ok(())
}
