//! Finding the source files to map: `ignore` rules, hidden entries, never-followed symlinks, the
//! crate's own sensitive-name and generated-file rules, and the caller's deny policy.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use ignore::{DirEntry, WalkBuilder};

use crate::lang::Lang;
use crate::rank::is_test_path;
use crate::{DenyFn, MAX_FILE_BYTES, rel_string};

/// A source file to map, with the stamp its cache entry is keyed by.
#[derive(Debug, Clone)]
pub(crate) struct Candidate {
    pub(crate) abs: PathBuf,
    /// Root-relative, forward slashes.
    pub(crate) rel: String,
    pub(crate) lang: Lang,
    pub(crate) stamp: Stamp,
    /// `(device, inode)` as the walk saw it (Unix): a read keeps only this very file.
    #[cfg_attr(not(unix), allow(dead_code))]
    pub(crate) identity: Option<(u64, u64)>,
}

/// File modification time (ns since the epoch) and size: a changed file gets a new stamp.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Stamp {
    pub(crate) mtime_ns: u64,
    pub(crate) size: u64,
}

/// Folders never mapped even when no ignore file lists them (dependencies, caches, build output).
const SKIP_DIRS: &[&str] = &[
    "node_modules",
    "bower_components",
    "__pycache__",
    "venv",
    "Pods",
    "DerivedData",
    "Carthage",
    "target",
    "dist",
    "build",
    "coverage",
    "out",
];

/// Most entries (folders and files of any kind) one walk visits; a larger tree answers truncated.
pub(crate) const MAX_VISITED_ENTRIES: usize = 200_000;

/// Folders whose contents are credentials or repository internals.
const SENSITIVE_DIRS: &[&str] = &[
    ".git",
    ".hg",
    ".svn",
    ".ssh",
    ".gnupg",
    ".aws",
    ".azure",
    ".kube",
    ".docker",
    ".password-store",
];

/// Credential file names.
const SENSITIVE_FILES: &[&str] = &[
    ".envrc",
    ".npmrc",
    ".pypirc",
    ".netrc",
    "_netrc",
    ".git-credentials",
    ".pgpass",
    "credentials",
    "credentials.json",
];

/// Private key name prefixes.
const KEY_PREFIXES: &[&str] = &["id_rsa", "id_dsa", "id_ecdsa", "id_ed25519"];

/// Key, certificate and keystore extensions.
const KEY_EXTENSIONS: &[&str] = &[
    "pem", "key", "p12", "pfx", "jks", "keystore", "kdbx", "ppk", "gpg", "asc", "p8", "der",
];

/// Generated or bundled file name endings.
const GENERATED_SUFFIXES: &[&str] = &[
    ".min.js",
    ".min.mjs",
    ".min.cjs",
    ".bundle.js",
    ".pb.go",
    ".pb.swift",
    "_pb2.py",
    ".g.dart",
    ".d.ts.map",
];

/// Whether a directory component names a credential or repository-internal folder.
pub(crate) fn sensitive_dir_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    SENSITIVE_DIRS.contains(&lower.as_str())
}

/// Whether a path component names a credential, key or repository-internal location.
pub(crate) fn sensitive_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if SENSITIVE_DIRS.contains(&lower.as_str()) || SENSITIVE_FILES.contains(&lower.as_str()) {
        return true;
    }
    if lower == ".env" || lower.starts_with(".env.") {
        return true;
    }
    if KEY_PREFIXES.iter().any(|p| lower.starts_with(p)) {
        return true;
    }
    lower
        .rsplit_once('.')
        .is_some_and(|(_, ext)| KEY_EXTENSIONS.contains(&ext))
}

fn generated_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    GENERATED_SUFFIXES.iter().any(|s| lower.ends_with(s))
        || lower.contains(".generated.")
        || lower.contains("_generated.")
}

