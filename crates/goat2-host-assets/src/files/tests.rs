//! Files module tests (Linux path here; the watcher seam keeps macOS/Windows behind `notify`).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
#[cfg(any(target_os = "linux", target_os = "macos"))]
use std::time::Duration;

use goat2_contracts::{WorkspaceEntry, WorkspaceEntryKind};

use super::*;

fn git(dir: &Path, args: &[&str]) -> bool {
    goat2_host_testkit::git()
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "-c",
            "init.defaultBranch=main",
            "-c",
            "protocol.file.allow=always",
        ])
        .args(args)
        .current_dir(dir)
        .output()
        .is_ok_and(|o| o.status.success())
        && (args.first() != Some(&"init") || args.contains(&"--bare") || no_global_excludes(dir))
}

/// Hermetic fixtures: a repository-local empty excludes file overrides the machine's global one
/// (~/.config/git/ignore or core.excludesFile), which would otherwise hide fixture files on a Mac
/// whose global ignore lists, say, *.png (lane G 2026-11-30).
fn no_global_excludes(repo: &Path) -> bool {
    let empty = repo.join(".git/no-global-excludes");
    std::fs::write(&empty, b"").is_ok()
        && goat2_host_testkit::git()
            .args(["config", "core.excludesFile"])
            .arg(&empty)
            .current_dir(repo)
            .status()
            .is_ok_and(|s| s.success())
}

fn has_git() -> bool {
    goat2_host_testkit::git()
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn service() -> Arc<FilesService> {
    FilesService::new(NotifyBackend::factory())
}

/// Changes arriving within `quiet` of each other, for at most `limit` (a gone folder repeats its
/// Missing notice every LOST_RETRY, so a plain drain would never end).
#[cfg(any(target_os = "linux", target_os = "macos"))]
async fn drain(
    rx: &mut tokio::sync::mpsc::UnboundedReceiver<Change>,
    quiet: Duration,
    limit: Duration,
) -> Vec<Change> {
    let end = tokio::time::Instant::now() + limit;
    let mut seen = Vec::new();
    while tokio::time::Instant::now() < end {
        match tokio::time::timeout(quiet, rx.recv()).await {
            Ok(Some(change)) => seen.push(change),
            _ => break,
        }
    }
    seen
}

/// The next change that is not a Missing notice.
#[cfg(target_os = "linux")]
async fn next_listing(rx: &mut tokio::sync::mpsc::UnboundedReceiver<Change>) -> Change {
    let end = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let left = end.saturating_duration_since(tokio::time::Instant::now());
        match tokio::time::timeout(left, rx.recv())
            .await
            .expect("a change within 5 s")
            .expect("open")
        {
            Change::Missing(_) => continue,
            change => return change,
        }
    }
}

mod search_tests {
    use super::super::ignore_rules::IgnoreCache;
    use super::super::search::{self, SearchFailure};
    use goat2_contracts::project_search::{ProjectSearchContentsInput, ProjectSearchEntriesInput};
    use std::path::Path;

    fn ws(files: &[(&str, &[u8])]) -> (tempfile::TempDir, String) {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        // A git workspace: the listing (and so search) answers ignore questions as git does.
        assert!(
            goat2_host_testkit::git()
                .args(["init", "-q"])
                .current_dir(&root)
                .status()
                .unwrap()
                .success()
        );
        // Hermetic: the machine's global excludes (~/.config/git/ignore, core.excludesFile) must not
        // hide fixture files; a repository-local empty excludes file overrides them (a Mac whose
        // global ignore lists *.png failed imageOnly, lane G 2026-11-30).
        std::fs::write(root.join(".git/no-global-excludes"), b"").unwrap();
        assert!(
            goat2_host_testkit::git()
                .args(["config", "core.excludesFile"])
                .arg(root.join(".git/no-global-excludes"))
                .current_dir(&root)
                .status()
                .unwrap()
                .success()
        );
        for (rel, bytes) in files {
            let path = root.join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        }
        (dir, root.to_str().unwrap().to_owned())
    }
    fn names(cwd: &str, extra: serde_json::Value) -> Result<Vec<String>, SearchFailure> {
        let mut input = serde_json::json!({"cwd": cwd, "query": "", "limit": 50});
        input
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let input: ProjectSearchEntriesInput = serde_json::from_value(input).unwrap();
        search::search_entries(&IgnoreCache::default(), &input).map(|r| {
            r.entries
                .into_iter()
                .map(|e| e.path.as_str().to_owned())
                .collect()
        })
    }
    fn grep(
        cwd: &str,
        extra: serde_json::Value,
    ) -> goat2_contracts::project_search::ProjectSearchContentsResult {
        let mut input = serde_json::json!({"cwd": cwd, "query": "x", "limit": 50,
            "caseSensitive": false, "wholeWord": false, "useRegex": false});
        input
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let input: ProjectSearchContentsInput = serde_json::from_value(input).unwrap();
        search::search_contents(&IgnoreCache::default(), &input).unwrap()
    }

    #[test]
    fn names_match_in_order_skip_ignored_and_filter_kinds() {
        let (_d, cwd) = ws(&[
            (".gitignore", b"node_modules/\n"),
            ("src/main.rs", b""),
            ("src/domain/maintenance.rs", b""),
            ("docs/[id]/page.md", b""),
            ("node_modules/main.js", b""),
            ("logo.png", b""),
        ]);
        let found = names(&cwd, serde_json::json!({"query": "main"})).unwrap();
        assert_eq!(
            found[0], "src/main.rs",
            "a name starting with the word comes first: {found:?}"
        );
        assert!(found.contains(&"src/domain/maintenance.rs".to_owned()));
        assert!(
            !found
                .iter()
                .any(|p| p.starts_with("node_modules") || p.starts_with(".git/"))
        );
        assert_eq!(
            names(&cwd, serde_json::json!({"query": "sm r"})).unwrap()[0],
            "src/main.rs",
            "words and scattered letters"
        );
        assert!(
            names(&cwd, serde_json::json!({"query": "[id]"}))
                .unwrap()
                .contains(&"docs/[id]".to_owned())
        );
        assert_eq!(
            names(
                &cwd,
                serde_json::json!({"query": "src", "kind": "directory"})
            )
            .unwrap(),
            vec!["src", "src/domain"]
        );
        assert_eq!(
            names(&cwd, serde_json::json!({"imageOnly": true})).unwrap(),
            vec!["logo.png"]
        );
        let input: ProjectSearchEntriesInput =
            serde_json::from_value(serde_json::json!({"cwd": cwd, "query": "", "limit": 2}))
                .unwrap();
        let limited = search::search_entries(&IgnoreCache::default(), &input).unwrap();
        assert!(limited.truncated && limited.entries.len() == 2);
        let gone = format!("{cwd}/missing");
        assert_eq!(
            names(&gone, serde_json::json!({})).unwrap_err(),
            SearchFailure::RootNotFound
        );
        assert_eq!(
            SearchFailure::RootNotFound.to_command_error().reason,
            "workspace_root_not_found"
        );
    }

    #[test]
    fn contents_match_with_v1_options_and_utf16_ranges() {
        let (_d, cwd) = ws(&[
            ("a.rs", "let Foo = foo_bar + foo;\n😀 foo\n".as_bytes()),
            ("bin.dat", b"foo\0foo"),
            (".gitignore", b"skip.txt\n"),
            ("skip.txt", b"foo"),
        ]);
        let any = grep(&cwd, serde_json::json!({"query": "foo"}));
        assert!(
            any.matches.iter().all(|m| m.path.as_str() == "a.rs"),
            "binary and ignored files are skipped"
        );
        assert_eq!(any.matches[0].line_number, 1);
        assert_eq!(any.matches[0].match_ranges.len(), 3, "any case");
        // UTF-16 offsets: the emoji is two units, then a space.
        assert_eq!(
            (
                any.matches[1].match_ranges[0].start,
                any.matches[1].match_ranges[0].end
            ),
            (3, 6)
        );
        let exact = grep(
            &cwd,
            serde_json::json!({"query": "Foo", "caseSensitive": true}),
        );
        assert_eq!(exact.matches.len(), 1);
        assert_eq!(exact.matches[0].match_ranges.len(), 1);
        let words = grep(&cwd, serde_json::json!({"query": "foo", "wholeWord": true}));
        assert_eq!(
            words.matches[0].match_ranges.len(),
            2,
            "foo_bar is not the word foo"
        );
        let regex = grep(
            &cwd,
            serde_json::json!({"query": "fo+_b", "useRegex": true}),
        );
        assert_eq!(regex.matches.len(), 1);
        let broken = grep(&cwd, serde_json::json!({"query": "foo(", "useRegex": true}));
        assert!(
            broken.regex_fallback_error.is_some(),
            "an invalid pattern is searched literally"
        );
        assert!(broken.matches.is_empty());
    }

    /// Review on 486e0179c: search sees what the Files listing sees. A link out of the workspace or
    /// into .git is neither listed nor read; a tracked file that .gitignore also matches is searched;
    /// globs work; whole words know Unicode marks; an unreadable file marks the answer incomplete.
    #[cfg(unix)]
    #[test]
    fn content_search_refuses_symlinks_and_sensitive_env_files() {
        let (_d, cwd) = ws(&[
            ("real.txt", b"needle_secret_token\n".as_slice()),
            (".env", b"API_KEY=needle_secret_token\n"),
            (".ssh/id_rsa", b"needle_secret_token\n"),
        ]);
        let root = Path::new(&cwd);
        // Even an in-workspace symlink must not be followed by content search (O_NOFOLLOW).
        std::os::unix::fs::symlink(root.join("real.txt"), root.join("link.txt")).unwrap();
        let hits = grep(&cwd, serde_json::json!({"query": "needle_secret_token"}));
        let paths: Vec<&str> = hits.matches.iter().map(|m| m.path.as_str()).collect();
        assert_eq!(
            paths,
            vec!["real.txt"],
            "symlinks, .env, and .ssh files must never be read by content search: {paths:?}"
        );
        // A sensitive directory used directly as `cwd` is refused fail-closed.
        let ssh_cwd = root.join(".ssh");
        let ssh_input: ProjectSearchContentsInput = serde_json::from_value(serde_json::json!({
            "cwd": ssh_cwd.to_str().unwrap(),
            "query": "needle_secret_token",
            "limit": 50,
            "caseSensitive": false,
            "wholeWord": false,
            "useRegex": false
        }))
        .unwrap();
        assert_eq!(
            search::search_contents(&IgnoreCache::default(), &ssh_input).unwrap_err(),
            SearchFailure::OutsideRoot
        );
    }

    #[cfg(unix)]
    #[test]
    fn content_search_discards_matches_on_toctou_inode_swap() {
        let (_d, cwd) = ws(&[("target.txt", b"needle_before_swap\n".as_slice())]);
        let root = Path::new(&cwd).to_path_buf();
        let _guard = crate::files::search_stream::toctou_hook::install(move |rel| {
            if rel == Path::new("target.txt") {
                // Swap the path to a brand-new inode while streaming completes.
                let replacement = root.join("replacement.tmp");
                std::fs::write(&replacement, b"swapped_content\n").unwrap();
                std::fs::rename(&replacement, root.join("target.txt")).unwrap();
            }
        });
        let hits = grep(&cwd, serde_json::json!({"query": "needle_before_swap"}));
        assert!(
            hits.matches.is_empty(),
            "matches from a TOCTOU-swapped file must be discarded: {:?}",
            hits.matches
        );
        assert!(
            hits.truncated,
            "a TOCTOU identity mismatch must mark the answer incomplete"
        );
    }

    #[test]
    fn content_search_streams_bounded_discards_late_binary_and_respects_cancellation() {
        // Place NUL past the 16 KiB BufReader buffer (at ~24 KiB) with multiple hits up front so
        // both normal scans and global limit=1 early-StopAll scans verify binary exclusion.
        let mut late_binary = b"needle_early\nneedle_early\n".to_vec();
        late_binary.resize(24 * 1024, b'x');
        late_binary.extend_from_slice(b"\nbinary_payload\0after_nul\n");
        let (_d, cwd) = ws(&[
            ("a_late_bin.txt", late_binary.as_slice()),
            ("z_ok.txt", b"needle_early\n"),
        ]);

        // Late NUL byte discards all staged matches from a_late_bin.txt even under limit=1 StopAll.
        let limited = grep(
            &cwd,
            serde_json::json!({"query": "needle_early", "limit": 1}),
        );
        let limited_paths: Vec<&str> = limited.matches.iter().map(|m| m.path.as_str()).collect();
        assert_eq!(limited_paths, vec!["z_ok.txt"]);

        let hits = grep(&cwd, serde_json::json!({"query": "needle_early"}));
        let paths: Vec<&str> = hits.matches.iter().map(|m| m.path.as_str()).collect();
        assert_eq!(paths, vec!["z_ok.txt"]);

        // Cooperative cancellation stops cleanly with truncated = true.
        let input: ProjectSearchContentsInput = serde_json::from_value(serde_json::json!({
            "cwd": cwd,
            "query": "needle_early",
            "limit": 50,
            "caseSensitive": false,
            "wholeWord": false,
            "useRegex": false
        }))
        .unwrap();
        let cancel = std::sync::atomic::AtomicBool::new(true);
        let cancelled = search::search_contents_cancellable(
            &IgnoreCache::default(),
            &input,
            None,
            Some(&cancel),
        )
        .unwrap();
        assert!(cancelled.matches.is_empty());
        assert!(cancelled.truncated);

        // Smartcase & UTF-8 safe context snippet invariants.
        assert!(!search::smartcase_sensitive("드리밍"));
        assert!(search::smartcase_sensitive("Dreaming"));
        let line = format!("{}드리밍😀{}", "가".repeat(60), "나".repeat(150));
        let snippet = search::context_snippet(
            &line,
            "가".repeat(60).len() + 1,
            search::CONTEXT_SNIPPET_BEFORE_CHARS,
            search::CONTEXT_SNIPPET_AFTER_CHARS,
        );
        assert!(snippet.contains("드리밍😀"));
        assert_eq!(
            snippet.chars().count(),
            search::CONTEXT_SNIPPET_BEFORE_CHARS + search::CONTEXT_SNIPPET_AFTER_CHARS
        );
    }

    #[cfg(unix)]
    #[test]
    fn search_follows_the_listing_policy_and_reports_what_it_could_not_read() {
        let (_o, outside) = ws(&[("secret.txt", b"needle outside")]);
        let (_d, cwd) = ws(&[
            ("src/a.rs", "needle\ncafe\u{301} cafe\u{301}s\n".as_bytes()),
            ("src/b.ts", b""),
            ("tracked.log", b"needle tracked"),
        ]);
        let root = Path::new(&cwd);
        std::os::unix::fs::symlink(Path::new(&outside).join("secret.txt"), root.join("out.txt"))
            .unwrap();
        std::fs::write(root.join(".git/note"), "needle in git").unwrap();
        std::os::unix::fs::symlink(root.join(".git/note"), root.join("git.txt")).unwrap();
        // Tracked, then ignored: git keeps showing it, and so does search.
        assert!(
            goat2_host_testkit::git()
                .args(["add", "-f", "tracked.log"])
                .current_dir(root)
                .status()
                .unwrap()
                .success()
        );
        std::fs::write(root.join(".gitignore"), "*.log\n").unwrap();
        let hits = grep(&cwd, serde_json::json!({"query": "needle"}));
        let paths: Vec<&str> = hits.matches.iter().map(|m| m.path.as_str()).collect();
        assert!(
            paths.contains(&"src/a.rs") && paths.contains(&"tracked.log"),
            "{paths:?}"
        );
        assert!(
            !paths
                .iter()
                .any(|p| *p == "out.txt" || *p == "git.txt" || p.starts_with(".git")),
            "{paths:?}"
        );
        let found = names(&cwd, serde_json::json!({"query": "txt"})).unwrap();
        assert!(
            !found.iter().any(|p| p == "out.txt" || p == "git.txt"),
            "{found:?}"
        );
        assert_eq!(
            names(&cwd, serde_json::json!({"query": "*.rs"})).unwrap(),
            vec!["src/a.rs"]
        );
        assert_eq!(
            names(&cwd, serde_json::json!({"query": "src/*.{rs,ts}"}))
                .unwrap()
                .len(),
            2
        );
        // "café" written with a combining accent: "café" is a whole word, the "cafe" in it is not.
        let words = grep(
            &cwd,
            serde_json::json!({"query": "cafe", "wholeWord": true}),
        );
        assert!(
            words.matches.is_empty(),
            "the mark continues the word: {:?}",
            words.matches
        );
        std::fs::write(root.join("locked.txt"), "needle").unwrap();
        std::fs::set_permissions(
            root.join("locked.txt"),
            std::os::unix::fs::PermissionsExt::from_mode(0o000),
        )
        .unwrap();
        if std::fs::read(root.join("locked.txt")).is_err() {
            assert!(
                grep(&cwd, serde_json::json!({"query": "needle"})).truncated,
                "an unreadable file is reported"
            );
        }
    }

    #[test]
    fn contents_stop_at_the_limit_and_the_per_file_cap() {
        let many = "hit\n".repeat(search::CONTENT_MAX_MATCHES_PER_FILE + 20);
        let (_d, cwd) = ws(&[("a.txt", many.as_bytes()), ("b.txt", b"hit\nhit\n")]);
        let capped = grep(&cwd, serde_json::json!({"query": "hit", "limit": 500}));
        assert_eq!(
            capped
                .matches
                .iter()
                .filter(|m| m.path.as_str() == "a.txt")
                .count(),
            search::CONTENT_MAX_MATCHES_PER_FILE
        );
        assert!(capped.truncated, "hits past the per-file cap were left out");
        let limited = grep(&cwd, serde_json::json!({"query": "hit", "limit": 5}));
        assert!(limited.truncated && limited.matches.len() == 5);
        let long = format!("{}needle", "x".repeat(600));
        let (_e, cwd2) = ws(&[("long.txt", long.as_bytes())]);
        let past_cap = grep(&cwd2, serde_json::json!({"query": "needle"}));
        assert_eq!(
            past_cap.matches.len(),
            1,
            "a hit past the shown part still counts"
        );
        assert!(past_cap.matches[0].match_ranges.is_empty());
        assert_eq!(past_cap.matches[0].line_content.chars().count(), 512);
        let _ = Path::new(&cwd);
    }

