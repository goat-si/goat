//! The storage cleanup on scratch data folders. Change times cannot be set, so tests move the clock
//! forward instead of making files old.

use std::fs;
use std::os::fd::AsRawFd;
use std::sync::atomic::AtomicU64;

use goat2_engine_api::ONE_OFF_SESSIONS_DIR as ONE_OFF_DIR;

use super::*;

const PROFILE: &str = "providers/antigravity/ac0a3dfd6dddb20962cecff6ee5fe65e19d3923be20e52c5ab52ff877f7e4c32/antigravity-acp";
const TEMP: &str = "antigravity-tmp/ac0a3dfd6ddd";
const LIVE: &str = "11111111-1111-4111-8111-111111111111";
const CHILD: &str = "22222222-2222-4222-8222-222222222222";
const LOST: &str = "33333333-3333-4333-8333-333333333333";
const ONCE: &str = "44444444-4444-4444-8444-444444444444";

struct Home {
    dir: tempfile::TempDir,
    open: Arc<Mutex<in_use::OpenPaths>>,
}

fn small(area: Area) -> Rules {
    Rules {
        high_bytes: 400 * 1024,
        low_bytes: 200 * 1024,
        ..area.rules()
    }
}

impl Home {
    fn new() -> Self {
        Self {
            dir: tempfile::tempdir().unwrap(),
            open: Arc::new(Mutex::new(Some(BTreeSet::new()))),
        }
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.dir.path().join(rel)
    }

    fn put(&self, rel: &str, bytes: impl AsRef<[u8]>) -> PathBuf {
        let path = self.path(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, bytes).unwrap();
        path
    }

    /// A host start: only what is on disk carries over.
    fn start(&self) -> Reclaimer {
        self.start_with(Area::rules)
    }

    fn start_with(&self, rules: fn(Area) -> Rules) -> Reclaimer {
        let open = self.open.clone();
        Reclaimer::with(
            self.dir.path().to_path_buf(),
            Arc::new(move || lock(&open).clone()),
            rules,
        )
    }

    fn hold_open(&self, path: &Path) {
        let real = path.canonicalize().unwrap();
        lock(&self.open).as_mut().unwrap().insert(real);
    }

    fn conversation(&self, id: &str, text: &str) {
        self.put(&format!("{PROFILE}/conversations/{id}.db"), text);
        self.put(&format!("{PROFILE}/brain/{id}/notes.md"), id);
    }
}

fn days(n: u32) -> SystemTime {
    SystemTime::now() + DAY * n
}

fn used_at(path: &Path, at: SystemTime) {
    let file = fs::File::options().write(true).open(path).unwrap();
    file.set_modified(at).unwrap();
}

fn run(reclaimer: &Reclaimer, area: Area, ctx: &Context, now: SystemTime) -> AreaReport {
    let budget = Duration::from_secs(60);
    reclaimer.pass(area, ctx, Pass::default(), budget, now, &|| false)
}

fn thread(id: &str, active: bool, updated: SystemTime) -> Context {
    Context {
        conversations: HashMap::from([(id.to_owned(), ThreadUse { active, updated })]),
    }
}

fn read_at(path: &Path, at: SystemTime) {
    let file = fs::File::options().write(true).open(path).unwrap();
    file.set_times(fs::FileTimes::new().set_accessed(at))
        .unwrap();
}

/// The cleanup reads the tag of each cache on every pass and every conversation on each scan. That
/// must not make them look used, or they would never go. A temp file somebody reads is in use.
#[test]
fn its_own_reading_never_keeps_an_entry() {
    let home = Home::new();
    let now = days(9);
    home.conversation(LIVE, "db");
    home.conversation(LOST, "db");
    let scratch = format!("{PROFILE}/brain/{LIVE}/scratch");
    read_at(
        &home.put(&format!("{scratch}/target/CACHEDIR.TAG"), TAG),
        now,
    );
    read_at(
        &home.path(&format!("{PROFILE}/conversations/{LOST}.db")),
        now,
    );
    read_at(&home.path(&format!("{PROFILE}/brain/{LOST}/notes.md")), now);
    read_at(&home.put(&format!("{TEMP}/library/lib.py"), "x"), now);
    let ctx = thread(LIVE, false, SystemTime::UNIX_EPOCH);
    assert_eq!(run(&home.start(), Area::AgentCaches, &ctx, now).removed, 1);
    assert_eq!(week_later(&home, &ctx).removed, 1);
    assert_eq!(run(&home.start(), Area::AgentTemp, &ctx, now).removed, 0);
    // A cache a build still reads is in use.
    home.put(&format!("{scratch}/target/CACHEDIR.TAG"), TAG);
    read_at(&home.put(&format!("{scratch}/target/lib.rlib"), "x"), now);
    assert_eq!(run(&home.start(), Area::AgentCaches, &ctx, now).removed, 0);
}

