//! Unused Simulator and emulator cleaner, driven with a scripted tool runner, a scripted AVD folder
//! view and a fixed clock. No test runs a real device tool or reads a real device folder.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;

use serde_json::json;

use super::super::test_support::FakeDeviceHost;
use super::*;

/// 2027-01-31T12:00:00Z.
const NOW_SECS: u64 = 1_801_396_800;
const DAY: u64 = SECS_PER_DAY;

const SIM_OLD: &str = "11111111-1111-4111-8111-111111111111";
const SIM_OLD_2: &str = "22222222-2222-4222-8222-222222222222";
const SIM_RECENT: &str = "33333333-3333-4333-8333-333333333333";
const SIM_SHARED: &str = "44444444-4444-4444-8444-444444444444";
const SIM_BOOTED: &str = "55555555-5555-4555-8555-555555555555";
const SIM_NO_TIME: &str = "66666666-6666-4666-8666-666666666666";
const SIM_BAD_TIME: &str = "77777777-7777-4777-8777-777777777777";
const SIM_AT_THRESHOLD: &str = "88888888-8888-4888-8888-888888888888";
const SIM_JUST_UNDER: &str = "99999999-9999-4999-8999-999999999999";

const OLD: &str = "2026-10-01T08:30:00.123Z";
const RECENT: &str = "2027-01-20T09:00:00Z";
/// Exactly 30 days before NOW, written with a +09:00 offset.
const AT_THRESHOLD: &str = "2027-01-01T21:00:00+09:00";
const JUST_UNDER: &str = "2027-01-01T12:00:01Z";

const SIMCTL_LIST: &str = "simctl list devices --json";
const AVD_LIST: &str = "avdmanager list avd";
const ADB_DEVICES: &str = "adb devices";

fn now() -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(NOW_SECS)
}

fn days_ago(days: u64) -> SystemTime {
    now() - Duration::from_secs(days * DAY)
}

fn ok(stdout: &str) -> Result<ToolOutput, String> {
    Ok(ToolOutput {
        success: true,
        stdout: stdout.to_owned(),
        stderr: String::new(),
    })
}

fn refused(stderr: &str) -> Result<ToolOutput, String> {
    Ok(ToolOutput {
        success: false,
        stdout: String::new(),
        stderr: stderr.to_owned(),
    })
}

fn tool_name(tool: CleanupTool) -> &'static str {
    match tool {
        CleanupTool::Simctl => "simctl",
        CleanupTool::Adb => "adb",
        CleanupTool::AvdManager => "avdmanager",
    }
}

/// Replies per command line, consumed in order; the last reply repeats. Unknown commands fail.
#[derive(Default)]
struct FakeRunner {
    replies: Mutex<HashMap<String, Vec<Result<ToolOutput, String>>>>,
    calls: Mutex<Vec<String>>,
}

impl FakeRunner {
    fn reply(self, command: &str, replies: Vec<Result<ToolOutput, String>>) -> Self {
        self.replies
            .lock()
            .unwrap()
            .insert(command.to_owned(), replies);
        self
    }

    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }

    fn deletes(&self) -> Vec<String> {
        self.calls()
            .into_iter()
            .filter(|c| c.contains(" delete "))
            .collect()
    }
}

#[async_trait::async_trait]
impl CleanupToolRunner for FakeRunner {
    async fn run(&self, tool: CleanupTool, args: &[&str]) -> Result<ToolOutput, String> {
        let command = format!("{} {}", tool_name(tool), args.join(" "));
        self.calls.lock().unwrap().push(command.clone());
        let mut replies = self.replies.lock().unwrap();
        match replies.get_mut(&command) {
            Some(queue) if queue.len() > 1 => queue.remove(0),
            Some(queue) => queue
                .first()
                .cloned()
                .unwrap_or_else(|| Err("no reply".to_owned())),
            None => Err(format!("unexpected command: {command}")),
        }
    }
}

/// Snapshots per folder, consumed in order; the last repeats. Unknown folders fail.
#[derive(Default)]
struct FakeFolders {
    snapshots: Mutex<HashMap<PathBuf, Vec<Result<AvdFolderSnapshot, String>>>>,
    reads: Mutex<Vec<PathBuf>>,
}

impl FakeFolders {
    fn folder(self, avd: &str, snapshots: Vec<Result<AvdFolderSnapshot, String>>) -> Self {
        self.snapshots
            .lock()
            .unwrap()
            .insert(avd_folder(avd), snapshots);
        self
    }

    fn reads(&self) -> usize {
        self.reads.lock().unwrap().len()
    }
}

impl AvdFolderView for FakeFolders {
    fn inspect(&self, folder: &Path) -> Result<AvdFolderSnapshot, String> {
        self.reads.lock().unwrap().push(folder.to_path_buf());
        let mut snapshots = self.snapshots.lock().unwrap();
        match snapshots.get_mut(folder) {
            Some(queue) if queue.len() > 1 => queue.remove(0),
            Some(queue) => queue
                .first()
                .cloned()
                .unwrap_or_else(|| Err("no snapshot".to_owned())),
            None => Err("unknown folder".to_owned()),
        }
    }
}

fn avd_folder(name: &str) -> PathBuf {
    let root = if cfg!(windows) {
        "C:\\avd-home"
    } else {
        "/avd-home"
    };
    PathBuf::from(root).join(format!("{name}.avd"))
}

fn idle_since(days: u64) -> Result<AvdFolderSnapshot, String> {
    Ok(AvdFolderSnapshot {
        newest_modified: Some(days_ago(days)),
        lock_entries: Vec::new(),
    })
}

fn locked(days: u64) -> Result<AvdFolderSnapshot, String> {
    Ok(AvdFolderSnapshot {
        newest_modified: Some(days_ago(days)),
        lock_entries: vec!["hardware-qemu.ini.lock".to_owned()],
    })
}

