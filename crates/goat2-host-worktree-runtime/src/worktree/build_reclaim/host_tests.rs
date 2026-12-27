//! The build-output cleanup on a whole host: which worktrees count as idle, what is read again under
//! the lease, the settings, the schedule, and that source, commits and status stay as they were.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use goat2_contracts::{BuildOutputCleanup, ClientFrame, ThreadId};
use goat2_host_core::core::Host;
use serde_json::json;

use super::{AHEAD, AUTOMATIC_FOR, Ask, Kept, LOW, SIZES_FILE, pass};
use crate::worktree::host_tests::removal_tests::{
    Fixture, eventually_true, fixture, project_host_with, send_to, worktree, worktree_thread_host,
};
use crate::worktree::host_tests::sh;
use crate::worktree::managed_record;

const HOUR: Duration = Duration::from_secs(60 * 60);
const MIB: usize = 1024 * 1024;

struct Home {
    f: Fixture,
    host: Host,
    thread: ThreadId,
    wt: PathBuf,
}

/// A debug build of 3 MiB in "at".
fn build(at: &Path) {
    let debug = at.join("target/debug");
    for folder in ["deps", ".fingerprint/app"] {
        std::fs::create_dir_all(debug.join(folder)).unwrap();
    }
    std::fs::write(
        at.join("target/CACHEDIR.TAG"),
        "Signature: 8a477f597d28d172789f06886806bc55\n",
    )
    .unwrap();
    std::fs::write(debug.join(".cargo-lock"), "").unwrap();
    std::fs::write(debug.join(".fingerprint/app/dep"), "x").unwrap();
    let file = std::fs::File::create(debug.join("deps/app")).unwrap();
    std::io::Write::write_all(&mut &file, &vec![1u8; 3 * MIB]).unwrap();
    file.sync_all().unwrap();
}

/// A project with a tracked manifest and an ignored "target".
async fn rust_project() -> Fixture {
    let f = fixture().await;
    std::fs::write(f.root.join("Cargo.toml"), "[package]\nname = \"app\"\n").unwrap();
    std::fs::write(f.root.join(".gitignore"), "/target\n").unwrap();
    sh(&f.root, &["add", "."]);
    sh(&f.root, &["commit", "-q", "-m", "rust"]);
    f
}

/// A managed worktree with a build, whose thread finished a run and has no session any more.
async fn home() -> Home {
    let f = rust_project().await;
    let wt = worktree(&f, "r/build").await;
    build(&wt);
    let thread = ThreadId::from("thr_build");
    managed_record::insert(&f.data, &wt, &f.root, thread.as_str()).unwrap();
    let host = worktree_thread_host(&f, &wt, "r/build", &thread).await;
    Home {
        f,
        host,
        thread,
        wt,
    }
}