/// Every file below `root` with its contents, links by their target.
fn contents(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut out = BTreeMap::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            let kind = entry.file_type().unwrap();
            if kind.is_dir() {
                stack.push(entry.path());
            } else if kind.is_file() {
                out.insert(entry.path(), fs::read(entry.path()).unwrap());
            }
        }
    }
    out
}

#[test]
fn unused_temp_entries_go_and_everything_doubtful_stays() {
    let home = Home::new();
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("precious"), "x").unwrap();
    home.put(&format!("{TEMP}/old/deep/file"), "x");
    home.put(&format!("{TEMP}/old.txt"), "x");
    home.put(&format!("{PROFILE}/tmp/added-account"), "x");
    std::os::unix::fs::symlink(outside.path(), home.path(&format!("{TEMP}/link"))).unwrap();
    std::os::unix::fs::symlink(outside.path(), home.path(&format!("{TEMP}/old/link"))).unwrap();
    let fresh = home.put(&format!("{TEMP}/one-fresh-file/a/b/c"), "x");
    home.put(&format!("{TEMP}/one-fresh-file/old"), "x");
    home.put(&format!("{TEMP}/checkout/.git/HEAD"), "x");
    home.put(&format!("{TEMP}/worktree/.git"), "gitdir: elsewhere");
    let served = home.put(&format!("{TEMP}/server/venv/bin/python"), "x");
    home.hold_open(&served);
    fs::create_dir_all(home.path(&format!("{TEMP}/sock"))).unwrap();
    let _socket =
        std::os::unix::net::UnixListener::bind(home.path(&format!("{TEMP}/sock/s"))).unwrap();
    home.put("antigravity-tmp/not-an-instance/keep", "x");
    let now = days(8);
    used_at(&fresh, now - Duration::from_secs(3600));

    let report = run(&home.start(), Area::AgentTemp, &Context::default(), now);
    assert_eq!(report.removed, 4, "{report:?}");
    assert_eq!(report.remaining, 1, "the open one: {report:?}");
    for (why, n) in [("git_checkout", 2), ("socket_or_pipe", 1), ("in_use", 1)] {
        assert_eq!(report.skipped.get(why), Some(&n), "{why}: {report:?}");
    }
    let mut left: Vec<String> = fs::read_dir(home.path(TEMP))
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    left.sort();
    assert_eq!(
        left,
        ["checkout", "one-fresh-file", "server", "sock", "worktree"]
    );
    assert!(home.path("antigravity-tmp/not-an-instance/keep").exists());
    assert!(outside.path().join("precious").exists());
    assert!(report.bytes_reclaimed > 0 && report.bytes_after < report.bytes_before);
}

#[test]
fn nothing_goes_when_the_open_files_cannot_be_told() {
    let home = Home::new();
    home.put(&format!("{TEMP}/old"), "x");
    *lock(&home.open) = None;
    let report = run(
        &home.start(),
        Area::AgentTemp,
        &Context::default(),
        days(30),
    );
    assert_eq!((report.removed, report.remaining), (0, 1), "{report:?}");
    assert!(home.path(&format!("{TEMP}/old")).exists());
}