    /// P5-M review: with the host's data folder inside the workspace, search never walks into it under
    /// any name, never reads a file through a link into it, and its contents cannot change the answer
    /// or its truncated flag; a workspace inside it is refused unless it is one of its worktrees.
    #[test]
    fn search_leaves_out_the_host_data_folder() {
        let (_d, cwd) = ws(&[
            ("a.txt", b"needle here".as_slice()),
            (".goat2/secret.txt", b"needle secret"),
            (".goat2/needle-name.txt", b""),
            (".goat2/worktrees/w/b.txt", b"needle in a worktree"),
        ]);
        let root = Path::new(&cwd);
        let data = root.join(".goat2");
        #[cfg(unix)]
        std::os::unix::fs::symlink(data.join("secret.txt"), root.join("l.txt")).unwrap();
        let input = |cwd: &str, query: &str| -> ProjectSearchContentsInput {
            serde_json::from_value(serde_json::json!({"cwd": cwd, "query": query, "limit": 50,
                "caseSensitive": false, "wholeWord": false, "useRegex": false}))
            .unwrap()
        };
        let cache = IgnoreCache::default();
        let hits =
            search::search_contents_excluding(&cache, &input(&cwd, "needle"), Some(&data)).unwrap();
        let paths: Vec<&str> = hits.matches.iter().map(|m| m.path.as_str()).collect();
        assert_eq!(paths, vec!["a.txt"]);
        assert!(!hits.truncated);
        let names: ProjectSearchEntriesInput =
            serde_json::from_value(serde_json::json!({"cwd": cwd, "query": "needle", "limit": 50}))
                .unwrap();
        let found = search::search_entries_excluding(&cache, &names, Some(&data)).unwrap();
        assert!(
            found.entries.is_empty() && !found.truncated,
            "{:?}",
            found.entries
        );
        // Review on 9facea0f3: the data folder named in another case (a case-insensitive volume,
        // the macOS default) is left out all the same, by identity.
        if root.join(".GOAT2").exists() {
            let other = root.join(".GOAT2");
            let hits =
                search::search_contents_excluding(&cache, &input(&cwd, "needle"), Some(&other))
                    .unwrap();
            let paths: Vec<&str> = hits.matches.iter().map(|m| m.path.as_str()).collect();
            assert_eq!(paths, vec!["a.txt"], "case-variant data folder");
        }
        // Without the exclusion the data folder is searched (the test sees what it guards).
        let open = search::search_contents(&cache, &input(&cwd, "needle")).unwrap();
        assert!(
            open.matches
                .iter()
                .any(|m| m.path.as_str() == ".goat2/secret.txt")
        );
        let inside = data.to_str().unwrap();
        assert_eq!(
            search::search_contents_excluding(&cache, &input(inside, "needle"), Some(&data))
                .unwrap_err(),
            SearchFailure::OutsideRoot
        );
        let tree = data.join("worktrees/w");
        let in_tree = search::search_contents_excluding(
            &cache,
            &input(tree.to_str().unwrap(), "needle"),
            Some(&data),
        )
        .unwrap();
        assert_eq!(in_tree.matches.len(), 1);
        assert_eq!(
            search::search_contents_excluding(
                &cache,
                &input(&cwd, "needle"),
                Some(&root.join("gone"))
            )
            .unwrap_err(),
            SearchFailure::SearchFailed
        );
    }

    /// Review on 2a5a534cc: `**/` also matches no folder, a brace query that finds nothing as a
    /// glob is searched again without `{` (v1 :694-701), and a file longer than the read cap marks
    /// the answer incomplete.
    #[test]
    fn globstar_brace_fallback_and_the_read_cap() {
        let mut big = b"needle\n".to_vec();
        big.resize(1024 * 1024 + 10, b'a');
        let (_d, cwd) = ws(&[
            ("main.rs", b"fn main() {}".as_slice()),
            ("src/lib.rs", b""),
            ("a{b}.txt", b""),
            ("big.txt", &big),
        ]);
        assert_eq!(
            names(&cwd, serde_json::json!({"query": "**/*.rs"})).unwrap(),
            vec!["main.rs", "src/lib.rs"]
        );
        assert_eq!(
            names(&cwd, serde_json::json!({"query": "a{b}"})).unwrap(),
            vec!["a{b}.txt"]
        );
        let cut = grep(&cwd, serde_json::json!({"query": "needle"}));
        assert_eq!(cut.matches.len(), 1);
        assert!(cut.truncated, "bytes past the read cap were not searched");
    }

    /// Review on 2a5a534cc: a content read opens the checked path from the root without following
    /// links, so an ancestor swapped for a link to an outside folder after the check is refused.
    #[cfg(unix)]
    /// The client frame's name index (v1's finder cache): reused while fresh, walked again after a
    /// host write or once stale, at most [search::INDEX_CACHE_CAPACITY] workspaces.
    #[test]
    fn a_kept_name_index_is_reused_walked_again_and_bounded() {
        let (_d, cwd) = ws(&[("src/main.rs", b"")]);
        let cache = IgnoreCache::default();
        let input = |cwd: &str, q: &str| -> ProjectSearchEntriesInput {
            serde_json::from_value(serde_json::json!({"cwd": cwd, "query": q, "limit": 50}))
                .unwrap()
        };
        let find = |indexes: &search::EntryIndexes, q: &str| -> Vec<String> {
            search::search_entries_indexed(&cache, indexes, &input(&cwd, q), None)
                .unwrap()
                .entries
                .into_iter()
                .map(|e| e.path.as_str().to_owned())
                .collect()
        };
        let kept = search::EntryIndexes::with_fresh_for(std::time::Duration::from_secs(3600));
        assert_eq!(find(&kept, "main"), ["src/main.rs"]);
        std::fs::write(Path::new(&cwd).join("src/added.rs"), b"").unwrap();
        assert!(
            find(&kept, "added").is_empty(),
            "a fresh index answers without walking"
        );
        kept.written(&std::fs::canonicalize(&cwd).unwrap());
        assert_eq!(find(&kept, "added"), ["src/added.rs"], "a host write");
        let stale = search::EntryIndexes::with_fresh_for(std::time::Duration::ZERO);
        assert_eq!(find(&stale, "main"), ["src/main.rs"]);
        std::fs::write(Path::new(&cwd).join("src/later.rs"), b"").unwrap();
        assert_eq!(find(&stale, "later"), ["src/later.rs"], "a stale index");
        let others: Vec<_> = (0..search::INDEX_CACHE_CAPACITY + 1)
            .map(|_| ws(&[("a.txt", b"")]))
            .collect();
        for (_, other) in &others {
            search::search_entries_indexed(&cache, &kept, &input(other, "a"), None).unwrap();
        }
        assert_eq!(kept.kept(), search::INDEX_CACHE_CAPACITY);
    }

    /// An invalid pattern is searched as text and its error reported, bounded (lane C review).
    #[test]
    fn a_regex_error_is_reported_bounded() {
        let (_d, cwd) = ws(&[(
            "a.txt", b"((((
",
        )]);
        let result = grep(
            &cwd,
            serde_json::json!({"query": "(".repeat(256), "useRegex": true}),
        );
        let error = result.regex_fallback_error.expect("an invalid pattern");
        assert!(!error.is_empty());
        assert!(
            error.encode_utf16().count() <= search::REGEX_ERROR_MAX_UTF16,
            "{}",
            error.len()
        );
    }

    /// The largest search answer still fits one host frame: 4 MiB of matches, each a 512-character
    /// line of control characters (six bytes each on the wire) with ranges, plus the longest request id
    /// and a capped regex error (lane C review).
    #[test]
    fn a_worst_case_search_answer_fits_one_host_frame() {
        use goat2_contracts::project_search::{
            ProjectContentMatch, ProjectContentMatchRange, ProjectSearchContentsResult,
        };
        let line = "\u{1}".repeat(512);
        let one = ProjectContentMatch {
            path: goat2_contracts::ProjectText::parse(&"p".repeat(255)).unwrap(),
            line_number: 1,
            line_content: line,
            match_ranges: (0..512)
                .map(|i| ProjectContentMatchRange {
                    start: i,
                    end: i + 1,
                })
                .collect(),
        };
        let mut budget = search::Budget::default();
        let mut matches = Vec::new();
        while budget.take(&one) {
            matches.push(one.clone());
        }
        let result = ProjectSearchContentsResult {
            matches,
            truncated: true,
            regex_fallback_error: Some("\u{1}".repeat(search::REGEX_ERROR_MAX_UTF16)),
        };
        let frame = goat2_contracts::HostFrame::command_ok(
            "r".repeat(goat2_contracts::limits::CLIENT_FRAME_ID_MAX_UTF16),
            goat2_contracts::CommandValue {
                workspace_search_contents: Some(Box::new(result)),
                ..Default::default()
            },
        );
        let size = serde_json::to_vec(&frame).unwrap().len();
        assert!(
            size <= goat2_contracts::limits::HOST_FRAME_MAX_BYTES,
            "{size}"
        );
    }

    /// An answer's entries or matches stop at
    /// [goat2_contracts::limits::WORKSPACE_SEARCH_RESULT_MAX_BYTES] of serialized JSON, escaping
    /// counted: the item that would cross it is refused (the answer then says `truncated`).
    #[test]
    fn an_answer_budget_counts_serialized_bytes_up_to_its_bound() {
        let max = goat2_contracts::limits::WORKSPACE_SEARCH_RESULT_MAX_BYTES;
        // Control characters serialize as six bytes each (\u0001): 100 KiB of them is 600 KiB.
        let item = "\u{1}".repeat(100 * 1024);
        let size = serde_json::to_vec(&item).unwrap().len() + 1;
        assert!(size > 6 * 100 * 1024);
        let mut budget = search::Budget::default();
        for _ in 0..max / size {
            assert!(budget.take(&item));
        }
        assert!(!budget.take(&item), "the item past the bound is refused");
        assert!(budget.take(&"x"), "a small item still fits under it");
    }

    // `anchored` and symlinks are unix-only (files/mod.rs); the test is too, so this crate's unit
    // tests build on Windows.
    #[cfg(unix)]
    #[test]
    fn a_read_refuses_an_ancestor_swapped_for_a_link() {
        use super::super::anchored;
        let (_d, cwd) = ws(&[("a/f.txt", b"inside")]);
        let root = Path::new(&cwd);
        let outside = tempfile::tempdir().unwrap();
        std::fs::create_dir(outside.path().join("a")).unwrap();
        std::fs::write(outside.path().join("a/f.txt"), "secret").unwrap();
        let rel = Path::new("a/f.txt");
        let mut text = String::new();
        std::io::Read::read_to_string(
            &mut anchored::open_file_in(&anchored::open_root(root).unwrap(), rel).unwrap(),
            &mut text,
        )
        .unwrap();
        assert_eq!(text, "inside");
        std::fs::remove_dir_all(root.join("a")).unwrap();
        std::os::unix::fs::symlink(outside.path().join("a"), root.join("a")).unwrap();
        assert!(anchored::open_file_in(&anchored::open_root(root).unwrap(), rel).is_err());
        std::fs::create_dir(root.join("b")).unwrap();
        std::os::unix::fs::symlink(outside.path().join("a/f.txt"), root.join("b/f.txt")).unwrap();
        assert!(
            anchored::open_file_in(&anchored::open_root(root).unwrap(), Path::new("b/f.txt"))
                .is_err()
        );
        // Review on 0b8e879b3: the root itself is walked from "/" without links, so a folder above
        // it swapped for a link to another tree after the root was resolved is refused.
        let base = tempfile::tempdir().unwrap();
        let base = std::fs::canonicalize(base.path()).unwrap();
        std::fs::create_dir_all(base.join("up/ws")).unwrap();
        let ws_root = base.join("up/ws");
        assert!(anchored::open_root(&ws_root).is_ok());
        std::fs::create_dir_all(base.join("other/ws")).unwrap();
        std::fs::rename(base.join("up"), base.join("up.moved")).unwrap();
        std::os::unix::fs::symlink(base.join("other"), base.join("up")).unwrap();
        assert!(anchored::open_root(&ws_root).is_err());
        // Review on 4bce109aa: a held root keeps reading the folder that was resolved when a real
        // folder from elsewhere is moved into its path.
        std::fs::write(base.join("up.moved/ws/f.txt"), "inside").unwrap();
        std::fs::remove_file(base.join("up")).unwrap();
        std::fs::rename(base.join("up.moved"), base.join("up")).unwrap();
        let held = anchored::open_root(&ws_root).unwrap();
        std::fs::rename(base.join("up/ws"), base.join("ws.away")).unwrap();
        std::fs::write(base.join("other/ws/f.txt"), "secret").unwrap();
        std::fs::rename(base.join("other/ws"), base.join("up/ws")).unwrap();
        let mut text = String::new();
        std::io::Read::read_to_string(
            &mut anchored::open_file_in(&held, Path::new("f.txt")).unwrap(),
            &mut text,
        )
        .unwrap();
        assert_eq!(text, "inside");
        // Review on a33658bed: a real folder moved into the root's path between opening the named
        // path and resolving it is refused.
        let named = base.join("up/ws");
        let swapped = anchored::hold_root_with(&named, || {
            std::fs::rename(base.join("up/ws"), base.join("ws.second")).unwrap();
            std::fs::rename(base.join("ws.away"), base.join("up/ws")).unwrap();
        });
        assert!(swapped.is_err());
        assert!(anchored::hold_root(&named).is_ok());
    }
}

// Its callers are unix-only tests (symlinks).
#[cfg_attr(not(unix), allow(dead_code))]
fn names(entries: &[WorkspaceEntry]) -> Vec<(String, WorkspaceEntryKind, bool)> {
    entries
        .iter()
        .map(|e| (e.path.clone(), e.kind, e.ignored == Some(true)))
        .collect()
}

#[cfg(unix)]
#[test]
fn lists_one_level_like_v1_with_links_checked_and_git_hidden() {
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("w");
    write(&root.join("b.txt"), "b");
    write(&root.join("a/inner.txt"), "i");
    write(&root.join(".git/HEAD"), "ref: refs/heads/main\n");
    write(&dir.path().join("outside.txt"), "o");
    symlink(root.join("b.txt"), root.join("link-file")).unwrap();
    symlink(root.join("a"), root.join("link-dir")).unwrap();
    symlink(dir.path().join("outside.txt"), root.join("link-out")).unwrap();
    symlink(root.join(".git"), root.join("link-git")).unwrap();
    symlink(root.join("missing"), root.join("link-broken")).unwrap();
    // A link back up to the root would let "Expand all folders" loop.
    symlink(&root, root.join("a/loop")).unwrap();
    let svc = service();
    let cwd = root.to_str().unwrap();
    let top = svc.list(cwd, "").unwrap();
    assert!(!top.truncated);
    assert_eq!(
        names(&top.entries),
        vec![
            ("a".into(), WorkspaceEntryKind::Directory, false),
            ("b.txt".into(), WorkspaceEntryKind::File, false),
            ("link-dir".into(), WorkspaceEntryKind::Directory, false),
            ("link-file".into(), WorkspaceEntryKind::File, false),
        ]
    );
    let inner = svc.list(cwd, "a").unwrap();
    assert_eq!(
        names(&inner.entries),
        vec![("a/inner.txt".into(), WorkspaceEntryKind::File, false)]
    );
    // Through a link the folder still lists (paths keep the name it was reached by).
    let through = svc.list(cwd, "link-dir").unwrap();
    assert_eq!(through.entries[0].path, "link-dir/inner.txt");
    // Refused: .git, leaving the root, a missing folder.
    for bad in [".git", "link-git", "../", "a/../../x"] {
        assert_eq!(
            svc.list(cwd, bad).unwrap_err().reason(),
            "directory_list_failed",
            "{bad}"
        );
    }
    let missing = svc.list(cwd, "nope").unwrap_err();
    assert_eq!(
        missing.to_command_error().code,
        goat2_contracts::AgentSurfaceErrorCode::NotFound
    );
}

/// v1's own call (`WorkspaceEntries.ts:565-577`): which of `paths` git reports as ignored.
fn check_ignore(
    root: &Path,
    git_root: &str,
    prefix: &str,
    paths: &[String],
) -> Option<Vec<String>> {
    use std::io::Write;
    let mut child = goat2_host_testkit::git()
        .args([
            "-c",
            "core.fsmonitor=false",
            "check-ignore",
            "-z",
            "--stdin",
        ])
        .current_dir(root.join(git_root))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    let input: String = paths
        .iter()
        .map(|p| format!("./{}\0", &p[prefix.len()..]))
        .collect();
    child.stdin.take()?.write_all(input.as_bytes()).ok()?;
    let out = child.wait_with_output().ok()?;
    if !matches!(out.status.code(), Some(0 | 1)) {
        return None;
    }
    let text = String::from_utf8(out.stdout).ok()?;
    Some(
        text.split('\0')
            .filter(|s| !s.is_empty())
            .map(|s| format!("{prefix}{}", s.trim_start_matches("./")))
            .collect(),
    )
}