fn sim(udid: &str, name: &str, state: &str, last_booted: Option<&str>) -> serde_json::Value {
    let mut row = json!({ "udid": udid, "name": name, "state": state, "isAvailable": true });
    if let Some(at) = last_booted {
        row["lastBootedAt"] = json!(at);
    }
    row
}

fn sim_list(rows: Vec<serde_json::Value>) -> String {
    let (first, second) = rows.split_at(rows.len() / 2);
    json!({ "devices": { "runtime-a": first, "runtime-b": second } }).to_string()
}

fn avd_list(names: &[&str]) -> String {
    let mut out = String::from("Available Android Virtual Devices:\n");
    for (i, name) in names.iter().enumerate() {
        if i > 0 {
            out.push_str("---------\n");
        }
        out.push_str(&format!(
            "    Name: {name}\n  Device: phone (Generic)\n    Path: {}\n  Target: Default Android System Image\n          Based on: Android 15.0 Tag/ABI: default/arm64-v8a\n",
            avd_folder(name).display()
        ));
    }
    out
}

fn no_android() -> FakeRunner {
    FakeRunner::default()
        .reply(AVD_LIST, vec![ok(&avd_list(&[]))])
        .reply(ADB_DEVICES, vec![ok("List of devices attached\n\n")])
}

fn no_simulators(runner: FakeRunner) -> FakeRunner {
    runner.reply(SIMCTL_LIST, vec![ok(&sim_list(Vec::new()))])
}

fn cleaner(runner: &Arc<FakeRunner>, folders: &Arc<FakeFolders>) -> UnusedDeviceCleaner {
    UnusedDeviceCleaner::new(runner.clone(), folders.clone(), Arc::new(now))
}

fn entry<'a>(
    report: &'a UnusedDeviceCleanupReport,
    platform: CleanupPlatform,
    id: &str,
) -> &'a DeviceCleanupEntry {
    report
        .entry(platform, id)
        .unwrap_or_else(|| panic!("no report entry for {id}: {report:#?}"))
}

fn sim_reason(report: &UnusedDeviceCleanupReport, id: &str) -> (CleanupAction, CleanupReason) {
    let e = entry(report, CleanupPlatform::IosSimulator, id);
    (e.action, e.reason.clone())
}

fn avd_reason(report: &UnusedDeviceCleanupReport, id: &str) -> (CleanupAction, CleanupReason) {
    let e = entry(report, CleanupPlatform::AndroidEmulator, id);
    (e.action, e.reason.clone())
}

fn mixed_simulators() -> String {
    sim_list(vec![
        sim(SIM_OLD, "Old Phone", "Shutdown", Some(OLD)),
        sim(SIM_RECENT, "Recent Phone", "Shutdown", Some(RECENT)),
        sim(SIM_SHARED, "GOAT Dev iPhone", "Shutdown", Some(OLD)),
        sim(SIM_BOOTED, "Booted Phone", "Booted", Some(OLD)),
        sim(SIM_NO_TIME, "Never Booted", "Shutdown", None),
        sim(SIM_BAD_TIME, "Odd Time", "Shutdown", Some("last tuesday")),
        sim("booted", "Bulk Selector", "Shutdown", Some(OLD)),
    ])
}

#[tokio::test]
async fn opt_in_off_is_the_default_and_runs_no_tool() {
    let request = UnusedDeviceCleanupRequest::default();
    assert!(!request.enabled);
    assert!(request.dry_run);
    let runner = Arc::new(FakeRunner::default());
    let folders = Arc::new(FakeFolders::default());
    let report = cleaner(&runner, &folders).run(request).await;
    assert!(!report.enabled);
    assert!(report.platforms.is_empty() && report.devices.is_empty());
    assert!(runner.calls().is_empty());
    assert_eq!(folders.reads(), 0);
}

#[tokio::test]
async fn enabled_run_defaults_to_a_dry_run_that_deletes_nothing() {
    let runner = Arc::new(
        FakeRunner::default()
            .reply(SIMCTL_LIST, vec![ok(&mixed_simulators())])
            .reply(AVD_LIST, vec![ok(&avd_list(&["old_avd"]))])
            .reply(ADB_DEVICES, vec![ok("List of devices attached\n\n")]),
    );
    let folders = Arc::new(FakeFolders::default().folder("old_avd", vec![idle_since(45)]));
    let request = UnusedDeviceCleanupRequest {
        enabled: true,
        ..Default::default()
    };
    assert_eq!(request, UnusedDeviceCleanupRequest::preview());
    let report = cleaner(&runner, &folders).run(request).await;

    assert!(report.enabled && report.dry_run);
    assert_eq!(report.threshold, Duration::from_secs(30 * DAY));
    assert_eq!(
        report.ids_with(CleanupAction::WouldRemove),
        vec![SIM_OLD, "old_avd"]
    );
    assert_eq!(
        sim_reason(&report, SIM_OLD),
        (
            CleanupAction::WouldRemove,
            CleanupReason::UnusedFor { days: 122 }
        )
    );
    assert_eq!(
        avd_reason(&report, "old_avd"),
        (
            CleanupAction::WouldRemove,
            CleanupReason::UnusedFor { days: 45 }
        )
    );
    assert_eq!(runner.deletes(), Vec::<String>::new());
    assert_eq!(
        runner.calls(),
        vec![SIMCTL_LIST, AVD_LIST, ADB_DEVICES],
        "a dry run lists each platform once and re-checks nothing"
    );
}

