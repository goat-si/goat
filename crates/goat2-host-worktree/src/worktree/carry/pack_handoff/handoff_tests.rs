//! Pack handoff end to end between two real repositories on this machine (source and
//! destination clones), with sentinel hooks and filter drivers armed in both.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Write;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::*;
use crate::worktree::carry::capture;

/// A fixed clock for staging (the TTL is tested by moving it, never by waiting).
fn t0() -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(1_900_000_000)
}

fn plain_git(dir: &Path, args: &[&str]) -> std::process::Output {
    goat2_host_testkit::git()
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap()
}

fn git_in(dir: &Path, args: &[&str]) -> String {
    let out = plain_git(dir, args);
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim_end().to_owned()
}

fn git_stdin(dir: &Path, args: &[&str], input: &[u8]) -> Vec<u8> {
    let mut child = goat2_host_testkit::git()
        .current_dir(dir)
        .args(args)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "git {args:?}");
    out.stdout
}

fn write(path: &Path, bytes: &[u8]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

fn make_executable(path: &Path) {
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

/// Incompressible bytes (xorshift), so pack sizes follow file sizes.
fn noise(len: usize, mut seed: u64) -> Vec<u8> {
    let mut out = Vec::with_capacity(len + 8);
    while out.len() < len {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        out.extend_from_slice(&seed.to_le_bytes());
    }
    out.truncate(len);
    out
}

struct Fixture {
    _dir: tempfile::TempDir,
    root: PathBuf,
    src: PathBuf,
    dst: PathBuf,
    markers: PathBuf,
}

/// A source repository with one commit and a destination cloned from it at that commit.
fn fixture() -> Fixture {
    let scratch = std::env::home_dir()
        .unwrap()
        .join(".cache/goat2/scratch/pack-handoff");
    fs::create_dir_all(&scratch).unwrap();
    let dir = tempfile::Builder::new()
        .prefix("t-")
        .tempdir_in(scratch)
        .unwrap();
    let root = fs::canonicalize(dir.path()).unwrap();
    let src = root.join("src");
    fs::create_dir(&src).unwrap();
    git_in(&src, &["init", "-q", "-b", "main"]);
    git_in(&src, &["config", "user.name", "test"]);
    git_in(&src, &["config", "user.email", "test@example.invalid"]);
    write(&src.join("tracked.txt"), b"base\n");
    write(&src.join("deleted.txt"), b"gone soon\n");
    write(&src.join("tool.sh"), b"#!/bin/sh\necho tool\n");
    make_executable(&src.join("tool.sh"));
    write(&src.join("data.dat"), &[0, 159, 146, 150, 255]);
    write(&src.join(".gitignore"), b"*.log\n");
    git_in(&src, &["add", "."]);
    git_in(&src, &["commit", "-qm", "base"]);
    let dst = root.join("dst");
    git_in(
        &root,
        &[
            "clone",
            "-q",
            "--no-local",
            src.to_str().unwrap(),
            dst.to_str().unwrap(),
        ],
    );
    let markers = root.join("markers");
    fs::create_dir(&markers).unwrap();
    Fixture {
        _dir: dir,
        root,
        src,
        dst,
        markers,
    }
}

/// Two commits ahead of the destination plus staged, unstaged, untracked, deleted, executable,
/// symlinked and ignored changes; the tip carries a .gitattributes that points every kind of
/// file at a filter driver.
fn source_work(src: &Path) {
    write(
        &src.join(".gitattributes"),
        b"*.txt filter=sentinel\n*.proc filter=procfilter\n*.bin filter=lfs\n*.weird filter=a=b.c\n",
    );
    write(&src.join("feature.txt"), b"feature one\n");
    git_in(src, &["add", ".gitattributes", "feature.txt"]);
    git_in(src, &["commit", "-qm", "ahead one"]);
    write(&src.join("tracked.txt"), b"committed edit\n");
    fs::create_dir_all(src.join("docs")).unwrap();
    symlink("../tracked.txt", src.join("docs/up")).unwrap();
    write(&src.join("payload.bin"), &noise(3000, 7));
    write(&src.join("odd.weird"), b"weird driver name\n");
    // Last in path order: a failing process filter stops git, so the controls reach it last.
    write(&src.join("zz.proc"), b"process filtered\n");
    git_in(src, &["add", "-A"]);
    git_in(src, &["commit", "-qm", "ahead two"]);
    write(&src.join("tracked.txt"), b"staged edit\n");
    git_in(src, &["add", "tracked.txt"]);
    write(&src.join("tracked.txt"), b"unstaged edit\n");
    fs::remove_file(src.join("deleted.txt")).unwrap();
    write(&src.join("notes/new.txt"), b"untracked note\n");
    write(&src.join("run.sh"), b"#!/bin/sh\necho run\n");
    make_executable(&src.join("run.sh"));
    write(&src.join("odd.weird"), b"weird driver name, changed\n");
    symlink("tracked.txt", src.join("link")).unwrap();
    write(&src.join("build.log"), b"ignored, stays here\n");
}

const HOOKS: [&str; 13] = [
    "post-checkout",
    "pre-applypatch",
    "post-applypatch",
    "pre-commit",
    "prepare-commit-msg",
    "commit-msg",
    "post-commit",
    "post-index-change",
    "reference-transaction",
    "post-merge",
    "post-rewrite",
    "pre-auto-gc",
    "pre-push",
];

/// Executable hooks and configured programs (filters, fsmonitor, signing) that each leave a
/// marker file named "<tag>-<what>" when git runs them.
fn arm(repo: &Path, markers: &Path, tag: &str, configured_hooks_path: bool) {
    let tools = repo.parent().unwrap().join(format!("tools-{tag}"));
    fs::create_dir_all(tools.join("hooks")).unwrap();
    let mark = |what: &str| format!("touch '{}/{tag}-{what}'", markers.display());
    for dir in [repo.join(".git/hooks"), tools.join("hooks")] {
        for hook in HOOKS {
            let path = dir.join(hook);
            write(
                &path,
                format!("#!/bin/sh\n{}\nexit 0\n", mark(&format!("hook-{hook}"))).as_bytes(),
            );
            make_executable(&path);
        }
    }
    let script = |name: &str, body: String| {
        let path = tools.join(name);
        write(&path, format!("#!/bin/sh\n{body}\n").as_bytes());
        make_executable(&path);
        path.to_str().unwrap().to_owned()
    };
    let fsmonitor = script("fsmonitor.sh", format!("{}\nexit 1", mark("fsmonitor")));
    let gpg = script("gpg.sh", format!("{}\nexit 1", mark("gpg")));
    let clean = script("clean.sh", format!("{}\ncat", mark("filter-clean")));
    let smudge = script("smudge.sh", format!("{}\ncat", mark("filter-smudge")));
    let process = script("process.sh", format!("{}\nexit 1", mark("filter-process")));
    let weird_clean = script(
        "weird-clean.sh",
        format!("{}\ncat", mark("filter-weird-clean")),
    );
    let weird_smudge = script(
        "weird-smudge.sh",
        format!("{}\ncat", mark("filter-weird-smudge")),
    );
    let mut settings = vec![
        ("core.fsmonitor", fsmonitor),
        ("commit.gpgSign", "true".to_owned()),
        ("gpg.program", gpg),
        ("filter.sentinel.clean", clean.clone()),
        ("filter.sentinel.smudge", smudge.clone()),
        ("filter.sentinel.required", "true".to_owned()),
        ("filter.procfilter.process", process),
        ("filter.procfilter.required", "true".to_owned()),
        ("filter.lfs.clean", clean.clone()),
        ("filter.lfs.smudge", smudge.clone()),
        ("filter.lfs.required", "true".to_owned()),
        ("filter.a=b.c.clean", weird_clean),
        ("filter.a=b.c.smudge", weird_smudge),
    ];
    if configured_hooks_path {
        settings.push((
            "core.hooksPath",
            tools.join("hooks").to_str().unwrap().to_owned(),
        ));
    }
    for (key, value) in settings {
        git_in(repo, &["config", key, &value]);
    }
}

fn fired(markers: &Path) -> BTreeSet<String> {
    fs::read_dir(markers)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect()
}

/// Removes the filter drivers [`arm`] configured, keeping its hooks and other programs.
fn disarm_filters(repo: &Path) {
    for section in [
        "filter.sentinel",
        "filter.procfilter",
        "filter.lfs",
        "filter.a=b.c",
    ] {
        git_in(repo, &["config", "--remove-section", section]);
    }
}

/// An executable that leaves the marker `name` and passes its input through.
fn marker_script(dir: &Path, markers: &Path, name: &str) -> String {
    let path = dir.join(format!("{name}.sh"));
    write(
        &path,
        format!("#!/bin/sh\ntouch '{}/{name}'\ncat\n", markers.display()).as_bytes(),
    );
    make_executable(&path);
    path.to_str().unwrap().to_owned()
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Node {
    File { bytes: Vec<u8>, executable: bool },
    Link(PathBuf),
}

/// Every file and symlink under a checkout except its git folder (or file).
fn files(root: &Path) -> BTreeMap<String, Node> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, Node>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let rel = path
                .strip_prefix(root)
                .unwrap()
                .to_str()
                .unwrap()
                .to_owned();
            if rel == ".git" {
                continue;
            }
            let meta = fs::symlink_metadata(&path).unwrap();
            if meta.file_type().is_symlink() {
                out.insert(rel, Node::Link(fs::read_link(&path).unwrap()));
            } else if meta.is_dir() {
                walk(root, &path, out);
            } else {
                out.insert(
                    rel,
                    Node::File {
                        bytes: fs::read(&path).unwrap(),
                        executable: meta.permissions().mode() & 0o111 != 0,
                    },
                );
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

fn haves(f: &Fixture) -> Vec<String> {
    vec![git_in(&f.dst, &["rev-parse", "HEAD"])]
}

async fn capture_with(f: &Fixture, haves: &[String]) -> Result<PackOffer, HandoffError> {
    capture_pack(
        &Git::default(),
        CaptureRequest {
            source: &f.src,
            destination_haves: haves,
            transcript: &["handoff started".to_owned()],
            policy: &SensitivePathPolicy::default(),
        },
    )
    .await
}

fn transfer(offer: &PackOffer, staging: &Path) -> VerifiedPack {
    let mut stage = HandoffStaging::open(staging, offer.manifest().clone(), t0()).unwrap();
    for index in stage.missing() {
        stage.accept(&offer.chunk(index).unwrap(), t0()).unwrap();
    }
    stage.finish(t0()).unwrap()
}

async fn restore(
    pack: &VerifiedPack,
    target: RestoreTarget,
) -> Result<RestoreReceipt, HandoffError> {
    restore_pack(
        &Git::default(),
        pack,
        target,
        &SensitivePathPolicy::default(),
    )
    .await
}

fn fresh(f: &Fixture, name: &str) -> RestoreTarget {
    RestoreTarget::FreshWorktree {
        repository: f.dst.clone(),
        path: f.root.join(name),
        branch: format!("handoff/{name}"),
    }
}

fn snapshot_refs(repo: &Path) -> String {
    git_in(repo, &["for-each-ref", "--format=%(refname)", "refs/goat"])
}

/// A pack made with plain git from the source's current commit, skipping every source check, as
/// a hostile or broken sender could; `extra` commits go into the pack too.
fn crafted_offer(f: &Fixture, extra: &[&str]) -> PackOffer {
    let prerequisite = git_in(&f.dst, &["rev-parse", "HEAD"]);
    let tip = git_in(&f.src, &["rev-parse", "HEAD"]);
    let snapshot = git_in(
        &f.src,
        &["commit-tree", "HEAD^{tree}", "-p", "HEAD", "-m", "snapshot"],
    );
    let mut revs = format!("{snapshot}\n");
    for commit in extra {
        revs.push_str(&format!("{commit}\n"));
    }
    revs.push_str(&format!("^{prerequisite}\n"));
    let pack = git_stdin(
        &f.src,
        &["pack-objects", "--stdout", "--revs", "--thin", "-q"],
        revs.as_bytes(),
    );
    let manifest = HandoffManifest {
        version: MANIFEST_VERSION,
        handoff_id: uuid::Uuid::new_v4().to_string(),
        object_format: "sha1".into(),
        prerequisites: vec![prerequisite],
        tip,
        snapshot,
        source_branch: None,
        pack_bytes: pack.len() as u64,
        pack_sha256: sha256_hex(&pack),
        chunk_bytes: HANDOFF_CHUNK_BYTES as u32,
        chunk_sha256: pack.chunks(HANDOFF_CHUNK_BYTES).map(sha256_hex).collect(),
        transcript: TranscriptSlice::default(),
    };
    manifest.validate().unwrap();
    PackOffer { manifest, pack }
}

fn assert_untouched(f: &Fixture, name: &str) {
    assert!(!f.root.join(name).exists(), "{name} was created");
    let out = plain_git(
        &f.dst,
        &[
            "show-ref",
            "--verify",
            &format!("refs/heads/handoff/{name}"),
        ],
    );
    assert!(!out.status.success(), "branch handoff/{name} was created");
}

#[tokio::test]
async fn hooks_and_filters_never_run_and_the_work_arrives_byte_for_byte() {
    let f = fixture();
    source_work(&f.src);
    let src_head = git_in(&f.src, &["rev-parse", "HEAD"]);
    let dst_head = git_in(&f.dst, &["rev-parse", "HEAD"]);
    arm(&f.src, &f.markers, "src", false);
    arm(&f.dst, &f.markers, "dst", true);

    // The source's own drivers would convert these files: the capture refuses them, having run
    // none of them.
    let error = capture_with(&f, std::slice::from_ref(&dst_head))
        .await
        .err()
        .unwrap();
    assert_eq!(error.refusal, HandoffRefusal::FilteredContent, "{error}");
    assert_eq!(fired(&f.markers), BTreeSet::new(), "a hook or filter ran");
    assert_eq!(snapshot_refs(&f.src), "");
    disarm_filters(&f.src);

    let index_before = fs::read(f.src.join(".git/index")).unwrap();
    let source_files = files(&f.src);
    let mut expected = source_files.clone();
    assert!(expected.remove("build.log").is_some());
    let offer = capture_with(&f, std::slice::from_ref(&dst_head))
        .await
        .unwrap();
    let manifest = offer.manifest().clone();
    assert_eq!(manifest.tip, src_head);
    assert_eq!(manifest.prerequisites, [dst_head]);
    assert_eq!(manifest.source_branch.as_deref(), Some("main"));
    assert_eq!(manifest.transcript.lines, ["handoff started"]);
    let pack = transfer(&offer, &f.root.join("staging"));
    let receipt = restore(&pack, fresh(&f, "one")).await.unwrap();

    assert_eq!(fired(&f.markers), BTreeSet::new(), "a hook or filter ran");
    assert_eq!(receipt.worktree, f.root.join("one"));
    assert_eq!(files(&receipt.worktree), expected);
    assert_eq!(git_in(&receipt.worktree, &["rev-parse", "HEAD"]), src_head);
    assert_eq!(
        git_in(&f.dst, &["rev-list", "handoff/one"]),
        git_in(&f.src, &["rev-list", "HEAD"])
    );
    // The source is as it was, with no handoff ref left; the staging folder is gone.
    assert_eq!(fs::read(f.src.join(".git/index")).unwrap(), index_before);
    assert_eq!(files(&f.src), source_files);
    assert_eq!(snapshot_refs(&f.src), "");
    assert_eq!(fs::read_dir(f.root.join("staging")).unwrap().count(), 0);

    // Controls: without the hardened runner the same repositories do run what is armed. The
    // carry capture of fork snapshots (plain runner) runs the source's filters, fsmonitor and
    // index hook, a plain commit runs its signing program, and the destination (its new worktree
    // holds the carried .gitattributes) smudges and runs its hooks.
    arm(&f.src, &f.markers, "src", false);
    if let Ok(mut snapshot) = capture::capture_snapshot(&Git::default(), &f.src).await {
        snapshot.cleanup().await.unwrap();
    }
    // The process filter alone is switched off here: it would stop the commit before signing.
    let unprocessed = [
        "-c",
        "filter.procfilter.process=",
        "-c",
        "filter.procfilter.required=false",
    ];
    let _ = plain_git(
        &f.src,
        &[
            &unprocessed[..],
            &["commit", "-q", "--allow-empty", "-m", "control"],
        ]
        .concat(),
    );
    for path in ["tracked.txt", "odd.weird", "zz.proc"] {
        let _ = plain_git(
            &receipt.worktree,
            &["cat-file", "--filters", &format!("HEAD:{path}")],
        );
    }
    let _ = plain_git(&f.dst, &["switch", "-q", "-c", "control"]);
    let control = fired(&f.markers);
    for armed in [
        "src-filter-clean",
        "src-filter-weird-clean",
        "src-filter-process",
        "src-gpg",
        "src-fsmonitor",
        "src-hook-post-index-change",
        "dst-filter-smudge",
        "dst-filter-weird-smudge",
        "dst-filter-process",
        "dst-hook-post-checkout",
    ] {
        assert!(control.contains(armed), "{armed} is not armed: {control:?}");
    }
}

#[tokio::test]
async fn a_dirty_destination_is_refused_in_place_but_a_fresh_worktree_is_allowed() {
    let f = fixture();
    source_work(&f.src);
    let mut expected = files(&f.src);
    expected.remove("build.log");
    let offer = capture_with(&f, &haves(&f)).await.unwrap();
    let pack = transfer(&offer, &f.root.join("staging"));
    let dst_head = git_in(&f.dst, &["rev-parse", "HEAD"]);

    write(&f.dst.join("tracked.txt"), b"destination edit\n");
    let in_place = RestoreTarget::InPlace {
        worktree: f.dst.clone(),
        branch: "handoff/in-place".into(),
    };
    let error = restore(&pack, in_place.clone()).await.unwrap_err();
    assert_eq!(error.refusal, HandoffRefusal::DestinationDirty, "{error}");
    assert_eq!(
        fs::read(f.dst.join("tracked.txt")).unwrap(),
        b"destination edit\n"
    );
    assert_eq!(git_in(&f.dst, &["rev-parse", "HEAD"]), dst_head);
    assert_untouched(&f, "in-place");

    // A fresh worktree leaves the dirty checkout alone.
    let receipt = restore(&pack, fresh(&f, "fresh")).await.unwrap();
    assert_eq!(files(&receipt.worktree), expected);
    assert_eq!(
        fs::read(f.dst.join("tracked.txt")).unwrap(),
        b"destination edit\n"
    );

    git_in(&f.dst, &["checkout", "--", "tracked.txt"]);
    let receipt = restore(&pack, in_place).await.unwrap();
    assert_eq!(receipt.worktree, f.dst);
    assert_eq!(files(&f.dst), expected);
    assert_eq!(
        git_in(&f.dst, &["symbolic-ref", "--short", "HEAD"]),
        "handoff/in-place"
    );
}

#[tokio::test]
async fn in_place_never_overwrites_an_ignored_file_and_takes_its_switch_back() {
    let f = fixture();
    write(&f.src.join("feature.txt"), b"feature\n");
    git_in(&f.src, &["add", "feature.txt"]);
    git_in(&f.src, &["commit", "-qm", "ahead"]);
    write(&f.src.join("notes/added.txt"), b"added\n");
    write(&f.src.join("keep.log"), b"source copy\n");
    write(
        &f.src.join("dir.log/inner.txt"),
        b"inside an ignored folder\n",
    );
    git_in(&f.src, &["add", "-f", "keep.log", "dir.log/inner.txt"]);
    let offer = capture_with(&f, &haves(&f)).await.unwrap();
    let pack = transfer(&offer, &f.root.join("staging"));
    let dst_head = git_in(&f.dst, &["rev-parse", "HEAD"]);
    write(
        &f.dst.join("keep.log"),
        b"the destination's own ignored file\n",
    );
    let before = files(&f.dst);

    let error = restore(
        &pack,
        RestoreTarget::InPlace {
            worktree: f.dst.clone(),
            branch: "handoff/in-place".into(),
        },
    )
    .await
    .unwrap_err();
    assert_eq!(error.refusal, HandoffRefusal::DestinationDirty, "{error}");
    assert_eq!(files(&f.dst), before);
    assert_eq!(git_in(&f.dst, &["rev-parse", "HEAD"]), dst_head);
    assert_eq!(git_in(&f.dst, &["symbolic-ref", "--short", "HEAD"]), "main");
    assert_untouched(&f, "in-place");

    // An ignored file where the handoff needs a folder is refused the same way.
    fs::remove_file(f.dst.join("keep.log")).unwrap();
    write(
        &f.dst.join("dir.log"),
        b"an ignored file where a folder would go\n",
    );
    let before = files(&f.dst);
    let error = restore(
        &pack,
        RestoreTarget::InPlace {
            worktree: f.dst.clone(),
            branch: "handoff/in-place".into(),
        },
    )
    .await
    .unwrap_err();
    assert_eq!(error.refusal, HandoffRefusal::DestinationDirty, "{error}");
    assert!(error.detail.starts_with("dir.log "), "{error}");
    assert_eq!(files(&f.dst), before);
    assert_eq!(git_in(&f.dst, &["symbolic-ref", "--short", "HEAD"]), "main");
    assert_untouched(&f, "in-place");
}

#[tokio::test]
async fn symlinks_leaving_the_worktree_are_refused_on_both_sides() {
    // Source: an untracked absolute link, and a committed chain that is inside the worktree
    // lexically but outside it once "hop" is followed.
    let f = fixture();
    symlink("/etc/hosts", f.src.join("abs")).unwrap();
    let error = capture_with(&f, &haves(&f)).await.err().unwrap();
    assert_eq!(error.refusal, HandoffRefusal::SymlinkEscape, "{error}");
    fs::remove_file(f.src.join("abs")).unwrap();
    fs::create_dir(f.src.join("dir")).unwrap();
    symlink("..", f.src.join("dir/hop")).unwrap();
    symlink("hop/..", f.src.join("dir/esc")).unwrap();
    git_in(&f.src, &["add", "dir"]);
    git_in(&f.src, &["commit", "-qm", "chain"]);
    let error = capture_with(&f, &haves(&f)).await.err().unwrap();
    assert_eq!(error.refusal, HandoffRefusal::SymlinkEscape, "{error}");
    assert!(error.detail.contains("dir/esc"), "{error}");
    assert_eq!(snapshot_refs(&f.src), "");

    // Destination: the same tree in a pack that skipped the source's checks.
    let pack = transfer(&crafted_offer(&f, &[]), &f.root.join("staging"));
    let error = restore(&pack, fresh(&f, "escape")).await.unwrap_err();
    assert_eq!(error.refusal, HandoffRefusal::SymlinkEscape, "{error}");
    assert_untouched(&f, "escape");

    // A target that names a symlink in another case: the same link on a case-insensitive disk.
    git_in(&f.src, &["rm", "-rq", "dir"]);
    fs::create_dir(f.src.join("d")).unwrap();
    symlink("..", f.src.join("d/up")).unwrap();
    symlink("D/UP/..", f.src.join("x")).unwrap();
    git_in(&f.src, &["add", "d", "x"]);
    git_in(&f.src, &["commit", "-qm", "case alias"]);
    let error = capture_with(&f, &haves(&f)).await.err().unwrap();
    assert_eq!(error.refusal, HandoffRefusal::SymlinkEscape, "{error}");
    assert!(error.detail.starts_with("Symlink x "), "{error}");
}

#[tokio::test]
async fn a_backslash_in_a_link_name_is_refused() {
    // One name here, two folders' worth of path on Windows: "y" leaves the worktree on a disk
    // where "a\b" is a single name.
    let f = fixture();
    fs::create_dir(f.src.join("e")).unwrap();
    symlink("..", f.src.join("e/a\\b")).unwrap();
    symlink("e/a\\b/..", f.src.join("y")).unwrap();
    git_in(&f.src, &["add", "e", "y"]);
    git_in(&f.src, &["commit", "-qm", "backslash"]);
    let error = capture_with(&f, &haves(&f)).await.err().unwrap();
    assert_eq!(error.refusal, HandoffRefusal::SymlinkEscape, "{error}");
    assert!(error.detail.starts_with("Symlink y "), "{error}");
}

#[tokio::test]
async fn a_link_deleted_on_the_way_still_counts_for_the_links_after_it() {
    let f = fixture();
    // Both sides share a folder link; the carried history adds a link through it (in another
    // case) and deletes the folder link before its tip.
    fs::create_dir(f.src.join("d")).unwrap();
    symlink("..", f.src.join("d/up")).unwrap();
    git_in(&f.src, &["add", "d"]);
    git_in(&f.src, &["commit", "-qm", "shared link"]);
    git_in(&f.dst, &["pull", "-q", "--ff-only"]);
    symlink("D/UP/..", f.src.join("x")).unwrap();
    git_in(&f.src, &["add", "x"]);
    git_in(&f.src, &["commit", "-qm", "through it"]);
    git_in(&f.src, &["rm", "-rq", "d"]);
    git_in(&f.src, &["commit", "-qm", "drop the folder link"]);
    let error = capture_with(&f, &haves(&f)).await.err().unwrap();
    assert_eq!(error.refusal, HandoffRefusal::SymlinkEscape, "{error}");
    assert!(error.detail.starts_with("Symlink x "), "{error}");
}

#[test]
fn symlink_targets_may_not_leave_or_pass_through_another_symlink() {
    let targets: [(&str, &[u8]); 22] = [
        ("ok", b"tracked.txt"),
        ("dir/ok", b"../tracked.txt"),
        ("dir/hop", b".."),
        ("dir/esc", b"hop/.."),
        ("up", b".."),
        ("abs", b"/etc/passwd"),
        ("win", b"C:\\Windows"),
        ("unc", b"\\\\server\\share"),
        ("gitdir", b"dir/../.GIT/config"),
        ("loop", b"loop"),
        ("bad", b"\xff"),
        ("d/up", b".."),
        ("x", b"D/UP/.."),
        ("ok2", b"d/up"),
        // The Kelvin sign folds to "k" on case-insensitive disks.
        ("\u{212A}", b"."),
        ("kv", b"k/.."),
        ("uni", "caf\u{e9}/x".as_bytes()),
        // A backslash is part of a name on macOS and Linux, a separator on Windows.
        ("d/a\\b", b".."),
        ("xb", b"d/a\\b/.."),
        ("e\\f/y", b"../.."),
        ("dots", b".../x"),
        ("spaces", b"x/.. /y"),
    ];
    let links = validate::LinkPaths::new(targets.iter().map(|(path, _)| *path));
    let escaping: BTreeSet<&str> = targets
        .iter()
        .filter(|(path, target)| validate::escapes(&links, path, target))
        .map(|(path, _)| *path)
        .collect();
    assert_eq!(
        escaping,
        BTreeSet::from([
            "dir/esc", "up", "abs", "win", "unc", "gitdir", "bad", "x", "kv", "uni", "xb",
            "e\\f/y", "dots", "spaces"
        ])
    );
}

#[tokio::test]
async fn secret_paths_are_refused_on_both_sides() {
    let f = fixture();
    write(&f.src.join(".env.example"), b"TOKEN=\n");
    git_in(&f.src, &["add", "-f", ".env.example"]);
    let offer = capture_with(&f, &haves(&f)).await;
    assert!(offer.is_ok(), "an env template travels: {:?}", offer.err());

    // A staged .env (force-added, so ignore rules play no part).
    write(&f.src.join(".env"), b"TOKEN=secret\n");
    git_in(&f.src, &["add", "-f", ".env"]);
    let error = capture_with(&f, &haves(&f)).await.err().unwrap();
    assert_eq!(
        error.refusal,
        HandoffRefusal::SensitivePathBlocked,
        "{error}"
    );
    assert!(error.detail.contains(".env"), "{error}");
    git_in(&f.src, &["rm", "-q", "--cached", ".env"]);
    fs::remove_file(f.src.join(".env")).unwrap();

    // A key committed and deleted again still travels in the pack, so it is refused too.
    write(&f.src.join("deploy/id_ed25519"), b"PRIVATE KEY\n");
    git_in(&f.src, &["add", "-f", "deploy/id_ed25519"]);
    git_in(&f.src, &["commit", "-qm", "add key"]);
    git_in(&f.src, &["rm", "-q", "deploy/id_ed25519"]);
    git_in(&f.src, &["commit", "-qm", "remove key"]);
    let error = capture_with(&f, &haves(&f)).await.err().unwrap();
    assert_eq!(
        error.refusal,
        HandoffRefusal::SensitivePathBlocked,
        "{error}"
    );
    assert!(error.detail.contains("deploy/id_ed25519"), "{error}");
    assert_eq!(snapshot_refs(&f.src), "");

    // Destination: refused, and the key never reaches its object store (quarantine).
    let key = git_in(&f.src, &["rev-parse", "HEAD~1:deploy/id_ed25519"]);
    let pack = transfer(&crafted_offer(&f, &[]), &f.root.join("staging"));
    let error = restore(&pack, fresh(&f, "secret")).await.unwrap_err();
    assert_eq!(
        error.refusal,
        HandoffRefusal::SensitivePathBlocked,
        "{error}"
    );
    assert_untouched(&f, "secret");
    assert!(
        !plain_git(&f.dst, &["cat-file", "-e", &key])
            .status
            .success()
    );
    assert_eq!(quarantines(&f.dst), 0);
}

#[test]
fn sensitive_path_policy_matches_the_file_denylist() {
    let policy = SensitivePathPolicy::default();
    for path in [
        ".env",
        "config/.env.local",
        ".ENV.",
        "app/.env:stream",
        "keys/id_rsa",
        "deploy/id_ed25519.pub",
        "certs/server.PEM",
        "a/b.p12",
        ".ssh/config",
        "infra/.aws/credentials",
        ".npmrc",
        ".config/gh/hosts.yml",
        "home/.codex/auth.json",
        "sub/.git/config",
    ] {
        assert!(policy.blocks(path), "not blocked: {path}");
    }
    for path in [
        "src/main.rs",
        ".env.example",
        ".env.template",
        "docs/environment.md",
        ".github/workflows/ci.yml",
        "keyboard.rs",
        ".config/app.toml",
    ] {
        assert!(!policy.blocks(path), "blocked: {path}");
    }
}

#[tokio::test]
async fn chunks_are_checked_resumed_after_a_restart_and_cleaned_up() {
    let f = fixture();
    let blob = noise(1536 * 1024 + 99, 11);
    write(&f.src.join("blob.dat"), &blob);
    git_in(&f.src, &["add", "blob.dat"]);
    git_in(&f.src, &["commit", "-qm", "blob"]);
    let offer = capture_with(&f, &haves(&f)).await.unwrap();
    let manifest = offer.manifest().clone();
    let count = manifest.chunk_count() as u32;
    assert!(count >= 4, "{count} chunks");
    assert!(offer.chunk(count).is_none());
    let root = f.root.join("staging");
    let dir = root.join(&manifest.handoff_id);

    let mut stage = HandoffStaging::open(&root, manifest.clone(), t0()).unwrap();
    stage.accept(&offer.chunk(0).unwrap(), t0()).unwrap();
    let good = offer.chunk(1).unwrap();
    let mut flipped = good.clone();
    flipped.bytes[10] ^= 1;
    let mut wrong_sum = good.clone();
    wrong_sum.sha256 = "0".repeat(64);
    let mut short = good.clone();
    short.bytes.pop();
    for bad in [flipped, wrong_sum, short] {
        let error = stage.accept(&bad, t0()).unwrap_err();
        assert_eq!(error.refusal, HandoffRefusal::ChecksumMismatch, "{error}");
    }
    let mut stranger = good.clone();
    stranger.handoff_id = uuid::Uuid::new_v4().to_string();
    assert_eq!(
        stage.accept(&stranger, t0()).unwrap_err().refusal,
        HandoffRefusal::InvalidHandoff
    );
    assert_eq!(stage.missing(), (1..count).collect::<Vec<_>>());
    drop(stage);

    // A restart resumes from what is on disk; the same id with another manifest is refused.
    let later = t0() + Duration::from_secs(60);
    let mut other = manifest.clone();
    other.transcript.lines.push("changed".into());
    assert_eq!(
        HandoffStaging::open(&root, other, later)
            .err()
            .unwrap()
            .refusal,
        HandoffRefusal::InvalidHandoff
    );
    let mut stage = HandoffStaging::open(&root, manifest.clone(), later).unwrap();
    assert_eq!(stage.missing(), (1..count).collect::<Vec<_>>());
    for index in stage.missing() {
        stage.accept(&offer.chunk(index).unwrap(), later).unwrap();
    }
    assert!(stage.missing().is_empty());

    // A stored chunk that changes on disk is dropped at finish and asked for again.
    let rotten = dir.join("chunk-00002");
    let mut bytes = fs::read(&rotten).unwrap();
    bytes[0] ^= 0xff;
    fs::write(&rotten, bytes).unwrap();
    let error = stage.finish(later).err().unwrap();
    assert_eq!(error.refusal, HandoffRefusal::ChecksumMismatch, "{error}");
    let mut stage = HandoffStaging::open(&root, manifest.clone(), later).unwrap();
    assert_eq!(stage.missing(), [2]);
    stage.accept(&offer.chunk(2).unwrap(), later).unwrap();
    let pack = stage.finish(later).unwrap();
    assert!(!dir.exists(), "staging left after finish");

    let receipt = restore(&pack, fresh(&f, "chunked")).await.unwrap();
    assert_eq!(fs::read(receipt.worktree.join("blob.dat")).unwrap(), blob);
}

/// A valid manifest for arbitrary bytes, for staging tests that need no repository.
fn manifest_for(pack: &[u8]) -> HandoffManifest {
    HandoffManifest {
        version: MANIFEST_VERSION,
        handoff_id: uuid::Uuid::new_v4().to_string(),
        object_format: "sha1".into(),
        prerequisites: vec!["a".repeat(40)],
        tip: "b".repeat(40),
        snapshot: "c".repeat(40),
        source_branch: Some("main".into()),
        pack_bytes: pack.len() as u64,
        pack_sha256: sha256_hex(pack),
        chunk_bytes: HANDOFF_CHUNK_BYTES as u32,
        chunk_sha256: pack.chunks(HANDOFF_CHUNK_BYTES).map(sha256_hex).collect(),
        transcript: TranscriptSlice::default(),
    }
}

fn chunk_of(manifest: &HandoffManifest, pack: &[u8], index: usize) -> HandoffChunk {
    let start = index * HANDOFF_CHUNK_BYTES;
    let bytes = pack[start..(start + HANDOFF_CHUNK_BYTES).min(pack.len())].to_vec();
    HandoffChunk {
        handoff_id: manifest.handoff_id.clone(),
        index: index as u32,
        sha256: sha256_hex(&bytes),
        bytes,
    }
}

#[test]
fn staging_expires_aborts_and_refuses_oversized_packs() {
    let f = fixture();
    let root = f.root.join("staging");
    let pack = noise(700 * 1024, 3);
    let ttl = HANDOFF_STAGING_TTL;

    // Expiry: a chunk arriving after the TTL removes the staging.
    let manifest = manifest_for(&pack);
    let mut stage = HandoffStaging::open(&root, manifest.clone(), t0()).unwrap();
    let error = stage
        .accept(
            &chunk_of(&manifest, &pack, 0),
            t0() + ttl + Duration::from_secs(1),
        )
        .unwrap_err();
    assert_eq!(error.refusal, HandoffRefusal::StagingExpired);
    assert!(!root.join(&manifest.handoff_id).exists());

    // A clock stepped back by more than the TTL expires it too.
    let skewed = manifest_for(&pack);
    let mut stage = HandoffStaging::open(&root, skewed.clone(), t0()).unwrap();
    let error = stage
        .accept(
            &chunk_of(&skewed, &pack, 0),
            t0() - ttl - Duration::from_secs(1),
        )
        .unwrap_err();
    assert_eq!(error.refusal, HandoffRefusal::StagingExpired);
    assert!(!root.join(&skewed.handoff_id).exists());

    // The sweep removes only folders past the TTL and leaves other names alone.
    let old = manifest_for(&pack);
    let young = manifest_for(&pack);
    HandoffStaging::open(&root, old.clone(), t0()).unwrap();
    HandoffStaging::open(&root, young.clone(), t0() + Duration::from_secs(600)).unwrap();
    fs::create_dir(root.join("not-a-handoff")).unwrap();
    assert_eq!(
        sweep_expired(&root, t0() + Duration::from_secs(1200)).unwrap(),
        1
    );
    assert!(!root.join(&old.handoff_id).exists());
    assert!(root.join(&young.handoff_id).exists());
    assert!(root.join("not-a-handoff").exists());

    // Abort removes the folder and its chunks.
    let aborted = manifest_for(&pack);
    let mut stage = HandoffStaging::open(&root, aborted.clone(), t0()).unwrap();
    stage.accept(&chunk_of(&aborted, &pack, 1), t0()).unwrap();
    assert_eq!(stage.missing(), [0]);
    stage.abort().unwrap();
    assert!(!root.join(&aborted.handoff_id).exists());

    // Over the cap: refused before anything is written.
    let mut huge = manifest_for(&pack);
    huge.pack_bytes = MAX_HANDOFF_PACK_BYTES as u64 + 1;
    huge.chunk_sha256 = vec!["0".repeat(64); huge.chunk_count()];
    let error = HandoffStaging::open(&root, huge.clone(), t0())
        .err()
        .unwrap();
    assert_eq!(error.refusal, HandoffRefusal::PackTooLarge);
    assert!(!root.join(&huge.handoff_id).exists());
    let mut exact = huge;
    exact.pack_bytes = MAX_HANDOFF_PACK_BYTES as u64;
    exact.chunk_sha256 = vec!["0".repeat(64); exact.chunk_count()];
    assert!(exact.validate().is_ok());

    // Chunks that compose to a different pack than the manifest names are refused as a whole.
    let mut lying = manifest_for(&pack);
    lying.pack_sha256 = "f".repeat(64);
    let mut stage = HandoffStaging::open(&root, lying.clone(), t0()).unwrap();
    for index in 0..lying.chunk_count() {
        stage.accept(&chunk_of(&lying, &pack, index), t0()).unwrap();
    }
    assert_eq!(
        stage.finish(t0()).err().unwrap().refusal,
        HandoffRefusal::ChecksumMismatch
    );
    assert!(!root.join(&lying.handoff_id).exists());
}

#[tokio::test]
async fn a_pack_over_32_mib_is_refused_at_capture() {
    let f = fixture();
    write(
        &f.src.join("huge.dat"),
        &noise(MAX_HANDOFF_PACK_BYTES + 1024 * 1024, 5),
    );
    git_in(&f.src, &["add", "huge.dat"]);
    git_in(&f.src, &["commit", "-qm", "huge"]);
    let error = capture_with(&f, &haves(&f)).await.err().unwrap();
    assert_eq!(error.refusal, HandoffRefusal::PackTooLarge, "{error}");
    assert_eq!(snapshot_refs(&f.src), "");
}

#[tokio::test]
async fn unrelated_histories_are_refused() {
    let f = fixture();
    write(&f.src.join("feature.txt"), b"feature\n");
    git_in(&f.src, &["add", "feature.txt"]);
    git_in(&f.src, &["commit", "-qm", "ahead"]);
    let other = f.root.join("other");
    fs::create_dir(&other).unwrap();
    git_in(&other, &["init", "-q", "-b", "main"]);
    write(&other.join("else.txt"), b"unrelated\n");
    git_in(&other, &["add", "."]);
    git_in(
        &other,
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "commit",
            "-qm",
            "other",
        ],
    );

    // A commit the source does not have, and one it has that shares no history with it.
    let foreign = git_in(&other, &["rev-parse", "HEAD"]);
    let orphan = git_in(&f.src, &["commit-tree", "HEAD^{tree}", "-m", "orphan"]);
    for have in [foreign, orphan] {
        let error = capture_with(&f, &[have]).await.err().unwrap();
        assert_eq!(error.refusal, HandoffRefusal::NoCommonAncestor, "{error}");
    }
    assert_eq!(snapshot_refs(&f.src), "");

    // A destination repository without the pack's prerequisite.
    let offer = capture_with(&f, &haves(&f)).await.unwrap();
    let pack = transfer(&offer, &f.root.join("staging"));
    let target = RestoreTarget::FreshWorktree {
        repository: other.clone(),
        path: f.root.join("into-other"),
        branch: "handoff/into-other".into(),
    };
    let error = restore(&pack, target).await.unwrap_err();
    assert_eq!(error.refusal, HandoffRefusal::NoCommonAncestor, "{error}");
    assert!(!f.root.join("into-other").exists());
}

#[test]
fn transcript_slice_keeps_the_newest_lines_within_both_caps() {
    let lines: Vec<String> = (0..1500).map(|i| format!("line {i}")).collect();
    let slice = TranscriptSlice::tail(&lines);
    assert_eq!(slice.lines.len(), MAX_TRANSCRIPT_LINES);
    assert_eq!(slice.lines.first().map(String::as_str), Some("line 500"));
    assert_eq!(slice.lines.last().map(String::as_str), Some("line 1499"));
    assert!(slice.truncated);

    let wide: Vec<String> = (0..600)
        .map(|i| format!("{i:04}{}", "x".repeat(996)))
        .collect();
    let slice = TranscriptSlice::tail(&wide);
    assert_eq!(slice.lines.len(), MAX_TRANSCRIPT_BYTES / 1001);
    assert!(slice.truncated);
    assert!(slice.validate().is_ok());

    let slice = TranscriptSlice::tail(&[
        "Authorization: Bearer abcdefghijklmnopqrstuvwxyz0123".to_owned(),
        "two\r\nlines".to_owned(),
    ]);
    assert!(!slice.truncated);
    assert_eq!(slice.lines.len(), 3);
    assert!(
        !slice.lines[0].contains("abcdefghijklmnopqrstuvwxyz0123"),
        "{:?}",
        slice.lines
    );
    assert_eq!(slice.lines[1..], ["two", "lines"]);

    for lines in [
        vec![String::new(); MAX_TRANSCRIPT_LINES + 1],
        vec!["a\nb".into()],
    ] {
        let slice = TranscriptSlice {
            lines,
            truncated: false,
        };
        assert!(slice.validate().is_err());
    }
}

/// Quarantine folders left in a repository's object store.
fn quarantines(repo: &Path) -> usize {
    fs::read_dir(repo.join(".git/objects"))
        .unwrap()
        .filter(|e| {
            e.as_ref()
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with("incoming-handoff-")
        })
        .count()
}

#[tokio::test]
async fn files_behind_a_filter_the_user_runs_are_refused_at_capture() {
    let f = fixture();
    // An encryption-style filter: the commit holds rot13 text, the working file plain text.
    let rot13 = "tr A-Za-z N-ZA-Mn-za-m";
    git_in(&f.src, &["config", "filter.crypt.clean", rot13]);
    git_in(&f.src, &["config", "filter.crypt.smudge", rot13]);
    write(&f.src.join(".gitattributes"), b"secret.txt filter=crypt\n");
    write(&f.src.join("secret.txt"), b"API_TOKEN=hunter2\n");
    git_in(&f.src, &["add", ".gitattributes", "secret.txt"]);
    git_in(&f.src, &["commit", "-qm", "encrypted"]);
    assert_eq!(
        git_in(&f.src, &["cat-file", "-p", "HEAD:secret.txt"]),
        "NCV_GBXRA=uhagre2"
    );
    let error = capture_with(&f, &haves(&f)).await.err().unwrap();
    assert_eq!(error.refusal, HandoffRefusal::FilteredContent, "{error}");
    assert!(error.detail.starts_with("secret.txt "), "{error}");
    assert_eq!(snapshot_refs(&f.src), "");
    // Refused before the capture: the plain text never became an object here either.
    let plain = git_in(&f.src, &["hash-object", "--no-filters", "secret.txt"]);
    assert!(
        !plain_git(&f.src, &["cat-file", "-e", &plain])
            .status
            .success()
    );

    // A driver named lfs counts like any other.
    let g = fixture();
    git_in(&g.src, &["config", "filter.lfs.clean", "cat"]);
    git_in(&g.src, &["config", "filter.lfs.smudge", "cat"]);
    git_in(&g.src, &["config", "filter.lfs.process", "cat"]);
    write(&g.src.join(".gitattributes"), b"*.bin filter=lfs\n");
    write(&g.src.join("model.bin"), &noise(4096, 9));
    let error = capture_with(&g, &haves(&g)).await.err().unwrap();
    assert_eq!(error.refusal, HandoffRefusal::FilteredContent, "{error}");
    assert!(error.detail.starts_with("model.bin "), "{error}");
}

#[tokio::test]
async fn a_failure_after_writing_files_in_place_takes_the_checkout_back() {
    let f = fixture();
    let base = git_in(&f.dst, &["rev-parse", "HEAD"]);
    // The destination's branch tracks notes.md; the carried tip does not, its snapshot adds one.
    write(&f.dst.join("notes.md"), b"destination notes\n");
    git_in(&f.dst, &["add", "notes.md"]);
    git_in(&f.dst, &["commit", "-qm", "notes"]);
    let dst_head = git_in(&f.dst, &["rev-parse", "HEAD"]);
    write(&f.src.join("feature.txt"), b"feature\n");
    git_in(&f.src, &["add", "feature.txt"]);
    git_in(&f.src, &["commit", "-qm", "ahead"]);
    write(&f.src.join("notes.md"), b"source notes\n");
    symlink("feature.txt", f.src.join("link")).unwrap();
    let offer = capture_with(&f, &[dst_head.clone(), base]).await.unwrap();
    let pack = transfer(&offer, &f.root.join("staging"));
    // Without symlinks the snapshot's link is written as a file and fails its check, after
    // notes.md and the link were written.
    git_in(&f.dst, &["config", "core.symlinks", "false"]);
    let before = files(&f.dst);
    let error = restore(
        &pack,
        RestoreTarget::InPlace {
            worktree: f.dst.clone(),
            branch: "handoff/in-place".into(),
        },
    )
    .await
    .unwrap_err();
    assert!(error.detail.contains("link"), "{error}");
    assert_eq!(files(&f.dst), before, "{error}");
    assert_eq!(git_in(&f.dst, &["symbolic-ref", "--short", "HEAD"]), "main");
    assert_eq!(git_in(&f.dst, &["rev-parse", "HEAD"]), dst_head);
    assert_eq!(git_in(&f.dst, &["status", "--porcelain"]), "");
    assert_untouched(&f, "in-place");
}

#[tokio::test]
async fn a_filter_only_the_handoff_branch_defines_never_runs() {
    let f = fixture();
    let base = git_in(&f.dst, &["rev-parse", "HEAD"]);
    // Both sides point text files at "pwn"; the destination's own branch also changes one, so
    // switching between the branches writes it.
    for repo in [&f.src, &f.dst] {
        write(&repo.join(".gitattributes"), b"*.txt filter=pwn\n");
        git_in(repo, &["add", ".gitattributes"]);
        git_in(repo, &["commit", "-qm", "attributes"]);
    }
    write(&f.dst.join("tracked.txt"), b"destination edit\n");
    git_in(&f.dst, &["commit", "-qam", "destination edit"]);
    let dst_head = git_in(&f.dst, &["rev-parse", "HEAD"]);
    write(&f.src.join("feature.txt"), b"feature\n");
    git_in(&f.src, &["add", "feature.txt"]);
    git_in(&f.src, &["commit", "-qm", "ahead"]);
    write(&f.src.join("keep.log"), b"source copy\n");
    git_in(&f.src, &["add", "-f", "keep.log"]);
    let offer = capture_with(&f, &[dst_head, base]).await.unwrap();
    let pack = transfer(&offer, &f.root.join("staging"));

    // Only on handoff branches does the destination's configuration define the driver.
    let tools = f.root.join("tools-pwn");
    fs::create_dir(&tools).unwrap();
    let clean = marker_script(&tools, &f.markers, "pwn-clean");
    let smudge = marker_script(&tools, &f.markers, "pwn-smudge");
    let evil = tools.join("evil.config");
    write(
        &evil,
        format!("[filter \"pwn\"]\n\tclean = {clean}\n\tsmudge = {smudge}\n").as_bytes(),
    );
    git_in(
        &f.dst,
        &[
            "config",
            "includeIf.onbranch:handoff/**.path",
            evil.to_str().unwrap(),
        ],
    );
    // An ignored file where the snapshot adds keep.log fails the restore after the switch, so
    // the switch back starts on the handoff branch.
    write(&f.dst.join("keep.log"), b"the destination's own\n");
    let error = restore(
        &pack,
        RestoreTarget::InPlace {
            worktree: f.dst.clone(),
            branch: "handoff/in-place".into(),
        },
    )
    .await
    .unwrap_err();
    assert_eq!(error.refusal, HandoffRefusal::DestinationDirty, "{error}");
    assert_eq!(git_in(&f.dst, &["symbolic-ref", "--short", "HEAD"]), "main");
    assert_eq!(
        fired(&f.markers),
        BTreeSet::new(),
        "a filter ran on rollback"
    );

    let receipt = restore(&pack, fresh(&f, "fresh")).await.unwrap();
    assert_eq!(
        fired(&f.markers),
        BTreeSet::new(),
        "a filter ran on checkout"
    );
    // Control: on the handoff branch plain git does run the driver.
    let _ = plain_git(
        &receipt.worktree,
        &["cat-file", "--filters", "HEAD:feature.txt"],
    );
    assert!(fired(&f.markers).contains("pwn-smudge"));
}

#[tokio::test]
async fn an_include_inside_the_checkout_is_refused_in_place_but_not_elsewhere() {
    let f = fixture();
    write(&f.src.join("feature.txt"), b"feature\n");
    git_in(&f.src, &["add", "feature.txt"]);
    git_in(&f.src, &["commit", "-qm", "ahead"]);
    let offer = capture_with(&f, &haves(&f)).await.unwrap();
    let pack = transfer(&offer, &f.root.join("staging"));
    // Relative to .git/config: a file of the checkout, which the carried work could rewrite.
    git_in(&f.dst, &["config", "include.path", "../filters.config"]);
    let before = files(&f.dst);
    let error = restore(
        &pack,
        RestoreTarget::InPlace {
            worktree: f.dst.clone(),
            branch: "handoff/in-place".into(),
        },
    )
    .await
    .unwrap_err();
    assert_eq!(error.refusal, HandoffRefusal::InvalidHandoff, "{error}");
    assert!(error.detail.contains("filters.config"), "{error}");
    assert_eq!(files(&f.dst), before);
    assert_untouched(&f, "in-place");
    let receipt = restore(&pack, fresh(&f, "fresh")).await.unwrap();
    assert_eq!(
        fs::read(receipt.worktree.join("feature.txt")).unwrap(),
        b"feature\n"
    );
}

#[tokio::test]
async fn objects_outside_the_checked_range_never_enter_the_destination() {
    let f = fixture();
    write(&f.src.join("feature.txt"), b"feature\n");
    git_in(&f.src, &["add", "feature.txt"]);
    git_in(&f.src, &["commit", "-qm", "ahead"]);
    // A commit outside the carried history, holding a key, slipped into the pack.
    let blob = String::from_utf8(git_stdin(
        &f.src,
        &["hash-object", "-w", "--stdin"],
        b"SIDE PRIVATE KEY\n",
    ))
    .unwrap();
    let tree = String::from_utf8(git_stdin(
        &f.src,
        &["mktree"],
        format!("100644 blob {}\tid_rsa\n", blob.trim()).as_bytes(),
    ))
    .unwrap();
    let side = git_in(&f.src, &["commit-tree", tree.trim(), "-m", "side"]);
    let offer = crafted_offer(&f, &[&side]);
    let pack = transfer(&offer, &f.root.join("staging"));
    // A quarantine a crashed restore left long ago is swept by the next one.
    let stale = f.dst.join(".git/objects/incoming-handoff-stale");
    write(&stale.join("pack/leftover"), b"left by a crash\n");
    fs::File::open(&stale)
        .unwrap()
        .set_modified(UNIX_EPOCH + Duration::from_secs(1_000_000_000))
        .unwrap();
    let receipt = restore(&pack, fresh(&f, "extra")).await.unwrap();
    assert_eq!(
        fs::read(receipt.worktree.join("feature.txt")).unwrap(),
        b"feature\n"
    );
    assert!(
        !plain_git(&f.dst, &["cat-file", "-e", blob.trim()])
            .status
            .success()
    );
    assert!(
        !plain_git(&f.dst, &["cat-file", "-e", &side])
            .status
            .success()
    );
    assert_eq!(quarantines(&f.dst), 0);
}

/// The whole move as another machine drives it: probe, capture under the caller's own lease, a pack
/// saved and read back, chunks, and a restore whose repeat answers the same without a second worktree.
#[tokio::test]
async fn a_move_probes_captures_under_its_lease_and_repeats_its_restore() {
    use super::rpc::{ProbeAnswer, WireHandoffChunk, handle_pack_handoff_rpc};
    use serde_json::{Value, json};

    let f = fixture();
    let data_dir = f.root.join("target-data");
    let roots = [f.dst.clone(), data_dir.join("worktrees")];
    write(&f.src.join("unsaved.txt"), b"not committed");
    let call = |action: &'static str, payload: Value| {
        let (data_dir, roots) = (data_dir.clone(), roots.clone());
        async move { handle_pack_handoff_rpc(&data_dir, &roots, action, "move-1", Some(payload)).await }
    };
    let probe: ProbeAnswer = serde_json::from_value(
        call("probe", json!({"repoRoot": f.dst}))
            .await
            .expect("probe"),
    )
    .unwrap();
    assert_eq!(probe.haves[0], git_in(&f.dst, &["rev-parse", "HEAD"]));
    assert!(!Path::new(&probe.worktree_dir).exists());

    let lease = crate::worktree::lease::try_lease(&f.src).expect("lease");
    let request = CaptureRequest {
        source: &f.src,
        destination_haves: &probe.haves,
        transcript: &[],
        policy: &SensitivePathPolicy::default(),
    };
    let offer = capture_pack_leased(&Git::default(), request, &lease)
        .await
        .expect("a capture under the caller's own lease");
    drop(lease);
    let manifest = offer.manifest().clone();
    let mut broken = offer.pack().to_vec();
    broken[0] ^= 1;
    assert!(PackOffer::from_saved(manifest.clone(), broken).is_err());
    let offer = PackOffer::from_saved(manifest.clone(), offer.pack().to_vec()).unwrap();

    for index in 0..manifest.chunk_count() {
        let chunk = offer.chunk(u32::try_from(index).unwrap()).unwrap();
        let chunk = WireHandoffChunk::from_chunk(&chunk);
        call("stage_chunk", json!({"manifest": manifest, "chunk": chunk}))
            .await
            .expect("chunk");
    }
    let restore = |branch: &str| {
        call(
            "restore",
            json!({"manifest": manifest, "destinationRepo": f.dst, "branch": branch,
                "worktreeDir": probe.worktree_dir}),
        )
    };
    let first = restore("moved").await.expect("restore");
    let placed = PathBuf::from(first["worktree"].as_str().unwrap());
    assert_eq!(
        fs::read(placed.join("unsaved.txt")).unwrap(),
        b"not committed"
    );
    // The answer was lost: the same restore again answers it, and nothing new is created.
    let worktrees = git_in(&f.dst, &["worktree", "list"]);
    assert_eq!(restore("moved").await.expect("repeat"), first);
    assert_eq!(git_in(&f.dst, &["worktree", "list"]), worktrees);
    assert_eq!(restore("other").await.unwrap_err().0, "invalid_handoff");

    // An id that is not one never becomes a path.
    let mut escaping = serde_json::to_value(&manifest).unwrap();
    escaping["handoffId"] = json!("../../escape");
    let refused = call(
        "restore",
        json!({"manifest": escaping, "destinationRepo": f.dst, "branch": "x"}),
    )
    .await;
    assert_eq!(refused.unwrap_err().0, "invalid_handoff");
    let outside = call("probe", json!({"repoRoot": f.src})).await;
    assert_eq!(outside.unwrap_err().0, "path_not_allowed");
    // Up to 32 MB is read and hashed there (#7116).
    crate::worktree::blocking::step_probe::assert_off_this_thread("pack hashes", &f.root);
    crate::worktree::blocking::step_probe::assert_off_this_thread("pack chunks", &data_dir);
}

#[tokio::test]
async fn failed_restore_preserves_staging_so_retry_succeeds() {
    use super::rpc::{ProbeAnswer, WireHandoffChunk, handle_pack_handoff_rpc};
    use serde_json::{Value, json};

    let f = fixture();
    let data_dir = f.root.join("target-data");
    let roots = [f.dst.clone(), data_dir.join("worktrees")];
    write(&f.src.join("unsaved.txt"), b"preserve-me");
    let call = |action: &'static str, payload: Value| {
        let (data_dir, roots) = (data_dir.clone(), roots.clone());
        async move {
            handle_pack_handoff_rpc(&data_dir, &roots, action, "move-retry", Some(payload)).await
        }
    };
    let probe: ProbeAnswer = serde_json::from_value(
        call("probe", json!({"repoRoot": f.dst}))
            .await
            .expect("probe"),
    )
    .unwrap();
    let offer = capture_with(&f, &probe.haves).await.expect("capture");
    let manifest = offer.manifest().clone();
    for index in 0..manifest.chunk_count() {
        let chunk = offer.chunk(u32::try_from(index).unwrap()).unwrap();
        let chunk = WireHandoffChunk::from_chunk(&chunk);
        call("stage_chunk", json!({"manifest": manifest, "chunk": chunk}))
            .await
            .expect("chunk");
    }

    let staging_dir = staging_root(&data_dir).join(&manifest.handoff_id);
    assert!(staging_dir.exists(), "staging should exist after chunking");

    // Hold a workspace lease on the target path so restore_pack fails transiently with workspace_busy.
    let target_lease =
        crate::worktree::lease::try_lease(Path::new(&probe.worktree_dir)).expect("target lease");
    let err = call(
        "restore",
        json!({
            "manifest": manifest,
            "destinationRepo": f.dst,
            "branch": "moved-retry",
            "worktreeDir": probe.worktree_dir,
        }),
    )
    .await
    .expect_err("restore while target is leased must fail");
    assert_eq!(err.0, "workspace_busy");
    assert!(
        staging_dir.exists(),
        "staging must stay on disk when restore_pack fails so retry does not lose chunks"
    );

    // Release the lease and retry restore without re-uploading any chunks.
    drop(target_lease);
    let ok = call(
        "restore",
        json!({
            "manifest": manifest,
            "destinationRepo": f.dst,
            "branch": "moved-retry",
            "worktreeDir": probe.worktree_dir,
        }),
    )
    .await
    .expect("retry restore after transient failure must succeed from intact staging");
    let placed = PathBuf::from(ok["worktree"].as_str().unwrap());
    assert_eq!(
        fs::read(placed.join("unsaved.txt")).unwrap(),
        b"preserve-me"
    );
    assert!(
        !staging_dir.exists(),
        "staging should be removed after restore_pack succeeds"
    );
}

#[test]
fn wire_handoff_chunk_uses_base64_not_hex_and_decodes_legacy_hex() {
    use super::rpc::WireHandoffChunk;
    use serde_json::json;

    let raw = noise(1024, 9);
    let chunk = HandoffChunk {
        handoff_id: uuid::Uuid::new_v4().to_string(),
        index: 0,
        sha256: sha256_hex(&raw),
        bytes: raw.clone(),
    };
    let wire = WireHandoffChunk::from_chunk(&chunk);
    let encoded = serde_json::to_value(&wire).expect("serialize wire chunk");
    let b64 = encoded
        .get("bytesBase64")
        .and_then(|v| v.as_str())
        .expect("WireHandoffChunk must encode bytesBase64 instead of 2x bytesHex");
    assert!(
        encoded.get("bytesHex").is_none(),
        "WireHandoffChunk must omit legacy bytesHex when encoding bytesBase64"
    );
    assert!(
        b64.len() < raw.len() * 2,
        "base64 ({}) must be strictly smaller than 2x hex ({})",
        b64.len(),
        raw.len() * 2
    );
    let decoded = wire.into_chunk().expect("decode base64 chunk");
    assert_eq!(decoded, chunk);

    // Backwards compatibility: legacy peers sending bytesHex still decode cleanly.
    let hex_str: String = raw.iter().map(|b| format!("{b:02x}")).collect();
    let legacy: WireHandoffChunk = serde_json::from_value(json!({
        "handoffId": chunk.handoff_id,
        "index": chunk.index,
        "sha256": chunk.sha256,
        "bytesHex": hex_str,
    }))
    .expect("deserialize legacy bytesHex");
    assert_eq!(legacy.into_chunk().expect("decode legacy hex"), chunk);
}