/// PRD done criterion 4: ignore labels equal GOAT v1's (git check-ignore) on every listed path.
#[cfg(unix)]
#[test]
fn ignore_labels_equal_git_check_ignore_on_every_listed_path() {
    if !has_git() {
        eprintln!("skipped: git is not installed");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    std::fs::create_dir_all(&root).unwrap();
    assert!(git(&root, &["init", "-q"]));
    write(
        &root.join(".gitignore"),
        "# build\n/target\nnode_modules/\n*.log\n!keep.log\nbuild/\ndocs/**/*.tmp\n\\#hash\n  \nvendor/*\n!vendor/keep/\nonly-dir/\n",
    );
    write(&root.join(".git/info/exclude"), "secret.env\n");
    write(&root.join("src/main.rs"), "fn main(){}");
    write(&root.join("src/debug.log"), "x");
    write(&root.join("src/keep.log"), "x");
    write(
        &root.join("src/.gitignore"),
        "generated/\n!important.log\n/local-only\n",
    );
    write(&root.join("src/important.log"), "x");
    write(&root.join("src/generated/out.rs"), "x");
    write(&root.join("src/local-only"), "x");
    write(&root.join("src/deep/local-only"), "x");
    write(&root.join("target/debug/app"), "x");
    write(&root.join("node_modules/pkg/index.js"), "x");
    write(
        &root.join("build/tracked.txt"),
        "tracked under an ignored folder",
    );
    write(&root.join("build/untracked.txt"), "x");
    write(&root.join("docs/a/b/c.tmp"), "x");
    write(&root.join("docs/a/b/c.md"), "x");
    write(&root.join("docs/x.tmp"), "x");
    write(&root.join("#hash"), "x");
    write(&root.join("vendor/drop/x.go"), "x");
    write(&root.join("vendor/keep/x.go"), "x");
    write(&root.join("vendor/file.go"), "x");
    write(&root.join("secret.env"), "x");
    write(&root.join("tracked.log"), "tracked though *.log");
    write(&root.join("Mixed.LOG"), "case differs");
    write(
        &root.join("only-dir"),
        "a file named like a folder-only pattern",
    );
    // A nested clone (not linked by the outer index) and a real submodule.
    let nested = root.join("nested-clone");
    std::fs::create_dir_all(&nested).unwrap();
    assert!(git(&nested, &["init", "-q"]));
    write(&nested.join(".gitignore"), "inner.out\n");
    write(&nested.join("inner.out"), "x");
    write(&nested.join("a.log"), "x");
    let upstream = dir.path().join("upstream");
    std::fs::create_dir_all(&upstream).unwrap();
    assert!(git(&upstream, &["init", "-q"]));
    write(&upstream.join(".gitignore"), "*.cache\n");
    write(&upstream.join("lib.rs"), "x");
    assert!(git(&upstream, &["add", "-A"]));
    assert!(git(&upstream, &["commit", "-qm", "u"]));
    assert!(git(
        &root,
        &["submodule", "add", "-q", upstream.to_str().unwrap(), "sub"]
    ));
    write(&root.join("sub/x.cache"), "x");
    write(&root.join("sub/y.log"), "x");
    assert!(git(
        &root,
        &["add", "-f", "build/tracked.txt", "tracked.log"]
    ));
    assert!(git(&root, &["add", "src/main.rs", ".gitignore"]));
    assert!(git(&root, &["commit", "-qm", "c"]));

    let svc = service();
    let cwd = root.to_str().unwrap();
    let mut compared = 0;
    let mut ignored_seen = 0;
    let mut stack = vec![String::new()];
    while let Some(folder) = stack.pop() {
        let listing = svc.list(cwd, &folder).unwrap();
        let paths: Vec<String> = listing.entries.iter().map(|e| e.path.clone()).collect();
        // v1 switched to the submodule's own repository for paths inside it.
        let (git_root, prefix) = if folder == "sub" || folder.starts_with("sub/") {
            ("sub", "sub/")
        } else {
            ("", "")
        };
        let expected = check_ignore(&root, git_root, prefix, &paths).expect("git check-ignore ran");
        for entry in &listing.entries {
            let want = expected.contains(&entry.path);
            assert_eq!(
                entry.ignored == Some(true),
                want,
                "{} (folder {folder:?})",
                entry.path
            );
            compared += 1;
            ignored_seen += usize::from(want);
            if entry.kind == WorkspaceEntryKind::Directory {
                stack.push(entry.path.clone());
            }
        }
    }
    eprintln!("parity: compared {compared} paths, {ignored_seen} ignored");
    assert!(compared >= 40, "compared {compared} paths");
    assert!(ignored_seen >= 15, "only {ignored_seen} ignored paths");
}

#[test]
fn index_reader_handles_versions_two_to_four() {
    if !has_git() {
        return;
    }
    for version in ["2", "3", "4"] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        assert!(git(root, &["init", "-q"]));
        for path in [
            "a.txt",
            "dir/b.txt",
            "dir/sub/c.txt",
            "dir-x/d.txt",
            "zz/longer/name/e.txt",
        ] {
            write(&root.join(path), "x");
        }
        assert!(git(root, &["add", "-A"]));
        assert!(git(root, &["update-index", "--index-version", version]));
        let repo = ignore_rules::Repo::discover(root).unwrap();
        let data = std::fs::read(repo.git_dir.join("index")).unwrap();
        let index = ignore_rules::Index::parse(&data, 20).unwrap_or_else(|| panic!("v{version}"));
        for tracked in [
            "a.txt",
            "dir",
            "dir/sub",
            "dir/sub/c.txt",
            "dir-x",
            "zz/longer",
        ] {
            assert!(index.tracks(tracked), "v{version} {tracked}");
        }
        for untracked in ["b.txt", "di", "dir/s", "zz/long"] {
            assert!(!index.tracks(untracked), "v{version} {untracked}");
        }
    }
}

/// A backend that records calls, for the hub's sharing rules.
#[derive(Default, Clone)]
struct Recorder(Arc<Mutex<Vec<String>>>, Arc<Mutex<Option<watch::Sink>>>);

impl WatchBackend for Recorder {
    fn watch(&mut self, dir: &Path) -> std::io::Result<()> {
        if dir.ends_with("refuse") {
            return Err(std::io::Error::other("no"));
        }
        self.0.lock().unwrap().push(format!("+{}", dir.display()));
        Ok(())
    }
    fn unwatch(&mut self, dir: &Path) -> std::io::Result<()> {
        self.0.lock().unwrap().push(format!("-{}", dir.display()));
        Ok(())
    }
}

fn recording_hub() -> (Arc<WatchHub>, Recorder) {
    let rec = Recorder::default();
    let made = rec.clone();
    let hub = WatchHub::new(Box::new(move |sink| {
        *made.1.lock().unwrap() = Some(sink);
        Ok(Box::new(made.clone()) as Box<dyn WatchBackend>)
    }));
    (hub, rec)
}

fn wanted(pairs: &[(&str, &str)]) -> HashMap<String, PathBuf> {
    pairs
        .iter()
        .map(|(r, d)| ((*r).to_owned(), PathBuf::from(d)))
        .collect()
}

/// A recording backend that, like notify's FSEvents one, loses events whenever its set changes.
#[derive(Default, Clone)]
struct LossyRecorder(Recorder);

impl WatchBackend for LossyRecorder {
    fn watch(&mut self, dir: &Path) -> std::io::Result<()> {
        self.0.watch(dir)
    }
    fn unwatch(&mut self, dir: &Path) -> std::io::Result<()> {
        self.0.unwatch(dir)
    }
    fn loses_events_on_change(&self) -> bool {
        true
    }
}

/// Owner (R-E, macOS): a backend restart after a watch-set change is not event loss to report as
/// Overflow; every subscriber is told to reread exactly its open folders, on every OS.
#[test]
fn a_lossy_restart_rereads_exactly_the_open_folders_of_each_tab() {
    let rec = LossyRecorder::default();
    let made = rec.clone();
    let hub = WatchHub::new(Box::new(move |sink| {
        *(made.0).1.lock().unwrap() = Some(sink);
        Ok(Box::new(made.clone()) as Box<dyn WatchBackend>)
    }));
    let (mut a, mut a_rx) = hub.subscribe();
    let (mut b, mut b_rx) = hub.subscribe();
    let (_, failed) = a.set(wanted(&[("", "/r"), ("src", "/r/src"), ("x", "/r/refuse")]));
    assert_eq!(failed, vec!["x".to_owned()]);
    assert_eq!(
        a_rx.try_recv().unwrap(),
        Change::Dirs(vec!["".into(), "src".into()]),
        "a folder that could not be watched is not reread"
    );
    b.set(wanted(&[("lib", "/r/lib")]));
    assert_eq!(
        a_rx.try_recv().unwrap(),
        Change::Dirs(vec!["".into(), "src".into()])
    );
    assert_eq!(b_rx.try_recv().unwrap(), Change::Dirs(vec!["lib".into()]));
    // Unchanged set: no restart, nothing to reread.
    a.set(wanted(&[("", "/r"), ("src", "/r/src")]));
    assert!(a_rx.try_recv().is_err() && b_rx.try_recv().is_err());
    // A real loss the backend reports is still Overflow.
    let sink = (rec.0).1.lock().unwrap().clone().unwrap();
    sink(RawEvent::Overflow);
    assert_eq!(a_rx.try_recv().unwrap(), Change::Overflow);
    assert_eq!(b_rx.try_recv().unwrap(), Change::Overflow);
}

#[test]
fn one_os_watch_per_open_folder_shared_by_tabs_and_none_when_closed() {
    let (hub, rec) = recording_hub();
    assert_eq!(hub.watch_count(), 0, "nothing is watched before a tab asks");
    let (mut a, mut a_rx) = hub.subscribe();
    let (mut b, mut b_rx) = hub.subscribe();
    assert!(
        rec.1.lock().unwrap().is_none(),
        "no OS watcher before the first folder"
    );
    let (added, failed) = a.set(wanted(&[("", "/r"), ("src", "/r/src"), ("x", "/r/refuse")]));
    assert_eq!(
        (added, failed),
        (vec!["".to_owned(), "src".to_owned()], vec!["x".to_owned()])
    );
    let (added, _) = b.set(wanted(&[("src", "/r/src")]));
    assert_eq!(added, vec!["src".to_owned()]);
    assert_eq!(hub.watch_count(), 2);
    assert_eq!(
        rec.0
            .lock()
            .unwrap()
            .iter()
            .filter(|c| c.starts_with('+'))
            .count(),
        2
    );

    let sink = rec.1.lock().unwrap().clone().unwrap();
    sink(RawEvent::Paths {
        paths: vec![PathBuf::from("/r/src/new.rs")],
        kind: PathChange::Listing,
    });
    assert_eq!(a_rx.try_recv().unwrap(), Change::Dirs(vec!["src".into()]));
    assert_eq!(b_rx.try_recv().unwrap(), Change::Dirs(vec!["src".into()]));
    // A file's content written reaches its folder (an open viewer and the git colours follow, S14);
    // a metadata-only change does not (reading can touch times), except for an ignore file.
    sink(RawEvent::Paths {
        paths: vec![PathBuf::from("/r/src/new.rs")],
        kind: PathChange::Content,
    });
    assert_eq!(a_rx.try_recv().unwrap(), Change::Dirs(vec!["src".into()]));
    assert_eq!(b_rx.try_recv().unwrap(), Change::Dirs(vec!["src".into()]));
    sink(RawEvent::Paths {
        paths: vec![PathBuf::from("/r/src/new.rs")],
        kind: PathChange::Metadata,
    });
    assert!(a_rx.try_recv().is_err());
    assert!(b_rx.try_recv().is_err());
    sink(RawEvent::Paths {
        paths: vec![PathBuf::from("/r/.gitignore")],
        kind: PathChange::Metadata,
    });
    // An ignore file changes labels in every open folder below it.
    assert_eq!(
        a_rx.try_recv().unwrap(),
        Change::Dirs(vec!["".into(), "src".into()])
    );
    assert_eq!(b_rx.try_recv().unwrap(), Change::Dirs(vec!["src".into()]));
    assert!(b_rx.try_recv().is_err());
    // Unwatched folders say nothing.
    sink(RawEvent::Paths {
        paths: vec![PathBuf::from("/r/other/f")],
        kind: PathChange::Listing,
    });
    assert!(a_rx.try_recv().is_err());

    // Closing a folder in one tab keeps the watch the other tab still needs.
    a.set(wanted(&[("", "/r")]));
    assert_eq!(hub.watch_count(), 2);
    drop(b);
    assert_eq!(hub.watch_count(), 1);
    drop(a);
    assert_eq!(hub.watch_count(), 0);
    let calls = rec.0.lock().unwrap().clone();
    assert!(
        calls.contains(&"-/r/src".to_owned()) && calls.contains(&"-/r".to_owned()),
        "{calls:?}"
    );
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn the_platform_watcher_reports_changes_in_open_folders_only() {
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    std::fs::create_dir_all(root.join("src/closed")).unwrap();
    let svc = service();
    assert_eq!(svc.hub.watch_count(), 0);
    let cwd = root.to_str().unwrap().to_owned();
    let (resolved, failed) = svc.resolve_watch(&cwd, &["".into(), "src".into(), "gone".into()]);
    assert_eq!(failed, vec!["gone".to_owned()]);
    let (mut sub, mut rx) = svc.hub.subscribe();
    let (added, refused) = sub.set(resolved);
    assert!(refused.is_empty());
    assert_eq!(added, vec!["".to_owned(), "src".to_owned()]);
    assert_eq!(svc.hub.watch_count(), 2);

    std::fs::write(root.join("src/closed/deep.txt"), "x").unwrap();
    std::fs::write(root.join("src/new.rs"), "x").unwrap();
    let change = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        change,
        Change::Dirs(vec!["src".into()]),
        "only the open folder hears it"
    );
    std::fs::remove_file(root.join("src/new.rs")).unwrap();
    let change = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(change, Change::Dirs(vec!["src".into()]));
    drop(sub);
    assert_eq!(svc.hub.watch_count(), 0);
}

/// Walks every folder of §root§ (no submodules) and checks each label against git; returns
/// (paths compared, ignored).
fn assert_parity(svc: &FilesService, root: &Path) -> (usize, usize) {
    let cwd = root.to_str().unwrap();
    let (mut compared, mut ignored) = (0, 0);
    let mut stack = vec![String::new()];
    while let Some(folder) = stack.pop() {
        let listing = svc.list(cwd, &folder).unwrap();
        let paths: Vec<String> = listing.entries.iter().map(|e| e.path.clone()).collect();
        let expected = check_ignore(root, "", "", &paths).expect("git check-ignore ran");
        for entry in &listing.entries {
            let want = expected.contains(&entry.path);
            assert_eq!(
                entry.ignored == Some(true),
                want,
                "{} (folder {folder:?})",
                entry.path
            );
            compared += 1;
            ignored += usize::from(want);
            if entry.kind == WorkspaceEntryKind::Directory {
                stack.push(entry.path.clone());
            }
        }
    }
    (compared, ignored)
}

fn repo_with(files: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    assert!(git(dir.path(), &["init", "-q"]));
    for (path, text) in files {
        write(&dir.path().join(path), text);
    }
    dir
}

/// Review probes on 00fd75a: repo-local excludesFile, literal braces, a symlinked .gitignore.
#[cfg(unix)]
#[test]
fn parity_with_repo_excludes_literal_braces_and_symlinked_gitignore() {
    if !has_git() {
        return;
    }
    let dir = repo_with(&[
        (".gitignore", "a{b}.txt\n{x,y}.md\n"),
        ("a{b}.txt", "x"),
        ("ab.txt", "x"),
        ("x.md", "x"),
        ("{x,y}.md", "x"),
        ("local-excludes", "*.secret\n"),
        ("k.secret", "x"),
        ("linked/real.ignore", "*.dat\n"),
        ("linked/a.dat", "x"),
    ]);
    let root = dir.path();
    std::os::unix::fs::symlink(
        root.join("linked/real.ignore"),
        root.join("linked/.gitignore"),
    )
    .unwrap();
    assert!(git(
        root,
        &["config", "core.excludesFile", "local-excludes"]
    ));
    let svc = service();
    let (compared, ignored) = assert_parity(&svc, root);
    assert!(compared >= 9 && ignored >= 3, "{compared} {ignored}");
}

#[test]
fn parity_follows_a_changed_core_ignorecase() {
    if !has_git() {
        return;
    }
    let dir = repo_with(&[
        (".gitignore", "*.log\nBuild/\n"),
        ("A.LOG", "x"),
        ("build/x", "x"),
    ]);
    let svc = service();
    assert!(git(dir.path(), &["config", "core.ignorecase", "false"]));
    assert_parity(&svc, dir.path());
    assert!(git(dir.path(), &["config", "core.ignorecase", "true"]));
    let (_, ignored) = assert_parity(&svc, dir.path());
    assert!(
        ignored >= 2,
        "case-insensitive matching now ignores A.LOG and build/"
    );
}

/// Split and sparse indexes are not read here: the listing asks git, so tracked files stay unlabelled.
#[test]
fn parity_with_split_and_sparse_indexes() {
    if !has_git() {
        return;
    }
    let dir = repo_with(&[
        (".gitignore", "*.log\nout/\n"),
        ("kept.log", "tracked"),
        ("out/t.txt", "tracked"),
        ("b.log", "x"),
        ("cone/x.log", "x"),
    ]);
    let root = dir.path();
    assert!(git(
        root,
        &[
            "add",
            "-f",
            "kept.log",
            "out/t.txt",
            ".gitignore",
            "cone/x.log"
        ]
    ));
    assert!(git(root, &["commit", "-qm", "c"]));
    assert!(git(root, &["update-index", "--split-index"]));
    write(&root.join("new.log"), "x");
    let svc = service();
    assert_parity(&svc, root);
    let listing = svc.list(root.to_str().unwrap(), "").unwrap();
    let kept = listing
        .entries
        .iter()
        .find(|e| e.path == "kept.log")
        .unwrap();
    assert_eq!(kept.ignored, None, "tracked under a split index");
    assert!(git(root, &["update-index", "--no-split-index"]));
    if git(
        root,
        &["sparse-checkout", "set", "--cone", "--sparse-index", "out"],
    ) {
        assert_parity(&svc, root);
    }
}

#[cfg(unix)]
#[test]
fn a_root_inside_git_or_a_file_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    write(&dir.path().join("repo/.git/objects/x"), "x");
    write(&dir.path().join("repo/file.txt"), "x");
    let svc = service();
    let inside = dir.path().join("repo/.git/objects");
    assert_eq!(
        svc.list(inside.to_str().unwrap(), "").unwrap_err().reason(),
        "directory_list_failed"
    );
    let cwd = dir.path().join("repo");
    let (wanted, failed) =
        svc.resolve_watch(cwd.to_str().unwrap(), &["file.txt".into(), "".into()]);
    assert_eq!(failed, vec!["file.txt".to_owned()]);
    assert_eq!(wanted.len(), 1);
}