#[tokio::test]
async fn simulators_keep_protected_booted_recent_and_unknown_age_devices() {
    let runner = Arc::new(
        no_android()
            .reply(SIMCTL_LIST, vec![ok(&mixed_simulators())])
            .reply(&format!("simctl delete {SIM_OLD}"), vec![ok("")]),
    );
    let folders = Arc::new(FakeFolders::default());
    let report = cleaner(&runner, &folders)
        .run(UnusedDeviceCleanupRequest::delete_unused())
        .await;

    assert_eq!(
        sim_reason(&report, SIM_SHARED),
        (CleanupAction::Kept, CleanupReason::ProtectedName)
    );
    assert_eq!(
        sim_reason(&report, SIM_BOOTED),
        (
            CleanupAction::Kept,
            CleanupReason::NotShutDown {
                state: "Booted".to_owned()
            }
        )
    );
    assert_eq!(
        sim_reason(&report, SIM_RECENT),
        (
            CleanupAction::Kept,
            CleanupReason::RecentlyUsed { days: 11 }
        )
    );
    assert_eq!(
        sim_reason(&report, SIM_NO_TIME),
        (CleanupAction::Kept, CleanupReason::UnknownLastUse)
    );
    assert_eq!(
        sim_reason(&report, SIM_BAD_TIME),
        (CleanupAction::Kept, CleanupReason::UnknownLastUse)
    );
    assert_eq!(
        sim_reason(&report, "booted"),
        (CleanupAction::Kept, CleanupReason::InvalidIdentifier)
    );
    assert_eq!(
        sim_reason(&report, SIM_OLD),
        (
            CleanupAction::Removed,
            CleanupReason::UnusedFor { days: 122 }
        )
    );
    assert_eq!(runner.deletes(), vec![format!("simctl delete {SIM_OLD}")]);
}

#[tokio::test]
async fn simulator_threshold_is_inclusive_at_exactly_thirty_days() {
    let list = sim_list(vec![
        sim(
            SIM_AT_THRESHOLD,
            "At Threshold",
            "Shutdown",
            Some(AT_THRESHOLD),
        ),
        sim(SIM_JUST_UNDER, "Just Under", "Shutdown", Some(JUST_UNDER)),
    ]);
    let runner = Arc::new(no_android().reply(SIMCTL_LIST, vec![ok(&list)]));
    let folders = Arc::new(FakeFolders::default());
    let report = cleaner(&runner, &folders)
        .run(UnusedDeviceCleanupRequest::preview())
        .await;
    assert_eq!(
        sim_reason(&report, SIM_AT_THRESHOLD),
        (
            CleanupAction::WouldRemove,
            CleanupReason::UnusedFor { days: 30 }
        )
    );
    assert_eq!(
        entry(&report, CleanupPlatform::IosSimulator, SIM_AT_THRESHOLD).last_used,
        Some(days_ago(30))
    );
    assert_eq!(
        sim_reason(&report, SIM_JUST_UNDER),
        (
            CleanupAction::Kept,
            CleanupReason::RecentlyUsed { days: 29 }
        )
    );
}

#[tokio::test]
async fn simulator_changed_at_the_final_check_is_skipped() {
    let before = sim_list(vec![
        sim(SIM_OLD, "Old Phone", "Shutdown", Some(OLD)),
        sim(SIM_OLD_2, "Old Tablet", "Shutdown", Some(OLD)),
    ]);
    let booted = sim_list(vec![
        sim(SIM_OLD, "Old Phone", "Booted", Some(OLD)),
        sim(SIM_OLD_2, "Old Tablet", "Shutdown", Some(OLD)),
    ]);
    let runner = Arc::new(
        no_android()
            .reply(SIMCTL_LIST, vec![ok(&before), ok(&booted), ok(&before)])
            .reply(&format!("simctl delete {SIM_OLD_2}"), vec![ok("")]),
    );
    let folders = Arc::new(FakeFolders::default());
    let report = cleaner(&runner, &folders)
        .run(UnusedDeviceCleanupRequest::delete_unused())
        .await;
    assert_eq!(
        sim_reason(&report, SIM_OLD),
        (
            CleanupAction::Skipped,
            CleanupReason::ChangedBeforeDelete {
                detail: "state is now Booted".to_owned()
            }
        )
    );
    assert_eq!(sim_reason(&report, SIM_OLD_2).0, CleanupAction::Removed);
    assert_eq!(runner.deletes(), vec![format!("simctl delete {SIM_OLD_2}")]);
}

#[tokio::test]
async fn simulator_refused_delete_is_reported_once_and_the_run_continues() {
    let list = sim_list(vec![
        sim(SIM_OLD, "Old Phone", "Shutdown", Some(OLD)),
        sim(SIM_OLD_2, "Old Tablet", "Shutdown", Some(OLD)),
    ]);
    let runner = Arc::new(
        no_android()
            .reply(SIMCTL_LIST, vec![ok(&list)])
            .reply(
                &format!("simctl delete {SIM_OLD}"),
                vec![refused(
                    "Unable to delete a device in the current state: Booted",
                )],
            )
            .reply(&format!("simctl delete {SIM_OLD_2}"), vec![ok("")]),
    );
    let folders = Arc::new(FakeFolders::default());
    let report = cleaner(&runner, &folders)
        .run(UnusedDeviceCleanupRequest::delete_unused())
        .await;
    assert_eq!(
        sim_reason(&report, SIM_OLD),
        (
            CleanupAction::Failed,
            CleanupReason::DeleteFailed {
                detail: "Unable to delete a device in the current state: Booted".to_owned()
            }
        )
    );
    assert_eq!(sim_reason(&report, SIM_OLD_2).0, CleanupAction::Removed);
    assert_eq!(
        runner.deletes(),
        vec![
            format!("simctl delete {SIM_OLD}"),
            format!("simctl delete {SIM_OLD_2}")
        ],
        "a refused delete is not retried"
    );
}