#[test]
fn an_entry_used_after_the_check_goes_back_untouched() {
    let home = Home::new();
    let file = home.put(&format!("{TEMP}/dir/file"), "before");
    let (path, root) = (home.path(&format!("{TEMP}/dir")), home.path(TEMP));
    let checked = tree::inspect(&path, false, Reads::Count).unwrap();
    fs::write(&file, "after").unwrap();
    used_at(&file, SystemTime::now() + Duration::from_secs(5));
    assert_eq!(
        tree::set_aside(&path, &root, &checked, Reads::Count),
        Err(NotRemoved::Changed)
    );
    assert_eq!(fs::read(&file).unwrap(), b"after");
    assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
    // Another entry under the same name is another entry.
    let checked = tree::inspect(&path, false, Reads::Count).unwrap();
    fs::rename(&path, home.path("elsewhere")).unwrap();
    fs::create_dir(&path).unwrap();
    assert_eq!(
        tree::set_aside(&path, &root, &checked, Reads::Count),
        Err(NotRemoved::Changed)
    );
    assert!(path.exists());
}

/// Above the high mark the oldest go before their week is over, down to the low mark, and nothing
/// within the least time, whatever the size.
#[test]
fn above_the_high_mark_the_oldest_go_early_down_to_the_low_mark() {
    let home = Home::new();
    let now = days(6);
    for n in 0..10u32 {
        let file = home.put(&format!("{TEMP}/e{n}"), vec![1u8; 64 * 1024]);
        used_at(&file, now - DAY * (6 - n / 2));
    }
    let report = run(
        &home.start_with(small),
        Area::AgentTemp,
        &Context::default(),
        now,
    );
    assert!(
        report.bytes_before > 400 * 1024 && !report.over_high_mark,
        "{report:?}"
    );
    // Unused for 6, 5 and 4 days: six entries of 64 KiB; the rest is within three days.
    let left: Vec<bool> = (0..10)
        .map(|n| home.path(&format!("{TEMP}/e{n}")).exists())
        .collect();
    assert_eq!(left.iter().filter(|kept| **kept).count(), 4, "{left:?}");
    assert_eq!(left[6..], [true; 4], "{left:?}");
    // The same entries below the mark all stay.
    let quiet = Home::new();
    quiet.put(&format!("{TEMP}/e"), vec![1u8; 64 * 1024]);
    let report = run(
        &quiet.start_with(small),
        Area::AgentTemp,
        &Context::default(),
        now,
    );
    assert_eq!(report.removed, 0);
    // A low disk counts as being above it.
    let low = Pass {
        disk_low: true,
        asked: false,
    };
    fn none(area: Area) -> Rules {
        Rules {
            low_bytes: 0,
            ..small(area)
        }
    }
    let report = quiet.start_with(none).pass(
        Area::AgentTemp,
        &Context::default(),
        low,
        Duration::from_secs(60),
        now,
        &|| false,
    );
    assert_eq!(report.removed, 1, "{report:?}");
}

/// A host that is always busy and restarts before every look still gets below the high mark, and
/// then keeps the area clean.
#[test]
fn a_busy_host_that_keeps_restarting_still_converges() {
    let home = Home::new();
    for n in 0..20 {
        home.put(&format!("{TEMP}/e{n}"), vec![1u8; 64 * 1024]);
    }
    let gate = Gate {
        busy: true,
        ..Gate::default()
    };
    let mut looks = 0;
    let mut now = days(8);
    while fs::read_dir(home.path(TEMP)).unwrap().count() > 0 {
        home.start().run_due(&gate, now, &|| false);
        now += Duration::from_secs(600);
        looks += 1;
        assert!(looks <= MAX_HELD + 1, "no progress after {looks} looks");
    }
    assert_eq!(looks, MAX_HELD + 1, "load holds a pass back a few times");
    let report = home.start().report()["agent_temp"].clone();
    assert_eq!(report.removed, 20);
    assert_eq!(report.consecutive_skips, 0);
    assert!(report.last_progress_at.is_some() && report.warning.is_none());

    // Above the high mark load does not hold it back at all.
    let full = Home::new();
    for n in 0..20 {
        full.put(&format!("{TEMP}/e{n}"), vec![1u8; 64 * 1024]);
    }
    full.start_with(small)
        .update("agent_temp", |report| report.over_high_mark = true);
    full.start_with(small).run_due(&gate, days(8), &|| false);
    assert_eq!(fs::read_dir(full.path(TEMP)).unwrap().count(), 0);
}