#[test]
fn an_ancestor_gitignore_edit_reaches_open_descendants() {
    let (hub, rec) = recording_hub();
    let (mut a, mut rx) = hub.subscribe();
    a.set(wanted(&[
        ("", "/r"),
        ("src", "/r/src"),
        ("src/deep", "/r/src/deep"),
    ]));
    let sink = rec.1.lock().unwrap().clone().unwrap();
    sink(RawEvent::Paths {
        paths: vec![PathBuf::from("/r/src/.gitignore")],
        kind: PathChange::Metadata,
    });
    assert_eq!(
        rx.try_recv().unwrap(),
        Change::Dirs(vec!["src".into(), "src/deep".into()])
    );
}

/// Review probe on 00fd75a: a watched folder removed and made again is watched again.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_recreated_folder_is_watched_again() {
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    std::fs::create_dir_all(root.join("src")).unwrap();
    let svc = service();
    let cwd = root.to_str().unwrap().to_owned();
    let (mut sub, mut rx) = svc.hub.subscribe();
    let set = || svc.resolve_watch(&cwd, &["".into(), "src".into()]).0;
    sub.set(set());
    std::fs::remove_dir(root.join("src")).unwrap();
    let seen = drain(&mut rx, Duration::from_millis(500), Duration::from_secs(2)).await;
    assert!(
        seen.iter()
            .any(|c| *c == Change::Dirs(vec!["".into(), "src".into()])
                || *c == Change::Dirs(vec!["src".into()])),
        "the removal is reported: {seen:?}"
    );
    assert!(
        seen.contains(&Change::Missing(vec!["src".into()])),
        "and src is reported missing: {seen:?}"
    );
    std::fs::create_dir_all(root.join("src")).unwrap();
    // The parent's event names the lost folder: it is registered again and reported, no new set needed.
    let seen = drain(&mut rx, Duration::from_millis(500), Duration::from_secs(2)).await;
    assert!(
        seen.contains(&Change::Dirs(vec!["src".into()])),
        "re-armed and reported so the client reads it again: {seen:?}"
    );
    let (added, failed) = sub.set(set());
    assert!(
        failed.is_empty() && added.is_empty(),
        "nothing left to re-arm"
    );
    std::fs::write(root.join("src/new.rs"), "x").unwrap();
    let change = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(change, Change::Dirs(vec!["src".into()]));
}

/// S14 on 956edd6: an append to a file in an open folder reaches the subscriber (an open viewer rereads,
/// the tree's git colours follow), with the real OS watcher; reading the file reports nothing.
/// Ignored by default on macOS (owner ruling 2026-11-30): FSEvents is one queue per Mac, and a busy
/// fseventsd delivers late or not within any bound (macbookpro2: an append reached a plain FSEventStream
/// client after 6 s, 19 s, then not within 60 s). Lane G's Dev gate on mac-studio runs it explicitly
/// (--ignored) every build; the mapping itself is tested on every OS below. Keep this test's path stable.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[cfg_attr(
    target_os = "macos",
    ignore = "real FSEvents delivery has no bound on a busy Mac; lane G's Dev gate runs it with --ignored"
)]
#[tokio::test]
async fn an_append_to_a_file_in_an_open_folder_is_reported_and_a_read_is_not() {
    use std::io::Write;
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    std::fs::create_dir_all(root.join("docs")).unwrap();
    std::fs::write(root.join("docs/notes.md"), "one\n").unwrap();
    let svc = service();
    let cwd = root.to_str().unwrap().to_owned();
    let (mut sub, mut rx) = svc.hub.subscribe();
    sub.set(svc.resolve_watch(&cwd, &["docs".into()]).0);
    // Settle first: macOS restarts its stream on a watch-set change and asks for a reread of the open
    // folders, and FSEvents may still deliver the fixture's own creation, late under load (R-D gate on
    // macbookpro2): 2 s quiet, at most 15 s.
    let _ = drain(&mut rx, Duration::from_secs(2), Duration::from_secs(15)).await;
    // Reading touches nothing a subscriber shows.
    let _ = std::fs::read_to_string(root.join("docs/notes.md")).unwrap();
    let quiet = drain(&mut rx, Duration::from_secs(1), Duration::from_secs(2)).await;
    assert!(quiet.is_empty(), "a read is not a change: {quiet:?}");
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(root.join("docs/notes.md"))
        .unwrap();
    file.write_all(b"two\n").unwrap();
    drop(file);
    let change = tokio::time::timeout(Duration::from_secs(30), rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(change, Change::Dirs(vec!["docs".into()]));
    // A size-only change (truncate) is a write too (review on f73186f93: the FSEvents edge).
    let _ = drain(&mut rx, Duration::from_secs(2), Duration::from_secs(15)).await;
    std::fs::OpenOptions::new()
        .write(true)
        .open(root.join("docs/notes.md"))
        .unwrap()
        .set_len(2)
        .unwrap();
    let change = tokio::time::timeout(Duration::from_secs(30), rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(change, Change::Dirs(vec!["docs".into()]));
}

/// What notify 8.2 makes of the OS events, on every OS: an append or truncate is a content write
/// (FSEvents ItemIsFile|ItemModified 0x11000, inotify IN_MODIFY), which reaches the open folder; a
/// read (Access) and a metadata-only change are not; a rescan flag is Overflow.
#[test]
fn os_events_map_writes_to_content_and_reads_to_nothing() {
    use notify::event::{AccessKind, DataChange, Flag, MetadataKind, ModifyKind};
    use notify::{Event, EventKind};
    let p = PathBuf::from("/r/docs/notes.md");
    let ev = |kind| Event::new(kind).add_path(p.clone());
    let paths = |e: Event| match watch::classify(e) {
        RawEvent::Paths { paths, kind } => Some((paths, kind)),
        RawEvent::Overflow => None,
    };
    assert_eq!(
        paths(ev(EventKind::Modify(ModifyKind::Data(DataChange::Content)))),
        Some((vec![p.clone()], PathChange::Content))
    );
    assert_eq!(
        paths(ev(EventKind::Modify(ModifyKind::Metadata(
            MetadataKind::Any
        )))),
        Some((vec![p.clone()], PathChange::Metadata))
    );
    assert_eq!(
        paths(ev(EventKind::Access(AccessKind::Read))),
        Some((Vec::new(), PathChange::Metadata))
    );
    assert_eq!(
        paths(ev(EventKind::Modify(ModifyKind::Any))),
        Some((vec![p.clone()], PathChange::Listing)),
        "Windows reports a write as Modify(Any): the folder is reread"
    );
    assert_eq!(paths(ev(EventKind::Any).set_flag(Flag::Rescan)), None);
}

/// Review round 2 probes on c0216a1: a BOM, config includes, and config.worktree without worktreeConfig.
#[test]
fn parity_with_bom_config_include_and_inactive_worktree_config() {
    if !has_git() {
        return;
    }
    let dir = repo_with(&[
        (".gitignore", "\u{feff}*.bom\n"),
        ("a.bom", "x"),
        ("extra.cfg", "[core]\n\texcludesFile = included-excludes\n"),
        ("included-excludes", "*.inc\n"),
        ("b.inc", "x"),
        ("worktree-excludes", "*.wt\n"),
        ("c.wt", "x"),
    ]);
    let root = dir.path();
    assert!(git(root, &["config", "include.path", "../extra.cfg"]));
    // Present but inactive: git reads config.worktree only with extensions.worktreeConfig.
    write(
        &root.join(".git/config.worktree"),
        "[core]\n\texcludesFile = worktree-excludes\n",
    );
    let svc = service();
    let (_, ignored) = assert_parity(&svc, root);
    assert!(
        ignored >= 2,
        "the BOM pattern and the included excludes file apply ({ignored})"
    );
}

/// Review round 2 probe: a watched folder replaced by one atomic rename is watched again at once.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_folder_replaced_by_rename_is_watched_again_without_a_new_set() {
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::create_dir_all(root.join("incoming")).unwrap();
    let svc = service();
    let cwd = root.to_str().unwrap().to_owned();
    let (mut sub, mut rx) = svc.hub.subscribe();
    sub.set(svc.resolve_watch(&cwd, &["".into(), "src".into()]).0);
    std::fs::rename(root.join("incoming"), root.join("src")).unwrap();
    // Changes for the rename, then the re-arm's own "read src again".
    while tokio::time::timeout(Duration::from_millis(500), rx.recv())
        .await
        .is_ok()
    {}
    std::fs::write(root.join("src/new.rs"), "x").unwrap();
    let change = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        change,
        Change::Dirs(vec!["src".into()]),
        "the new folder is watched"
    );
    assert_eq!(svc.hub.watch_count(), 2);
    drop(sub);
    assert_eq!(svc.hub.watch_count(), 0);
}

/// Final review probes on 7181c7c: braces inside a class, an unclosed class.
#[cfg(unix)]
#[test]
fn parity_with_bracket_classes_and_an_unclosed_bracket() {
    if !has_git() {
        return;
    }
    let dir = repo_with(&[
        (
            ".gitignore",
            "[{].log\nbroken[\n[!a]x.txt\n[]]y.txt\n[[:digit:]}].dat\nx/***/a.tmp\nq***r.tmp\n",
        ),
        // Review on 10be4bc: a negated leading "**/" keeps its recursion.
        ("keep/.gitignore", "*.tmp\n!**/keep.tmp\n"),
        ("keep/keep.tmp", "x"),
        ("keep/a/b/keep.tmp", "x"),
        ("keep/a/b/other.tmp", "x"),
        // Review on 85722d4: git trims the trailing space first, so "**" is a whole segment.
        ("sp/.gitignore", "x/** \n!x/y/\n"),
        ("sp/x/y/z.txt", "x"),
        ("sp/x/w.txt", "x"),
        ("sp/x/y/q/r.txt", "x"),
        ("esc/.gitignore", "e\\ \n"),
        ("esc/e ", "x"),
        ("esc/e", "x"),
        // Review on 020b81a: "\/" is a plain "/" to git, so "**" before it is still a whole segment.
        ("es2/.gitignore", "x/**\\/a.tmp\nfoo\\/\n"),
        ("es2/x/a.tmp", "x"),
        ("es2/x/y/a.tmp", "x"),
        ("es2/x/y/z/a.tmp", "x"),
        ("es2/foo/f.txt", "x"),
        ("es3/.gitignore", "**\\/b.tmp\n!**\\/keep\\/c.tmp\n*.c\n"),
        ("es3/b.tmp", "x"),
        ("es3/q/b.tmp", "x"),
        ("es3/q/r/b.tmp", "x"),
        ("es3/q/keep/c.tmp", "x"),
        ("es3/q/keep/d.c", "x"),
        // Review on 4535504: a leading "\/" is no anchor to git; such a pattern matches nothing.
        ("es4/.gitignore", "\\/foo\n!\\/bar\n*.b\n"),
        ("es4/foo", "x"),
        ("es4/bar.b", "x"),
        // Review on 1125d60: an escaped backslash before the folder mark names a folder "foo\".
        ("es5/.gitignore", "foo\\\\/\nbar\\\\\n"),
        ("es5/foo\\/f.txt", "x"),
        ("es5/fooX/f.txt", "x"),
        ("es5/foo/f.txt", "x"),
        ("es5/bar\\", "x"),
        ("{.log", "x"),
        ("x/a.tmp", "x"),
        ("x/y/z/a.tmp", "x"),
        ("qzr.tmp", "x"),
        ("\\.log", "x"),
        ("\\.dat", "x"),
        ("1.dat", "x"),
        ("}.dat", "x"),
        ("broken[", "x"),
        ("bx.txt", "x"),
        ("ax.txt", "x"),
        ("]y.txt", "x"),
    ]);
    let svc = service();
    let (compared, ignored) = assert_parity(&svc, dir.path());
    assert!(compared >= 7 && ignored >= 3, "{compared} {ignored}");
}

/// Final review probe on 7181c7c: the only watched folder deleted and made again comes back on its own.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn the_only_watched_folder_deleted_and_made_again_is_watched_again() {
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    std::fs::create_dir_all(root.join("src")).unwrap();
    let svc = service();
    let cwd = root.to_str().unwrap().to_owned();
    let (mut sub, mut rx) = svc.hub.subscribe();
    sub.set(svc.resolve_watch(&cwd, &["src".into()]).0);
    std::fs::remove_dir(root.join("src")).unwrap();
    let seen = drain(&mut rx, Duration::from_millis(400), Duration::from_secs(2)).await;
    assert!(
        seen.contains(&Change::Missing(vec!["src".into()])),
        "reported missing while gone: {seen:?}"
    );
    assert_eq!(svc.hub.watch_count(), 0);
    std::fs::create_dir_all(root.join("src")).unwrap();
    let back = next_listing(&mut rx).await;
    assert_eq!(
        back,
        Change::Dirs(vec!["src".into()]),
        "re-armed and reported"
    );
    assert_eq!(svc.hub.watch_count(), 1);
    std::fs::write(root.join("src/new.rs"), "x").unwrap();
    let change = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(change, Change::Dirs(vec!["src".into()]));
    drop(sub);
    assert_eq!(svc.hub.watch_count(), 0);
}

/// Final review 2 probe on f86cf2b: a watched folder's parent renamed away and a new tree put in its
/// place; open folders below it are watched again (inotify drops descendant watches with the parent).
#[cfg(target_os = "linux")]
#[tokio::test]
async fn open_folders_below_a_replaced_parent_are_watched_again() {
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    std::fs::create_dir_all(root.join("parent/nested")).unwrap();
    std::fs::create_dir_all(root.join("incoming/nested")).unwrap();
    let svc = service();
    let cwd = root.to_str().unwrap().to_owned();
    let (mut sub, mut rx) = svc.hub.subscribe();
    sub.set(
        svc.resolve_watch(&cwd, &["".into(), "parent".into(), "parent/nested".into()])
            .0,
    );
    std::fs::rename(root.join("parent"), root.join("old")).unwrap();
    std::fs::rename(root.join("incoming"), root.join("parent")).unwrap();
    while tokio::time::timeout(Duration::from_millis(600), rx.recv())
        .await
        .is_ok()
    {}
    std::fs::write(root.join("parent/nested/new.rs"), "x").unwrap();
    let change = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        change,
        Change::Dirs(vec!["parent/nested".into()]),
        "the nested folder is watched again"
    );
    assert_eq!(svc.hub.watch_count(), 3);
}

/// Final review probe on 2d18c07: a watched folder with no watched parent, moved by renaming an
/// unwatched folder above it, is noticed and watched again at its path.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_watched_root_moved_by_an_unwatched_ancestor_is_watched_again() {
    let dir = tempfile::tempdir().unwrap();
    let base = std::fs::canonicalize(dir.path()).unwrap();
    std::fs::create_dir_all(base.join("top/ws")).unwrap();
    let svc = service();
    let cwd = base.join("top/ws").to_str().unwrap().to_owned();
    let (mut sub, mut rx) = svc.hub.subscribe();
    sub.set(svc.resolve_watch(&cwd, &["".into()]).0);
    std::fs::rename(base.join("top"), base.join("old")).unwrap();
    std::fs::create_dir_all(base.join("top/ws")).unwrap();
    let back = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(back, Change::Dirs(vec!["".into()]), "re-armed and reported");
    while tokio::time::timeout(Duration::from_millis(300), rx.recv())
        .await
        .is_ok()
    {}
    std::fs::write(base.join("old/ws/stale.rs"), "x").unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(600), rx.recv())
            .await
            .is_err(),
        "the moved folder no longer reports"
    );
    std::fs::write(base.join("top/ws/new.rs"), "x").unwrap();
    let change = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(change, Change::Dirs(vec!["".into()]));
}

/// Final review probe on 7e3b065: a repository whose .git is a symbolic link to the real git folder.
#[cfg(unix)]
#[test]
fn parity_with_a_symlinked_git_folder() {
    if !has_git() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    std::fs::create_dir_all(&root).unwrap();
    assert!(git(&root, &["init", "-q"]));
    write(&root.join(".gitignore"), "*.log\n");
    write(&root.join("generated.log"), "x");
    write(&root.join("kept.txt"), "x");
    std::fs::rename(root.join(".git"), dir.path().join("real-git")).unwrap();
    std::os::unix::fs::symlink(dir.path().join("real-git"), root.join(".git")).unwrap();
    let svc = service();
    let (_, ignored) = assert_parity(&svc, &root);
    assert!(
        ignored >= 1,
        "generated.log is ignored through the linked .git"
    );
}

// ---------------------------------------------------------------------------------------------
// Workspace file reads and writes (lane P3-F slice 3; v1 WorkspaceFileSystem.ts parity).

mod file_io_tests {
    use super::super::file_io::{self, FileFailure};
    use goat2_contracts::limits;
    use goat2_contracts::workspace_files::{
        WorkspaceFileRange, WorkspaceLineEnding, WorkspaceTextEncoding, WorkspaceTextFormat,
    };
    use std::path::Path;

    /// The read budget of a short request id.
    const B: usize = 8 * 1024 * 1024 - 80 * 1024;

    fn ws() -> (tempfile::TempDir, String) {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let cwd = root.to_str().unwrap().to_owned();
        (dir, cwd)
    }
    fn put(cwd: &str, rel: &str, bytes: &[u8]) {
        let path = Path::new(cwd).join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }
    fn read(
        cwd: &str,
        rel: &str,
    ) -> Result<goat2_contracts::workspace_files::WorkspaceFile, FileFailure> {
        file_io::read(cwd, rel, false, None, None, B)
    }

    #[test]
    fn a_text_file_reads_with_its_format_and_version() {
        let (_d, cwd) = ws();
        put(&cwd, "src/a.rs", b"\xef\xbb\xbffn a() {}\r\nfn b() {}\r\n");
        let file = read(&cwd, "src/a.rs").unwrap();
        assert_eq!(file.relative_path, "src/a.rs");
        assert_eq!(
            file.contents, "fn a() {}\r\nfn b() {}\r\n",
            "the BOM is not text (v1 TextDecoder)"
        );
        assert_eq!(file.byte_length, 25);
        assert!(!file.truncated);
        let format = file.text_format.unwrap();
        assert!(format.bom);
        assert_eq!(format.encoding, WorkspaceTextEncoding::Utf8);
        assert_eq!(format.line_ending, WorkspaceLineEnding::Crlf);
        assert_eq!(
            file.version.unwrap(),
            file_io::version_of(b"\xef\xbb\xbffn a() {}\r\nfn b() {}\r\n")
        );
        assert_eq!(file.exists, Some(true));
        for (bytes, ending) in [
            (&b"a\nb\n"[..], WorkspaceLineEnding::Lf),
            (b"a\rb\r", WorkspaceLineEnding::Cr),
            (b"a\r\nb\n", WorkspaceLineEnding::Mixed),
            (b"", WorkspaceLineEnding::Lf),
        ] {
            put(&cwd, "e.txt", bytes);
            assert_eq!(
                read(&cwd, "e.txt")
                    .unwrap()
                    .text_format
                    .unwrap()
                    .line_ending,
                ending
            );
        }
    }