/// The source files under `target` (a folder or one file) in name order, and whether some were left
/// out: past [MAX_SCAN_FILES] they are picked, and ordered, as [fair_cut] says.
pub(crate) fn walk(
    root: &Path,
    target: &Path,
    deny: &DenyFn,
    _keep: &HashSet<String>,
    cap: usize,
) -> (Vec<Candidate>, bool) {
    let filter_deny = deny.clone();
    let mut builder = WalkBuilder::new(target);
    builder
        .standard_filters(true)
        .git_global(false)
        .require_git(false)
        .follow_links(false)
        .sort_by_file_name(|a, b| a.cmp(b))
        .filter_entry(move |entry| {
            if entry.depth() == 0 {
                return true;
            }
            let name = entry.file_name().to_string_lossy();
            let is_dir = entry.file_type().is_some_and(|t| t.is_dir());
            if sensitive_name(&name) || (is_dir && SKIP_DIRS.contains(&name.as_ref())) {
                return false;
            }
            !filter_deny(entry.path(), is_dir)
        });
    let mut found = Vec::new();
    let mut entries = builder.build();
    for entry in entries.by_ref().take(MAX_VISITED_ENTRIES) {
        let Ok(entry) = entry else {
            continue;
        };
        if entry.path_is_symlink() || !entry.file_type().is_some_and(|t| t.is_file()) {
            continue;
        }
        let path = entry.path();
        let name = entry.file_name().to_string_lossy();
        if generated_name(&name) || sensitive_name(&name) {
            continue;
        }
        let Some(lang) = Lang::of(path) else {
            continue;
        };
        if entry.depth() == 0 && deny(path, false) {
            continue;
        }
        let Ok(rel) = path.strip_prefix(root) else {
            continue;
        };
        let candidate = Candidate {
            abs: path.to_path_buf(),
            rel: rel_string(rel),
            lang,
            stamp: Stamp::default(),
            identity: None,
        };
        found.push((candidate, entry));
    }
    let cut = fair_cut(&mut found, cap);
    let out = found.into_iter().filter_map(|(c, entry)| stamp(c, &entry));
    (out.collect(), cut || entries.next().is_some())
}

/// Adds the size, modification time and identity of a file the map keeps; `None` drops one that
/// is gone or over [MAX_FILE_BYTES]. `DirEntry::metadata` follows no link and, on Windows, comes
/// with the directory listing.
fn stamp(mut c: Candidate, entry: &DirEntry) -> Option<Candidate> {
    let meta = entry.metadata().ok()?;
    c.stamp = Stamp {
        mtime_ns: meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| u64::try_from(d.as_nanos()).unwrap_or(u64::MAX)),
        size: meta.len(),
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        c.identity = Some((meta.dev(), meta.ino()));
    }
    (meta.len() <= MAX_FILE_BYTES).then_some(c)
}

/// Cuts `files` (in name order) to `cap`, so no folder is lost for sorting last: code goes before
/// tests and tests before Markdown, and within each the first file of every folder goes before any
/// folder's second. The kept files stay in that order, so a later cap drops the same ones first.
fn fair_cut<T>(files: &mut Vec<(Candidate, T)>, cap: usize) -> bool {
    if files.len() <= cap {
        return false;
    }
    let mut turns: HashMap<(u8, String), usize> = HashMap::new();
    let mut keyed: Vec<((u8, usize), (Candidate, T))> = files
        .drain(..)
        .map(|file| {
            let c = &file.0;
            let class = match c.lang {
                Lang::Markdown => 2,
                _ => u8::from(is_test_path(&c.rel)),
            };
            let folder = c.rel.rsplit_once('/').map_or("", |(folder, _)| folder);
            let turn = turns.entry((class, folder.to_owned())).or_default();
            *turn += 1;
            ((class, *turn), file)
        })
        .collect();
    keyed.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.0.rel.cmp(&b.1.0.rel)));
    files.extend(keyed.into_iter().take(cap).map(|(_, file)| file));
    true
}