#[tokio::test]
async fn failed_or_partial_simulator_discovery_deletes_nothing_there() {
    let duplicate = sim_list(vec![
        sim(SIM_OLD, "Old Phone", "Shutdown", Some(OLD)),
        sim(SIM_OLD, "Old Phone Again", "Shutdown", Some(OLD)),
    ]);
    let no_udid =
        json!({ "devices": { "runtime-a": [ { "name": "x", "state": "Shutdown" } ] } }).to_string();
    for reply in [
        Err("xcrun: not found".to_owned()),
        refused("CoreSimulator is busy"),
        ok("{\"devices\": "),
        ok(&duplicate),
        ok(&no_udid),
    ] {
        let runner = Arc::new(no_android().reply(SIMCTL_LIST, vec![reply.clone()]));
        let folders = Arc::new(FakeFolders::default());
        let report = cleaner(&runner, &folders)
            .run(UnusedDeviceCleanupRequest::delete_unused())
            .await;
        let platform = report.platform(CleanupPlatform::IosSimulator).unwrap();
        assert!(
            matches!(
                platform.skipped,
                Some(PlatformSkipReason::DiscoveryFailed { .. })
            ),
            "{reply:?} -> {platform:?}"
        );
        assert!(runner.deletes().is_empty(), "{reply:?}");
        assert!(
            report
                .devices
                .iter()
                .all(|d| d.platform != CleanupPlatform::IosSimulator)
        );
        assert_eq!(
            report
                .platform(CleanupPlatform::AndroidEmulator)
                .unwrap()
                .skipped,
            None,
            "a Simulator failure does not stop the Android scan"
        );
    }
}

#[tokio::test]
async fn simulator_recheck_failure_stops_deletion_on_that_platform() {
    let list = sim_list(vec![
        sim(SIM_OLD, "Old Phone", "Shutdown", Some(OLD)),
        sim(SIM_OLD_2, "Old Tablet", "Shutdown", Some(OLD)),
    ]);
    let runner = Arc::new(no_android().reply(
        SIMCTL_LIST,
        vec![ok(&list), refused("service unavailable"), ok(&list)],
    ));
    let folders = Arc::new(FakeFolders::default());
    let report = cleaner(&runner, &folders)
        .run(UnusedDeviceCleanupRequest::delete_unused())
        .await;
    for id in [SIM_OLD, SIM_OLD_2] {
        assert!(
            matches!(
                sim_reason(&report, id),
                (CleanupAction::Skipped, CleanupReason::RecheckFailed { .. })
            ),
            "{id}: {report:#?}"
        );
    }
    assert!(runner.deletes().is_empty());
    assert_eq!(
        runner
            .calls()
            .iter()
            .filter(|c| c.as_str() == SIMCTL_LIST)
            .count(),
        2,
        "after a failed re-check the platform is not listed again"
    );
}

fn android_runner(avds: &[&str], adb_devices: &str) -> FakeRunner {
    no_simulators(FakeRunner::default())
        .reply(AVD_LIST, vec![ok(&avd_list(avds))])
        .reply(ADB_DEVICES, vec![ok(adb_devices)])
}

#[tokio::test]
async fn emulators_keep_shared_running_locked_recent_unknown_and_unreadable_avds() {
    let avds = [
        "goat-dev",
        "running_avd",
        "locked_avd",
        "recent_avd",
        "empty_avd",
        "unreadable_avd",
        "old_avd",
    ];
    let runner = Arc::new(
        android_runner(
            &avds,
            "List of devices attached\nemulator-5554\tdevice product:sdk model:sdk device:emu64a transport_id:1\n\n",
        )
        .reply("adb -s emulator-5554 emu avd name", vec![ok("running_avd\nOK\n")])
        .reply("avdmanager delete avd -n old_avd", vec![ok("AVD 'old_avd' deleted.\n")]),
    );
    let folders = Arc::new(
        FakeFolders::default()
            .folder("goat-dev", vec![idle_since(90)])
            .folder("running_avd", vec![idle_since(90)])
            .folder("locked_avd", vec![locked(90)])
            .folder("recent_avd", vec![idle_since(3)])
            .folder("empty_avd", vec![Ok(AvdFolderSnapshot::default())])
            .folder("unreadable_avd", vec![Err("permission denied".to_owned())])
            .folder("old_avd", vec![idle_since(31)]),
    );
    let report = cleaner(&runner, &folders)
        .run(UnusedDeviceCleanupRequest::delete_unused())
        .await;

    assert_eq!(
        avd_reason(&report, "goat-dev"),
        (CleanupAction::Kept, CleanupReason::ProtectedName)
    );
    assert_eq!(
        avd_reason(&report, "running_avd"),
        (
            CleanupAction::Kept,
            CleanupReason::RunningEmulator {
                serial: "emulator-5554".to_owned()
            }
        )
    );
    assert_eq!(
        avd_reason(&report, "locked_avd"),
        (
            CleanupAction::Kept,
            CleanupReason::LockFilePresent {
                entries: vec!["hardware-qemu.ini.lock".to_owned()]
            }
        )
    );
    assert_eq!(
        avd_reason(&report, "recent_avd"),
        (CleanupAction::Kept, CleanupReason::RecentlyUsed { days: 3 })
    );
    assert_eq!(
        avd_reason(&report, "empty_avd"),
        (CleanupAction::Kept, CleanupReason::UnknownLastUse)
    );
    assert_eq!(
        avd_reason(&report, "unreadable_avd"),
        (
            CleanupAction::Kept,
            CleanupReason::FolderUnreadable {
                detail: "permission denied".to_owned()
            }
        )
    );
    assert_eq!(
        avd_reason(&report, "old_avd"),
        (
            CleanupAction::Removed,
            CleanupReason::UnusedFor { days: 31 }
        )
    );
    assert_eq!(runner.deletes(), vec!["avdmanager delete avd -n old_avd"]);
}