    #[test]
    fn binary_invalid_utf8_missing_and_folders_follow_v1() {
        let (_d, cwd) = ws();
        put(&cwd, "bin.dat", b"ab\0cd");
        assert_eq!(read(&cwd, "bin.dat").unwrap_err(), FileFailure::BinaryFile);
        put(&cwd, "latin1.txt", b"caf\xe9\n");
        let file = read(&cwd, "latin1.txt").unwrap();
        assert_eq!(
            file.text_format.unwrap().encoding,
            WorkspaceTextEncoding::Unsupported
        );
        assert!(file.contents.starts_with("caf"));
        assert_eq!(
            read(&cwd, "nope.txt").unwrap_err(),
            FileFailure::DeletedOnDisk
        );
        let missing = file_io::read(&cwd, "nope/deeper.txt", true, None, None, B).unwrap();
        assert_eq!(
            (
                missing.exists,
                missing.contents.as_str(),
                missing.byte_length
            ),
            (Some(false), "", 0)
        );
        std::fs::create_dir_all(Path::new(&cwd).join("dir")).unwrap();
        assert_eq!(read(&cwd, "dir").unwrap_err(), FileFailure::PathNotFile);
    }

    #[cfg(unix)]
    #[test]
    fn paths_outside_the_workspace_are_refused_and_absolute_paths_read_in_place() {
        let (_d, cwd) = ws();
        let (_o, outside) = ws();
        put(&outside, "secret.txt", b"s");
        assert_eq!(
            read(&cwd, "../x.txt").unwrap_err(),
            FileFailure::WorkspacePathOutsideRoot
        );
        std::os::unix::fs::symlink(
            Path::new(&outside).join("secret.txt"),
            Path::new(&cwd).join("link.txt"),
        )
        .unwrap();
        // Viewer reads allow following a workspace-relative symlink to a non-secret external file
        // (symmetric with absolute reads), while writes and anchored MCP reads stay workspace-confined.
        let linked = read(&cwd, "link.txt").unwrap();
        assert_eq!(linked.contents, "s");
        // External `.env` reached via symlink is blocked by SensitivePathPolicy.
        put(&outside, ".env", b"SECRET=1");
        std::os::unix::fs::symlink(
            Path::new(&outside).join(".env"),
            Path::new(&cwd).join("env-link.txt"),
        )
        .unwrap();
        assert_eq!(
            read(&cwd, "env-link.txt").unwrap_err(),
            FileFailure::SensitivePathBlocked
        );
        // v1: an absolute host path reads in place (an agent's report elsewhere).
        let absolute = Path::new(&outside).join("secret.txt");
        let file = read(&cwd, absolute.to_str().unwrap()).unwrap();
        assert_eq!(file.contents, "s");
        // ...but never the host's own data folder.
        assert_eq!(
            file_io::read(
                &cwd,
                absolute.to_str().unwrap(),
                false,
                None,
                Some(Path::new(&outside)),
                B
            )
            .unwrap_err(),
            FileFailure::WorkspacePathOutsideRoot
        );
    }

    #[test]
    fn a_large_file_is_capped_and_paged_on_character_boundaries() {
        let (_d, cwd) = ws();
        let cap = limits::WORKSPACE_FILE_CONTENTS_MAX_BYTES;
        // "é" is two bytes: the cap falls inside one at an odd offset.
        let mut big = vec![b'a'];
        while big.len() < cap + 10 {
            big.extend_from_slice("é".as_bytes());
        }
        put(&cwd, "big.txt", &big);
        let whole = read(&cwd, "big.txt").unwrap();
        assert!(whole.truncated && whole.version.is_none());
        assert_eq!(whole.byte_length, big.len() as u64);
        assert!(whole.contents.len() <= cap);
        assert_eq!(
            whole.text_format.unwrap().encoding,
            WorkspaceTextEncoding::Utf8,
            "a cut character is dropped"
        );
        let page = |offset: u64, length: u32| {
            file_io::read(
                &cwd,
                "big.txt",
                false,
                Some(WorkspaceFileRange { offset, length }),
                None,
                B,
            )
        };
        let first = page(0, 16 * 1024).unwrap();
        assert_eq!(first.offset, Some(0));
        let next = first.next_offset.unwrap();
        assert!(next <= 16 * 1024 && first.truncated && first.version.is_none());
        assert_eq!(first.contents.len() as u64, next);
        let second = page(next, 16 * 1024).unwrap();
        assert_eq!(second.offset, Some(next));
        assert_eq!(
            page(next + 1, 10).unwrap_err(),
            FileFailure::OperationFailed,
            "inside a character"
        );
        assert_eq!(
            page(big.len() as u64 + 1, 10).unwrap_err(),
            FileFailure::OperationFailed
        );
        assert_eq!(
            page(1, 1).unwrap_err(),
            FileFailure::OperationFailed,
            "smaller than the next character"
        );
        put(&cwd, "small.txt", b"hello");
        let all = file_io::read(
            &cwd,
            "small.txt",
            false,
            Some(WorkspaceFileRange {
                offset: 0,
                length: 100,
            }),
            None,
            B,
        )
        .unwrap();
        assert!(!all.truncated && all.next_offset == Some(5) && all.version.is_some());
    }

    #[test]
    fn the_largest_read_of_control_characters_fits_a_frame() {
        let (_d, cwd) = ws();
        put(
            &cwd,
            "ctl.txt",
            &vec![1u8; limits::WORKSPACE_FILE_CONTENTS_MAX_BYTES + 100],
        );
        let file = read(&cwd, "ctl.txt").unwrap();
        let frame = goat2_contracts::HostFrame::command_ok(
            "r".to_owned(),
            goat2_contracts::CommandValue {
                workspace_file: Some(Box::new(file)),
                ..Default::default()
            },
        );
        assert!(
            serde_json::to_string(&frame).unwrap().len() <= limits::WS_MAX_CLIENT_MESSAGE_BYTES
        );
    }

    /// Lane C review on 2c8a37e: the whole answer fits a frame whatever the request id and the file
    /// hold; a request id that leaves no room is refused; lossy decoding never grows past the cap.
    #[test]
    fn a_read_answer_fits_a_frame_for_any_request_id_and_any_bytes() {
        let (_d, cwd) = ws();
        let cap = limits::WORKSPACE_FILE_CONTENTS_MAX_BYTES;
        put(&cwd, "ctl.txt", &vec![1u8; cap]);
        let req_id = "r".repeat(3 * 1024 * 1024);
        let budget = file_io::read_budget(&req_id).unwrap();
        let file = file_io::read(&cwd, "ctl.txt", false, None, None, budget).unwrap();
        assert!(file.truncated && file.version.is_none());
        assert_eq!(file.offset, Some(0));
        assert_eq!(
            file.next_offset,
            Some(file.contents.len() as u64),
            "next unread source byte"
        );
        let frame = goat2_contracts::HostFrame::command_ok(
            req_id.clone(),
            goat2_contracts::CommandValue {
                workspace_file: Some(Box::new(file)),
                ..Default::default()
            },
        );
        assert!(
            serde_json::to_string(&frame).unwrap().len() <= limits::WS_MAX_CLIENT_MESSAGE_BYTES
        );
        assert!(file_io::read_budget(&"r".repeat(limits::WS_MAX_CLIENT_MESSAGE_BYTES)).is_none());
        // 1 MiB of invalid UTF-8: each byte is one U+FFFD (3 bytes), so the text stops at the cap and
        // says where the next unread byte is.
        put(&cwd, "bad.txt", &vec![0xffu8; cap]);
        let bad = file_io::read(&cwd, "bad.txt", false, None, None, B).unwrap();
        assert!(bad.contents.len() <= cap);
        assert_eq!(
            bad.text_format.clone().unwrap().encoding,
            WorkspaceTextEncoding::Unsupported
        );
        assert!(bad.truncated);
        assert_eq!(bad.next_offset, Some((bad.contents.len() / 3) as u64));
        let frame = goat2_contracts::HostFrame::command_ok(
            "r".to_owned(),
            goat2_contracts::CommandValue {
                workspace_file: Some(Box::new(bad)),
                ..Default::default()
            },
        );
        assert!(
            serde_json::to_string(&frame).unwrap().len() <= limits::WS_MAX_CLIENT_MESSAGE_BYTES
        );
        // v1 encoding rule for pages too: lossy text marked unsupported, not a refusal.
        put(&cwd, "latin.txt", b"caf\xe9 au lait");
        let page = file_io::read(
            &cwd,
            "latin.txt",
            false,
            Some(WorkspaceFileRange {
                offset: 0,
                length: 64,
            }),
            None,
            B,
        )
        .unwrap();
        assert_eq!(
            page.text_format.unwrap().encoding,
            WorkspaceTextEncoding::Unsupported
        );
        assert_eq!(page.contents, "caf\u{fffd} au lait");
        assert_eq!(page.next_offset, Some(12));
    }

    /// Lane C review on be147f7: a stray continuation byte at the page offset is invalid text, not a
    /// split character: the page decodes it lossily and paging moves on.
    #[test]
    fn paging_moves_past_a_stray_continuation_byte() {
        let (_d, cwd) = ws();
        put(&cwd, "stray.txt", b"ab\x80cd\xc3\xa9");
        let page = |offset: u64| {
            file_io::read(
                &cwd,
                "stray.txt",
                false,
                Some(WorkspaceFileRange { offset, length: 64 }),
                None,
                B,
            )
        };
        let from_stray = page(2).unwrap();
        assert_eq!(from_stray.contents, "\u{fffd}cd\u{e9}");
        assert_eq!(
            from_stray.text_format.unwrap().encoding,
            WorkspaceTextEncoding::Unsupported
        );
        assert_eq!(from_stray.next_offset, Some(7));
        assert_eq!(
            page(6).unwrap_err(),
            FileFailure::OperationFailed,
            "inside the é"
        );
    }