#[test]
fn memory_pressure_holds_every_pass_and_is_reported() {
    let home = Home::new();
    home.put(&format!("{TEMP}/old"), "x");
    let gate = Gate {
        blocked: true,
        disk_low: true,
        ..Gate::default()
    };
    for _ in 0..=4 * MAX_HELD {
        assert!(home.start().run_due(&gate, days(9), &|| false).is_empty());
    }
    assert!(home.path(&format!("{TEMP}/old")).exists());
    let warning = home.start().report()["agent_temp"].warning.clone().unwrap();
    assert!(warning.contains("held back 17 passes"), "{warning}");
}

/// Work that never gets done is a warning, also after a restart, and stops being one once it is done.
#[test]
fn no_progress_becomes_a_warning() {
    let home = Home::new();
    let file = home.put(&format!("{TEMP}/server/lib"), "x");
    home.hold_open(&file);
    for n in 1..=STALLED_AFTER {
        let report = run(&home.start(), Area::AgentTemp, &Context::default(), days(9));
        assert_eq!(report.warning.is_some(), n == STALLED_AFTER, "{report:?}");
    }
    let warning = home.start().report()["agent_temp"].warning.clone().unwrap();
    assert!(warning.contains("in_use: 1"), "{warning}");
    lock(&home.open).as_mut().unwrap().clear();
    let report = run(&home.start(), Area::AgentTemp, &Context::default(), days(9));
    assert_eq!((report.removed, report.warning), (1, None));
}

#[test]
fn an_area_is_due_at_first_with_work_left_and_after_some_hours() {
    let now = days(0);
    let report = |change: fn(&mut AreaReport)| {
        let mut report = AreaReport {
            last_pass_at: Some(unix(now) - 700),
            ..AreaReport::default()
        };
        change(&mut report);
        report
    };
    let due = |report: &AreaReport, low| schedule::is_due(Some(report), low, now);
    assert!(schedule::is_due(None, false, now));
    assert!(!due(&report(|_| {}), false));
    assert!(due(&report(|r| r.remaining = 1), false));
    assert!(due(&report(|r| r.over_high_mark = true), false));
    // Work nothing can do yet does not run every few minutes.
    assert!(!due(
        &report(|r| {
            r.remaining = 1;
            r.consecutive_stalls = STALLED_AFTER;
        }),
        false
    ));
    let earlier = |secs: u64| AreaReport {
        last_pass_at: Some(unix(now) - secs),
        ..AreaReport::default()
    };
    assert!(!due(&earlier(5 * 3600), false) && due(&earlier(7 * 3600), false));
    assert!(due(&earlier(2 * 3600), true));
    // A clock that was set back.
    let ahead = AreaReport {
        last_pass_at: Some(unix(now) + 90_000),
        ..AreaReport::default()
    };
    assert!(due(&ahead, false));
}

const TAG: &str = "Signature: 8a477f597d28d172789f06886806bc55\n";

