//! The storage cleanup on scratch data folders. Change times cannot be set, so tests move the clock
//! forward instead of making files old.

use std::collections::HashSet;
use std::fs;
use std::os::fd::AsRawFd;
use std::path::Path;
use std::sync::atomic::AtomicU64;

use goat2_engine_api::ONE_OFF_SESSIONS_DIR as ONE_OFF_DIR;

use super::moves::{MOVES_FILE, remove_all};
use super::names::{REFERENCE_SCAN_MIN_BYTES, Scan, UNREADABLE};
use super::report::MIB;
use super::tree::{NotRemoved, Reads};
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
        tree::set_aside(&path, &tree::aside_name(&root), &checked, Reads::Count),
        Err(NotRemoved::Changed)
    );
    assert_eq!(fs::read(&file).unwrap(), b"after");
    assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
    // Another entry under the same name is another entry.
    let checked = tree::inspect(&path, false, Reads::Count).unwrap();
    fs::rename(&path, home.path("elsewhere")).unwrap();
    fs::create_dir(&path).unwrap();
    assert_eq!(
        tree::set_aside(&path, &tree::aside_name(&root), &checked, Reads::Count),
        Err(NotRemoved::Changed)
    );
    assert!(path.exists());
}

/// Above the high mark the oldest go before their week is over, down to the low mark, and nothing
/// within the least time (24h), whatever the size.
#[test]
fn above_the_high_mark_the_oldest_go_early_down_to_the_low_mark() {
    let home = Home::new();
    let now = days(6);
    for n in 0..10u32 {
        let file = home.put(&format!("{TEMP}/e{n}"), vec![1u8; 64 * 1024]);
        let age = if n < 8 {
            DAY * (6 - n / 2)
        } else {
            // Within min_idle (24h): must stay even when above high mark.
            Duration::from_secs(12 * 3600)
        };
        used_at(&file, now - age);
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
    // 10 * 64 KiB = 640 KiB > 400 KiB high mark -> oldest 7 go (leaving 192 KiB <= 200 KiB low mark);
    // the newest two are within 24h min_idle and always stay.
    let left: Vec<bool> = (0..10)
        .map(|n| home.path(&format!("{TEMP}/e{n}")).exists())
        .collect();
    assert_eq!(left.iter().filter(|kept| **kept).count(), 3, "{left:?}");
    assert_eq!(left[7..], [true; 3], "{left:?}");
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
    // Above the mark with nothing old enough: every hour.
    assert!(!due(&report(|r| r.over_high_mark = true), false));
    assert!(due(
        &report(|r| {
            r.over_high_mark = true;
            r.last_pass_at = r.last_pass_at.map(|at| at - 3600);
        }),
        false
    ));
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
        format!("{PROFILE}/notes.pbtxt"),
        format!("provider-homes/antigravity-2/antigravity-acp/conversations/{LIVE}.db"),
        // Deleted, but a person can still take the thread back.
        "deleted-threads/r1/goat.jsonl".to_owned(),
        "channels/c1.json".to_owned(),
        "memory/.sessions/t.json".to_owned(),
        "remote-dispatch/d.json".to_owned(),
        "control/c.json".to_owned(),
        "a-folder-of-a-later-version/x".to_owned(),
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

/// The provider lists every conversation it ever had; that alone kept all of them for good.
#[test]
fn the_providers_own_list_keeps_nothing() {
    let home = Home::new();
    home.conversation(LOST, "db");
    for list in [
        "conversation_summaries.db",
        "conversation_summaries.db-wal",
        "jetbox_summaries_proto.pb",
    ] {
        home.put(&format!("{PROFILE}/{list}"), LOST);
    }
    assert_eq!(week_later(&home, &Context::default()).removed, 1);
}

/// A conversation and the agents it started name each other. They stay together while anything
/// names one of them, and go together after that.
#[test]
fn conversations_that_only_name_each_other_go_together() {
    let family = |named: bool| {
        let home = Home::new();
        home.conversation(LOST, CHILD);
        home.conversation(CHILD, LOST);
        // The record a parent keeps of an agent carries the agent's id as its name.
        home.put(
            &format!("{PROFILE}/brain/{ONCE}/.system_generated/subagents/{LIVE}.json"),
            "{}",
        );
        home.conversation(ONCE, "db");
        home.conversation(LIVE, "db");
        home.put(
            "cards.sqlite",
            if named {
                format!("{LOST} {ONCE}")
            } else {
                String::new()
            },
        );
        home
    };
    let home = family(true);
    let report = week_later(&home, &Context::default());
    assert_eq!(
        (report.removed, report.skipped.get("still_named")),
        (0, Some(&4)),
        "{report:?}"
    );
    let report = week_later(&family(false), &Context::default());
    assert_eq!((report.removed, report.warning), (4, None));
}

/// What an open conversation names stays with it.
#[test]
fn an_open_conversation_keeps_the_agents_it_started() {
    let home = Home::new();
    home.conversation(LOST, CHILD);
    home.conversation(CHILD, "db");
    // Any of its files counts, not only the first.
    home.hold_open(&home.path(&format!("{PROFILE}/brain/{LOST}/notes.md")));
    let report = week_later(&home, &Context::default());
    assert_eq!(report.removed, 0, "{report:?}");
    assert_eq!(report.skipped.get("in_use"), Some(&1));
}

/// Added accounts keep their provider folder in a home of their own.
#[test]
fn added_accounts_are_cleaned_as_well() {
    const ADDED: &str = "provider-homes/antigravity-2/antigravity-acp";
    let home = Home::new();
    home.put(&format!("{ADDED}/tmp/old"), "x");
    home.put(&format!("{ADDED}/log/old.log"), "x");
    home.put(&format!("{ADDED}/conversations/{ONCE}.db"), "x");
    home.put(&format!("{ADDED}/{ONE_OFF_DIR}/{ONCE}"), "");
    let token = home.put(&format!("{ADDED}/antigravity-oauth-token"), "secret");
    for area in [Area::AgentTemp, Area::AgentLogs, Area::AgentConversations] {
        let report = run(&home.start(), area, &Context::default(), days(9));
        assert_eq!(report.removed, 1, "{area:?}: {report:?}");
    }
    assert!(token.exists());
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

/// A scan that cannot succeed is a warning, and runs once a day instead of on every pass.
#[test]
fn a_scan_that_keeps_failing_becomes_a_warning() {
    let home = Home::new();
    let large = "x".repeat(REFERENCE_SCAN_MIN_BYTES as usize + 1);
    home.conversation(LOST, &large);
    home.put("threads/thr_1/goat.1-2.jsonl.zst", "not zstd");
    let pass = |now| {
        run(
            &home.start(),
            Area::AgentConversations,
            &Context::default(),
            now,
        )
    };
    let first = pass(days(9));
    assert!(
        first.reference_scan_failed && first.remaining == 1,
        "{first:?}"
    );
    let minutes = |n: u32| days(9) + Duration::from_secs(600) * n;
    let second = pass(minutes(1));
    assert_eq!(second.last_reference_scan_at, first.last_reference_scan_at);
    let third = pass(minutes(2));
    assert!(third.warning.unwrap().contains(UNREADABLE));
    // Repaired: the next day it goes. After a scan that worked the next one waits 24 hours.
    home.put(
        "threads/thr_1/goat.1-2.jsonl.zst",
        zstd::encode_all(&b"{}"[..], 1).unwrap(),
    );
    let done = pass(days(11));
    assert_eq!((done.removed, done.warning), (1, None));
    home.conversation(CHILD, &large);
    let early = pass(days(11) + Duration::from_secs(12 * 3600));
    assert_eq!(
        (early.removed, early.remaining, early.consecutive_stalls),
        (0, 1, 0),
        "{early:?}"
    );
    assert_eq!(
        early.skipped.get("reference_scan_not_due"),
        Some(&1),
        "{early:?}"
    );
    assert!(early.warning.is_none(), "{early:?}");
    // A clock set back does not put it off.
    home.start().update("agent_conversations", |report| {
        report.last_reference_scan_at = Some(unix(days(400)));
    });
    assert_eq!(pass(days(11) + Duration::from_secs(12 * 3600)).removed, 1);
}

/// The host stops during the scan: nothing is known, so nothing goes.
#[test]
fn a_scan_cut_short_removes_nothing() {
    let home = Home::new();
    home.conversation(LOST, "db");
    let profiles = areas::profiles(home.dir.path());
    let ids = HashSet::from([(profiles[0].clone(), LOST.to_owned())]);
    assert!(refs::mentioned(home.dir.path(), &profiles, &ids, &|| true).is_err());
    let found = refs::mentioned(home.dir.path(), &profiles, &ids, &|| false).unwrap();
    assert_eq!(found.families, [HashSet::from([LOST.to_owned()])]);
}

/// Used again, or locked by the provider: neither age nor missing names matter.
#[test]
fn a_locked_conversation_stays() {
    let home = Home::new();
    home.conversation(LOST, "db");
    let lock_file = home.put(&format!("{PROFILE}/presence/{LOST}.lock"), "");
    let file = fs::File::open(&lock_file).unwrap();
    // SAFETY: the descriptor is open.
    assert_eq!(unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) }, 0);
    let report = week_later(&home, &Context::default());
    assert_eq!(report.removed, 0);
    assert_eq!(report.skipped.get("active_session"), Some(&1));
    drop(file);
    assert_eq!(week_later(&home, &Context::default()).removed, 1);
}

/// One part was used after the check: every part is back under its name, with its contents.
#[test]
fn a_conversation_used_meanwhile_gets_all_its_files_back() {
    let home = Home::new();
    home.conversation(LOST, "db");
    let before = contents(home.dir.path());
    let reclaimer = home.start();
    let ctx = Context::default();
    let (mut found, _) = reclaimer.find(
        Area::AgentConversations,
        &ctx,
        &mut BTreeMap::new(),
        &|| false,
    );
    let mut entry = found.remove(0);
    assert_eq!(entry.trees.len(), 2);
    let last = entry.trees.last_mut().unwrap();
    last.last_used = SystemTime::UNIX_EPOCH;
    let moves = Moves(home.path(MOVES_FILE));
    let result = remove_all(&entry, Reads::Ignore, &moves);
    assert_eq!(result, Err("used_meanwhile"));
    assert_eq!(contents(home.dir.path()), before);
}

/// The host stopped while an entry was aside to be checked: it was never cleared for deletion.
#[test]
fn an_unfinished_check_is_undone() {
    let home = Home::new();
    let aside = home.put(&format!("{TEMP}/.goat-reclaim-1/file"), "x");
    let aside = aside.parent().unwrap();
    let path = home.path(&format!("{TEMP}/entry"));
    let gone = home.path(&format!("{TEMP}/.goat-reclaim-2"));
    Moves(home.path(MOVES_FILE))
        .write(&[
            (aside.to_path_buf(), path.clone()),
            (gone, home.path("never")),
        ])
        .unwrap();
    // At the start of the next host, before any pass.
    assert!(home.start().recover());
    assert_eq!(fs::read(path.join("file")).unwrap(), b"x");
    assert!(!aside.exists() && !home.path(MOVES_FILE).exists());
}

/// While it is not known what was still being checked, nothing aside is deleted and nothing else is
/// moved, and that becomes a warning.
#[test]
fn a_check_that_cannot_be_undone_keeps_everything() {
    let home = Home::new();
    let aside = home.put(&format!("{TEMP}/.goat-reclaim-1"), "x");
    let old = home.put(&format!("{TEMP}/old"), "x");
    home.put(MOVES_FILE, "");
    for _ in 0..STALLED_AFTER {
        run(&home.start(), Area::AgentTemp, &Context::default(), days(9));
    }
    assert!(aside.exists() && old.exists());
    let warning = home.start().report()["agent_temp"].warning.clone().unwrap();
    assert!(warning.contains("earlier_check_unfinished"), "{warning}");
    // Its folder is gone: it comes back with the entry.
    fs::remove_file(home.path(MOVES_FILE)).unwrap();
    let path = home.path(&format!("{TEMP}/gone/entry"));
    let moves = Moves(home.path(MOVES_FILE));
    moves.write(&[(aside.clone(), path.clone())]).unwrap();
    assert!(moves.write(&[]).is_err(), "an open note is never replaced");
    assert!(moves.undo());
    assert!(path.exists() && !aside.exists());
}

/// Without a note nothing is moved.
#[test]
fn nothing_moves_when_the_note_cannot_be_written() {
    let home = Home::new();
    let old = home.put(&format!("{TEMP}/old"), "x");
    let reclaimer = home.start();
    let (found, _) = reclaimer.find(
        Area::AgentTemp,
        &Context::default(),
        &mut BTreeMap::new(),
        &|| false,
    );
    let moves = Moves(home.path("no-such-folder/moves.json"));
    assert_eq!(remove_all(&found[0], Reads::Count, &moves), Err("failed"));
    assert!(old.exists());
    assert_eq!(fs::read_dir(home.path(TEMP)).unwrap().count(), 1);
}

/// Opened, or taken up by a restored thread, while the look for names ran: all wait.
#[test]
fn a_conversation_used_during_the_look_keeps_all() {
    for by_thread in [false, true] {
        let home = Home::new();
        home.conversation(LOST, CHILD);
        home.conversation(CHILD, "db");
        let db = home.path(&format!("{PROFILE}/conversations/{LOST}.db"));
        let db = db.canonicalize().unwrap();
        let looks = AtomicU64::new(0);
        let reclaimer = Reclaimer::with(
            home.dir.path().to_path_buf(),
            Arc::new(move || {
                let first = looks.fetch_add(1, Ordering::SeqCst) == 0;
                let open = (!first && !by_thread).then(|| db.clone());
                Some(open.into_iter().collect())
            }),
            Area::rules,
        );
        if by_thread {
            reclaimer.set_context(|| Some(thread(LOST, false, SystemTime::UNIX_EPOCH)));
        }
        let how = Pass {
            asked: true,
            disk_low: false,
        };
        let budget = Duration::from_secs(60);
        let area = Area::AgentConversations;
        let report = reclaimer.pass(area, &Context::default(), how, budget, days(9), &|| false);
        assert_eq!(report.removed, 0, "{report:?}");
        assert_eq!(report.skipped.get("used_meanwhile"), Some(&2));
        assert_eq!(report.last_reference_scan_at, None, "looked at again soon");
    }
}

/// The agent wrote last; its conversation is used again just before the removal: both stay whole.
#[test]
fn a_family_goes_together_or_not_at_all() {
    let home = Home::new();
    home.conversation(LOST, CHILD);
    home.conversation(CHILD, "db");
    let before = contents(home.dir.path());
    let reclaimer = home.start();
    let area = Area::AgentConversations;
    let (due, _) = reclaimer.find(area, &Context::default(), &mut BTreeMap::new(), &|| false);
    let mut families = reclaimer.unnamed(
        due,
        true,
        &mut BTreeMap::new(),
        &mut Scan::default(),
        days(9),
        &|| false,
    );
    assert_eq!((families.len(), families[0].count), (1, 2));
    let family = &mut families[0];
    let at = family
        .candidate
        .parts
        .iter()
        .position(|(p, _)| p.ends_with(LOST));
    family.trees[at.unwrap()].last_used = SystemTime::UNIX_EPOCH;
    let moves = Moves(home.path(MOVES_FILE));
    let result = remove_all(family, Reads::Ignore, &moves);
    assert_eq!(result, Err("used_meanwhile"));
    assert_eq!(contents(home.dir.path()), before);
}

/// The same id in two accounts: the copy still in use protects the agent it started.
#[test]
fn a_copy_in_another_account_protects_what_it_names() {
    const ADDED: &str = "provider-homes/antigravity-2/antigravity-acp";
    let home = Home::new();
    home.conversation(LOST, "old copy");
    home.conversation(CHILD, "db");
    let recent = home.put(&format!("{ADDED}/conversations/{LOST}.db"), CHILD);
    used_at(&recent, days(8));
    let report = week_later(&home, &Context::default());
    assert!(
        home.path(&format!("{PROFILE}/conversations/{CHILD}.db"))
            .exists()
    );
    assert_eq!(report.skipped.get("still_named"), Some(&1), "{report:?}");
}

/// Every system mounts something in its root folder.
#[test]
fn another_file_system_inside_is_noticed() {
    let tree = tree::inspect_chosen(Path::new("/")).unwrap();
    assert_eq!(tree.keep, Some(tree::Keep::Mount));
}

/// What took the name meanwhile is not replaced, and the entry is found again later.
#[test]
fn going_back_replaces_nothing() {
    let home = Home::new();
    let folder = format!("{PROFILE}/conversations");
    let path = home.put(&format!("{folder}/{LOST}.db"), "new");
    let aside = home.put(&format!("{folder}/.goat-reclaim-1"), "old");
    tree::put_back(&aside, &path);
    assert_eq!(fs::read(&path).unwrap(), b"new");
    assert!(!aside.exists());
    assert_eq!(fs::read_dir(home.path(&folder)).unwrap().count(), 2);
    assert_eq!(week_later(&home, &Context::default()).removed, 1);
    assert_eq!(fs::read_dir(home.path(&folder)).unwrap().count(), 0);
}

#[test]
fn an_entry_that_cannot_be_read_completely_stays() {
    use std::os::unix::fs::PermissionsExt;
    let home = Home::new();
    let inner = home.path(&format!("{TEMP}/entry/inner"));
    fs::create_dir_all(&inner).unwrap();
    fs::set_permissions(&inner, fs::Permissions::from_mode(0o000)).unwrap();
    if fs::read_dir(&inner).is_ok() {
        return; // Root reads everything.
    }
    let report = run(&home.start(), Area::AgentTemp, &Context::default(), days(9));
    fs::set_permissions(&inner, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(report.removed, 0);
    assert_eq!(report.skipped.get("unreadable"), Some(&1));
}

/// Another entry took the name between the look and the move.
#[test]
fn trash_is_recognised_again_after_it_was_moved() {
    let home = Home::new();
    let file = home.put("trash/worktrees/lane/file", "x");
    let root = home.path("trash/worktrees");
    let lane = root.join("lane");
    let looks = AtomicU64::new(0);
    let same = |_: &Path| looks.fetch_add(1, Ordering::SeqCst) == 0;
    let removed = home.start().remove_chosen(&lane, &root, same);
    assert_eq!(removed, Err("changed".to_owned()));
    assert_eq!(fs::read(file).unwrap(), b"x");
}

/// Young entries above the mark are no stall. An area that stays above it for a week is one.
#[test]
fn above_the_mark_is_a_warning_only_after_a_week() {
    let home = Home::new();
    for n in 0..10 {
        home.put(&format!("{TEMP}/e{n}"), vec![1u8; 64 * 1024]);
    }
    let pass = |now| {
        run(
            &home.start_with(small),
            Area::AgentTemp,
            &Context::default(),
            now,
        )
    };
    for _ in 0..=STALLED_AFTER {
        let report = pass(SystemTime::now() + Duration::from_secs(12 * 3600));
        assert!(
            report.over_high_mark && report.warning.is_none(),
            "{report:?}"
        );
    }
    for n in 0..10 {
        used_at(&home.path(&format!("{TEMP}/e{n}")), days(8));
    }
    let warning = pass(days(8)).warning.unwrap();
    assert!(
        warning.contains("above the high mark for 7 days"),
        "{warning}"
    );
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
    let offer = reclaimer.offer(Area::AgentTemp, now, &|| false).unwrap();
    assert_eq!(offer.entries, 1);
    let later = now + Duration::from_secs(60);
    assert_eq!(
        reclaimer
            .offer(Area::AgentTemp, later, &|| false)
            .unwrap()
            .token,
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
    assert!(reclaimer.offer(Area::AgentTemp, now, &|| false).is_none());
    // Conversations and caches need the host to say what its threads use.
    home.conversation(LOST, "db");
    assert!(
        reclaimer
            .offer(Area::AgentConversations, now, &|| false)
            .is_none()
    );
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
    let odd = in_use::parse_lsof("p7\nn/tab\\there/back\\\\slash\n", 7).unwrap();
    assert!(in_use::holds(&odd, Path::new("/tab\there")));
    assert!(in_use::holds(&odd, Path::new("/tab\there/back\\slash")));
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

/// Default high/low marks are concrete (not u64::MAX), the reference scan interval is 24h,
/// and deferred `reference_scan_not_due` entries are reported transparently in `remaining`
/// without triggering stall warnings or 10-minute spin loops.
#[test]
fn concrete_marks_daily_scan_and_transparent_deferred_remaining() {
    let conv_rules = Area::AgentConversations.rules();
    assert_eq!(conv_rules.high_bytes, 8192 * MIB);
    assert_eq!(conv_rules.low_bytes, 4096 * MIB);

    let temp_rules = Area::AgentTemp.rules();
    assert_eq!(temp_rules.high_bytes, 1024 * MIB);
    assert_eq!(temp_rules.low_bytes, 512 * MIB);
    assert_eq!(temp_rules.min_idle, DAY);

    // Above high mark triggers early eviction on unreferenced conversations down to low mark.
    let home = Home::new();
    let now = days(4);
    for (idx, id) in [
        "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaa1",
        "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaa2",
        "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaa3",
    ]
    .into_iter()
    .enumerate()
    {
        let db = home.put(
            &format!("{PROFILE}/conversations/{id}.db"),
            vec![1u8; 200 * 1024],
        );
        used_at(&db, now - DAY * (4 - idx as u32));
    }
    fn conv_small(area: Area) -> Rules {
        Rules {
            high_bytes: 400 * 1024,
            low_bytes: 200 * 1024,
            ..area.rules()
        }
    }
    let report = home.start_with(conv_small).pass(
        Area::AgentConversations,
        &Context::default(),
        Pass::default(),
        Duration::from_secs(60),
        now,
        &|| false,
    );
    // Below REFERENCE_SCAN_MIN_BYTES (64 MiB), deferred transparently in remaining, no stall.
    assert_eq!(report.removed, 0, "{report:?}");
    assert_eq!(
        report.skipped.get("reference_scan_not_due"),
        Some(&2),
        "{report:?}"
    );
    assert_eq!(report.remaining, 2, "{report:?}");
    assert!(report.over_high_mark, "{report:?}");
    assert_eq!(report.consecutive_stalls, 0, "{report:?}");
    assert!(report.warning.is_none(), "{report:?}");
    // Not immediately re-due every 10 minutes while deferred for scan.
    assert!(!schedule::is_due(
        Some(&report),
        false,
        now + Duration::from_secs(600)
    ));
    // With >= 64 MiB and 24h elapsed, the scan runs daily (not every 6 days).
    let large_home = Home::new();
    let large = vec![1u8; REFERENCE_SCAN_MIN_BYTES as usize + 1024];
    large_home.put(&format!("{PROFILE}/conversations/{LOST}.db"), &large);
    let first = run(
        &large_home.start(),
        Area::AgentConversations,
        &Context::default(),
        days(9),
    );
    assert_eq!(first.removed, 1, "{first:?}");
    // 12h later: within 24h cooldown -> deferred transparently, not stalled.
    large_home.put(&format!("{PROFILE}/conversations/{CHILD}.db"), &large);
    let within_day = run(
        &large_home.start(),
        Area::AgentConversations,
        &Context::default(),
        days(9) + Duration::from_secs(12 * 3600),
    );
    assert_eq!(within_day.removed, 0, "{within_day:?}");
    assert_eq!(within_day.remaining, 1, "{within_day:?}");
    assert_eq!(
        within_day.skipped.get("reference_scan_not_due"),
        Some(&1),
        "{within_day:?}"
    );
    assert_eq!(within_day.consecutive_stalls, 0, "{within_day:?}");
    // 24h later: scan runs again (no 6-day wait) and reclaims CHILD.
    let next_day = run(
        &large_home.start(),
        Area::AgentConversations,
        &Context::default(),
        days(10),
    );
    assert_eq!(next_day.removed, 1, "{next_day:?}");
}

/// Opening one conversation during a reference scan protects that conversation and its entire
/// connected family, while disjoint untouched idle conversations still get reclaimed safely.
#[test]
fn used_meanwhile_skips_only_touched_family_and_reclaims_disjoint_conversations() {
    const UNRELATED: &str = "55555555-5555-4555-8555-555555555555";
    let home = Home::new();
    home.conversation(LOST, CHILD);
    home.conversation(CHILD, "db");
    home.conversation(UNRELATED, "db");
    let db = home
        .path(&format!("{PROFILE}/conversations/{LOST}.db"))
        .canonicalize()
        .unwrap();
    let looks = AtomicU64::new(0);
    let reclaimer = Reclaimer::with(
        home.dir.path().to_path_buf(),
        Arc::new(move || {
            let first = looks.fetch_add(1, Ordering::SeqCst) == 0;
            let open = (!first).then(|| db.clone());
            Some(open.into_iter().collect())
        }),
        Area::rules,
    );
    let how = Pass {
        asked: true,
        disk_low: false,
    };
    let report = reclaimer.pass(
        Area::AgentConversations,
        &Context::default(),
        how,
        Duration::from_secs(60),
        days(9),
        &|| false,
    );
    assert_eq!(report.removed, 1, "{report:?}");
    assert_eq!(report.skipped.get("used_meanwhile"), Some(&2), "{report:?}");
    assert!(!report.reference_scan_failed, "{report:?}");
    assert!(
        home.path(&format!("{PROFILE}/conversations/{LOST}.db"))
            .exists()
    );
    assert!(
        home.path(&format!("{PROFILE}/conversations/{CHILD}.db"))
            .exists()
    );
    assert!(
        !home
            .path(&format!("{PROFILE}/conversations/{UNRELATED}.db"))
            .exists()
    );
}

/// Strictly ephemeral brain sub-artifacts of >7d idle referenced conversations are reclaimed
/// while preserving resumable DBs, UI media in steps, transcripts, subagents, artifacts, and
/// active or <7d threads.
#[test]
fn idle_referenced_brain_ephemera_reclaimed_while_preserving_resumable_state_and_media() {
    let home = Home::new();
    home.conversation(LIVE, "db");
    let brain = format!("{PROFILE}/brain/{LIVE}");
    // Strictly ephemeral sub-artifacts (must go after 7d idle):
    home.put(
        &format!("{brain}/.system_generated/steps/1/output.txt"),
        "big1",
    );
    home.put(
        &format!("{brain}/.system_generated/steps/2/output.txt"),
        "big2",
    );
    home.put(
        &format!("{brain}/.system_generated/tasks/task-7.log"),
        "tasklog",
    );
    home.put(&format!("{brain}/.tempmediaStorage/media_1.png"), "tmpimg");
    home.put(
        &format!("{brain}/.system_generated/logs/transcript_full.jsonl"),
        "full",
    );
    home.put(
        &format!("{brain}/.system_generated/logs/chunks/transcript_full/00000000.jsonl"),
        "fullchunk",
    );
    // Resumable state, UI media, compact transcript, artifacts, subagents (MUST STAY):
    let kept_rel = [
        format!("{PROFILE}/conversations/{LIVE}.db"),
        format!("{PROFILE}/annotations/{LIVE}.pbtxt"),
        format!("{brain}/notes.md"),
        format!("{brain}/walkthrough.md"),
        format!("{brain}/.user_uploaded/u.png"),
        format!("{brain}/scratch/plan.md"),
        format!("{brain}/.system_generated/steps/2/media_0.png"),
        format!("{brain}/.system_generated/subagents/a.json"),
        format!("{brain}/.system_generated/messages/m.json"),
        format!("{brain}/.system_generated/logs/transcript.jsonl"),
        format!("{brain}/.system_generated/logs/chunks/transcript/00000000.jsonl"),
    ];
    for rel in &kept_rel {
        home.put(rel, "keep");
    }

    let now = days(9);
    // Active session: nothing goes.
    let active = thread(LIVE, true, SystemTime::UNIX_EPOCH);
    assert_eq!(
        run(&home.start(), Area::AgentConversations, &active, now).removed,
        0
    );
    // Recent (<7d) session, even on low disk: nothing goes.
    let recent = thread(LIVE, false, now - DAY * 3);
    let low_disk = Pass {
        disk_low: true,
        asked: false,
    };
    assert_eq!(
        home.start()
            .pass(
                Area::AgentConversations,
                &recent,
                low_disk,
                Duration::from_secs(60),
                now,
                &|| false
            )
            .removed,
        0
    );
    // Open conversation DB: nothing goes.
    let old = thread(LIVE, false, SystemTime::UNIX_EPOCH);
    home.hold_open(&home.path(&format!("{PROFILE}/conversations/{LIVE}.db")));
    assert_eq!(
        run(&home.start(), Area::AgentConversations, &old, now).removed,
        0
    );
    lock(&home.open).as_mut().unwrap().clear();

    // Consent offer for AgentConversations ("conversations without a thread") must NOT include
    // referenced BrainEphemera.
    let reclaimer = home.start();
    reclaimer.set_context(|| Some(thread(LIVE, false, SystemTime::UNIX_EPOCH)));
    assert!(
        reclaimer
            .offer(Area::AgentConversations, now, &|| false)
            .is_none()
    );

    // Idle >7d automatic pass: reclaims strictly ephemeral items while keeping all resumable state
    // and step UI media, and without bumping brain/<LIVE> mtime.
    let brain_mtime_before = fs::symlink_metadata(home.path(&brain))
        .unwrap()
        .modified()
        .unwrap();
    let report = run(&home.start(), Area::AgentConversations, &old, now);
    assert!(report.removed >= 5, "{report:?}");
    let brain_mtime_after = fs::symlink_metadata(home.path(&brain))
        .unwrap()
        .modified()
        .unwrap();
    assert_eq!(
        brain_mtime_before, brain_mtime_after,
        "reclaiming brain ephemera must not poison brain/<id> mtime"
    );
    for gone in [
        format!("{brain}/.system_generated/steps/1"),
        format!("{brain}/.system_generated/steps/2/output.txt"),
        format!("{brain}/.system_generated/tasks"),
        format!("{brain}/.tempmediaStorage/media_1.png"),
        format!("{brain}/.system_generated/logs/transcript_full.jsonl"),
        format!("{brain}/.system_generated/logs/chunks/transcript_full"),
    ] {
        assert!(!home.path(&gone).exists(), "{gone} should be reclaimed");
    }
    for kept in &kept_rel {
        assert!(home.path(kept).exists(), "{kept} must be preserved");
    }
}

/// Orphaned >24h temp dirs in `antigravity-tmp` (without CACHEDIR.TAG) are reclaimed when
/// over the high mark (down to low mark), while <24h dirs stay.
#[test]
fn stale_antigravity_tmp_reclaimed_without_cachedir_tag_after_24h_above_high_mark() {
    let home = Home::new();
    let now = days(4);
    let old_dir_file = home.put(&format!("{TEMP}/orphan-2d/blob.bin"), vec![1u8; 300 * 1024]);
    used_at(&old_dir_file, now - DAY * 2);
    let fresh_dir_file = home.put(&format!("{TEMP}/fresh-12h/blob.bin"), vec![1u8; 300 * 1024]);
    used_at(&fresh_dir_file, now - Duration::from_secs(12 * 3600));

    let report = run(
        &home.start_with(small),
        Area::AgentTemp,
        &Context::default(),
        now,
    );
    assert_eq!(report.removed, 1, "{report:?}");
    assert!(!home.path(&format!("{TEMP}/orphan-2d")).exists());
    assert!(home.path(&format!("{TEMP}/fresh-12h/blob.bin")).exists());
}

/// Anchored `openat(O_NOFOLLOW)` + `renameat` prevents intermediate symlink swaps inside
/// `brain/<id>` from redirecting `set_aside` or `Moves::undo` outside the aside root (P0-1).
#[test]
fn anchored_set_aside_and_undo_refuse_intermediate_symlinks() {
    let home = Home::new();
    let outside = tempfile::tempdir().unwrap();
    let victim = outside.path().join("transcript_full.jsonl");
    fs::write(&victim, "precious-outside").unwrap();

    let brain_root = home.path(&format!("{PROFILE}/brain"));
    let target = home.put(
        &format!("{PROFILE}/brain/{LIVE}/.system_generated/logs/transcript_full.jsonl"),
        "ephemeral",
    );
    let checked = tree::inspect(&target, false, Reads::Ignore).unwrap();

    // Swap `.system_generated/logs` to a symlink pointing outside `brain` before `set_aside`.
    let logs_dir = target.parent().unwrap();
    fs::remove_dir_all(logs_dir).unwrap();
    std::os::unix::fs::symlink(outside.path(), logs_dir).unwrap();

    let aside = tree::aside_name(&brain_root);
    assert_eq!(
        tree::set_aside(&target, &aside, &checked, Reads::Ignore),
        Err(NotRemoved::Changed)
    );
    assert!(!aside.exists());
    assert_eq!(fs::read_to_string(&victim).unwrap(), "precious-outside");

    // `Moves::undo` must also refuse (fail closed) when an ancestor is a symlink.
    let undo_aside = home.put(&format!("{PROFILE}/brain/.goat-reclaim-undo"), "staged");
    let moves = Moves(home.path(MOVES_FILE));
    moves
        .write(&[(undo_aside.clone(), target.clone())])
        .unwrap();
    assert!(!moves.undo());
    assert!(undo_aside.exists());
    assert_eq!(fs::read_to_string(&victim).unwrap(), "precious-outside");
}

/// `<7d` `BrainEphemera` and `still_named` subagents never trigger `over_high_mark` or premature
/// 1-day eviction on unrelated unreferenced conversations (P1-2).
#[test]
fn recent_brain_ephemera_and_still_named_do_not_distort_high_mark() {
    let home = Home::new();
    let now = days(4);
    home.conversation(LIVE, "db");
    let recent_step = home.put(
        &format!("{PROFILE}/brain/{LIVE}/.system_generated/steps/1/output.txt"),
        vec![1u8; 500 * 1024],
    );
    used_at(&recent_step, now - DAY * 2);
    // `CHILD` is named by `LIVE` (`still_named`) and exceeds both the test high mark and
    // `REFERENCE_SCAN_MIN_BYTES` so the automatic reference scan runs.
    home.put(&format!("{PROFILE}/conversations/{LIVE}.db"), CHILD);
    let child_db = home.put(
        &format!("{PROFILE}/conversations/{CHILD}.db"),
        vec![1u8; REFERENCE_SCAN_MIN_BYTES as usize + 1024],
    );
    used_at(&child_db, now - DAY * 4);
    // `LOST` is unreferenced and only 4 days old (< 7d max_idle) and below the high mark on its own.
    let lost_db = home.put(
        &format!("{PROFILE}/conversations/{LOST}.db"),
        vec![1u8; 64 * 1024],
    );
    used_at(&lost_db, now - DAY * 4);
    let ctx = thread(LIVE, false, now - DAY * 2);
    let report = run(&home.start_with(small), Area::AgentConversations, &ctx, now);
    assert_eq!(report.removed, 0, "{report:?}");
    assert_eq!(report.skipped.get("still_named"), Some(&1), "{report:?}");
    assert!(!report.over_high_mark, "{report:?}");
    assert!(
        home.path(&format!("{PROFILE}/conversations/{LOST}.db"))
            .exists()
    );
    assert!(recent_step.exists());

    // 6h later (inside the 24h reference-scan cooldown): `over_high_mark` must STAY `false`
    // instead of flipping back to `true` when `still_named_bytes` is unknown (review P1-1).
    let cooldown = run(
        &home.start_with(small),
        Area::AgentConversations,
        &ctx,
        now + Duration::from_secs(6 * 3600),
    );
    assert_eq!(cooldown.removed, 0, "{cooldown:?}");
    assert_eq!(
        cooldown.skipped.get("reference_scan_not_due"),
        Some(&1),
        "{cooldown:?}"
    );
    assert!(!cooldown.over_high_mark, "{cooldown:?}");
}

/// Opening a `still_named` conversation during a scan whose removable families were already empty
/// must NOT discard `last_reference_scan_at` (review P2-3).
#[test]
fn touching_still_named_conversation_during_scan_preserves_scan_timestamp() {
    let home = Home::new();
    home.put(&format!("{PROFILE}/conversations/{LIVE}.db"), CHILD);
    home.conversation(CHILD, "db");
    let child_db = home
        .path(&format!("{PROFILE}/conversations/{CHILD}.db"))
        .canonicalize()
        .unwrap();
    let looks = AtomicU64::new(0);
    let reclaimer = Reclaimer::with(
        home.dir.path().to_path_buf(),
        Arc::new(move || {
            let first = looks.fetch_add(1, Ordering::SeqCst) == 0;
            let open = (!first).then(|| child_db.clone());
            Some(open.into_iter().collect())
        }),
        Area::rules,
    );
    let ctx = thread(LIVE, false, SystemTime::UNIX_EPOCH);
    let report = reclaimer.pass(
        Area::AgentConversations,
        &ctx,
        Pass {
            asked: true,
            disk_low: false,
        },
        Duration::from_secs(60),
        days(9),
        &|| false,
    );
    assert_eq!(report.removed, 0, "{report:?}");
    assert!(
        report.last_reference_scan_at.is_some(),
        "valid scan with zero removable families should keep its timestamp: {report:?}"
    );
}

/// If a `due` conversation newly appears in `threads.conversations` mid-scan (e.g. a thread was
/// restored from `deleted-threads/`), fail closed on all unnamed families (P1-5).
#[test]
fn restored_thread_during_scan_fails_closed_across_disjoint_families() {
    const UNRELATED: &str = "66666666-6666-4666-8666-666666666666";
    let home = Home::new();
    home.conversation(LOST, "db");
    home.conversation(UNRELATED, "db");
    let reclaimer = home.start();
    reclaimer.set_context(|| Some(thread(LOST, false, SystemTime::UNIX_EPOCH)));
    let report = reclaimer.pass(
        Area::AgentConversations,
        &Context::default(),
        Pass {
            asked: true,
            disk_low: false,
        },
        Duration::from_secs(60),
        days(9),
        &|| false,
    );
    assert_eq!(report.removed, 0, "{report:?}");
    assert_eq!(report.skipped.get("used_meanwhile"), Some(&2), "{report:?}");
    assert_eq!(report.last_reference_scan_at, None);
    assert!(
        home.path(&format!("{PROFILE}/conversations/{UNRELATED}.db"))
            .exists()
    );
}

/// A conversation an agent had for a thread is named only inside that thread's one. It stays as long as
/// that names it, but after a week its tool output goes like the thread's own.
#[test]
fn a_named_agents_conversation_gives_back_its_tool_output_after_a_week() {
    let home = Home::new();
    home.conversation(LIVE, CHILD);
    home.conversation(CHILD, "db");
    let brain = format!("{PROFILE}/brain/{CHILD}");
    let output = format!("{brain}/.system_generated/steps/1/output.txt");
    let tasks = format!("{brain}/.system_generated/tasks/task-7.log");
    let kept = [
        format!("{PROFILE}/conversations/{CHILD}.db"),
        format!("{brain}/notes.md"),
        format!("{brain}/.user_uploaded/u.png"),
        format!("{brain}/.system_generated/messages/m.json"),
        format!("{brain}/.system_generated/logs/transcript.jsonl"),
    ];
    for rel in &kept[2..] {
        home.put(rel, "keep");
    }
    // Enough for the automatic look for names.
    home.put(&output, vec![1u8; REFERENCE_SCAN_MIN_BYTES as usize + 1024]);
    home.put(&tasks, "log");
    let area = Area::AgentConversations;
    let stays = |why: &str, ctx: &Context, now: SystemTime| {
        let report = run(&home.start(), area, ctx, now);
        assert!(home.path(&output).exists(), "{why}: {report:?}");
        assert!(home.path(&tasks).exists(), "{why}: {report:?}");
    };
    let old = thread(LIVE, false, SystemTime::UNIX_EPOCH);
    stays("used this week", &old, days(5));
    // A low disk looks at conversations after a day, but the week for their parts stays.
    let low = Pass {
        disk_low: true,
        asked: false,
    };
    let early = Duration::from_secs(60);
    let reclaimer = home.start_with(small);
    let report = reclaimer.pass(area, &old, low, early, days(5), &|| false);
    assert_eq!(report.skipped.get("still_named"), Some(&1), "{report:?}");
    assert!(home.path(&output).exists(), "{report:?}");
    let open = home.path(&kept[0]);
    home.hold_open(&open);
    stays("its database is open", &old, days(8));
    lock(&home.open).as_mut().unwrap().clear();
    // A person who asked approved conversations nothing names, no parts of others.
    let asked = Pass {
        asked: true,
        ..Pass::default()
    };
    let budget = Duration::from_secs(60);
    let report = home
        .start()
        .pass(area, &old, asked, budget, days(10), &|| false);
    assert_eq!(report.removed, 0, "{report:?}");
    assert!(home.path(&output).exists());

    let report = run(&home.start(), area, &old, days(12));
    assert_eq!(report.removed, 2, "{report:?}");
    assert!(report.bytes_reclaimed >= REFERENCE_SCAN_MIN_BYTES);
    assert_eq!(report.skipped.get("still_named"), Some(&1), "{report:?}");
    assert!(!home.path(&output).exists() && !home.path(&tasks).exists());
    for rel in &kept {
        assert!(home.path(rel).exists(), "{rel}");
    }
    assert!(!report.over_high_mark, "{report:?}");
}

/// Memory, heat or a stalling host put a pass off for some hours, and on a low disk for less than one.
/// Without an end a machine that is always short of memory would fill its disk.
#[test]
fn a_blocked_host_still_cleans_up_in_the_end_and_sooner_on_a_low_disk() {
    for (disk_low, most) in [(false, 24), (true, MAX_HELD)] {
        let home = Home::new();
        home.put(&format!("{TEMP}/old"), "x");
        let gate = Gate {
            blocked: true,
            disk_low,
            ..Gate::default()
        };
        let mut held = 0;
        while home.path(&format!("{TEMP}/old")).exists() {
            home.start().run_due(&gate, days(9), &|| false);
            held += 1;
            assert!(held <= most + 1, "disk low {disk_low}: still held");
            if held == 4 * MAX_HELD + 1 {
                let warning = home.start().report()["agent_temp"].warning.clone().unwrap();
                assert!(warning.contains("held back 17 passes"), "{warning}");
            }
        }
        assert_eq!(held, most + 1, "disk low {disk_low}");
    }
}

#[test]
fn a_low_disk_counts_beside_any_other_pressure() {
    use goat2_host_kit::pressure::{Level, Reason, Signal};
    let gate = |signals: &[(Signal, Level)]| {
        let reasons: Vec<Reason> = signals
            .iter()
            .map(|(signal, level)| Reason {
                signal: *signal,
                level: *level,
                message: String::new(),
            })
            .collect();
        let gate = Gate::of(Context::default(), &reasons);
        (gate.busy, gate.blocked, gate.disk_low)
    };
    let full = (Signal::Disk, Level::Critical);
    assert_eq!(gate(&[]), (false, false, false));
    assert_eq!(gate(&[(Signal::Memory, Level::Ok)]), (false, false, false));
    assert_eq!(
        gate(&[(Signal::Memory, Level::Elevated), full]),
        (false, true, true)
    );
    assert_eq!(
        gate(&[full, (Signal::Cpu, Level::Elevated)]),
        (true, false, true)
    );
}

/// The look for names runs once a day and a pass has two minutes to delete. What it did not reach goes in
/// the next passes, not a day later each time.
#[test]
fn tool_output_a_pass_did_not_reach_goes_in_the_next_one() {
    let home = Home::new();
    home.conversation(LIVE, CHILD);
    home.conversation(CHILD, "db");
    let output = home.put(
        &format!("{PROFILE}/brain/{CHILD}/.system_generated/steps/1/output.txt"),
        vec![1u8; REFERENCE_SCAN_MIN_BYTES as usize + 1024],
    );
    let area = Area::AgentConversations;
    let old = thread(LIVE, false, SystemTime::UNIX_EPOCH);
    let reclaimer = home.start();
    let asked = Arc::new(AtomicU64::new(0));
    let count = asked.clone();
    reclaimer.set_context(move || {
        count.fetch_add(1, Ordering::SeqCst);
        Some(thread(LIVE, false, SystemTime::UNIX_EPOCH))
    });
    let at = days(9);
    let late = reclaimer.pass(area, &old, Pass::default(), Duration::ZERO, at, &|| false);
    assert_eq!(late.skipped.get("out_of_time"), Some(&1), "{late:?}");
    // Once for the look for names. Reading every thread again for each entry past the limit takes long.
    assert_eq!(asked.load(Ordering::SeqCst), 1);
    assert!(output.exists());
    let next = run(&reclaimer, area, &old, at + Duration::from_secs(600));
    assert_eq!(next.removed, 1, "{next:?}");
    assert!(!output.exists());
    assert!(
        home.path(&format!("{PROFILE}/conversations/{CHILD}.db"))
            .exists()
    );
}

/// The conversation came back to a thread while the pass ran: then that thread's use counts.
#[test]
fn a_named_conversation_a_thread_took_up_meanwhile_keeps_its_tool_output() {
    for (active, updated) in [(true, SystemTime::UNIX_EPOCH), (false, days(8))] {
        let home = Home::new();
        home.conversation(LIVE, CHILD);
        home.conversation(CHILD, "db");
        let output = home.put(
            &format!("{PROFILE}/brain/{CHILD}/.system_generated/steps/1/output.txt"),
            vec![1u8; REFERENCE_SCAN_MIN_BYTES as usize + 1024],
        );
        let reclaimer = home.start();
        let looks = AtomicU64::new(0);
        reclaimer.set_context(move || {
            let mut now = thread(LIVE, false, SystemTime::UNIX_EPOCH);
            if looks.fetch_add(1, Ordering::SeqCst) > 0 {
                now.conversations
                    .insert(CHILD.to_owned(), ThreadUse { active, updated });
            }
            Some(now)
        });
        let old = thread(LIVE, false, SystemTime::UNIX_EPOCH);
        let report = run(&reclaimer, Area::AgentConversations, &old, days(9));
        assert_eq!(report.removed, 0, "{report:?}");
        assert!(output.exists(), "{report:?}");
    }
}

/// The look for names a person's request made counts as the one of the day, so what it found must stay
/// known: the automatic passes until the next look need it.
#[test]
fn the_look_a_person_asked_for_also_serves_the_automatic_passes() {
    let home = Home::new();
    home.conversation(LIVE, CHILD);
    home.conversation(CHILD, "db");
    let output = home.put(
        &format!("{PROFILE}/brain/{CHILD}/.system_generated/steps/1/output.txt"),
        "big",
    );
    let area = Area::AgentConversations;
    let old = thread(LIVE, false, SystemTime::UNIX_EPOCH);
    let reclaimer = home.start();
    let asked = Pass {
        asked: true,
        ..Pass::default()
    };
    let budget = Duration::from_secs(60);
    let report = reclaimer.pass(area, &old, asked, budget, days(9), &|| false);
    assert_eq!(report.removed, 0, "{report:?}");
    assert!(output.exists());
    let next = run(&reclaimer, area, &old, days(9) + Duration::from_secs(600));
    assert_eq!(next.removed, 1, "{next:?}");
    assert!(!output.exists());
}