#[tokio::test]
async fn emulator_threshold_is_inclusive_at_exactly_thirty_days() {
    let runner = Arc::new(android_runner(
        &["at_threshold", "just_under"],
        "List of devices attached\n\n",
    ));
    let folders = Arc::new(
        FakeFolders::default()
            .folder("at_threshold", vec![idle_since(30)])
            .folder(
                "just_under",
                vec![Ok(AvdFolderSnapshot {
                    newest_modified: Some(days_ago(30) + Duration::from_secs(1)),
                    lock_entries: Vec::new(),
                })],
            ),
    );
    let report = cleaner(&runner, &folders)
        .run(UnusedDeviceCleanupRequest::preview())
        .await;
    assert_eq!(
        avd_reason(&report, "at_threshold"),
        (
            CleanupAction::WouldRemove,
            CleanupReason::UnusedFor { days: 30 }
        )
    );
    assert_eq!(
        avd_reason(&report, "just_under"),
        (
            CleanupAction::Kept,
            CleanupReason::RecentlyUsed { days: 29 }
        )
    );
}

#[tokio::test]
async fn unresolvable_running_emulator_skips_all_of_android() {
    for name_reply in [
        refused("error: device offline"),
        ok("KO: unknown command\n"),
        ok("OK\n"),
        Err("adb timed out".to_owned()),
    ] {
        let runner = Arc::new(
            android_runner(
                &["old_avd"],
                "List of devices attached\nemulator-5556\toffline\n\n",
            )
            .reply(
                "adb -s emulator-5556 emu avd name",
                vec![name_reply.clone()],
            ),
        );
        let folders = Arc::new(FakeFolders::default().folder("old_avd", vec![idle_since(90)]));
        let report = cleaner(&runner, &folders)
            .run(UnusedDeviceCleanupRequest::delete_unused())
            .await;
        let platform = report.platform(CleanupPlatform::AndroidEmulator).unwrap();
        assert!(
            matches!(
                &platform.skipped,
                Some(PlatformSkipReason::UnresolvedRunningEmulator { serial, .. })
                    if serial == "emulator-5556"
            ),
            "{name_reply:?} -> {platform:?}"
        );
        assert!(runner.deletes().is_empty(), "{name_reply:?}");
        assert!(
            report
                .entry(CleanupPlatform::AndroidEmulator, "old_avd")
                .is_none()
        );
        assert_eq!(folders.reads(), 0);
    }
}

#[tokio::test]
async fn failed_or_partial_android_discovery_deletes_nothing_there() {
    let no_path = "Available Android Virtual Devices:\n    Name: old_avd\n  Device: phone\n";
    let relative =
        "Available Android Virtual Devices:\n    Name: old_avd\n    Path: avd/old_avd.avd\n";
    let cases: Vec<(&str, Result<ToolOutput, String>)> = vec![
        (
            AVD_LIST,
            Err("the Android SDK AVD tool was not found".to_owned()),
        ),
        (AVD_LIST, refused("JAVA_HOME is not set")),
        (AVD_LIST, ok(no_path)),
        (AVD_LIST, ok(relative)),
        (ADB_DEVICES, Err("adb: not found".to_owned())),
        (ADB_DEVICES, refused("cannot connect to daemon")),
    ];
    for (command, reply) in cases {
        let runner = Arc::new(
            android_runner(&["old_avd"], "List of devices attached\n\n")
                .reply(command, vec![reply.clone()]),
        );
        let folders = Arc::new(FakeFolders::default().folder("old_avd", vec![idle_since(90)]));
        let report = cleaner(&runner, &folders)
            .run(UnusedDeviceCleanupRequest::delete_unused())
            .await;
        let platform = report.platform(CleanupPlatform::AndroidEmulator).unwrap();
        assert!(
            matches!(
                platform.skipped,
                Some(PlatformSkipReason::DiscoveryFailed { .. })
            ),
            "{command} {reply:?} -> {platform:?}"
        );
        assert!(runner.deletes().is_empty(), "{command} {reply:?}");
        assert_eq!(
            report
                .platform(CleanupPlatform::IosSimulator)
                .unwrap()
                .skipped,
            None
        );
    }
}

#[tokio::test]
async fn avd_that_changed_at_the_final_check_is_skipped() {
    let idle = "List of devices attached\n\n";
    let runner = Arc::new(
        no_simulators(FakeRunner::default())
            .reply(
                AVD_LIST,
                vec![ok(&avd_list(&[
                    "lock_later",
                    "boot_later",
                    "newer_files",
                    "steady",
                ]))],
            )
            .reply(
                ADB_DEVICES,
                vec![
                    ok(idle),
                    ok(idle),
                    ok("List of devices attached\nemulator-5554\tdevice\n\n"),
                    ok(idle),
                    ok(idle),
                ],
            )
            .reply(
                "adb -s emulator-5554 emu avd name",
                vec![ok("boot_later\nOK\n")],
            )
            .reply("avdmanager delete avd -n steady", vec![ok("")]),
    );
    let folders = Arc::new(
        FakeFolders::default()
            .folder("lock_later", vec![idle_since(60), locked(60)])
            .folder("boot_later", vec![idle_since(60)])
            .folder("newer_files", vec![idle_since(60), idle_since(40)])
            .folder("steady", vec![idle_since(60)]),
    );
    let report = cleaner(&runner, &folders)
        .run(UnusedDeviceCleanupRequest::delete_unused())
        .await;
    for name in ["lock_later", "boot_later", "newer_files"] {
        assert!(
            matches!(
                avd_reason(&report, name),
                (
                    CleanupAction::Skipped,
                    CleanupReason::ChangedBeforeDelete { .. }
                )
            ),
            "{name}: {report:#?}"
        );
    }
    assert_eq!(avd_reason(&report, "steady").0, CleanupAction::Removed);
    assert_eq!(runner.deletes(), vec!["avdmanager delete avd -n steady"]);
}