/// Only a build cache goes from a conversation that a thread still has; every other byte stays.
#[test]
fn of_a_threads_conversation_only_unused_build_caches_go() {
    let home = Home::new();
    home.conversation(LIVE, "db");
    let brain = format!("{PROFILE}/brain/{LIVE}");
    home.put(&format!("{brain}/scratch/probe/target/CACHEDIR.TAG"), TAG);
    home.put(&format!("{brain}/scratch/probe/target/debug/lib.rlib"), "x");
    home.put(
        &format!("{brain}/scratch/probe/target/inner/CACHEDIR.TAG"),
        TAG,
    );
    let before = contents(home.dir.path());
    for kept in [
        "scratch/probe/src/main.rs",
        "scratch/probe/Cargo.toml",
        "scratch/target/no-tag.rlib",
        "scratch/fake/CACHEDIR.TAG",
        "scratch/plan.md",
        "walkthrough.md",
        ".system_generated/logs/transcript.jsonl",
        ".system_generated/logs/transcript_full.jsonl",
        ".system_generated/steps/3/output.txt",
        ".system_generated/steps/3/media_1.png",
        ".system_generated/tasks/task-7.log",
        ".system_generated/subagents/a.json",
        ".tempmediaStorage/m.png",
        "CACHEDIR.TAG",
    ] {
        home.put(&format!("{brain}/{kept}"), "kept");
    }
    // A tag outside scratch declares nothing about the agent's own files.
    home.put(&format!("{brain}/CACHEDIR.TAG"), TAG);
    let all = contents(home.dir.path());
    let old = thread(LIVE, false, SystemTime::UNIX_EPOCH);

    // In use by its thread, by a lock, by a fresh write-ahead log: nothing goes.
    let now = days(9);
    let active = thread(LIVE, true, SystemTime::UNIX_EPOCH);
    assert_eq!(
        run(&home.start(), Area::AgentCaches, &active, now).removed,
        0
    );
    let recent = thread(LIVE, false, now - DAY * 2);
    assert_eq!(
        run(&home.start(), Area::AgentCaches, &recent, now).removed,
        0
    );
    let presence = home.put(&format!("{PROFILE}/presence/{LIVE}.lock"), "");
    let held = fs::File::open(&presence).unwrap();
    assert_eq!(unsafe { libc::flock(held.as_raw_fd(), libc::LOCK_EX) }, 0);
    let report = run(&home.start(), Area::AgentCaches, &old, now);
    assert_eq!(report.skipped.get("active_session"), Some(&1), "{report:?}");
    drop(held);
    let wal = home.put(&format!("{PROFILE}/conversations/{LIVE}.db-wal"), "");
    used_at(&wal, now - Duration::from_secs(60));
    assert_eq!(run(&home.start(), Area::AgentCaches, &old, now).removed, 0);
    for extra in [presence, wal] {
        fs::remove_file(extra).unwrap();
    }
    fs::remove_file(home.path(STATE_FILE)).unwrap();
    assert_eq!(contents(home.dir.path()), all);

    let report = run(&home.start(), Area::AgentCaches, &old, now);
    assert_eq!(report.removed, 1, "{report:?}");
    fs::remove_file(home.path(STATE_FILE)).unwrap();
    let target = home.path(&format!("{brain}/scratch/probe/target"));
    assert!(!target.exists());
    let expected: BTreeMap<_, _> = all
        .into_iter()
        .filter(|(path, _)| !path.starts_with(&target))
        .collect();
    assert_eq!(contents(home.dir.path()), expected);
    assert!(before.keys().any(|path| path.starts_with(&target)));
}

fn week_later(home: &Home, ctx: &Context) -> AreaReport {
    // Asked: the weekly turn and the least size of the scan do not matter here.
    let how = Pass {
        asked: true,
        disk_low: false,
    };
    let budget = Duration::from_secs(60);
    let reclaimer = home.start();
    reclaimer.pass(Area::AgentConversations, ctx, how, budget, days(9), &|| {
        false
    })
}

/// A conversation another one started is named only inside that one. It is no orphan.
#[test]
fn a_conversation_goes_only_when_nothing_names_it() {
    for place in [
        format!("{PROFILE}/brain/{LIVE}/.system_generated/subagents/a.json"),
        format!("{PROFILE}/conversations/{LIVE}.db"),
        format!("{PROFILE}/conversation_summaries.db"),
        "threads/thr_1/goat.jsonl".to_owned(),
        "threads/thr_1/goat.1-9.jsonl.zst".to_owned(),
        "cards.sqlite".to_owned(),
        "bots/ops/profile.json".to_owned(),
    ] {
        let home = Home::new();
        home.conversation(LIVE, "db");
        home.conversation(CHILD, CHILD);
        home.conversation(LOST, LOST);
        // The name lies across two reads of the file.
        let mut text = vec![b'-'; 1024 * 1024 + 50];
        text.extend_from_slice(CHILD.as_bytes());
        if place.ends_with(".zst") {
            text = zstd::encode_all(&text[..], 1).unwrap();
        }
        home.put(&place, text);
        let ctx = thread(LIVE, false, SystemTime::UNIX_EPOCH);
        let report = week_later(&home, &ctx);
        assert_eq!(report.removed, 1, "{place}: {report:?}");
        for (id, kept) in [(LIVE, true), (CHILD, true), (LOST, false)] {
            let db = home.path(&format!("{PROFILE}/conversations/{id}.db"));
            let brain = home.path(&format!("{PROFILE}/brain/{id}"));
            assert_eq!((db.exists(), brain.exists()), (kept, kept), "{place} {id}");
        }
    }
}