    /// P5-M audit: a create never replaces a file; of many creating one name at once, exactly one
    /// wins and the file holds its bytes (v1 createOnly).
    #[test]
    fn a_create_never_replaces_a_file_and_one_racer_wins() {
        let (_d, cwd) = ws();
        let made = file_io::create(&cwd, "new/a.txt", "first", None).unwrap();
        assert_eq!(made.relative_path, "new/a.txt");
        assert_eq!(
            file_io::create(&cwd, "new/a.txt", "second", None).unwrap_err(),
            FileFailure::ChangedOnDisk
        );
        assert_eq!(
            std::fs::read_to_string(Path::new(&cwd).join("new/a.txt")).unwrap(),
            "first"
        );
        let racers: Vec<_> = (0..16)
            .map(|i| {
                let cwd = cwd.clone();
                std::thread::spawn(move || {
                    file_io::create(&cwd, "race.txt", &format!("racer {i}"), None).map(|_| i)
                })
            })
            .collect();
        let results: Vec<_> = racers.into_iter().map(|t| t.join().unwrap()).collect();
        let winners: Vec<_> = results.iter().filter_map(|r| r.as_ref().ok()).collect();
        assert_eq!(winners.len(), 1, "{results:?}");
        assert!(
            results
                .iter()
                .filter(|r| r.is_err())
                .all(|r| *r.as_ref().unwrap_err() == FileFailure::ChangedOnDisk),
            "every loser is told the file now exists: {results:?}"
        );
        assert_eq!(
            std::fs::read_to_string(Path::new(&cwd).join("race.txt")).unwrap(),
            format!("racer {}", winners[0])
        );
        let left: Vec<_> = std::fs::read_dir(&cwd)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with(".goat."))
            .collect();
        assert!(left.is_empty(), "no staging file is left behind");
    }

    /// P5-S load proof: a create whose target appears between the failed resolve and the dangling-link
    /// check (another create publishing it) is told the file exists (changed_on_disk), never
    /// operation_failed; a real dangling link is still refused.
    #[test]
    fn a_target_published_mid_resolve_is_changed_on_disk_and_a_dangling_link_still_fails() {
        let (_d, cwd) = ws();
        let target = Path::new(&cwd).join("mid.txt");
        let hook_target = target.clone();
        file_io::AFTER_MISSING.with(|hook| {
            *hook.borrow_mut() = Some(Box::new(move |candidate: &Path| {
                if candidate == hook_target && !hook_target.exists() {
                    std::fs::write(&hook_target, "winner").unwrap();
                }
            }));
        });
        let raced = file_io::create(&cwd, "mid.txt", "loser", None);
        file_io::AFTER_MISSING.with(|hook| *hook.borrow_mut() = None);
        assert_eq!(raced.unwrap_err(), FileFailure::ChangedOnDisk);
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "winner");
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(
                Path::new(&cwd).join("nowhere"),
                Path::new(&cwd).join("dangling.txt"),
            )
            .unwrap();
            assert_eq!(
                file_io::create(&cwd, "dangling.txt", "x", None).unwrap_err(),
                FileFailure::OperationFailed
            );
        }
    }

    #[test]
    fn a_save_keeps_the_format_and_guards_the_version() {
        let (_d, cwd) = ws();
        put(&cwd, "a.txt", b"one\r\n");
        let read_back = read(&cwd, "a.txt").unwrap();
        let format = read_back.text_format.clone().unwrap();
        let version = read_back.version.clone().unwrap();
        let saved =
            file_io::write(&cwd, "a.txt", "one\ntwo\n", Some(&version), Some(&format)).unwrap();
        assert_eq!(
            std::fs::read(Path::new(&cwd).join("a.txt")).unwrap(),
            b"one\r\ntwo\r\n"
        );
        assert_eq!(
            saved.version.clone().unwrap(),
            file_io::version_of(b"one\r\ntwo\r\n")
        );
        // The old version no longer matches: nothing is written.
        assert_eq!(
            file_io::write(&cwd, "a.txt", "x", Some(&version), None).unwrap_err(),
            FileFailure::ChangedOnDisk
        );
        assert_eq!(
            std::fs::read(Path::new(&cwd).join("a.txt")).unwrap(),
            b"one\r\ntwo\r\n"
        );
        std::fs::remove_file(Path::new(&cwd).join("a.txt")).unwrap();
        assert_eq!(
            file_io::write(&cwd, "a.txt", "x", saved.version.as_deref(), None).unwrap_err(),
            FileFailure::DeletedOnDisk
        );
        // A new file in new folders; a BOM written back.
        let bom = WorkspaceTextFormat {
            encoding: WorkspaceTextEncoding::Utf8,
            bom: true,
            line_ending: WorkspaceLineEnding::Lf,
        };
        file_io::write(&cwd, "n/e/w.md", "# t\r\n", None, Some(&bom)).unwrap();
        assert_eq!(
            std::fs::read(Path::new(&cwd).join("n/e/w.md")).unwrap(),
            b"\xef\xbb\xbf# t\n"
        );
        let mixed = WorkspaceTextFormat {
            line_ending: WorkspaceLineEnding::Mixed,
            ..bom
        };
        assert_eq!(
            file_io::write(&cwd, "m.txt", "x", None, Some(&mixed)).unwrap_err(),
            FileFailure::UnsupportedTextFormat
        );
        // No staging file is left behind.
        let left: Vec<_> = std::fs::read_dir(&cwd)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with(".goat."))
            .collect();
        assert!(left.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn saves_stay_inside_the_workspace_and_out_of_git() {
        let (_d, cwd) = ws();
        let (_o, outside) = ws();
        assert_eq!(
            file_io::write(&cwd, "../x", "x", None, None).unwrap_err(),
            FileFailure::WorkspacePathOutsideRoot
        );
        let absolute = Path::new(&outside).join("x");
        assert_eq!(
            file_io::write(&cwd, absolute.to_str().unwrap(), "x", None, None).unwrap_err(),
            FileFailure::WorkspacePathOutsideRoot
        );
        std::os::unix::fs::symlink(&outside, Path::new(&cwd).join("out")).unwrap();
        assert_eq!(
            file_io::write(&cwd, "out/x", "x", None, None).unwrap_err(),
            FileFailure::ResolvedPathOutsideRoot
        );
        assert!(!Path::new(&outside).join("x").exists());
        std::fs::create_dir_all(Path::new(&cwd).join(".git")).unwrap();
        assert_eq!(
            file_io::write(&cwd, ".git/config", "x", None, None).unwrap_err(),
            FileFailure::ResolvedPathOutsideRoot
        );
        assert_eq!(
            file_io::write(&cwd, ".GIT./hooks/x", "x", None, None).unwrap_err(),
            FileFailure::ResolvedPathOutsideRoot
        );
        // A renamed bare repository: HEAD with objects and refs.
        for name in ["bare/HEAD", "bare/objects/x", "bare/refs/x"] {
            put(&cwd, name, b"x");
        }
        assert_eq!(
            file_io::write(&cwd, "bare/config", "x", None, None).unwrap_err(),
            FileFailure::ResolvedPathOutsideRoot
        );
        // A dangling link is not a missing file.
        std::os::unix::fs::symlink(
            Path::new(&outside).join("gone"),
            Path::new(&cwd).join("dangling"),
        )
        .unwrap();
        assert!(file_io::write(&cwd, "dangling", "x", None, None).is_err());
        assert!(!Path::new(&outside).join("gone").exists());
    }

    #[test]
    fn writes_only_go_to_known_workspaces() {
        let (_d, cwd) = ws();
        let (_o, other) = ws();
        assert!(file_io::known_workspace(
            &cwd,
            &[Path::new(&cwd).to_path_buf()]
        ));
        assert!(file_io::known_workspace(
            &format!("{cwd}/"),
            &[Path::new(&cwd).to_path_buf()]
        ));
        assert!(!file_io::known_workspace(
            &cwd,
            &[Path::new(&other).to_path_buf()]
        ));
        assert!(!file_io::known_workspace(&cwd, &[]));
        assert!(
            !file_io::known_workspace(&cwd, &[Path::new("/").to_path_buf()]),
            "a filesystem root grants nothing"
        );
    }

    #[test]
    fn refusals_never_name_the_path_or_contents() {
        let (_d, cwd) = ws();
        let sentinel = "SENTINEL_P3F_8812";
        put(&cwd, &format!("{sentinel}.bin"), b"\0");
        for failure in [
            read(&cwd, &format!("{sentinel}.bin")).unwrap_err(),
            read(&cwd, &format!("../{sentinel}")).unwrap_err(),
            read(&cwd, &format!("{sentinel}.missing")).unwrap_err(),
            file_io::write(&cwd, &format!("../{sentinel}"), sentinel, None, None).unwrap_err(),
        ] {
            let error = failure.to_command_error();
            assert!(!error.message.contains(sentinel) && !error.reason.contains(sentinel));
        }
    }

    /// A workspace with `sub/`, a folder outside it, and a step that moves `sub` out and leaves a
    /// link to it in its place (reviews on 2a5a534cc and 0b8e879b3).
    #[cfg(unix)]
    fn moved_out_at(
        stage: file_io::publish_hook::Stage,
        existing: Option<&[u8]>,
        then: impl FnOnce(&Path) + Send + 'static,
    ) -> (
        tempfile::TempDir,
        tempfile::TempDir,
        String,
        std::path::PathBuf,
    ) {
        let (d, cwd) = ws();
        put(&cwd, "sub/keep.txt", b"");
        if let Some(bytes) = existing {
            put(&cwd, "sub/x.txt", bytes);
        }
        let outside = tempfile::tempdir().unwrap();
        let moved = std::fs::canonicalize(outside.path()).unwrap().join("sub");
        let inside = Path::new(&cwd).join("sub");
        let (from, to) = (inside.clone(), moved.clone());
        file_io::publish_hook::set(inside.join("x.txt"), stage, move || {
            std::fs::rename(&from, &to).unwrap();
            std::os::unix::fs::symlink(&to, &from).unwrap();
            then(&to);
        });
        (d, outside, cwd, moved)
    }
    #[cfg(unix)]
    fn names_in(dir: &Path) -> Vec<String> {
        let mut names: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    /// A create whose folder moves out just before or just after publishing is refused and leaves
    /// nothing outside.
    #[cfg(unix)]
    #[test]
    fn a_create_refuses_a_folder_moved_out_around_publishing() {
        use file_io::publish_hook::Stage;
        for stage in [Stage::Before, Stage::After] {
            let (_d, _o, cwd, moved) = moved_out_at(stage, None, |_| {});
            assert_eq!(
                file_io::create(&cwd, "sub/x.txt", "bytes", None).unwrap_err(),
                FileFailure::ResolvedPathOutsideRoot,
                "{stage:?}"
            );
            assert_eq!(names_in(&moved), vec!["keep.txt"], "{stage:?}");
        }
    }

    /// The create's rollback removes only its own file: one that took the name meanwhile stays.
    #[cfg(unix)]
    #[test]
    fn a_create_rollback_never_removes_a_file_that_replaced_it() {
        let (_d, _o, cwd, moved) =
            moved_out_at(file_io::publish_hook::Stage::After, None, |to: &Path| {
                std::fs::write(to.join("theirs.tmp"), "theirs").unwrap();
                std::fs::rename(to.join("theirs.tmp"), to.join("x.txt")).unwrap();
            });
        assert_eq!(
            file_io::create(&cwd, "sub/x.txt", "bytes", None).unwrap_err(),
            FileFailure::ResolvedPathOutsideRoot
        );
        assert_eq!(names_in(&moved), vec!["keep.txt", "x.txt"]);
        assert_eq!(
            std::fs::read_to_string(moved.join("x.txt")).unwrap(),
            "theirs"
        );
    }

    /// A save over a file whose folder moves out just after publishing is undone: the old bytes are
    /// back and nothing is staged outside.
    #[cfg(unix)]
    #[test]
    fn a_save_into_a_folder_moved_out_puts_the_old_bytes_back() {
        let (_d, _o, cwd, moved) =
            moved_out_at(file_io::publish_hook::Stage::After, Some(b"old"), |_| {});
        let version = file_io::version_of(b"old");
        assert_eq!(
            file_io::write(&cwd, "sub/x.txt", "new", Some(&version), None).unwrap_err(),
            FileFailure::ResolvedPathOutsideRoot
        );
        assert_eq!(names_in(&moved), vec!["keep.txt", "x.txt"]);
        assert_eq!(std::fs::read_to_string(moved.join("x.txt")).unwrap(), "old");
    }

    /// P5-M workspace.read: the anchored read decodes like [file_io::read] and refuses a link on the
    /// file or any folder on the way, `.git`, escapes, missing files and the host's data folder.
    #[cfg(unix)]
    #[test]
    fn an_anchored_read_never_follows_a_link_and_tells_failures_apart() {
        let (_d, cwd) = ws();
        let root = Path::new(&cwd);
        put(&cwd, "src/a.rs", b"fn a() {}\n");
        put(&cwd, ".git/config", b"[core]");
        put(&cwd, "data/state.json", b"{}");
        let outside = tempfile::tempdir().unwrap();
        std::fs::create_dir(outside.path().join("src")).unwrap();
        std::fs::write(outside.path().join("src/a.rs"), "secret").unwrap();
        let read = |rel: &str| file_io::read_anchored(root, rel, None, Some(&root.join("data")), B);
        let file = read("src/a.rs").unwrap();
        assert_eq!(
            (file.relative_path.as_str(), file.contents.as_str()),
            ("src/a.rs", "fn a() {}\n")
        );
        let page = file_io::read_anchored(
            root,
            "src/a.rs",
            Some(WorkspaceFileRange {
                offset: 3,
                length: 2,
            }),
            None,
            B,
        )
        .unwrap();
        assert_eq!(page.contents, "a(");
        for bad in [
            "",
            "/etc/passwd",
            "../x",
            "src/../src/a.rs",
            "./src/a.rs",
            ".git/config",
            "src//a.rs",
        ] {
            assert_eq!(
                read(bad).unwrap_err(),
                FileFailure::WorkspacePathOutsideRoot,
                "{bad}"
            );
        }
        assert_eq!(
            read("data/state.json").unwrap_err(),
            FileFailure::WorkspacePathOutsideRoot
        );
        // Review on c9ac0aeee: the data folder is refused by identity, so another spelling that a
        // case-insensitive volume (macOS default) opens is refused too; a case-sensitive volume has
        // no such folder, and the read is missing.
        let other_case = root.join("DATA").exists();
        assert_eq!(
            read("DATA/state.json").unwrap_err(),
            if other_case {
                FileFailure::WorkspacePathOutsideRoot
            } else {
                FileFailure::DeletedOnDisk
            },
            "case-insensitive volume: {other_case}"
        );
        let data = root.join("data");
        assert_eq!(
            file_io::read_anchored(&data, "state.json", None, Some(&data), B).unwrap_err(),
            FileFailure::WorkspacePathOutsideRoot
        );
        assert_eq!(read("src/none.rs").unwrap_err(), FileFailure::DeletedOnDisk);
        assert_eq!(read("none/a.rs").unwrap_err(), FileFailure::DeletedOnDisk);
        assert_eq!(read("src").unwrap_err(), FileFailure::PathNotFile);
        std::os::unix::fs::symlink(outside.path().join("src/a.rs"), root.join("link.rs")).unwrap();
        std::os::unix::fs::symlink(root.join(".git"), root.join("g")).unwrap();
        assert_eq!(
            read("link.rs").unwrap_err(),
            FileFailure::ResolvedPathOutsideRoot
        );
        assert_eq!(
            read("g/config").unwrap_err(),
            FileFailure::ResolvedPathOutsideRoot
        );
        // An ancestor swapped for a link to an outside folder after the caller's check.
        std::fs::rename(root.join("src"), root.join("src.old")).unwrap();
        std::os::unix::fs::symlink(outside.path().join("src"), root.join("src")).unwrap();
        assert_eq!(
            read("src/a.rs").unwrap_err(),
            FileFailure::ResolvedPathOutsideRoot
        );
        assert_eq!(
            file_io::read_anchored(&root.join("missing"), "a", None, None, B).unwrap_err(),
            FileFailure::DeletedOnDisk
        );
        // Review on 05762a37d: a configured data folder that cannot be resolved refuses the read.
        assert_eq!(
            file_io::read_anchored(root, "src.old/a.rs", None, Some(&root.join("gone")), B)
                .unwrap_err(),
            FileFailure::OperationFailed
        );
    }

    /// Review on f90cd1e04: the data folder stays unreadable except the managed worktrees GOAT keeps
    /// in it (worktree/wiring.rs default), which are user workspaces.
    #[test]
    fn a_managed_worktree_in_the_data_folder_is_readable_and_the_rest_is_not() {
        let (_d, cwd) = ws();
        let data = Path::new(&cwd).join("data");
        put(&cwd, "data/host.json", b"{}");
        put(&cwd, "data/worktrees/w1/src/a.rs", b"fn a() {}");
        let tree = data.join("worktrees/w1");
        let tree_cwd = tree.to_str().unwrap();
        let read_in = |cwd: &str, rel: &str| file_io::read(cwd, rel, false, None, Some(&data), B);
        assert_eq!(read_in(tree_cwd, "src/a.rs").unwrap().contents, "fn a() {}");
        assert_eq!(
            file_io::read_anchored(&tree, "src/a.rs", None, Some(&data), B)
                .unwrap()
                .contents,
            "fn a() {}"
        );
        assert_eq!(
            read_in(&cwd, "data/host.json").unwrap_err(),
            FileFailure::WorkspacePathOutsideRoot
        );
        for (root, rel) in [
            (Path::new(&cwd), "data/host.json"),
            (data.as_path(), "host.json"),
        ] {
            assert_eq!(
                file_io::read_anchored(root, rel, None, Some(&data), B).unwrap_err(),
                FileFailure::WorkspacePathOutsideRoot,
                "{rel}"
            );
        }
        // Reached from a root above the data folder, a worktree file still passes through the data
        // folder on the way down and is refused (it is read from its own worktree root instead).
        assert_eq!(
            file_io::read_anchored(
                Path::new(&cwd),
                "data/worktrees/w1/src/a.rs",
                None,
                Some(&data),
                B
            )
            .unwrap_err(),
            FileFailure::WorkspacePathOutsideRoot
        );
    }

    /// P5-M write review: the last version check opens the destination in the held folder without
    /// following a link, so a link swapped in to an outside file with the same bytes (which a check
    /// by name would accept) is refused and the link stays as it is.
    #[cfg(unix)]
    #[test]
    fn a_save_never_checks_its_version_through_a_swapped_in_link() {
        let (_d, cwd) = ws();
        put(&cwd, "sub/x.txt", b"old");
        let outside = tempfile::tempdir().unwrap();
        let theirs = outside.path().join("theirs.txt");
        std::fs::write(&theirs, "old").unwrap();
        let destination = Path::new(&cwd).join("sub/x.txt");
        let (at, to) = (destination.clone(), theirs.clone());
        file_io::publish_hook::set(
            destination.clone(),
            file_io::publish_hook::Stage::Version,
            move || {
                std::fs::remove_file(&at).unwrap();
                std::os::unix::fs::symlink(&to, &at).unwrap();
            },
        );
        let version = file_io::version_of(b"old");
        assert_eq!(
            file_io::write(&cwd, "sub/x.txt", "new", Some(&version), None).unwrap_err(),
            FileFailure::ChangedOnDisk
        );
        assert_eq!(std::fs::read_to_string(&theirs).unwrap(), "old");
        assert!(
            std::fs::symlink_metadata(&destination)
                .unwrap()
                .file_type()
                .is_symlink()
        );
    }
}

/// P5-M workspace.list: folders are read through a descriptor from the held root.
#[cfg(unix)]
mod anchored_list_tests {
    use super::super::ignore_rules::IgnoreCache;
    use super::super::{anchored, list};
    use std::path::Path;

    #[test]
    fn entries_come_from_the_held_folder_and_a_swapped_root_is_refused() {
        let base = tempfile::tempdir().unwrap();
        let base = std::fs::canonicalize(base.path()).unwrap();
        let root = base.join("ws");
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("a.txt"), "").unwrap();
        std::os::unix::fs::symlink(root.join("a.txt"), root.join("l.txt")).unwrap();
        let held = anchored::open_root(&root).unwrap();
        let mut kinds = anchored::read_dir_in(&held).unwrap();
        kinds.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(
            kinds,
            vec![
                ("a.txt".into(), anchored::EntryKind::File),
                ("l.txt".into(), anchored::EntryKind::Symlink),
                ("src".into(), anchored::EntryKind::Directory),
            ]
        );
        let cwd = root.to_str().unwrap();
        let cache = IgnoreCache::default();
        let held = anchored::hold_root(&root).unwrap();
        let listed = list::list_held(&cache, cwd, "", Some(&held)).unwrap();
        let names: Vec<_> = listed.entries.iter().map(|e| e.path.as_str()).collect();
        assert_eq!(names, vec!["a.txt", "l.txt", "src"]);
        // Another real folder takes the root's path after it was held: refused, never listed.
        std::fs::rename(&root, base.join("ws.old")).unwrap();
        std::fs::create_dir_all(root.join("secret")).unwrap();
        assert!(list::list_held(&cache, cwd, "", Some(&held)).is_err());
        assert_eq!(
            list::list(&cache, cwd, "").unwrap().entries[0].path,
            "secret",
            "a fresh listing names what is there now"
        );
        let _ = Path::new(cwd);
    }

    /// Review on 05762a37d: a parent swapped for a link to an outside tree just before the folder is
    /// opened, and put back before it is checked again, is refused; a listing by path would have
    /// returned the outside folder's names and passed the recheck.
    #[test]
    fn a_parent_swapped_and_restored_around_the_read_is_refused() {
        let base = tempfile::tempdir().unwrap();
        let base = std::fs::canonicalize(base.path()).unwrap();
        let root = base.join("ws");
        std::fs::create_dir_all(root.join("a/b")).unwrap();
        std::fs::write(root.join("a/b/mine.txt"), "").unwrap();
        std::fs::create_dir_all(base.join("out/b")).unwrap();
        std::fs::write(base.join("out/b/secret.txt"), "").unwrap();
        let (a, kept, out) = (root.join("a"), base.join("a.kept"), base.join("out"));
        let restore = {
            let (a, kept) = (a.clone(), kept.clone());
            move || {
                if std::fs::symlink_metadata(&a).is_ok_and(|m| m.file_type().is_symlink()) {
                    std::fs::remove_file(&a).unwrap();
                    std::fs::rename(&kept, &a).unwrap();
                }
            }
        };
        list::list_hook::set(root.join("a/b"), list::list_hook::Stage::Open, move || {
            std::fs::rename(&a, &kept).unwrap();
            std::os::unix::fs::symlink(&out, &a).unwrap();
        });
        list::list_hook::set(
            root.join("a/b"),
            list::list_hook::Stage::Recheck,
            restore.clone(),
        );
        let cache = IgnoreCache::default();
        let cwd = root.to_str().unwrap();
        let listed = list::list(&cache, cwd, "a/b");
        assert!(listed.is_err(), "{listed:?}");
        restore();
        let names: Vec<_> = list::list(&cache, cwd, "a/b")
            .unwrap()
            .entries
            .into_iter()
            .map(|e| e.path)
            .collect();
        assert_eq!(names, vec!["a/b/mine.txt"]);
    }

    /// Names that are not UTF-8 are read as they are (where the filesystem allows them).
    #[test]
    fn read_dir_in_keeps_names_that_are_not_utf8() {
        use std::os::unix::ffi::OsStrExt;
        let dir = tempfile::tempdir().unwrap();
        let odd = std::ffi::OsStr::from_bytes(b"caf\xe9.txt");
        // APFS refuses names that are not UTF-8 (EILSEQ), so no macOS listing can hold one.
        if let Err(e) = std::fs::write(dir.path().join(odd), "") {
            assert_eq!(e.raw_os_error(), Some(libc::EILSEQ), "{e}");
            return;
        }
        let held = anchored::open_root(&std::fs::canonicalize(dir.path()).unwrap()).unwrap();
        assert_eq!(
            anchored::read_dir_in(&held).unwrap(),
            vec![(odd.to_owned(), anchored::EntryKind::File)]
        );
    }

    #[test]
    fn s4b_host_read_maps_enoent_and_eacces_distinctly_without_leaking_paths() {
        use super::{file_io, file_io::FileFailure};
        use std::os::unix::fs::PermissionsExt;
        const B: usize = 4 * 1024 * 1024;
        let base = tempfile::tempdir().unwrap();
        let base = std::fs::canonicalize(base.path()).unwrap();
        let repo = base.join("repo");
        let outside = base.join("outside");
        let internal = base.join("goat2-data");
        let managed_wt = internal.join("worktrees/proj/w1");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::create_dir_all(internal.join("secrets")).unwrap();
        std::fs::create_dir_all(&managed_wt).unwrap();
        std::fs::write(internal.join("secrets/token"), "SECRET_TOKEN_VALUE").unwrap();
        std::fs::write(managed_wt.join("README.md"), "# wt").unwrap();
        let cwd = repo.to_str().unwrap();

        // Missing file inside repo -> DeletedOnDisk (ENOENT), never OperationFailed or path leak.
        let missing_rel =
            file_io::read(cwd, "does-not-exist.md", false, None, Some(&internal), B).unwrap_err();
        assert_eq!(missing_rel, FileFailure::DeletedOnDisk);
        let err = missing_rel.to_command_error();
        assert_eq!(err.code, goat2_contracts::AgentSurfaceErrorCode::NotFound);
        assert_eq!(err.reason, "deleted_on_disk");
        assert!(!err.message.contains("does-not-exist.md"));

        // Missing outside-repo absolute path -> DeletedOnDisk (ENOENT).
        let missing_abs_path = outside.join("absent-secret-name.md");
        let missing_abs = file_io::read(
            cwd,
            missing_abs_path.to_str().unwrap(),
            false,
            None,
            Some(&internal),
            B,
        )
        .unwrap_err();
        assert_eq!(missing_abs, FileFailure::DeletedOnDisk);
        assert!(
            !missing_abs
                .to_command_error()
                .message
                .contains("absent-secret-name")
        );

        // Missing file inside host internal data dir -> WorkspacePathOutsideRoot (no existence oracle!).
        let internal_missing = internal.join("secrets/missing.token");
        assert_eq!(
            file_io::read(
                cwd,
                internal_missing.to_str().unwrap(),
                false,
                None,
                Some(&internal),
                B,
            )
            .unwrap_err(),
            FileFailure::WorkspacePathOutsideRoot
        );

        // symlink/.. escape from a symlink targeting a managed worktree must NOT probe internal.
        let wt_link = outside.join("wt-link");
        std::os::unix::fs::symlink(&managed_wt, &wt_link).unwrap();
        for probe in [
            format!("{}/../../../secrets/missing.token", wt_link.display()),
            format!("{}/../../../secrets/token", wt_link.display()),
            format!("{}/../../../worktrees", wt_link.display()),
        ] {
            assert_eq!(
                file_io::read(cwd, &probe, false, None, Some(&internal), B).unwrap_err(),
                FileFailure::WorkspacePathOutsideRoot,
                "symlink/.. probe must be blocked before canonicalize: {probe}"
            );
        }

        // Dangling symlink targeting a missing file inside internal -> WorkspacePathOutsideRoot
        // (never OperationFailed, so dangling symlinks cannot be an existence oracle).
        let dangling_probe = outside.join("dangling-internal");
        std::os::unix::fs::symlink(internal.join("secrets/nope.token"), &dangling_probe).unwrap();
        assert_eq!(
            file_io::read(
                cwd,
                dangling_probe.to_str().unwrap(),
                false,
                None,
                Some(&internal),
                B,
            )
            .unwrap_err(),
            FileFailure::WorkspacePathOutsideRoot
        );

        // Symlink to internal/secrets + /.. must also be refused before canonicalize.
        let secrets_link = outside.join("secrets-link");
        std::os::unix::fs::symlink(internal.join("secrets"), &secrets_link).unwrap();
        assert_eq!(
            file_io::read(
                cwd,
                &format!("{}/../host.json", secrets_link.display()),
                false,
                None,
                Some(&internal),
                B,
            )
            .unwrap_err(),
            FileFailure::WorkspacePathOutsideRoot
        );

        // GOAT 1 serverInternalPaths parity: /dev/fd and symlinks to /dev/fd are refused.
        let dev_fd_link = outside.join("fd-link");
        std::os::unix::fs::symlink("/dev/fd", &dev_fd_link).unwrap();
        for probe in ["/dev/fd/0", &format!("{}/0", dev_fd_link.display())] {
            assert_eq!(
                file_io::read(cwd, probe, false, None, Some(&internal), B).unwrap_err(),
                FileFailure::WorkspacePathOutsideRoot,
                "dev/fd probe must be refused: {probe}"
            );
        }

        // On case-insensitive Unix volumes (e.g. macOS APFS), alternate case spellings of internal
        // must still be refused for both existing and missing targets (no case-bypass oracle).
        let alt_case = base.join("GOAT2-DATA");
        if alt_case.exists() {
            for probe in [
                alt_case.join("secrets/token"),
                alt_case.join("secrets/missing.token"),
            ] {
                assert_eq!(
                    file_io::read(
                        cwd,
                        probe.to_str().unwrap(),
                        false,
                        None,
                        Some(&internal),
                        B,
                    )
                    .unwrap_err(),
                    FileFailure::WorkspacePathOutsideRoot,
                    "case-variant internal probe must be refused: {}",
                    probe.display()
                );
            }
        }

        // Unreadable file (chmod 000) outside internal -> PermissionDenied; inside internal ->
        // WorkspacePathOutsideRoot (no permission oracle).
        let denied_file = outside.join("locked.txt");
        let internal_locked = internal.join("secrets/locked.txt");
        std::fs::write(&denied_file, "TOP_SECRET_BODY").unwrap();
        std::fs::write(&internal_locked, "INTERNAL_SECRET").unwrap();
        std::fs::set_permissions(&denied_file, std::fs::Permissions::from_mode(0o000)).unwrap();
        std::fs::set_permissions(&internal_locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        let unreadable = std::fs::File::open(&denied_file).is_err();
        let denied_res = file_io::read(
            cwd,
            denied_file.to_str().unwrap(),
            false,
            None,
            Some(&internal),
            B,
        );
        let internal_locked_res = file_io::read(
            cwd,
            internal_locked.to_str().unwrap(),
            false,
            None,
            Some(&internal),
            B,
        );
        let _ = std::fs::set_permissions(&denied_file, std::fs::Permissions::from_mode(0o644));
        let _ = std::fs::set_permissions(&internal_locked, std::fs::Permissions::from_mode(0o644));
        assert_eq!(
            internal_locked_res.unwrap_err(),
            FileFailure::WorkspacePathOutsideRoot
        );
        if unreadable {
            let err = denied_res.unwrap_err().to_command_error();
            assert_eq!(
                err.code,
                goat2_contracts::AgentSurfaceErrorCode::PermissionDenied
            );
            assert_eq!(err.reason, "permission_denied");
            assert!(!err.message.contains("locked.txt"));
            assert!(!err.message.contains("TOP_SECRET_BODY"));
        }
    }

    #[test]
    fn s4b_host_list_allows_outside_repo_folders_with_guards() {
        use super::service;
        use goat2_contracts::WorkspaceEntryKind;
        use std::os::unix::fs::PermissionsExt;
        let base = tempfile::tempdir().unwrap();
        let base = std::fs::canonicalize(base.path()).unwrap();
        let repo = base.join("repo");
        let skill_dir = base.join("skills/aside-jun");
        let refs_dir = skill_dir.join("references");
        let internal = base.join("goat2-data");
        let managed_wt = internal.join("worktrees/proj/my-wt");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::create_dir_all(&refs_dir).unwrap();
        std::fs::create_dir_all(internal.join("secrets")).unwrap();
        std::fs::create_dir_all(&managed_wt).unwrap();
        std::fs::write(skill_dir.join("SKILL.md"), "# skill").unwrap();
        std::fs::write(refs_dir.join("codemode.md"), "# ref").unwrap();
        std::fs::write(internal.join("secrets/token"), "SECRET").unwrap();
        std::fs::write(internal.join("host.json"), "{}").unwrap();
        std::fs::write(managed_wt.join("README.md"), "# ok").unwrap();
        // .git (and uppercase .GIT) inside outside folder must never be listed or enterable.
        std::fs::create_dir_all(skill_dir.join(".git")).unwrap();
        std::fs::write(skill_dir.join(".git/HEAD"), "ref: refs/heads/main").unwrap();
        let _ = std::fs::create_dir_all(refs_dir.join(".GIT"));
        // Symlink cycle back to parent & symlink into internal must be omitted.
        std::os::unix::fs::symlink(&skill_dir, skill_dir.join("loop")).unwrap();
        std::os::unix::fs::symlink(internal.join("secrets"), skill_dir.join("leak")).unwrap();

        let svc = service();
        let cwd = repo.to_str().unwrap();
        let skill_str = skill_dir.to_str().unwrap();
        let refs_str = refs_dir.to_str().unwrap();

        // Plain `list()` stays strictly workspace-relative (defense-in-depth).
        assert_eq!(
            svc.list(cwd, skill_str).unwrap_err().reason(),
            "directory_list_failed"
        );

        let listed = svc.list_excluding(cwd, skill_str, Some(&internal)).unwrap();
        let entries: Vec<(String, WorkspaceEntryKind)> = listed
            .entries
            .into_iter()
            .map(|e| (e.path, e.kind))
            .collect();
        assert_eq!(
            entries,
            vec![
                (format!("{skill_str}/SKILL.md"), WorkspaceEntryKind::File),
                (
                    format!("{skill_str}/references"),
                    WorkspaceEntryKind::Directory
                ),
            ]
        );

        // .GIT child is hidden and entering .git / .GIT is refused without leaking paths.
        let nested = svc.list_excluding(cwd, refs_str, Some(&internal)).unwrap();
        assert_eq!(
            nested
                .entries
                .iter()
                .map(|e| e.path.as_str())
                .collect::<Vec<_>>(),
            vec![format!("{refs_str}/codemode.md")]
        );
        for git_path in [skill_dir.join(".git"), refs_dir.join(".GIT")] {
            let err = svc
                .list_excluding(cwd, git_path.to_str().unwrap(), Some(&internal))
                .unwrap_err()
                .to_command_error();
            assert_eq!(err.reason, "directory_list_failed");
            assert!(!err.message.contains("aside-jun"));
            assert!(!err.message.contains(base.to_str().unwrap()));
        }

        // Listing the parent of `internal` (analogous to `~`) must hide `internal` itself.
        let parent_listed = svc
            .list_excluding(cwd, base.to_str().unwrap(), Some(&internal))
            .unwrap();
        assert!(
            !parent_listed
                .entries
                .iter()
                .any(|e| e.path.ends_with("/goat2-data")),
            "parent listing must hide host internal data dir: {:?}",
            parent_listed.entries
        );

        // Relative `list_excluding` from parent `cwd` into `internal` (existing, missing, file)
        // must all return DirectoryRestricted without leaking existence or paths.
        let base_cwd = base.to_str().unwrap();
        for rel_probe in [
            "goat2-data",
            "goat2-data/secrets",
            "goat2-data/secrets/nope",
            "goat2-data/host.json",
            "goat2-data/worktrees",
        ] {
            let err = svc
                .list_excluding(base_cwd, rel_probe, Some(&internal))
                .unwrap_err()
                .to_command_error();
            assert_eq!(
                err.code,
                goat2_contracts::AgentSurfaceErrorCode::PermissionDenied,
                "relative probe {rel_probe}"
            );
            assert_eq!(err.reason, "workspace_path_outside_root", "{rel_probe}");
            assert!(!err.message.contains("goat2-data"));
        }

        // Outside-repo probes into internal: existing, missing, worktrees container, symlink/..,
        // dangling symlink, /dev/fd, and case-variant spelling -> all DirectoryRestricted.
        let wt_link = base.join("wt-link");
        std::os::unix::fs::symlink(&managed_wt, &wt_link).unwrap();
        let dangling_dir = base.join("dangling-dir");
        std::os::unix::fs::symlink(internal.join("secrets/nope"), &dangling_dir).unwrap();
        let mut restricted_probes = vec![
            internal.to_str().unwrap().to_owned(),
            internal.join("secrets/nope").to_str().unwrap().to_owned(),
            internal.join("worktrees").to_str().unwrap().to_owned(),
            format!("{}/../../../secrets/nope", wt_link.display()),
            format!("{}/../../../secrets", wt_link.display()),
            dangling_dir.to_str().unwrap().to_owned(),
            "/dev/fd".to_owned(),
        ];
        let alt_case = base.join("GOAT2-DATA");
        if alt_case.exists() {
            restricted_probes.push(alt_case.join("secrets").to_str().unwrap().to_owned());
            restricted_probes.push(alt_case.join("secrets/nope").to_str().unwrap().to_owned());
        }
        for probe in restricted_probes {
            let err = svc
                .list_excluding(cwd, &probe, Some(&internal))
                .unwrap_err()
                .to_command_error();
            assert_eq!(
                err.code,
                goat2_contracts::AgentSurfaceErrorCode::PermissionDenied,
                "probe {probe}"
            );
            assert_eq!(err.reason, "workspace_path_outside_root", "probe {probe}");
            assert!(!err.message.contains("goat2-data"));
            assert!(!err.message.contains(base.to_str().unwrap()));
        }

        // Managed worktree inside internal/worktrees is allowed.
        let wt_str = managed_wt.to_str().unwrap();
        let wt_listed = svc.list_excluding(cwd, wt_str, Some(&internal)).unwrap();
        assert_eq!(
            wt_listed
                .entries
                .iter()
                .map(|e| e.path.as_str())
                .collect::<Vec<_>>(),
            vec![format!("{wt_str}/README.md")]
        );

        // Outside-repo regular file (and symlink to file) -> FailedPrecondition without path leak.
        let file_symlink = base.join("link-to-skill-md");
        std::os::unix::fs::symlink(skill_dir.join("SKILL.md"), &file_symlink).unwrap();
        for non_dir in [skill_dir.join("SKILL.md"), file_symlink] {
            let err = svc
                .list_excluding(cwd, non_dir.to_str().unwrap(), Some(&internal))
                .unwrap_err()
                .to_command_error();
            assert_eq!(
                err.code,
                goat2_contracts::AgentSurfaceErrorCode::FailedPrecondition
            );
            assert_eq!(err.reason, "directory_list_failed");
            assert!(!err.message.contains("SKILL.md"));
            assert!(!err.message.contains(base.to_str().unwrap()));
        }

        // Missing outside-repo folder -> NotFound without leaking path.
        let missing_dir = base.join("does-not-exist-dir");
        let missing_err = svc
            .list_excluding(cwd, missing_dir.to_str().unwrap(), Some(&internal))
            .unwrap_err()
            .to_command_error();
        assert_eq!(
            missing_err.code,
            goat2_contracts::AgentSurfaceErrorCode::NotFound
        );
        assert_eq!(missing_err.reason, "directory_list_failed");
        assert!(!missing_err.message.contains("does-not-exist-dir"));

        // TOCTOU folder swap on outside-repo listing -> path-free DirectoryReadFailed.
        let swap_dir = base.join("swap-me");
        let swap_moved = base.join("swap-moved");
        std::fs::create_dir_all(&swap_dir).unwrap();
        let (from, to) = (swap_dir.clone(), swap_moved.clone());
        list::list_hook::set(
            swap_dir.clone(),
            list::list_hook::Stage::Recheck,
            move || {
                let _ = std::fs::rename(&from, &to);
                let _ = std::fs::create_dir_all(&from);
            },
        );
        let toctou_err = svc
            .list_excluding(cwd, swap_dir.to_str().unwrap(), Some(&internal))
            .unwrap_err()
            .to_command_error();
        assert_eq!(toctou_err.reason, "directory_list_failed");
        assert!(!toctou_err.message.contains("swap-me"));
        assert!(!toctou_err.message.contains(base.to_str().unwrap()));

        // Unreadable outside-repo folder (chmod 000) -> PermissionDenied without leaking path.
        let locked_dir = base.join("locked-dir");
        std::fs::create_dir_all(&locked_dir).unwrap();
        std::fs::set_permissions(&locked_dir, std::fs::Permissions::from_mode(0o000)).unwrap();
        let unreadable = std::fs::read_dir(&locked_dir).is_err();
        let locked_res = svc.list_excluding(cwd, locked_dir.to_str().unwrap(), Some(&internal));
        let _ = std::fs::set_permissions(&locked_dir, std::fs::Permissions::from_mode(0o755));
        if unreadable {
            let err = locked_res.unwrap_err().to_command_error();
            assert_eq!(
                err.code,
                goat2_contracts::AgentSurfaceErrorCode::PermissionDenied
            );
            assert_eq!(err.reason, "permission_denied");
            assert!(!err.message.contains("locked-dir"));
        }
    }
}

/// Cross-platform S4b-host tests (run on Unix AND Windows).
mod s4b_host_cross_platform_tests {
    use super::super::{file_io, list};
    use super::service;
    use goat2_contracts::{AgentSurfaceErrorCode, WorkspaceEntryKind};

    #[test]
    fn entry_prefix_and_join_handle_unix_and_windows_separators_cleanly() {
        // Unix host prefixes.
        assert_eq!(list::normalize_host_entry_prefix("/", false), "/");
        assert_eq!(list::normalize_host_entry_prefix("///", false), "/");
        assert_eq!(list::normalize_host_entry_prefix("~", false), "~");
        assert_eq!(list::normalize_host_entry_prefix("~/", false), "~");
        assert_eq!(list::normalize_host_entry_prefix("~\\", false), "~");
        assert_eq!(list::normalize_host_entry_prefix("~/sub/", false), "~/sub");
        assert_eq!(
            list::normalize_host_entry_prefix("/tmp/foo\\", false),
            "/tmp/foo\\"
        );

        assert_eq!(list::join_entry_path("/", "Users", true, false), "/Users");
        assert_eq!(
            list::join_entry_path("~", "SKILL.md", true, false),
            "~/SKILL.md"
        );
        assert_eq!(
            list::join_entry_path("~/sub", "a.md", true, false),
            "~/sub/a.md"
        );
        assert_eq!(
            list::join_entry_path("/tmp/foo\\", "a.md", true, false),
            "/tmp/foo\\/a.md"
        );
        assert_eq!(
            list::join_entry_path("es5/foo\\", "a.txt", false, false),
            "es5/foo\\/a.txt"
        );

        // Windows host prefixes: never produce mixed `C:\dir/child` separators.
        assert_eq!(list::normalize_host_entry_prefix("C:\\", true), "C:\\");
        assert_eq!(list::normalize_host_entry_prefix("C:/", true), "C:\\");
        assert_eq!(
            list::normalize_host_entry_prefix("C:\\dir\\", true),
            "C:\\dir"
        );
        assert_eq!(list::normalize_host_entry_prefix("~\\", true), "~");
        assert_eq!(
            list::join_entry_path("C:\\", "Users", true, true),
            "C:\\Users"
        );
        assert_eq!(
            list::join_entry_path("C:\\dir", "a.md", true, true),
            "C:\\dir\\a.md"
        );
        assert_eq!(
            list::join_entry_path("C:/dir", "a.md", true, true),
            "C:/dir/a.md"
        );
        assert_eq!(list::join_entry_path("~", "a.md", true, true), "~/a.md");
    }

    #[test]
    fn windows_network_and_device_namespace_classifier_blocks_unc_and_device_paths() {
        for blocked in [
            r"\\server\share\file.txt",
            "//server/share/file.txt",
            r"\\?\UNC\server\share\file.txt",
            r"\\?\GLOBALROOT\Device\Mup\attacker\share",
            r"\\.\pipe\docker_engine",
            r"\\.\GLOBALROOT\Device\Mup\attacker\share",
        ] {
            assert!(
                file_io::is_windows_network_or_device_str(blocked),
                "expected network/device path to be blocked: {blocked}"
            );
        }
        for local in [
            r"C:\Users\jun\notes.md",
            r"\\?\C:\Users\jun\notes.md",
            "\\?/D:/repo/file.md",
            "/Users/jun/notes.md",
            "~/notes.md",
            "relative/path.md",
        ] {
            assert!(
                !file_io::is_windows_network_or_device_str(local),
                "expected local path to be allowed: {local}"
            );
        }
    }

    #[test]
    fn outside_repo_listing_and_guards_work_cross_platform() {
        let base = tempfile::tempdir().unwrap();
        let base = std::fs::canonicalize(base.path()).unwrap();
        let repo = base.join("repo");
        let outside = base.join("outside-folder");
        let internal = base.join("goat2-data");
        let wt = internal.join("worktrees/proj/wt1");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::create_dir_all(outside.join("sub")).unwrap();
        std::fs::create_dir_all(outside.join(".GIT")).unwrap();
        std::fs::create_dir_all(internal.join("secrets")).unwrap();
        std::fs::create_dir_all(&wt).unwrap();
        std::fs::write(outside.join("note.md"), "# hi").unwrap();
        std::fs::write(outside.join("sub/inner.md"), "# inner").unwrap();
        std::fs::write(outside.join(".GIT/config"), "x").unwrap();
        std::fs::write(internal.join("secrets/key"), "SECRET").unwrap();
        std::fs::write(wt.join("ok.txt"), "ok").unwrap();

        let svc = service();
        let cwd = repo.to_str().unwrap();
        let outside_str = outside.to_str().unwrap();

        // Plain `list` refuses outside-repo folder; `list_excluding` allows it and hides `.GIT`.
        assert_eq!(
            svc.list(cwd, outside_str).unwrap_err().reason(),
            "directory_list_failed"
        );
        let listed = svc
            .list_excluding(cwd, outside_str, Some(&internal))
            .unwrap();
        assert_eq!(listed.entries.len(), 2);
        assert!(
            listed
                .entries
                .iter()
                .any(|e| { e.kind == WorkspaceEntryKind::File && e.path.ends_with("note.md") })
        );
        assert!(
            listed
                .entries
                .iter()
                .any(|e| { e.kind == WorkspaceEntryKind::Directory && e.path.ends_with("sub") })
        );
        assert!(
            !listed
                .entries
                .iter()
                .any(|e| e.path.to_ascii_lowercase().contains(".git"))
        );

        // Entering `.GIT` or `GIT~1` is refused without path leak.
        for bad in [outside.join(".GIT"), outside.join("GIT~1")] {
            let err = svc
                .list_excluding(cwd, bad.to_str().unwrap(), Some(&internal))
                .unwrap_err()
                .to_command_error();
            assert_eq!(err.reason, "directory_list_failed");
            assert!(!err.message.contains("outside-folder"));
        }

        // Missing outside folder -> NotFound; regular file -> FailedPrecondition; zero path leak.
        let missing = svc
            .list_excluding(
                cwd,
                base.join("absent-dir").to_str().unwrap(),
                Some(&internal),
            )
            .unwrap_err()
            .to_command_error();
        assert_eq!(missing.code, AgentSurfaceErrorCode::NotFound);
        assert!(!missing.message.contains("absent-dir"));

        let not_dir = svc
            .list_excluding(
                cwd,
                outside.join("note.md").to_str().unwrap(),
                Some(&internal),
            )
            .unwrap_err()
            .to_command_error();
        assert_eq!(not_dir.code, AgentSurfaceErrorCode::FailedPrecondition);
        assert!(!not_dir.message.contains("note.md"));

        // Internal data dir, missing paths inside it, and `worktrees` container are restricted,
        // while a managed worktree inside `worktrees` is allowed.
        for blocked in [
            internal.clone(),
            internal.join("secrets/absent"),
            internal.join("worktrees"),
        ] {
            let err = svc
                .list_excluding(cwd, blocked.to_str().unwrap(), Some(&internal))
                .unwrap_err()
                .to_command_error();
            assert_eq!(err.code, AgentSurfaceErrorCode::PermissionDenied);
            assert_eq!(err.reason, "workspace_path_outside_root");
            assert!(!err.message.contains("goat2-data"));
        }
        let wt_listed = svc
            .list_excluding(cwd, wt.to_str().unwrap(), Some(&internal))
            .unwrap();
        assert_eq!(wt_listed.entries.len(), 1);
        assert!(wt_listed.entries[0].path.ends_with("ok.txt"));
    }

    #[cfg(unix)]
    #[test]
    fn arbitrary_path_doc_viewer_allows_dot_folders_and_scoped_internal_while_blocking_secrets() {
        use super::service;
        use crate::files::file_io::{self, FileFailure};
        use crate::files::policy::ThreadInternalScope;
        const B: usize = 8 * 1024 * 1024 - 80 * 1024;

        let dir = tempfile::tempdir().unwrap();
        let base = std::fs::canonicalize(dir.path()).unwrap();
        let repo = base.join("repo");
        let gestalt = base.join(".gestalt");
        let sibling = base.join("iosforge");
        let ssh = base.join(".ssh");
        let aws = base.join(".aws");
        let internal = base.join("goat2-data");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::create_dir_all(&gestalt).unwrap();
        std::fs::create_dir_all(&sibling).unwrap();
        std::fs::create_dir_all(&ssh).unwrap();
        std::fs::create_dir_all(&aws).unwrap();
        std::fs::create_dir_all(internal.join("skills/dev")).unwrap();
        std::fs::create_dir_all(internal.join("memory")).unwrap();
        std::fs::create_dir_all(internal.join("secrets")).unwrap();
        std::fs::create_dir_all(internal.join("threads/thr-a/artifacts")).unwrap();
        std::fs::create_dir_all(internal.join("threads/thr-b/artifacts")).unwrap();

        std::fs::write(repo.join(".env"), "LOCAL_DEV=1").unwrap();
        std::fs::write(gestalt.join("doc.md"), "# Gestalt Doc").unwrap();
        std::fs::write(sibling.join("notes.md"), "# Sibling Doc").unwrap();
        std::fs::write(sibling.join(".env"), "EXTERNAL_SECRET=1").unwrap();
        std::fs::write(sibling.join(".env.example"), "EXAMPLE=1").unwrap();
        std::fs::write(ssh.join("id_ed25519"), "PRIVATE KEY").unwrap();
        std::fs::write(aws.join("credentials"), "[default]").unwrap();
        std::fs::write(internal.join("skills/dev/SKILL.md"), "# Skill").unwrap();
        std::fs::write(internal.join("memory/USER.md"), "# Memory").unwrap();
        std::fs::write(internal.join("secrets/vault.json"), "{}").unwrap();
        std::fs::write(internal.join("threads/thr-a/card.json"), "{}").unwrap();
        std::fs::write(internal.join("threads/thr-a/artifacts/plan.md"), "# Plan A").unwrap();
        std::fs::write(internal.join("threads/thr-b/artifacts/plan.md"), "# Plan B").unwrap();

        // Symlink inside repo to external doc (regular file) vs secret vs external dir.
        std::os::unix::fs::symlink(sibling.join("notes.md"), repo.join("ext-doc.md")).unwrap();
        std::os::unix::fs::symlink(ssh.join("id_ed25519"), repo.join("leak-key.md")).unwrap();
        std::os::unix::fs::symlink(&sibling, repo.join("ext-dir")).unwrap();

        let cwd = repo.to_str().unwrap();
        let scope_a = ThreadInternalScope {
            thread_id: Some("thr-a".into()),
            antigravity_brain_rel: None,
        };

        // Positive reads: in-workspace `.env`, `.gestalt/doc.md`, sibling doc, `.env.example`,
        // external file symlink, global user-readable internal (`skills/`, `memory/`),
        // and requesting thread's own `artifacts/`.
        assert_eq!(
            file_io::read_with_scope(cwd, ".env", false, None, Some(&internal), Some(&scope_a), B)
                .unwrap()
                .contents,
            "LOCAL_DEV=1"
        );
        assert_eq!(
            file_io::read_with_scope(
                cwd,
                gestalt.join("doc.md").to_str().unwrap(),
                false,
                None,
                Some(&internal),
                Some(&scope_a),
                B
            )
            .unwrap()
            .contents,
            "# Gestalt Doc"
        );
        assert_eq!(
            file_io::read_with_scope(
                cwd,
                sibling.join("notes.md").to_str().unwrap(),
                false,
                None,
                Some(&internal),
                Some(&scope_a),
                B
            )
            .unwrap()
            .contents,
            "# Sibling Doc"
        );
        assert_eq!(
            file_io::read_with_scope(
                cwd,
                sibling.join(".env.example").to_str().unwrap(),
                false,
                None,
                Some(&internal),
                Some(&scope_a),
                B
            )
            .unwrap()
            .contents,
            "EXAMPLE=1"
        );
        assert_eq!(
            file_io::read_with_scope(
                cwd,
                "ext-doc.md",
                false,
                None,
                Some(&internal),
                Some(&scope_a),
                B
            )
            .unwrap()
            .contents,
            "# Sibling Doc"
        );
        assert_eq!(
            file_io::read_with_scope(
                cwd,
                internal.join("skills/dev/SKILL.md").to_str().unwrap(),
                false,
                None,
                Some(&internal),
                Some(&scope_a),
                B
            )
            .unwrap()
            .contents,
            "# Skill"
        );
        assert_eq!(
            file_io::read_with_scope(
                cwd,
                internal.join("memory/USER.md").to_str().unwrap(),
                false,
                None,
                Some(&internal),
                Some(&scope_a),
                B
            )
            .unwrap()
            .contents,
            "# Memory"
        );
        assert_eq!(
            file_io::read_with_scope(
                cwd,
                internal
                    .join("threads/thr-a/artifacts/plan.md")
                    .to_str()
                    .unwrap(),
                false,
                None,
                Some(&internal),
                Some(&scope_a),
                B
            )
            .unwrap()
            .contents,
            "# Plan A"
        );

        // Security negatives: `.ssh`, `.aws`, external `.env`, symlink-to-secret, `/etc/shadow`
        // ALL fail with `SensitivePathBlocked` (same error whether existing or missing).
        for secret in [
            ssh.join("id_ed25519").to_str().unwrap().to_owned(),
            ssh.join("does-not-exist").to_str().unwrap().to_owned(),
            aws.join("credentials").to_str().unwrap().to_owned(),
            sibling.join(".env").to_str().unwrap().to_owned(),
            "leak-key.md".to_owned(),
            "/etc/shadow".to_owned(),
        ] {
            assert_eq!(
                file_io::read_with_scope(
                    cwd,
                    &secret,
                    false,
                    None,
                    Some(&internal),
                    Some(&scope_a),
                    B
                )
                .unwrap_err(),
                FileFailure::SensitivePathBlocked,
                "must fail closed as SensitivePathBlocked: {secret}"
            );
        }

        // Host internal secrets, cross-thread artifacts, and `..` exit from `artifacts/` fail closed.
        for blocked_internal in [
            internal.join("secrets/vault.json"),
            internal.join("threads/thr-a/card.json"),
            internal.join("threads/thr-b/artifacts/plan.md"),
            internal.join("threads/thr-a/artifacts/../card.json"),
        ] {
            assert_eq!(
                file_io::read_with_scope(
                    cwd,
                    blocked_internal.to_str().unwrap(),
                    false,
                    None,
                    Some(&internal),
                    Some(&scope_a),
                    B
                )
                .unwrap_err(),
                FileFailure::WorkspacePathOutsideRoot,
                "must fail closed as WorkspacePathOutsideRoot: {}",
                blocked_internal.display()
            );
        }

        // Listing: external regular-file symlink is listed; secret symlink & external dir symlink
        // are omitted; listing `~/.ssh` is refused; listing `skills/dev` succeeds.
        let svc = service();
        let repo_list = svc
            .list_excluding_with_scope(cwd, "", Some(&internal), Some(&scope_a))
            .unwrap();
        let names: Vec<&str> = repo_list.entries.iter().map(|e| e.path.as_str()).collect();
        assert!(names.contains(&"ext-doc.md"), "{names:?}");
        assert!(names.contains(&".env"), "{names:?}");
        assert!(!names.contains(&"leak-key.md"), "{names:?}");
        assert!(!names.contains(&"ext-dir"), "{names:?}");
        assert!(
            svc.list_excluding_with_scope(
                cwd,
                ssh.to_str().unwrap(),
                Some(&internal),
                Some(&scope_a)
            )
            .is_err()
        );
        let skills_list = svc
            .list_excluding_with_scope(
                cwd,
                internal.join("skills/dev").to_str().unwrap(),
                Some(&internal),
                Some(&scope_a),
            )
            .unwrap();
        assert_eq!(skills_list.entries.len(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn resolve_asset_file_blocks_missing_secret_and_dangling_secret_symlink_before_canonicalize() {
        use crate::files::file_io::FileFailure;
        use std::fs;

        let dir = tempfile::tempdir().unwrap();
        let base = fs::canonicalize(dir.path()).unwrap();
        let repo = base.join("repo");
        let ssh = base.join(".ssh");
        fs::create_dir_all(&repo).unwrap();
        fs::create_dir_all(&ssh).unwrap();

        // Dangling symlink pointing at a non-existent file inside `.ssh/`.
        std::os::unix::fs::symlink(ssh.join("missing.png"), repo.join("dangling-secret.png"))
            .unwrap();

        let cwd = repo.to_str().unwrap();
        assert_eq!(
            file_io::resolve_asset_file(cwd, ".ssh/missing.png", None).unwrap_err(),
            FileFailure::SensitivePathBlocked
        );
        assert_eq!(
            file_io::resolve_asset_file(cwd, "dangling-secret.png", None).unwrap_err(),
            FileFailure::SensitivePathBlocked
        );
    }

    #[cfg(unix)]
    #[test]
    fn browse_root_containment_blocks_traversal_and_escaping_symlinks() {
        use super::service;
        use crate::files::file_io::{self, FileFailure};
        use goat2_contracts::{AgentSurfaceErrorCode, WorkspaceEntryKind};

        const B: usize = 1024 * 1024;
        let dir = tempfile::tempdir().unwrap();
        let base = std::fs::canonicalize(dir.path()).unwrap();
        let repo = base.join("workspace");
        let switched_root = base.join("other-project");
        let sibling = base.join("sibling");
        let internal = base.join("goat2-data");
        std::fs::create_dir_all(switched_root.join("src")).unwrap();
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::create_dir_all(&sibling).unwrap();
        std::fs::create_dir_all(internal.join("secrets")).unwrap();

        std::fs::write(switched_root.join("README.md"), "# Other Project\n").unwrap();
        std::fs::write(switched_root.join("src/main.rs"), "fn main() {}\n").unwrap();
        std::fs::write(switched_root.join(".env"), "API_KEY=secret\n").unwrap();
        std::fs::write(sibling.join("private.txt"), "OUTSIDE_ROOT").unwrap();
        std::fs::write(internal.join("secrets/token"), "INTERNAL").unwrap();
        // Symlink inside switched_root pointing to a regular file outside switched_root.
        std::os::unix::fs::symlink(
            sibling.join("private.txt"),
            switched_root.join("escape-link.txt"),
        )
        .unwrap();

        let svc = service();
        let cwd = repo.to_str().unwrap();
        let root_str = switched_root.to_str().unwrap();

        // Valid switched root lists its files and hides `.env` and escaping file symlinks.
        let listed = svc
            .list_excluding_with_scope(cwd, root_str, Some(&internal), None)
            .unwrap();
        let paths: Vec<&str> = listed.entries.iter().map(|e| e.path.as_str()).collect();
        assert!(paths.contains(&format!("{root_str}/README.md").as_str()));
        assert!(paths.contains(&format!("{root_str}/src").as_str()));
        assert!(
            !paths.iter().any(|p| p.ends_with("/.env")),
            "switched browse root must hide .env: {paths:?}"
        );
        assert!(
            !paths.iter().any(|p| p.ends_with("/escape-link.txt")),
            "switched browse root must omit symlinks escaping the root: {paths:?}"
        );
        assert!(listed.entries.iter().any(
            |e| e.path == format!("{root_str}/src") && e.kind == WorkspaceEntryKind::Directory
        ));

        // Reading a normal file under switched root succeeds; `.env` is blocked.
        let read_ok = file_io::read_with_scope(
            cwd,
            &format!("{root_str}/src/main.rs"),
            false,
            None,
            Some(&internal),
            None,
            B,
        )
        .unwrap();
        assert_eq!(read_ok.contents, "fn main() {}\n");
        assert_eq!(
            file_io::read_with_scope(
                cwd,
                &format!("{root_str}/.env"),
                false,
                None,
                Some(&internal),
                None,
                B,
            )
            .unwrap_err(),
            FileFailure::SensitivePathBlocked
        );

        // Path traversal via `..` out of switched root MUST fail closed for both listing and reads.
        let traverse_dir = format!("{root_str}/../sibling");
        let list_err = svc
            .list_excluding_with_scope(cwd, &traverse_dir, Some(&internal), None)
            .unwrap_err()
            .to_command_error();
        assert_eq!(list_err.code, AgentSurfaceErrorCode::PermissionDenied);
        assert_eq!(list_err.reason, "workspace_path_outside_root");

        let traverse_file = format!("{root_str}/../sibling/private.txt");
        assert_eq!(
            file_io::read_with_scope(cwd, &traverse_file, false, None, Some(&internal), None, B)
                .unwrap_err(),
            FileFailure::WorkspacePathOutsideRoot
        );

        // Control characters fail closed without path leak.
        let ctrl_dir = format!("{root_str}\0/src");
        let ctrl_err = svc
            .list_excluding_with_scope(cwd, &ctrl_dir, Some(&internal), None)
            .unwrap_err()
            .to_command_error();
        assert_eq!(ctrl_err.code, AgentSurfaceErrorCode::PermissionDenied);
        assert_eq!(ctrl_err.reason, "workspace_path_outside_root");
        assert_eq!(
            file_io::read_with_scope(
                cwd,
                &format!("{root_str}/README.md\n"),
                false,
                None,
                Some(&internal),
                None,
                B,
            )
            .unwrap_err(),
            FileFailure::WorkspacePathOutsideRoot
        );
    }
}