#[tokio::test]
async fn avd_delete_failure_is_reported_once() {
    let runner = Arc::new(
        android_runner(&["old_avd"], "List of devices attached\n\n").reply(
            "avdmanager delete avd -n old_avd",
            vec![refused("Error: An error occurred while deleting the AVD.")],
        ),
    );
    let folders = Arc::new(FakeFolders::default().folder("old_avd", vec![idle_since(90)]));
    let report = cleaner(&runner, &folders)
        .run(UnusedDeviceCleanupRequest::delete_unused())
        .await;
    assert_eq!(
        avd_reason(&report, "old_avd"),
        (
            CleanupAction::Failed,
            CleanupReason::DeleteFailed {
                detail: "Error: An error occurred while deleting the AVD.".to_owned()
            }
        )
    );
    assert_eq!(runner.deletes().len(), 1);
}

#[test]
fn avd_list_marks_rows_the_tool_could_not_load() {
    let text = format!(
        "{}\nThe following Android Virtual Devices could not be loaded:\n    Name: broken_avd\n    Path: {}\n   Error: missing system image\n",
        avd_list(&["good_avd"]),
        avd_folder("broken_avd").display()
    );
    let rows = parse_avd_list(&text).unwrap();
    assert_eq!(
        rows,
        vec![
            AvdRow {
                name: "good_avd".to_owned(),
                folder: avd_folder("good_avd"),
                loadable: true
            },
            AvdRow {
                name: "broken_avd".to_owned(),
                folder: avd_folder("broken_avd"),
                loadable: false
            },
        ]
    );
    assert!(parse_avd_list(&format!("{}{}", avd_list(&["a"]), avd_list(&["a"]))).is_err());
}

#[test]
fn rfc3339_parser_accepts_offsets_and_fractions_and_rejects_the_rest() {
    let at = |secs: i64| {
        if secs >= 0 {
            UNIX_EPOCH + Duration::from_secs(secs.unsigned_abs())
        } else {
            UNIX_EPOCH - Duration::from_secs(secs.unsigned_abs())
        }
    };
    assert_eq!(parse_rfc3339("1970-01-01T00:00:00Z"), Some(at(0)));
    assert_eq!(parse_rfc3339("2000-03-01T00:00:00Z"), Some(at(951_868_800)));
    assert_eq!(
        parse_rfc3339("2024-02-29T23:59:59+09:00"),
        Some(at(1_709_218_799))
    );
    assert_eq!(
        parse_rfc3339("1969-12-31T23:59:59.999z"),
        Some(at(-1) + Duration::from_millis(999))
    );
    assert_eq!(parse_rfc3339("2027-01-31T12:00:00Z"), Some(now()));
    assert_eq!(parse_rfc3339(AT_THRESHOLD), Some(days_ago(30)));
    assert_eq!(
        parse_rfc3339("2026-10-01T08:30:00.123456Z"),
        Some(at(1_790_843_400) + Duration::from_micros(123_456))
    );
    for bad in [
        "",
        "last tuesday",
        "2026-10-01",
        "2026-10-01T08:30:00",
        "2026-10-01T08:30:00+0900",
        "2026-02-29T00:00:00Z",
        "2026-13-01T00:00:00Z",
        "2026-10-01T24:00:00Z",
        "2026-10-01T08:30:00.Z",
        "2026-10-01T08:30:00Z trailing",
        "+2026-10-01T08:30:00Z",
    ] {
        assert_eq!(parse_rfc3339(bad), None, "{bad}");
    }
}

#[test]
fn protected_names_cover_the_shared_devices() {
    for name in ["GOAT Dev iPhone", "GOAT Dev iPad", "goat-dev"] {
        assert!(is_protected_device_name(name), "{name}");
    }
    for name in ["My iPhone", "goat-dev-2", "Pixel_API_35"] {
        assert!(!is_protected_device_name(name), "{name}");
    }
}

#[test]
fn folder_inspection_finds_lock_entries_and_the_newest_file() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("sample.avd");
    std::fs::create_dir_all(root.join("snapshots/default_boot")).unwrap();
    let set = |rel: &str, days: u64| {
        let path = root.join(rel);
        std::fs::write(&path, b"x").unwrap();
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(days_ago(days))
            .unwrap();
    };
    set("config.ini", 90);
    set("userdata-qemu.img", 60);
    set("snapshots/default_boot/ram.bin", 45);
    let snapshot = inspect_avd_folder(&root).unwrap();
    assert_eq!(snapshot.newest_modified, Some(days_ago(45)));
    assert!(snapshot.lock_entries.is_empty());

    set("multiinstance.lock", 90);
    std::fs::create_dir(root.join("hardware-qemu.ini.lock")).unwrap();
    let snapshot = inspect_avd_folder(&root).unwrap();
    assert_eq!(
        snapshot.lock_entries,
        vec!["hardware-qemu.ini.lock", "multiinstance.lock"]
    );

    let empty = dir.path().join("empty.avd");
    std::fs::create_dir(&empty).unwrap();
    assert_eq!(
        inspect_avd_folder(&empty).unwrap(),
        AvdFolderSnapshot::default()
    );
    assert!(inspect_avd_folder(&dir.path().join("missing.avd")).is_err());
}

