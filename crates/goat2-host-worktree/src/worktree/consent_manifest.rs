//! Fail-closed enumeration of a prepared snapshot; this performs no filesystem removal.
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::time::Duration;

use super::git::{Git, GitOptions, complete};
use super::removal::Prepared;

const MAX_BYTES: usize = 16 * 1024 * 1024;
const MAX_ROWS: usize = 100_000;
const TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestEntry {
    pub path: PathBuf,
    pub oid: String,
    pub mode: BlobMode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlobMode {
    Regular,
    Executable,
    Symlink,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeletionManifest {
    pub entries: Vec<ManifestEntry>,
    /// Relative directories, deepest first. The root is never included.
    pub directories: Vec<PathBuf>,
}

/// Enumerate the exact snapshot tree of an already checked worktree. A manifest is evidence of
/// snapshot contents only; a remover must independently guard against subsequent filesystem changes.
pub async fn from_prepared(git: &Git, prepared: &Prepared) -> Result<DeletionManifest, String> {
    let tree = &prepared.snapshot_tree;
    if !valid_oid(tree, tree.len()) {
        return Err("invalid snapshot tree id".into());
    }
    let out = git
        .run(
            "worktree.consent_manifest",
            &prepared.real_path,
            &[
                "--no-replace-objects",
                "ls-tree",
                "--full-tree",
                "-r",
                "-z",
                tree,
            ],
            GitOptions {
                raw_stdout: true,
                timeout: Some(TIMEOUT),
                max_stdout: Some(MAX_BYTES),
                ..Default::default()
            },
        )
        .await
        .map_err(|_| "could not list snapshot tree".to_string())?;
    complete("worktree.consent_manifest", &prepared.real_path, &out)
        .map_err(|_| "incomplete snapshot tree listing".to_string())?;
    parse(&out.stdout_bytes, tree.len(), MAX_ROWS)
}

fn valid_oid(oid: &str, len: usize) -> bool {
    matches!(len, 40 | 64)
        && oid.len() == len
        && oid
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn parse(bytes: &[u8], oid_len: usize, max_rows: usize) -> Result<DeletionManifest, String> {
    if !bytes.is_empty() && bytes.last() != Some(&0) {
        return Err("unterminated tree listing".into());
    }
    let mut entries = Vec::new();
    let mut names = BTreeSet::new();
    let mut dirs = BTreeSet::new();
    let records = if bytes.is_empty() {
        &[][..]
    } else {
        &bytes[..bytes.len() - 1]
    };
    for row in records.split(|b| *b == 0).filter(|_| !bytes.is_empty()) {
        if entries.len() >= max_rows {
            return Err("too many tree entries".into());
        }
        let row = std::str::from_utf8(row).map_err(|_| "non-UTF-8 tree entry")?;
        let (meta, name) = row.split_once('\t').ok_or("invalid tree entry")?;
        let mut fields = meta.split(' ');
        let mode = match (fields.next(), fields.next(), fields.next(), fields.next()) {
            (Some("100644"), Some("blob"), Some(oid), None) if valid_oid(oid, oid_len) => {
                (BlobMode::Regular, oid)
            }
            (Some("100755"), Some("blob"), Some(oid), None) if valid_oid(oid, oid_len) => {
                (BlobMode::Executable, oid)
            }
            (Some("120000"), Some("blob"), Some(oid), None) if valid_oid(oid, oid_len) => {
                (BlobMode::Symlink, oid)
            }
            _ => return Err("unsupported tree entry".into()),
        };
        let components: Vec<_> = name.split('/').collect();
        if components.iter().any(|c| {
            c.is_empty()
                || *c == "."
                || *c == ".."
                || c.eq_ignore_ascii_case(".git")
                || c.ends_with(['.', ' '])
                || c.bytes()
                    .any(|b| b < 32 || b == 127 || b == b'\\' || b == b':')
        }) {
            return Err("unsafe tree path".into());
        }
        if !names.insert(name.to_owned()) {
            return Err("duplicate tree path".into());
        }
        for end in 1..components.len() {
            dirs.insert(components[..end].join("/"));
        }
        entries.push(ManifestEntry {
            path: PathBuf::from(name),
            oid: mode.1.to_owned(),
            mode: mode.0,
        });
    }
    if dirs.iter().any(|dir| names.contains(dir)) {
        return Err("tree path is also a directory".into());
    }
    let mut directories: Vec<_> = dirs.into_iter().map(PathBuf::from).collect();
    directories.sort_by(|a, b| {
        b.components()
            .count()
            .cmp(&a.components().count())
            .then_with(|| a.cmp(b))
    });
    Ok(DeletionManifest {
        entries,
        directories,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn git(root: &std::path::Path, args: &[&str]) -> String {
        let output = Command::new("git")
            .current_dir(root)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success());
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    }

    #[tokio::test]
    async fn lists_snapshot_not_ignored_files() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        git(root, &["init", "-q"]);
        std::fs::create_dir_all(root.join("a/b")).unwrap();
        std::fs::write(root.join("a/b/file"), b"hello").unwrap();
        std::fs::write(root.join("ignored"), b"ignored").unwrap();
        std::fs::write(root.join(".gitignore"), b"ignored\n").unwrap();
        git(root, &["add", "--", "a/b/file", ".gitignore"]);
        let tree = git(root, &["write-tree"]);
        let prepared = Prepared {
            repository: root.into(),
            common_dir: root.into(),
            admin_dir: root.into(),
            real_path: root.into(),
            snapshot_ref: String::new(),
            snapshot_tree: tree,
            has_changes: true,
        };
        let manifest = from_prepared(&Git::default(), &prepared).await.unwrap();
        assert_eq!(
            manifest
                .entries
                .iter()
                .map(|e| e.path.clone())
                .collect::<Vec<_>>(),
            [PathBuf::from(".gitignore"), PathBuf::from("a/b/file")]
        );
        assert_eq!(
            manifest.directories,
            [PathBuf::from("a/b"), PathBuf::from("a")]
        );
        assert_eq!(
            manifest.entries[1].oid,
            git(root, &["hash-object", "a/b/file"])
        );
        assert_eq!(manifest.entries[1].mode, BlobMode::Regular);
    }

    #[test]
    fn rejects_unsafe_or_incomplete_records_and_limits() {
        let oid = "a".repeat(40);
        let row = |meta: &str, path: &str| format!("{meta} {oid}\t{path}\0").into_bytes();
        for (meta, path) in [
            ("160000 commit", "sub"),
            ("040000 tree", "x"),
            ("100644 blob", "../x"),
            ("100644 blob", "a/.git/x"),
            ("100644 blob", "/x"),
            ("100644 blob", "a//b"),
            ("100644 blob", "a\\b"),
        ] {
            assert!(parse(&row(meta, path), 40, 100).is_err());
        }
        let good = row("100644 blob", "a");
        assert!(parse(&good, 40, 0).is_err());
        assert!(parse(&good[..good.len() - 1], 40, 10).is_err());
        assert!(parse(&[good.clone(), good].concat(), 40, 10).is_err());
        assert!(parse(b"100644 blob \xff\tx\0", 40, 10).is_err());
        let mut non_utf8_name = format!("100644 blob {oid}\t").into_bytes();
        non_utf8_name.extend_from_slice(b"\xff\0");
        assert!(parse(&non_utf8_name, 40, 10).is_err());
        assert!(parse(b"100644 blob deadbeef\tx\0", 40, 10).is_err());
        assert!(
            parse(
                &[row("100644 blob", "a"), row("100644 blob", "a/b")].concat(),
                40,
                10
            )
            .is_err()
        );
        assert!(parse(b"", 40, 10).unwrap().entries.is_empty());
        assert!(parse(&row("100755 blob", "exec"), 40, 1).is_ok());
        assert!(parse(&row("120000 blob", "link"), 40, 1).is_ok());
    }
}