/// Half an id counts: a database can store one across two pages.
#[test]
fn half_a_name_is_a_name() {
    for half in [&CHILD[..18], &CHILD[18..]] {
        let home = Home::new();
        home.conversation(CHILD, "db");
        home.put("cards.sqlite", format!("..{half}.."));
        assert_eq!(week_later(&home, &Context::default()).removed, 0, "{half}");
    }
}

#[test]
fn conversations_stay_when_not_everything_could_be_read() {
    use std::os::unix::fs::PermissionsExt;
    let home = Home::new();
    home.conversation(LOST, "db");
    let log = home.put("threads/thr_1/goat.jsonl", "x");
    fs::set_permissions(&log, fs::Permissions::from_mode(0o000)).unwrap();
    if fs::File::open(&log).is_ok() {
        return; // Root reads everything.
    }
    let report = week_later(&home, &Context::default());
    assert_eq!(report.removed, 0, "{report:?}");
    assert_eq!(report.skipped.get("references_unreadable"), Some(&1));
    // A damaged sealed log is the same.
    fs::remove_file(&log).unwrap();
    home.put("threads/thr_1/goat.1-2.jsonl.zst", "not zstd");
    assert_eq!(week_later(&home, &Context::default()).removed, 0);
}

/// A conversation the host made for one answer is its own to remove, after a day. The scan of
/// everything else runs at most weekly.
#[test]
fn one_off_conversations_go_after_a_day_without_a_scan() {
    let home = Home::new();
    home.conversation(ONCE, "db");
    home.conversation(LOST, "db");
    home.put(&format!("{PROFILE}/{ONE_OFF_DIR}/{ONCE}"), "");
    let ctx = Context::default();
    let area = Area::AgentConversations;
    let hour = SystemTime::now() + Duration::from_secs(3600);
    assert_eq!(run(&home.start(), area, &ctx, hour).removed, 0);
    let report = run(&home.start(), area, &ctx, days(2));
    assert_eq!(report.removed, 1, "{report:?}");
    assert!(
        !home
            .path(&format!("{PROFILE}/conversations/{ONCE}.db"))
            .exists()
    );
    assert!(
        !home
            .path(&format!("{PROFILE}/{ONE_OFF_DIR}/{ONCE}"))
            .exists()
    );
    let report = run(&home.start(), area, &ctx, days(9));
    assert_eq!(report.skipped.get("reference_scan_not_due"), Some(&1));
    assert_eq!(report.last_reference_scan_at, None);
    assert!(
        home.path(&format!("{PROFILE}/conversations/{LOST}.db"))
            .exists()
    );
}

/// Sign-in, settings, caches and records of a profile are no candidates, however old and however
/// full the disk is.
#[test]
fn what_must_never_go_never_goes() {
    let home = Home::new();
    for file in [
        "antigravity-oauth-token",
        "antigravity-oauth-token-unified",
        "acp_token.json",
        "acp_auth_state.json",
        "cache/acp-auth-state.json",
        "cache/other",
        "installation_id",
        "settings.json",
        "jetski_state.pbtxt",
        "conversation_summaries.db",
        "daemon/cli_123.json",
        "crashes/crash_123_1.log",
        "conversations/notes.txt",
        "brain/not-a-conversation/file",
        "mcp/config.json",
    ] {
        home.put(&format!("{PROFILE}/{file}"), file);
    }
    home.put(&format!("{PROFILE}/../config/projects.json"), "x");
    home.put("memory/MEMORY.md", "knowledge");
    home.put("threads/thr_1/goat.jsonl", "history");
    home.put("mcp-keys/key", "secret");
    home.put(&format!("{PROFILE}/log/current.log"), "being written");
    std::os::unix::fs::symlink(
        home.path(&format!("{PROFILE}/log/current.log")),
        home.path(&format!("{PROFILE}/cli.log")),
    )
    .unwrap();
    let before = contents(home.dir.path());
    home.put(&format!("{PROFILE}/log/old.log"), "old");
    home.put(&format!("{TEMP}/old"), "old");
    let gate = Gate {
        disk_low: true,
        ..Gate::default()
    };
    let ran = home.start().run_due(&gate, days(4000), &|| false);
    assert_eq!(ran, Area::ALL);
    fs::remove_file(home.path(STATE_FILE)).unwrap();
    assert_eq!(contents(home.dir.path()), before);
}