#[tokio::test]
async fn device_service_runs_the_injected_cleaner_and_never_real_tools_by_default() {
    let tmp = tempfile::tempdir().unwrap();
    let svc = DeviceService::with_host(
        tmp.path().to_path_buf(),
        "tok".to_owned(),
        FakeDeviceHost::new(Vec::new()),
    );

    // Unit-test default: every tool is refused, so both platforms are skipped and nothing runs.
    let report = svc
        .clean_unused_devices(UnusedDeviceCleanupRequest::delete_unused())
        .await;
    assert_eq!(report.platforms.len(), 2);
    assert!(report.platforms.iter().all(|p| p.skipped.is_some()));
    assert!(report.devices.is_empty());

    let runner = Arc::new(no_android().reply(SIMCTL_LIST, vec![ok(&mixed_simulators())]));
    let folders = Arc::new(FakeFolders::default());
    svc.set_unused_device_cleaner_for_test(cleaner(&runner, &folders));

    let off = svc
        .clean_unused_devices(UnusedDeviceCleanupRequest::default())
        .await;
    assert!(!off.enabled && off.devices.is_empty());
    assert!(runner.calls().is_empty());

    let preview = svc
        .clean_unused_devices(UnusedDeviceCleanupRequest::preview())
        .await;
    assert_eq!(preview.ids_with(CleanupAction::WouldRemove), vec![SIM_OLD]);
    assert!(runner.deletes().is_empty());
}

// ---- Strict adb listing for the cleaner (review P1) ----

/// Every adb listing here fails to prove which emulators run; Android must be skipped whole.
const UNPROVEN_ADB_LISTINGS: [(&str, &str); 12] = [
    // adb ends a complete listing with a blank line; output cut before it proves nothing.
    ("header without a newline", "List of devices attached"),
    ("header line only", "List of devices attached\n"),
    (
        "cut after a full device line",
        "List of devices attached\nemulator-5554\tdevice\n",
    ),
    (
        "truncated line",
        "List of devices attached\nemulator-5554\n",
    ),
    ("missing header", "emulator-5554\tdevice\n"),
    ("empty output", ""),
    (
        "unknown state",
        "List of devices attached\nemulator-5554\tzombie\n",
    ),
    (
        "adb unknown state",
        "List of devices attached\nemulator-5554\tunknown\n",
    ),
    (
        "garbage line",
        "List of devices attached\n%%% not a device line %%%\n",
    ),
    (
        "garbage field",
        "List of devices attached\nemulator-5554\tdevice\tbogus\n",
    ),
    (
        "text before header",
        "adb server version (41) doesn't match this client\nList of devices attached\n\n",
    ),
    (
        "second header",
        "List of devices attached\n\nList of devices attached\nemulator-5554\n",
    ),
];

#[tokio::test]
async fn unproven_adb_listing_skips_all_of_android() {
    for (case, listing) in UNPROVEN_ADB_LISTINGS {
        let runner = Arc::new(android_runner(&["old_avd"], listing));
        let folders = Arc::new(FakeFolders::default().folder("old_avd", vec![idle_since(90)]));
        let report = cleaner(&runner, &folders)
            .run(UnusedDeviceCleanupRequest::delete_unused())
            .await;
        let platform = report.platform(CleanupPlatform::AndroidEmulator).unwrap();
        assert!(
            matches!(
                &platform.skipped,
                Some(PlatformSkipReason::DiscoveryFailed { step, .. })
                    if *step == "listing running emulators"
            ),
            "{case} -> {platform:?}"
        );
        assert!(runner.deletes().is_empty(), "{case}");
        assert!(
            report
                .entry(CleanupPlatform::AndroidEmulator, "old_avd")
                .is_none(),
            "{case}"
        );
        assert_eq!(folders.reads(), 0, "{case}");
    }
}

#[tokio::test]
async fn unproven_adb_listing_at_the_final_check_stops_android_deletes() {
    for (case, listing) in UNPROVEN_ADB_LISTINGS {
        let runner = Arc::new(
            android_runner(&["old_avd"], "List of devices attached\n\n").reply(
                ADB_DEVICES,
                vec![ok("List of devices attached\n\n"), ok(listing)],
            ),
        );
        let folders = Arc::new(FakeFolders::default().folder("old_avd", vec![idle_since(90)]));
        let report = cleaner(&runner, &folders)
            .run(UnusedDeviceCleanupRequest::delete_unused())
            .await;
        let (action, reason) = avd_reason(&report, "old_avd");
        assert_eq!(action, CleanupAction::Skipped, "{case}");
        assert!(
            matches!(reason, CleanupReason::RecheckFailed { .. }),
            "{case} -> {reason:?}"
        );
        assert!(runner.deletes().is_empty(), "{case}");
    }
}

#[tokio::test]
async fn valid_adb_listings_still_resolve_running_emulators() {
    for listing in [
        "List of devices attached\nemulator-5554\tdevice\n\n",
        "* daemon not running; starting now at tcp:5037\n* daemon started successfully\nList of devices attached\nemulator-5554\tdevice\n\n",
        "List of devices attached\r\nemulator-5554\tdevice\r\nR5CT0000000\tunauthorized\r\n\r\n",
        "List of devices attached\nemulator-5554          device product:sdk model:sdk device:emu64a transport_id:1\n\n",
        "List of devices attached\nemulator-5554\tdevice\nR5CT0000000\tno permissions (missing udev rules?); see [http://developer.android.com/tools/device.html]\n\n",
    ] {
        let runner = Arc::new(
            android_runner(&["running_avd", "old_avd"], listing)
                .reply(
                    "adb -s emulator-5554 emu avd name",
                    vec![ok("running_avd\nOK\n")],
                )
                .reply(
                    "avdmanager delete avd -n old_avd",
                    vec![ok("AVD 'old_avd' deleted.\n")],
                ),
        );
        let folders = Arc::new(
            FakeFolders::default()
                .folder("running_avd", vec![idle_since(90)])
                .folder("old_avd", vec![idle_since(90)]),
        );
        let report = cleaner(&runner, &folders)
            .run(UnusedDeviceCleanupRequest::delete_unused())
            .await;
        assert_eq!(
            report
                .platform(CleanupPlatform::AndroidEmulator)
                .unwrap()
                .skipped,
            None,
            "{listing:?}"
        );
        assert_eq!(
            avd_reason(&report, "running_avd"),
            (
                CleanupAction::Kept,
                CleanupReason::RunningEmulator {
                    serial: "emulator-5554".to_owned()
                }
            ),
            "{listing:?}"
        );
        assert_eq!(
            runner.deletes(),
            vec!["avdmanager delete avd -n old_avd"],
            "{listing:?}"
        );
    }
}