impl Home {
    async fn finish_a_run(&self) {
        send_to(&self.host, &self.thread, "first").await;
        eventually_true("the run ends", || {
            let card = self.host.store().card(&self.thread).unwrap();
            card.latest_run_completed_at.is_some() && card.active_run_id.is_none()
        })
        .await;
        // The actor still writes that its session lives until it is idle, so the end goes through it.
        tokio::time::timeout(Duration::from_secs(30), async {
            while (self
                .host
                .stop_idle_session_for_workspace(&self.thread)
                .await)
                .is_err()
            {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the session ends");
    }

    fn session(&self, alive: bool) {
        self.host
            .runtime_table()
            .lock()
            .unwrap()
            .entry(self.thread.clone())
            .or_default()
            .session_alive = alive;
    }

    /// The host's clock runs "hours" ahead.
    fn later(&self, hours: u32) {
        AHEAD
            .lock()
            .unwrap()
            .insert(self.f.data.clone(), HOUR * hours);
    }

    /// One pass. The host can run a git of its own in the worktree at any moment, and a pass keeps what
    /// a program uses. So while something stays for that reason alone, a pass runs again, for a while;
    /// what the earlier ones removed counts too.
    async fn run(&self, dry_run: bool, asked: bool) -> BuildOutputCleanup {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        let mut gone: Vec<goat2_contracts::BuildOutputRow> = Vec::new();
        loop {
            let ask = Ask {
                dry_run,
                asked,
                work: AUTOMATIC_FOR,
            };
            let mut report = pass(&self.host, ask, Arc::new(AtomicBool::new(false)))
                .await
                .unwrap();
            let in_use = Kept::InUse.reason();
            let is_held = report.rows.iter().any(|row| row.reason == in_use);
            if !is_held || tokio::time::Instant::now() >= deadline {
                report.removed += gone.len() as u64;
                report.bytes_freed += gone.iter().filter_map(|row| row.bytes).sum::<u64>();
                report.rows.append(&mut gone);
                report
                    .rows
                    .sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.path.cmp(&b.path)));
                return report;
            }
            if !dry_run {
                gone.extend(report.rows.into_iter().filter(|row| row.removed));
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    async fn automatic(&self) -> BuildOutputCleanup {
        self.run(false, false).await
    }

    fn built(&self) -> bool {
        self.wt.join("target/debug/deps/app").exists()
    }

    fn settings(&self, change: impl FnOnce(&mut goat2_contracts::HostSettings)) {
        let _ = self.host.settings_store().update(change);
    }

    /// Nothing went and nothing was even a candidate.
    async fn is_left_alone(&self, why: &str) {
        let report = self.automatic().await;
        assert_eq!((report.removed, report.bytes_freed), (0, 0), "{why}");
        assert!(self.built(), "{why}");
    }
}

#[tokio::test]
async fn a_day_idle_the_output_goes_and_the_work_stays() {
    let h = home().await;
    h.finish_a_run().await;
    std::fs::write(h.wt.join("README.md"), "edited, never committed\n").unwrap();
    std::fs::write(h.wt.join("new.txt"), "untracked\n").unwrap();
    sh(
        &h.wt,
        &["commit", "-q", "--allow-empty", "-m", "never pushed"],
    );
    let state = || {
        (
            sh(&h.wt, &["rev-parse", "HEAD"]),
            sh(&h.wt, &["status", "--porcelain"]),
            std::fs::read_to_string(h.wt.join("README.md")).unwrap(),
        )
    };
    let before = state();

    h.later(23);
    let early = h.automatic().await;
    assert_eq!((early.removed, early.kept), (0, 1), "{early:?}");
    assert_eq!(early.rows[0].reason, "used too recently");
    assert!(h.built());

    h.later(25);
    let dry = h.run(true, false).await;
    assert_eq!((dry.removed, dry.kept), (1, 0), "{dry:?}");
    assert!(h.built(), "a dry run removes nothing");
    let done = h.automatic().await;
    assert_eq!((done.removed, done.kept), (1, 0), "{done:?}");
    let size = 3 * MIB as u64;
    assert!(
        (size..size + MIB as u64).contains(&done.bytes_freed),
        "{done:?}"
    );
    assert_eq!(dry.bytes_freed, done.bytes_freed);
    assert_eq!(dry.rows[0].path, done.rows[0].path);
    assert!(!h.built());
    assert_eq!(state(), before);
    assert!(h.wt.join("target/CACHEDIR.TAG").exists());

    let again = h.automatic().await;
    assert_eq!(again, BuildOutputCleanup::default());
    h.host.shutdown().await;
}

#[tokio::test]
async fn a_worktree_in_use_or_not_ours_is_left_alone() {
    let h = home().await;
    h.later(500);
    h.is_left_alone("its thread never finished a run").await;
    h.finish_a_run().await;

    h.session(true);
    h.is_left_alone("a session is open").await;
    h.session(false);

    let pin = |kind: &str| {
        let frame: ClientFrame = serde_json::from_value(json!({"type": kind, "reqId": "p",
            "clientRequestId": kind, "threadId": h.thread}))
        .unwrap();
        frame
    };
    use goat2_host_core::api::WsHost;
    h.host.command(pin("pin_thread")).await.unwrap();
    h.is_left_alone("its thread is pinned").await;
    h.host.command(pin("unpin_thread")).await.unwrap();

    let lease = crate::worktree::lease::try_share(&h.wt).unwrap();
    let held = h.automatic().await;
    assert_eq!((held.removed, held.kept), (0, 1), "{held:?}");
    assert!(h.built(), "a run holds the worktree");
    drop(lease);

    let other = h.f.data.parent().unwrap().join(".goat2-dev/worktrees");
    std::fs::create_dir_all(&other).unwrap();
    let record = other.join("managed.json");
    std::fs::write(
        &record,
        json!({"version": 1, "records": [{"worktreePath": h.wt}]}).to_string(),
    )
    .unwrap();
    h.is_left_alone("another GOAT app has it").await;
    std::fs::write(&record, "{ damaged").unwrap();
    h.is_left_alone("another GOAT app's records cannot be read")
        .await;
    std::fs::remove_file(&record).unwrap();

    managed_record::retire(&h.f.data, &h.wt).unwrap();
    h.is_left_alone("GOAT has no record of making it").await;
    managed_record::insert(&h.f.data, &h.wt, &h.f.root, h.thread.as_str()).unwrap();

    // The project's own checkout is never looked at, whatever it holds.
    build(&h.f.root);
    assert_eq!(h.automatic().await.removed, 1);
    assert!(!h.built());
    assert!(h.f.root.join("target/debug/deps/app").exists());
    h.host.shutdown().await;
}

#[tokio::test]
async fn git_must_track_the_manifest_and_ignore_the_output() {
    let h = home().await;
    h.finish_a_run().await;
    h.later(500);
    let ignore = h.wt.join(".gitignore");
    std::fs::write(&ignore, "").unwrap();
    h.is_left_alone("git does not ignore it").await;
    std::fs::write(&ignore, "/target\n").unwrap();
    sh(&h.wt, &["add", "-f", "target/debug/deps/app"]);
    h.is_left_alone("git tracks a file in it").await;
    sh(&h.wt, &["rm", "-q", "--cached", "target/debug/deps/app"]);
    sh(&h.wt, &["rm", "-q", "--cached", "Cargo.toml"]);
    h.is_left_alone("the manifest is no tracked file").await;
    sh(&h.wt, &["add", "Cargo.toml"]);
    let done = h.automatic().await;
    assert_eq!(done.removed, 1, "{done:?}");
    h.host.shutdown().await;
}

#[tokio::test]
async fn a_low_disk_and_the_size_limit_shorten_the_wait_to_two_hours() {
    let h = home().await;
    h.finish_a_run().await;
    let low = |path: &Path| HashSet::from([path.to_path_buf()]);
    let other = low(Path::new("/some/other/volume"));
    LOW.lock().unwrap().extend(other);
    h.later(3);
    h.is_left_alone("another volume is low").await;
    let folder = std::fs::canonicalize(&h.f.data).unwrap();
    LOW.lock().unwrap().extend(low(&folder));
    h.later(1);
    h.is_left_alone("used an hour ago").await;
    h.later(3);
    // A person who asks gets the set time, not the low disk's.
    assert_eq!(h.run(false, true).await.removed, 0);
    let done = h.automatic().await;
    assert_eq!(done.removed, 1, "{done:?}");
    assert_eq!(done.rows[0].reason, "the disk is low");
    LOW.lock().unwrap().remove(&folder);
    h.host.shutdown().await;
}

#[tokio::test]
async fn switched_off_nothing_runs_but_a_person_can_still_ask() {
    let h = home().await;
    h.finish_a_run().await;
    h.later(500);
    h.settings(|s| s.storage_cleanup.worktree_build_output_hours = None);
    assert_eq!(h.automatic().await, BuildOutputCleanup::default());
    // Without a set time a person gets the default one.
    h.later(23);
    assert_eq!(h.run(true, true).await.removed, 0);
    h.later(25);
    assert_eq!(h.run(true, true).await.removed, 1);
    h.settings(|s| {
        s.storage_cleanup.worktree_build_output_hours = Some(24);
        s.worktree_cleanup = Some(goat2_contracts::storage_cleanup::WorktreeCleanup::Off);
    });
    assert_eq!(h.automatic().await, BuildOutputCleanup::default());
    assert!(h.built());
    assert_eq!(h.run(true, true).await.removed, 1);
    assert!(h.built());
    assert_eq!(h.run(false, true).await.removed, 1);
    assert!(!h.built());
    h.host.shutdown().await;
}

#[tokio::test]
async fn one_pass_at_a_time_and_sizes_are_kept_between_passes() {
    let h = home().await;
    h.finish_a_run().await;
    h.later(1);
    let busy = super::Running::begin(&h.f.data).unwrap();
    let ask = Ask {
        dry_run: true,
        asked: true,
        work: AUTOMATIC_FOR,
    };
    let refused = pass(&h.host, ask, Arc::new(AtomicBool::new(false))).await;
    assert!(refused.unwrap_err().contains("already running"));
    drop(busy);
    let first = h.run(true, true).await;
    let file = h.f.data.join(SIZES_FILE);
    let mut sizes: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    let entry = sizes.as_object_mut().unwrap().values_mut().next().unwrap();
    assert_eq!(entry["bytes"].as_u64(), first.rows[0].bytes);
    // The same output is not walked again for a while; a changed one is.
    entry["bytes"] = json!(7);
    std::fs::write(&file, sizes.to_string()).unwrap();
    assert_eq!(h.run(true, true).await.rows[0].bytes, Some(7));
    h.later(8);
    assert!(h.run(true, true).await.rows[0].bytes > Some(MIB as u64));
    std::fs::write(&file, sizes.to_string()).unwrap();
    std::fs::write(h.wt.join("target/debug/deps/more"), "x").unwrap();
    assert!(h.run(true, true).await.rows[0].bytes > Some(MIB as u64));
    // A damaged file only costs the walk.
    std::fs::write(&file, "{").unwrap();
    assert!(h.run(true, true).await.rows[0].bytes > Some(MIB as u64));
    h.host.shutdown().await;
}

/// A size read while a compiler cache had the file as well is no reason to keep it for ever: when the
/// cache lets go of its copy, nothing in the worktree shows it.
#[tokio::test]
async fn a_remembered_small_size_does_not_keep_the_output() {
    let h = home().await;
    h.finish_a_run().await;
    let copy = h.f.data.join("cache-copy");
    std::fs::hard_link(h.wt.join("target/debug/deps/app"), &copy).unwrap();
    h.later(25);
    let small = h.automatic().await;
    assert_eq!((small.removed, small.kept), (0, 1), "{small:?}");
    assert_eq!(small.rows[0].reason, "would free too little");
    std::fs::remove_file(&copy).unwrap();
    // Within the time the size is remembered for.
    let dry = h.run(true, false).await;
    assert_eq!(dry.removed, 1, "{dry:?}");
    assert!(dry.bytes_freed >= 3 * MIB as u64, "{dry:?}");
    let done = h.automatic().await;
    assert_eq!((done.removed, done.bytes_freed), (1, dry.bytes_freed));
    h.host.shutdown().await;
}

/// What a stopped host left under a private name goes with the next real pass, and only then.
#[tokio::test]
async fn leftovers_of_a_stopped_host_go_with_the_next_pass() {
    let h = home().await;
    h.finish_a_run().await;
    let debug = h.wt.join("target/debug");
    let left = debug.join(format!("{}dead", super::producers::ASIDE_PREFIX));
    std::fs::rename(debug.join("deps"), &left).unwrap();
    std::fs::remove_dir_all(debug.join(".fingerprint")).unwrap();
    h.later(25);
    assert_eq!(h.run(true, false).await.removed, 1);
    assert!(left.exists(), "a dry run leaves it");
    assert_eq!(h.automatic().await.removed, 1);
    assert!(!left.exists());
    h.host.shutdown().await;
}

/// Between the plan and the removal: everything the plan relied on is read again.
#[tokio::test]
async fn what_changed_since_the_plan_keeps_the_output() {
    let h = home().await;
    h.finish_a_run().await;
    h.later(25);
    let git = crate::worktree::git::Git::default();
    let plan = async || {
        let time = super::Time {
            sizes: Duration::from_secs(30),
            end: std::time::Instant::now() + Duration::from_secs(60),
        };
        let mut found = super::find(&h.host, &git, super::clock(&h.f.data), time)
            .await
            .unwrap();
        assert_eq!(found.len(), 1);
        found.remove(0)
    };
    let remove = async |found: &super::Found| {
        super::remove(&h.host, &git, found, Arc::new(AtomicBool::new(false))).await
    };
    let found = plan().await;
    h.session(true);
    assert!(remove(&found).await.is_err(), "a session opened");
    h.session(false);
    sh(&h.wt, &["add", "-f", "target/debug/deps/app"]);
    assert!(remove(&found).await.is_err(), "git tracks a file in it");
    sh(&h.wt, &["rm", "-q", "--cached", "target/debug/deps/app"]);
    std::fs::write(h.wt.join("target/debug/deps/new"), "x").unwrap();
    assert!(remove(&found).await.is_err(), "a build wrote to it");
    assert!(h.built());
    // Another GOAT app's idle thread in this worktree.
    let found = plan().await;
    let card = h.f.data.parent().unwrap().join(".goat2-dev/threads/thr_x");
    std::fs::create_dir_all(&card).unwrap();
    std::fs::write(
        card.join("card.json"),
        json!({"v": 1, "card": {"workspace": {"worktreePath": h.wt}}}).to_string(),
    )
    .unwrap();
    assert!(remove(&found).await.is_err(), "another app's thread");
    assert!(h.built());
    std::fs::remove_dir_all(h.f.data.parent().unwrap().join(".goat2-dev")).unwrap();
    // The worktree is free again as soon as the removal is over.
    remove(&found).await.unwrap();
    assert!(!h.built());
    assert!(crate::worktree::lease::try_lease(&h.wt).is_some());
    h.host.shutdown().await;
}

/// A refusal ends the trimming to below the limit: 7 GiB stay, and the 9 GiB left are within 10.
#[tokio::test]
async fn an_output_that_stays_does_not_push_the_next_one_out() {
    let h = home().await;
    h.finish_a_run().await;
    std::fs::write(h.wt.join(".gitignore"), "target\n").unwrap();
    // Found only when its turn comes: until then the remembered size counts. Written before the
    // other builds, so this output is the oldest.
    std::fs::write(h.wt.join("target/debug/deps/x.sqlite"), "x").unwrap();
    for name in ["a", "b"] {
        let app = h.wt.join(name);
        std::fs::create_dir_all(&app).unwrap();
        std::fs::write(app.join("Cargo.toml"), "[package]\nname = \"x\"\n").unwrap();
        build(&app);
    }
    sh(&h.wt, &["add", "."]);
    h.settings(|s| s.storage_cleanup.worktree_build_output_budget_gib = Some(10));
    h.later(3);
    h.run(true, false).await;
    let file = h.f.data.join(SIZES_FILE);
    let mut sizes: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    let wt = std::fs::canonicalize(&h.wt).unwrap();
    for (folder, gib) in [("", 7u64), ("a", 5), ("b", 4)] {
        let key = wt.join(folder).join("target/debug");
        sizes[key.to_str().unwrap()]["bytes"] = json!(gib << 30);
    }
    std::fs::write(&file, sizes.to_string()).unwrap();
    let done = h.automatic().await;
    assert_eq!((done.removed, done.kept), (0, 3), "{done:?}");
    // Without the part that holds the database, the rest is not worth a rebuild.
    assert_eq!(done.rows[0].reason, "would free too little", "{done:?}");
    h.host.shutdown().await;
}

/// A dry run lists what is known already instead of reading all of it again.
#[tokio::test]
async fn a_dry_run_uses_a_recent_size() {
    let h = home().await;
    h.finish_a_run().await;
    h.later(25);
    assert_eq!(h.run(true, true).await.removed, 1);
    let file = h.f.data.join(SIZES_FILE);
    let mut sizes: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    let entry = sizes.as_object_mut().unwrap().values_mut().next().unwrap();
    entry["bytes"] = json!(5u64 << 30);
    std::fs::write(&file, sizes.to_string()).unwrap();
    let dry = h.run(true, true).await;
    assert_eq!((dry.removed, dry.bytes_freed), (1, 5 << 30));
    // The removal itself counts what is really there.
    let done = h.run(false, true).await;
    assert_eq!(done.removed, 1);
    assert!(done.bytes_freed < 10 * MIB as u64, "{done:?}");
    h.host.shutdown().await;
}

#[test]
fn reading_sizes_leaves_half_of_what_is_left() {
    let now = std::time::Instant::now();
    let ends = |sizes, left| {
        let time = super::Time {
            sizes: Duration::from_secs(sizes),
            end: now + Duration::from_secs(left),
        };
        (time.sizes_end(now) - now).as_secs()
    };
    assert_eq!((ends(60, 600), ends(20, 40), ends(20, 10)), (60, 20, 5));
    let over = super::Time {
        sizes: HOUR,
        end: now,
    };
    assert_eq!(over.sizes_end(now + HOUR), now + HOUR);
}

#[test]
fn a_late_answer_speaks_of_a_removal_only_when_there_is_one() {
    assert!(!super::late(true).contains("removal"));
    assert!(super::late(false).contains("removal"));
}

/// Folders whose names are not ASCII, and what the pass never takes beside them.
#[tokio::test]
async fn a_project_in_a_named_folder_goes_and_other_output_stays() {
    let h = home().await;
    h.finish_a_run().await;
    let app = h.wt.join("앱 하나");
    std::fs::create_dir_all(&app).unwrap();
    std::fs::write(app.join("Cargo.toml"), "[package]\nname = \"b\"\n").unwrap();
    std::fs::write(
        h.wt.join(".gitignore"),
        "target\nnode_modules\nbuild\ndist\n",
    )
    .unwrap();
    sh(&h.wt, &["add", "."]);
    build(&app);
    let others = ["node_modules/x/a.js", "build/intermediates/a", "dist/a.js"];
    for other in others {
        let path = app.join(other);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, vec![0u8; 2 * MIB]).unwrap();
    }
    std::fs::write(app.join("build.gradle"), "").unwrap();
    sh(&h.wt, &["add", "."]);
    h.later(25);
    let done = h.automatic().await;
    assert_eq!(done.removed, 2, "{done:?}");
    assert!(!app.join("target/debug/deps").exists());
    for other in others {
        assert!(app.join(other).exists(), "{other}");
    }
    h.host.shutdown().await;
}

/// The schedule itself: a worktree no thread uses, on a host whose sweep is short.
#[tokio::test]
async fn the_schedule_runs_by_itself_and_not_where_it_is_off() {
    for on in [true, false] {
        let f = rust_project().await;
        let wt = worktree(&f, "r/alone").await;
        build(&wt);
        managed_record::insert(&f.data, &wt, &f.root, "thr_gone").unwrap();
        AHEAD.lock().unwrap().insert(f.data.clone(), HOUR * 30);
        let host = project_host_with(&f, |o| {
            o.storage_cleanup_sweep = on.then_some(Duration::from_millis(40));
        })
        .await;
        // Whole worktrees no thread uses would go as well: only the output is the matter here.
        let _ = host.settings_store().update(|s| {
            s.storage_cleanup.worktree_on_delete = false;
        });
        let output = wt.join("target/debug/deps");
        if on {
            eventually_true("the schedule removes the output", || !output.exists()).await;
        } else {
            assert!(!super::start(&host), "no task is started");
            assert!(output.exists());
        }
        assert!(wt.join("Cargo.toml").exists());
        host.shutdown().await;
    }
}

/// Before and after with what Cargo itself builds: sizes, the source untouched, and a build that works
/// again from what is left.
#[tokio::test]
#[ignore = "measurement with a real cargo build (about a minute); run by hand with --ignored --nocapture"]
async fn measure_a_real_cargo_project() {
    let h = home().await;
    std::fs::remove_dir_all(h.wt.join("target")).unwrap();
    std::fs::write(
        h.wt.join("Cargo.toml"),
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[workspace]\n",
    )
    .unwrap();
    std::fs::write(h.wt.join(".gitignore"), "/target\n").unwrap();
    std::fs::create_dir_all(h.wt.join("src/bin")).unwrap();
    for n in 0..12 {
        let program = format!(
            "fn main() {{\n    let all: std::collections::BTreeMap<u32, String> = (0..{n}).map(|i| (i, format!(\"{{i:?}}\"))).collect();\n    println!(\"{{all:?}}\");\n}}\n"
        );
        std::fs::write(h.wt.join(format!("src/bin/p{n}.rs")), program).unwrap();
    }
    sh(&h.wt, &["add", "."]);
    sh(&h.wt, &["commit", "-q", "-m", "programs"]);
    h.finish_a_run().await;
    let cargo = |args: &[&str]| {
        let done = std::process::Command::new("cargo")
            .args(args)
            .current_dir(&h.wt)
            .env_remove("CARGO_TARGET_DIR")
            .output()
            .unwrap();
        assert!(
            done.status.success(),
            "{}",
            String::from_utf8_lossy(&done.stderr)
        );
        String::from_utf8_lossy(&done.stdout).into_owned()
    };
    cargo(&["build", "--quiet"]);
    cargo(&["build", "--quiet", "--release", "--bin", "p1"]);
    // A compiler cache may still be storing what was built.
    eventually_true("the build's helpers end", || {
        let open = goat2_host_core::diagnostics::reclaim::holders().unwrap();
        goat2_host_core::diagnostics::reclaim::holder_within(&open, &h.wt, &[]).is_none()
    })
    .await;
    let limits = crate::worktree::disk_usage::Limits::within(1_000_000, Duration::from_secs(60));
    let size = |what: &str| {
        let used = crate::worktree::disk_usage::measure(&h.wt, &limits, "test").unwrap();
        println!("{what}: {} bytes, {} entries", used.bytes, used.files);
        used.bytes
    };
    // Cargo wrote a lock file: what counts is that the cleanup changes nothing git sees.
    let state = || {
        (
            sh(&h.wt, &["rev-parse", "HEAD"]),
            sh(&h.wt, &["status", "--porcelain"]),
        )
    };
    let source = state();
    let before = size("before");
    h.later(25);
    let dry = h.run(true, false).await;
    assert_eq!(size("after the dry run"), before);
    let done = h.automatic().await;
    let after = size("after");
    println!(
        "dry run {} bytes, freed {} bytes",
        dry.bytes_freed, done.bytes_freed
    );
    assert_eq!(
        (done.removed, done.bytes_freed),
        (1, dry.bytes_freed),
        "{done:?}"
    );
    // The folders themselves hold a few blocks as well, which the report leaves out.
    assert!(before - after >= done.bytes_freed);
    assert!(before - after - done.bytes_freed < 4 * MIB as u64);
    assert_eq!(state(), source);
    assert!(h.wt.join("target/release/p1").exists());
    assert_eq!(
        cargo(&["run", "--quiet", "--bin", "p2"]).trim(),
        "{0: \"0\", 1: \"1\"}"
    );
    h.host.shutdown().await;
}