/// An entry checked and moved aside before a crash is deleted by the next pass, at any age.
#[test]
fn the_next_pass_finishes_what_a_crash_left() {
    let home = Home::new();
    home.put(&format!("{TEMP}/.goat-reclaim-1/half/deleted"), "x");
    home.put("trash/worktrees/.goat-reclaim-2/file", "x");
    home.put("trash/worktrees/kept/file", "x");
    run(&home.start(), Area::AgentTemp, &Context::default(), days(0));
    assert_eq!(fs::read_dir(home.path(TEMP)).unwrap().count(), 0);
    let trash: Vec<_> = fs::read_dir(home.path("trash/worktrees"))
        .unwrap()
        .collect();
    assert_eq!(trash.len(), 1);
}

/// A person approves exact entries: what changed since is refused, what is younger stays, also when
/// the area is above its high mark.
#[test]
fn an_approval_covers_exactly_what_was_offered() {
    let home = Home::new();
    let now = days(8);
    home.put(&format!("{TEMP}/old"), vec![1u8; 512 * 1024]);
    let young = home.put(&format!("{TEMP}/young"), vec![1u8; 512 * 1024]);
    used_at(&young, now - DAY * 5);
    let reclaimer = home.start_with(small);
    let offer = reclaimer.offer(Area::AgentTemp, now).unwrap();
    assert_eq!(offer.entries, 1);
    let later = now + Duration::from_secs(60);
    assert_eq!(
        reclaimer.offer(Area::AgentTemp, later).unwrap().token,
        offer.token
    );
    assert!(
        reclaimer
            .remove_offered(Area::AgentTemp, "other", now)
            .is_none()
    );
    let report = reclaimer.remove_offered(Area::AgentTemp, &offer.token, later);
    assert_eq!(report.unwrap().removed, 1);
    assert!(young.exists() && !home.path(&format!("{TEMP}/old")).exists());
    assert!(reclaimer.offer(Area::AgentTemp, now).is_none());
    // Conversations and caches need the host to say what its threads use.
    home.conversation(LOST, "db");
    assert!(reclaimer.offer(Area::AgentConversations, now).is_none());
}

#[test]
fn an_unreadable_progress_file_only_loses_counters() {
    let home = Home::new();
    home.put(STATE_FILE, "{ not json");
    home.put(&format!("{TEMP}/young"), "x");
    let report = run(&home.start(), Area::AgentTemp, &Context::default(), days(1));
    assert_eq!((report.removed, report.remaining), (0, 0));
}

/// The real check: a file this process has open, by its folder.
#[test]
fn the_system_tells_which_files_are_open() {
    let dir = tempfile::tempdir().unwrap();
    let busy = dir.path().join("busy");
    fs::create_dir_all(busy.join("deep")).unwrap();
    let idle = dir.path().join("busy-not");
    fs::create_dir(&idle).unwrap();
    let _open = fs::File::create(busy.join("deep/file")).unwrap();
    let open = in_use::open_paths().expect("this system tells what is open");
    assert!(in_use::holds(&open, &busy));
    assert!(!in_use::holds(&open, &idle));
    let listed = in_use::parse_lsof("p7\nfcwd\nn/a b/c\nnpipe\n", 7).unwrap();
    assert!(in_use::holds(&listed, Path::new("/a b")));
    assert_eq!(in_use::parse_lsof("p8\nn/a\n", 7), None);
}

/// Passes of two requests never overlap.
#[test]
fn one_pass_at_a_time() {
    static INSIDE: AtomicU64 = AtomicU64::new(0);
    let home = Home::new();
    for n in 0..40 {
        home.put(&format!("{TEMP}/e{n}"), "x");
    }
    let reclaimer = Reclaimer::with(
        home.dir.path().to_path_buf(),
        Arc::new(|| {
            assert_eq!(INSIDE.fetch_add(1, Ordering::SeqCst), 0);
            std::thread::sleep(Duration::from_millis(50));
            INSIDE.fetch_sub(1, Ordering::SeqCst);
            Some(BTreeSet::new())
        }),
        Area::rules,
    );
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| run(&reclaimer, Area::AgentTemp, &Context::default(), days(9)));
        }
    });
    assert_eq!(fs::read_dir(home.path(TEMP)).unwrap().count(), 0);
}