// ---- Sub-second last boot times (review P1) ----

async fn simulator_preview_at(
    clock: SystemTime,
    last_booted: &str,
) -> (CleanupAction, CleanupReason) {
    let list = sim_list(vec![sim(SIM_OLD, "Phone", "Shutdown", Some(last_booted))]);
    let runner = Arc::new(no_android().reply(SIMCTL_LIST, vec![ok(&list)]));
    let folders = Arc::new(FakeFolders::default());
    let report = UnusedDeviceCleaner::new(runner, folders, Arc::new(move || clock))
        .run(UnusedDeviceCleanupRequest::preview())
        .await;
    sim_reason(&report, SIM_OLD)
}

#[tokio::test]
async fn simulator_threshold_compares_fractions_of_a_second_exactly() {
    let kept = (
        CleanupAction::Kept,
        CleanupReason::RecentlyUsed { days: 29 },
    );
    let eligible = (
        CleanupAction::WouldRemove,
        CleanupReason::UnusedFor { days: 30 },
    );
    let ms = Duration::from_millis;
    // NOW is exactly 30 days after 2027-01-01T12:00:00.000Z.
    let cases: [(SystemTime, &str, &(CleanupAction, CleanupReason)); 9] = [
        (now(), "2027-01-01T12:00:00.900Z", &kept),
        (now(), "2027-01-01T12:00:00.000000001Z", &kept),
        (now(), "2027-01-01T12:00:00.0000000001Z", &kept),
        (now(), "2027-01-01T12:00:00.000Z", &eligible),
        (now() + ms(900), "2027-01-01T12:00:00.900Z", &eligible),
        (now() + ms(899), "2027-01-01T12:00:00.900Z", &kept),
        (now(), "2027-01-01T21:00:00.5+09:00", &kept),
        (now() + ms(500), "2027-01-01T21:00:00.5+09:00", &eligible),
        (now(), "2027-01-01T03:00:00.25-09:00", &kept),
    ];
    for (clock, at, expected) in cases {
        assert_eq!(
            &simulator_preview_at(clock, at).await,
            expected,
            "{at} at {clock:?}"
        );
    }
}

#[test]
fn rfc3339_parser_keeps_sub_second_precision_and_rejects_malformed_fractions() {
    let base_exact = parse_rfc3339_exact("2027-01-01T12:00:00Z").unwrap();
    for (text, nanos) in [
        ("2027-01-01T12:00:00.5Z", 500_000_000),
        ("2027-01-01T12:00:00.900Z", 900_000_000),
        ("2027-01-01T12:00:00.123456789Z", 123_456_789),
        ("2027-01-01T21:00:00.000000001+09:00", 1),
        // Digits past nanoseconds round up, toward "used more recently" (keep).
        ("2027-01-01T12:00:00.0000000001Z", 1),
        ("2027-01-01T12:00:00.1234567891Z", 123_456_790),
        ("2027-01-01T12:00:00.9999999999Z", 1_000_000_000),
        ("2027-01-01T12:00:00.1000000000Z", 100_000_000),
    ] {
        let exact = parse_rfc3339_exact(text).unwrap_or_else(|| panic!("expected Some for {text}"));
        assert_eq!(
            exact,
            ExactTimestamp::from_nanos(base_exact.as_nanos() + i128::from(nanos)),
            "{text}"
        );
        // SystemTime projection rounds up on coarser platform clocks (100 ns on Windows) so a
        // timestamp never appears older than parsed.
        let sys = parse_rfc3339(text).unwrap_or_else(|| panic!("expected SystemTime for {text}"));
        let sys_exact = ExactTimestamp::from_system_time(sys);
        assert!(
            sys_exact >= exact,
            "SystemTime rounded earlier for {text}: {sys_exact:?} < {exact:?}"
        );
        #[cfg(not(windows))]
        assert_eq!(sys_exact, exact, "{text}");
        #[cfg(windows)]
        assert!(
            sys_exact.as_nanos() - exact.as_nanos() < 100,
            "Windows SystemTime rounded up by more than one 100 ns tick for {text}"
        );
    }
    // A leap second counts as the start of the next minute: never earlier than the real moment.
    assert_eq!(
        parse_rfc3339_exact("2016-12-31T23:59:60.5Z"),
        parse_rfc3339_exact("2017-01-01T00:00:00Z")
    );
    assert_eq!(
        parse_rfc3339("2016-12-31T23:59:60.5Z"),
        parse_rfc3339("2017-01-01T00:00:00Z")
    );
    for bad in [
        "2027-01-01T12:00:00.Z",
        "2027-01-01T12:00:00,5Z",
        "2027-01-01T12:00:00..5Z",
        "2027-01-01T12:00:00.-5Z",
        "2027-01-01T12:00:00.5x",
        "2027-01-01T12:00:00.5",
        "2027-01-01T12:00:00.5 Z",
        "2027-01-01T12:00:00.５Z",
    ] {
        assert_eq!(parse_rfc3339_exact(bad), None, "{bad}");
        assert_eq!(parse_rfc3339(bad), None, "{bad}");
    }
}