/// Bytes the map does not read: binary (a NUL in the first 8 KiB) or minified (a line over 4,000 bytes).
pub(crate) fn unreadable(bytes: &[u8]) -> bool {
    if bytes[..bytes.len().min(8192)].contains(&0) {
        return true;
    }
    bytes.split(|b| *b == b'\n').any(|line| line.len() > 4000)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sensitive_and_generated_names() {
        for name in [
            ".env",
            ".env.local",
            ".ENV.production",
            ".git",
            ".ssh",
            "id_rsa",
            "id_ed25519.pub",
            "server.pem",
            "tls.key",
            "store.jks",
            ".npmrc",
            "credentials.json",
        ] {
            assert!(sensitive_name(name), "{name}");
        }
        for name in [
            "env.rs",
            "environment.ts",
            "keys.rs",
            "git.go",
            "id.py",
            "README.md",
        ] {
            assert!(!sensitive_name(name), "{name}");
        }
        assert!(generated_name("app.min.js"));
        assert!(generated_name("api.pb.go"));
        assert!(generated_name("schema_generated.rs"));
        assert!(!generated_name("main.go"));
    }

    #[test]
    fn the_file_cap_takes_turns_between_folders_code_first() {
        let cut = |cap: usize| {
            let mut files: Vec<(Candidate, ())> = [
                "a/1.rs",
                "a/2.rs",
                "a/3.rs",
                "a/README.md",
                "a/tests/t.rs",
                "b/1.rs",
                "c/1.test.ts",
                "c/1.ts",
            ]
            .map(|rel| Candidate {
                abs: rel.into(),
                rel: rel.into(),
                lang: Lang::of(Path::new(rel)).unwrap(),
                stamp: Stamp::default(),
                identity: None,
            })
            .map(|c| (c, ()))
            .to_vec();
            let truncated = fair_cut(&mut files, cap);
            let rels: Vec<String> = files.into_iter().map(|(c, ())| c.rel).collect();
            (truncated, rels.join(" "))
        };
        assert_eq!(cut(4), (true, "a/1.rs b/1.rs c/1.ts a/2.rs".into()));
        assert_eq!(
            cut(7),
            (
                true,
                "a/1.rs b/1.rs c/1.ts a/2.rs a/3.rs a/tests/t.rs c/1.test.ts".into()
            )
        );
        assert!(!cut(8).0, "nothing to cut");
    }

    /// What `walk` keeps of the files under `root` with a small cap.
    fn walked(root: &Path, keep: &[&str], cap: usize) -> (Vec<String>, bool) {
        let deny: DenyFn = std::sync::Arc::new(|_: &Path, _| false);
        let keep = keep.iter().map(|k| (*k).to_owned()).collect();
        let (files, truncated) = walk(root, root, &deny, &keep, cap);
        (files.into_iter().map(|c| c.rel).collect(), truncated)
    }

    fn put(root: &Path, rel: &str, content: &str) {
        let path = root.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }

    #[test]
    fn focus_files_survive_the_cap() {
        let dir = tempfile::tempdir().unwrap();
        for rel in ["a/1.rs", "b/1.rs", "c/NOTES.md", "c/tests/t.rs"] {
            put(dir.path(), rel, "fn f() {}\n");
        }
        let (files, truncated) = walked(dir.path(), &["c/NOTES.md", "c/tests/t.rs"], 3);
        assert_eq!(files, ["c/NOTES.md", "c/tests/t.rs", "a/1.rs"]);
        assert!(truncated);
    }

    #[test]
    fn an_oversized_file_takes_no_slot() {
        let dir = tempfile::tempdir().unwrap();
        let big = "x\n".repeat(usize::try_from(MAX_FILE_BYTES).unwrap());
        put(dir.path(), "a/0_big.rs", &big);
        put(dir.path(), "a/1.rs", "fn f() {}\n");
        put(dir.path(), "a/2.rs", "fn g() {}\n");
        let (files, truncated) = walked(dir.path(), &[], 2);
        assert_eq!(files, ["a/1.rs", "a/2.rs"]);
        assert!(!truncated, "nothing readable was left out");
    }

    #[test]
    fn binary_and_minified_bytes() {
        assert!(unreadable(b"fn a() {}\0"));
        assert!(unreadable(&[b'x'; 4001]));
        assert!(!unreadable(b"fn a() {}\nfn b() {}\n"));
    }
}
