use super::*;
use serde_json::json;

thread_local! {
    /// Test seam: makes [super::write_new] fail, as a full disk or a refused create would.
    pub(super) static FAIL_WRITE_NEW: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// [super::apply] without the settled list, for tests that only count.
fn apply(dir: &Path, files: &[FileUndo], dry_run: bool) -> RollbackSummary {
    super::apply(dir, files, dry_run).0
}

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let root =
            std::env::temp_dir().join(format!("goat2-claude-automem-{}", crate::util::uuid()));
        std::fs::create_dir_all(root.join(".claude/projects/-work-repo/memory")).unwrap();
        Self(root)
    }
    fn dir(&self) -> PathBuf {
        self.0.join(".claude/projects/-work-repo/memory")
    }
    fn file(&self, name: &str) -> PathBuf {
        self.dir().join(name)
    }
    fn init(&self) -> Value {
        json!({"type": "system", "subtype": "init", "memory_paths": {"auto": format!("{}/", self.dir().display())}})
    }
    fn read(&self, name: &str) -> Option<String> {
        std::fs::read_to_string(self.file(name)).ok()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn write_result(path: &Path, before: Option<&str>, after: &str) -> Value {
    json!({
        "type": if before.is_some() { "update" } else { "create" },
        "filePath": path.to_string_lossy(),
        "content": after,
        "structuredPatch": [],
        "originalFile": before,
    })
}

fn edit_result(path: &Path, original: &str, old: &str, new: &str) -> Value {
    json!({
        "filePath": path.to_string_lossy(),
        "oldString": old,
        "newString": new,
        "originalFile": original,
        "structuredPatch": [],
        "userModified": false,
        "replaceAll": false,
    })
}

const ROLE_A: &str = "---\nname: user role\ntype: user\nmodified: 2026-12-01T09:00:00Z\n---\nThe user is a data scientist.\n";
const ROLE_B: &str = "---\nname: user role\ntype: user\nmodified: 2026-12-02T09:00:00Z\n---\nThe user is a Rust engineer.\n";

/// `unix` (a `/`-rooted path) as an absolute path of this platform: itself on Unix, `C:\...` with
/// backslashes on Windows (where a path without a drive is not absolute).
fn abs(unix: &str) -> String {
    if cfg!(windows) {
        format!("C:{}", unix.replace('/', "\\"))
    } else {
        unix.to_owned()
    }
}

#[test]
fn modified_stamp_is_ignored_only_inside_leading_frontmatter() {
    assert_eq!(
        without_modified_stamp("---\nname: a\nmodified: 1\n---\nbody\n"),
        "---\nname: a\n---\nbody\n"
    );
    assert_eq!(
        without_modified_stamp("---\r\nmodified: 1\r\nname: a\r\n---\r\nbody"),
        "---\r\nname: a\r\n---\r\nbody"
    );
    // Body text and text without (or with unclosed) frontmatter are compared whole.
    assert_eq!(
        without_modified_stamp("body\nmodified: 1\n"),
        "body\nmodified: 1\n"
    );
    assert_eq!(
        without_modified_stamp("---\nmodified: 1\nno end"),
        "---\nmodified: 1\nno end"
    );
    assert_eq!(
        without_modified_stamp("---\nname: a\n---\nmodified: 2\n"),
        "---\nname: a\n---\nmodified: 2\n"
    );
    assert!(same(
        ROLE_A,
        &ROLE_A.replace("2026-12-01T09:00:00Z", "2026-12-09T00:00:00Z")
    ));
    assert!(!same(ROLE_A, ROLE_B));
}

#[test]
fn only_a_projects_memory_folder_named_by_init_counts() {
    let ok = memory_dir_from_init(
        &json!({"memory_paths": {"auto": abs("/home/u/.claude/projects/-tmp-x/memory/")}}),
    );
    assert_eq!(
        ok,
        Some(PathBuf::from(abs("/home/u/.claude/projects/-tmp-x/memory")))
    );
    for bad in [
        json!({"memory_paths": {"auto": "relative/projects/x/memory"}}),
        json!({"memory_paths": {"auto": abs("/home/u/.claude/projects/../memory")}}),
        json!({"memory_paths": {"auto": abs("/home/u/.claude/memory")}}),
        json!({"memory_paths": {"auto": abs("/home/u/.claude/projects/x/memory/sub")}}),
        json!({"memory_paths": {"auto": abs("/home/u/.claude/projects/x/memory\n")}}),
        json!({"memory_paths": {"auto": 7}}),
        json!({"memory_paths": {}}),
        json!({}),
    ] {
        assert_eq!(memory_dir_from_init(&bad), None, "{bad}");
    }
    // Windows: a forward-slash drive spelling names the same folder; a path without a drive is
    // not absolute there and never counts.
    #[cfg(windows)]
    {
        assert_eq!(
            memory_dir_from_init(
                &json!({"memory_paths": {"auto": "C:/home/u/.claude/projects/-tmp-x/memory/"}})
            ),
            Some(PathBuf::from(r"C:\home\u\.claude\projects\-tmp-x\memory"))
        );
        assert_eq!(
            memory_dir_from_init(
                &json!({"memory_paths": {"auto": "/home/u/.claude/projects/-tmp-x/memory"}})
            ),
            None
        );
    }
}

/// The first turn starts before Claude's first init names the folder: its writes still belong to
/// it. A later init naming another folder forgets the turns traced against the old one.
#[test]
fn the_first_init_keeps_the_turn_it_arrives_in_and_a_moved_folder_forgets() {
    let s = Scratch::new();
    let mut journal = Journal::default();
    journal.begin_turn("first");
    journal.on_init(&s.init());
    journal.record_result(&write_result(&s.file("a.md"), None, "x\n"));
    let (_, files) = journal.plan("first").unwrap();
    assert_eq!(files.len(), 1);
    journal.on_init(&s.init());
    assert!(
        journal.plan("first").is_some(),
        "the same folder again keeps the turns"
    );
    journal.on_init(
        &json!({"memory_paths": {"auto": abs("/elsewhere/.claude/projects/-other/memory")}}),
    );
    assert!(journal.plan("first").is_none());
}

/// Two turns write auto memory; rolling back the second restores what the first left (Claude's
/// re-stamped `modified:` notwithstanding) and deletes what the second created; rolling back the
/// first then deletes its new file and puts the index back.
#[test]
fn rollback_restores_or_deletes_the_rewound_turns_memory_writes() {
    let s = Scratch::new();
    let mut journal = Journal::default();
    journal.on_init(&s.init());

    // Turn a: creates user_role.md and adds it to MEMORY.md.
    journal.begin_turn("prompt-a");
    std::fs::write(s.file("user_role.md"), ROLE_A).unwrap();
    journal.record_result(&write_result(&s.file("user_role.md"), None, ROLE_A));
    let index_before = "# Memory\n";
    let index_after = "# Memory\n- [User role](user_role.md)\n";
    std::fs::write(s.file("MEMORY.md"), index_after).unwrap();
    journal.record_result(&edit_result(
        &s.file("MEMORY.md"),
        index_before,
        "# Memory\n",
        index_after,
    ));

    // Turn b: rewrites user_role.md and creates project_x.md.
    journal.begin_turn("prompt-b");
    std::fs::write(s.file("user_role.md"), ROLE_B).unwrap();
    journal.record_result(&write_result(&s.file("user_role.md"), Some(ROLE_A), ROLE_B));
    std::fs::write(s.file("project_x.md"), "Project X ships Friday.\n").unwrap();
    journal.record_result(&write_result(
        &s.file("project_x.md"),
        None,
        "Project X ships Friday.\n",
    ));
    // Claude stamps the file again afterwards: only `modified:` changed.
    std::fs::write(
        s.file("user_role.md"),
        ROLE_B.replace("2026-12-02T09:00:00Z", "2026-12-03T01:02:03Z"),
    )
    .unwrap();

    let (dir, files) = journal.plan("prompt-b").unwrap();
    let dry = apply(&dir, &files, true);
    assert_eq!(
        dry,
        RollbackSummary {
            restored: 1,
            deleted: 1,
            kept: 0,
            unchanged: 0
        }
    );
    assert!(
        s.read("project_x.md").is_some(),
        "a dry run changes nothing"
    );

    let done = apply(&dir, &files, false);
    assert_eq!(
        done,
        RollbackSummary {
            restored: 1,
            deleted: 1,
            kept: 0,
            unchanged: 0
        }
    );
    assert_eq!(s.read("user_role.md").as_deref(), Some(ROLE_A));
    assert_eq!(s.read("project_x.md"), None);
    assert_eq!(
        s.read("MEMORY.md").as_deref(),
        Some(index_after),
        "turn a's index stays"
    );
    let settled: Vec<PathBuf> = files.iter().map(|f| f.relative.clone()).collect();
    journal.forget_settled_from("prompt-b", &settled);
    assert!(journal.plan("prompt-b").is_none());

    // Rolling back turn a too: its new file goes and the index is put back.
    let (dir, files) = journal.plan("prompt-a").unwrap();
    let done = apply(&dir, &files, false);
    assert_eq!(
        done,
        RollbackSummary {
            restored: 1,
            deleted: 1,
            kept: 0,
            unchanged: 0
        }
    );
    assert_eq!(s.read("user_role.md"), None);
    assert_eq!(s.read("MEMORY.md").as_deref(), Some(index_before));
    // Nothing is left behind in the folder but the index.
    let left: Vec<_> = std::fs::read_dir(s.dir())
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(left, vec![std::ffi::OsString::from("MEMORY.md")]);
}

#[test]
fn a_memory_changed_since_or_written_untraceably_is_kept() {
    let s = Scratch::new();
    let mut journal = Journal::default();
    journal.on_init(&s.init());
    journal.begin_turn("p1");
    std::fs::write(s.file("a.md"), "mine\n").unwrap();
    journal.record_result(&write_result(&s.file("a.md"), Some("old\n"), "mine\n"));
    // A person edited the index proposal before it applied: not traceable.
    journal.record_result(&json!({
        "filePath": s.file("b.md").to_string_lossy(), "oldString": "x", "newString": "y",
        "originalFile": "x", "userModified": true
    }));
    std::fs::write(s.file("b.md"), "y\n").unwrap();
    // c.md was already put back by hand: nothing to do.
    journal.record_result(&write_result(&s.file("c.md"), Some("c0\n"), "c1\n"));
    std::fs::write(s.file("c.md"), "c0\n").unwrap();
    // d.md was deleted by someone after the turn rewrote it: never resurrected.
    journal.record_result(&write_result(&s.file("d.md"), Some("d0\n"), "d1\n"));
    // Another thread in the same project wrote a.md after this turn.
    std::fs::write(s.file("a.md"), "another thread\n").unwrap();

    let (dir, files) = journal.plan("p1").unwrap();
    let done = apply(&dir, &files, false);
    assert_eq!(
        done,
        RollbackSummary {
            restored: 0,
            deleted: 0,
            kept: 3,
            unchanged: 1
        }
    );
    assert_eq!(s.read("a.md").as_deref(), Some("another thread\n"));
    assert_eq!(s.read("b.md").as_deref(), Some("y\n"));
    assert_eq!(s.read("d.md"), None);
}

#[test]
fn writes_outside_the_folder_or_not_markdown_are_never_traced() {
    let s = Scratch::new();
    let mut journal = Journal::default();
    // Before init nothing is traced.
    journal.begin_turn("p0");
    journal.record_result(&write_result(&s.file("early.md"), None, "x"));
    assert!(journal.plan("p0").unwrap_or_default_files().is_empty());

    journal.on_init(&s.init());
    journal.begin_turn("p1");
    let outside = s.0.join("outside.md");
    let sibling = s.0.join(".claude/projects/-work-repo/notes.md");
    for path in [
        outside.clone(),
        sibling,
        s.file("script.sh"),
        s.dir().join("../memory2/x.md"),
        s.dir().join("sub/../../x.md"),
    ] {
        journal.record_result(&write_result(&path, None, "x"));
        journal.record_untraceable(&path.to_string_lossy());
    }
    let (_, files) = journal.plan("p1").unwrap();
    assert!(files.is_empty(), "{files:?}");
    assert!(!journal.names_memory_file(&outside.to_string_lossy()));
    assert!(journal.names_memory_file(&s.file("x.MD").to_string_lossy()));
    assert!(journal.plan("unknown-prompt").is_none());
}

#[cfg(unix)]
#[test]
fn a_link_in_the_folder_is_never_followed_read_or_replaced() {
    let s = Scratch::new();
    let target = s.0.join("secret.md");
    std::fs::write(&target, "after\n").unwrap();
    std::os::unix::fs::symlink(&target, s.file("link.md")).unwrap();
    let mut journal = Journal::default();
    journal.on_init(&s.init());
    journal.begin_turn("p1");
    journal.record_result(&write_result(
        &s.file("link.md"),
        Some("before\n"),
        "after\n",
    ));
    journal.record_result(&write_result(&s.file("gone.md"), None, "after\n"));
    std::fs::write(s.file("gone.md"), "after\n").unwrap();
    std::fs::remove_file(s.file("gone.md")).unwrap();
    std::os::unix::fs::symlink(&target, s.file("gone.md")).unwrap();
    let (dir, files) = journal.plan("p1").unwrap();
    let done = apply(&dir, &files, false);
    assert_eq!(done.kept, 2, "{done:?}");
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "after\n");
    assert!(
        std::fs::symlink_metadata(s.file("link.md"))
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert!(
        std::fs::symlink_metadata(s.file("gone.md"))
            .unwrap()
            .file_type()
            .is_symlink()
    );
}

#[test]
fn oversized_images_are_untraceable_and_the_journal_stays_bounded() {
    let s = Scratch::new();
    let mut journal = Journal::default();
    journal.on_init(&s.init());
    journal.begin_turn("big");
    let huge = "x".repeat(MAX_IMAGE_BYTES + 1);
    journal.record_result(&write_result(&s.file("huge.md"), None, &huge));
    let (_, files) = journal.plan("big").unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(
        files[0].after, None,
        "an untraceable write is kept, never undone"
    );

    for n in 0..(MAX_TURNS + 5) {
        journal.begin_turn(&format!("t{n}"));
    }
    assert!(
        journal.plan("big").is_none(),
        "the oldest turns are forgotten"
    );
    assert!(journal.plan(&format!("t{}", MAX_TURNS + 4)).is_some());
    journal.cancel_turn(&format!("t{}", MAX_TURNS + 4));
    assert!(journal.plan(&format!("t{}", MAX_TURNS + 4)).is_none());
}

trait PlanFiles {
    fn unwrap_or_default_files(self) -> Vec<FileUndo>;
}

impl PlanFiles for Option<(PathBuf, Vec<FileUndo>)> {
    fn unwrap_or_default_files(self) -> Vec<FileUndo> {
        self.map(|(_, files)| files).unwrap_or_default()
    }
}

/// Review round 1: a subagent write whose frames carry no structured result (GOAT 1 fixtures show
/// none) is remembered as untraceable, so a rollback reports it kept instead of forgetting it; a
/// failed write records nothing; a result naming another file does not stand for this one.
#[test]
fn subagent_writes_without_a_structured_result_are_kept_not_forgotten() {
    let s = Scratch::new();
    let mut journal = Journal::default();
    journal.on_init(&s.init());
    journal.begin_turn("p1");
    let file = s.file("from_subagent.md");
    let name = file.to_string_lossy().into_owned();
    journal.note_pending("toolu_sub_1", &name);
    journal.settle_pending("toolu_sub_1", false, None);
    journal.note_pending("toolu_sub_2", &s.file("failed.md").to_string_lossy());
    journal.settle_pending("toolu_sub_2", true, None);
    let other = write_result(&s.file("other.md"), None, "x\n");
    journal.note_pending("toolu_sub_3", &s.file("third.md").to_string_lossy());
    journal.settle_pending("toolu_sub_3", false, Some(&other));
    // Not a memory file: never pending.
    journal.note_pending("toolu_sub_4", &s.0.join("outside.md").to_string_lossy());
    journal.settle_pending("toolu_sub_4", false, None);
    std::fs::write(&file, "subagent memory\n").unwrap();
    let (dir, files) = journal.plan("p1").unwrap();
    let names: Vec<_> = files.iter().map(|f| f.relative.clone()).collect();
    assert_eq!(
        names,
        vec![PathBuf::from("from_subagent.md"), PathBuf::from("third.md")]
    );
    assert!(files.iter().all(|f| f.after.is_none()));
    let done = apply(&dir, &files, false);
    assert_eq!(done.kept, 2, "{done:?}");
    assert_eq!(
        s.read("from_subagent.md").as_deref(),
        Some("subagent memory\n")
    );
}

/// Review round 1: another thread of the same project may write between the decision and the
/// change. The undo moves the file aside first and checks the exact file it moved, so a change in
/// between is put back untouched, and nothing is put over a file that took the path meanwhile.
#[test]
fn an_undo_never_destroys_a_write_that_lands_after_the_decision() {
    let s = Scratch::new();
    let real = std::fs::canonicalize(s.dir()).unwrap();
    std::fs::write(s.file("shared.md"), "another thread\n").unwrap();
    // Decided on "mine"; the file now holds another thread's text.
    assert!(!settle(
        &real,
        Path::new("shared.md"),
        "mine\n",
        Some("before\n")
    ));
    assert!(!settle(&real, Path::new("shared.md"), "mine\n", None));
    assert_eq!(s.read("shared.md").as_deref(), Some("another thread\n"));
    // A file that matches is replaced, and nothing is left behind.
    std::fs::write(s.file("mine.md"), "mine\n").unwrap();
    assert!(settle(
        &real,
        Path::new("mine.md"),
        "mine\n",
        Some("before\n")
    ));
    assert_eq!(s.read("mine.md").as_deref(), Some("before\n"));
    // Putting a file back never lands on one that appeared.
    std::fs::write(s.file("from.tmp"), "moved\n").unwrap();
    assert!(place(&s.file("from.tmp"), &s.file("shared.md")).is_err());
    assert_eq!(s.read("shared.md").as_deref(), Some("another thread\n"));
    assert!(place(&s.file("from.tmp"), &s.file("free.md")).is_ok());
    assert_eq!(s.read("free.md").as_deref(), Some("moved\n"));
    let mut left: Vec<String> = std::fs::read_dir(s.dir())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    left.sort();
    assert_eq!(left, vec!["free.md", "mine.md", "shared.md"]);
}

/// Review round 2: when the replacement cannot be written, the file moved aside goes back, so the
/// path keeps what it held and a later rewind can try again (it is never left empty).
#[test]
fn a_failed_restore_puts_the_moved_file_back() {
    let s = Scratch::new();
    let real = std::fs::canonicalize(s.dir()).unwrap();
    std::fs::write(s.file("mine.md"), "mine\n").unwrap();
    FAIL_WRITE_NEW.with(|fail| fail.set(true));
    let settled = settle(&real, Path::new("mine.md"), "mine\n", Some("before\n"));
    FAIL_WRITE_NEW.with(|fail| fail.set(false));
    assert!(!settled);
    assert_eq!(s.read("mine.md").as_deref(), Some("mine\n"));
    let left: Vec<String> = std::fs::read_dir(s.dir())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(left, vec!["mine.md"]);
    // Tried again, it settles.
    assert!(settle(
        &real,
        Path::new("mine.md"),
        "mine\n",
        Some("before\n")
    ));
    assert_eq!(s.read("mine.md").as_deref(), Some("before\n"));
}

/// Review round 1 (wakes): writes with no prompt of their own (a background wake, or a wake that ran
/// before the prompt it is folded into) belong to the window after the latest prompt before them,
/// so rewinding that prompt undoes them and rewinding a later one does not; a wake before any
/// prompt precedes every rewind point and is never undone.
#[test]
fn writes_without_a_prompt_belong_to_the_prompt_before_them() {
    let s = Scratch::new();
    let mut journal = Journal::default();
    journal.on_init(&s.init());
    journal.record_result(&write_result(&s.file("early_wake.md"), None, "w0\n"));
    journal.begin_turn("a");
    journal.record_result(&write_result(&s.file("a.md"), None, "w1\n"));
    journal.record_result(&write_result(&s.file("wake.md"), None, "w2\n"));
    journal.begin_turn("b");
    journal.record_result(&write_result(&s.file("b.md"), None, "w3\n"));
    let names = |prompt: &str| -> Vec<PathBuf> {
        journal
            .plan(prompt)
            .unwrap()
            .1
            .into_iter()
            .map(|f| f.relative)
            .collect()
    };
    assert_eq!(names("b"), vec![PathBuf::from("b.md")]);
    assert_eq!(
        names("a"),
        vec![
            PathBuf::from("a.md"),
            PathBuf::from("b.md"),
            PathBuf::from("wake.md")
        ]
    );
}

/// Review round 1: rewriting a traced file within a turn replaces its trace; the journal's byte
/// count follows the kept text instead of growing with every rewrite.
#[test]
fn rewriting_a_file_in_one_turn_counts_its_bytes_once() {
    let s = Scratch::new();
    let mut journal = Journal::default();
    journal.on_init(&s.init());
    journal.begin_turn("p");
    let big = "x".repeat(1000);
    journal.record_result(&write_result(&s.file("a.md"), None, &big));
    for _ in 0..50 {
        journal.record_result(&write_result(&s.file("a.md"), Some(&big), &big));
    }
    assert_eq!(journal.bytes, big.len());
}

/// Opus review: one turn writing many large files never pushes the journal past its budget (the
/// newest turn is never trimmed); writes past it are kept, not traced.
#[test]
fn one_turn_cannot_exceed_the_journal_budget() {
    let s = Scratch::new();
    let mut journal = Journal::default();
    journal.on_init(&s.init());
    journal.begin_turn("p");
    let big = "x".repeat(MAX_IMAGE_BYTES);
    let files = MAX_JOURNAL_BYTES / MAX_IMAGE_BYTES + 4;
    for n in 0..files {
        journal.record_result(&write_result(&s.file(&format!("f{n}.md")), None, &big));
    }
    assert!(journal.bytes <= MAX_JOURNAL_BYTES, "{}", journal.bytes);
    let (_, planned) = journal.plan("p").unwrap();
    assert_eq!(planned.len(), files);
    assert!(planned.iter().any(|f| f.after.is_none()));
}
