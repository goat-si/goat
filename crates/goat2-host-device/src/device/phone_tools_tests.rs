use std::process::{Output, Stdio};
use std::sync::Mutex as StdMutex;
use std::sync::atomic::{AtomicBool, Ordering};

use goat2_phone::{ScreenCheck, ToolFence};
use tokio::process::Child;

use super::record::{Recordings, Source, fronted_since};
use super::run::StartLine;
use super::*;

const NOTES: &str = "com.example.notes";
const BANK: &str = "com.example.bank";
const TALKBACK: &str =
    "com.google.android.marvin.talkback/com.google.android.marvin.talkback.TalkBackService";

type Answer = Box<dyn Fn(&str) -> Option<String> + Send + Sync>;

/// Answers each command by its words. A recorder is a real process that ends on an interrupt.
pub(super) struct Fake {
    log: StdMutex<Vec<String>>,
    answer: Answer,
}

impl Fake {
    pub(super) fn new(
        answer: impl Fn(&str) -> Option<String> + Send + Sync + 'static,
    ) -> Arc<Self> {
        Arc::new(Self {
            log: StdMutex::default(),
            answer: Box::new(answer),
        })
    }

    pub(super) fn ran(&self, part: &str) -> usize {
        let log = self.log.lock().unwrap();
        log.iter().filter(|line| line.contains(part)).count()
    }
}

fn output(ok: bool, text: String) -> Output {
    use std::os::unix::process::ExitStatusExt as _;
    Output {
        status: std::process::ExitStatus::from_raw(if ok { 0 } else { 256 }),
        stdout: text.into_bytes(),
        stderr: Vec::new(),
    }
}

#[async_trait::async_trait]
impl ToolRunner for Fake {
    async fn run(&self, _: &str, args: &[&str], _: Duration) -> Result<Output, String> {
        let line = args.join(" ").replace('\'', "");
        self.log.lock().unwrap().push(line.clone());
        if let Some(pid) = line.split("kill -2 ").nth(1) {
            // SAFETY: the number is the one the recorder of this test printed about itself.
            unsafe { libc::kill(pid.trim().parse().unwrap(), libc::SIGINT) };
            return Ok(output(true, String::new()));
        }
        if args.contains(&"pull") {
            std::fs::write(args[args.len() - 1], b"a film").unwrap();
        }
        let answer = (self.answer)(&line);
        Ok(output(answer.is_some(), answer.unwrap_or_default()))
    }

    async fn start(&self, _: &str, args: &[&str], _: StartLine) -> Result<Child, String> {
        self.log.lock().unwrap().push(args.join(" "));
        let script = "trap 'exit 0' INT; echo $$; while :; do sleep 0.02; done";
        tokio::process::Command::new("/bin/sh")
            .args(["-c", script])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| e.to_string())
    }
}

/// A lease that never changes.
struct Held(bool);

#[async_trait::async_trait]
impl ToolFence for Held {
    async fn holds(&self) -> bool {
        self.0
    }

    async fn screen(&self) -> ScreenCheck {
        ScreenCheck::Clear
    }
}

/// Whether the lease holds, and what the screen shows.
struct Lease(AtomicBool, StdMutex<ScreenCheck>);

#[async_trait::async_trait]
impl ToolFence for Lease {
    async fn holds(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }

    async fn screen(&self) -> ScreenCheck {
        *self.1.lock().unwrap()
    }
}

fn windows(apps: &[&str]) -> String {
    let front = format!("mCurrentFocus=Window{{1 u0 {}/.Main}}\n", apps[0]);
    let rows = apps
        .iter()
        .map(|app| format!("Window #1 Window{{1 u0 {app}/.Main}}:\n"));
    front + &rows.collect::<String>()
}

const START: u64 = 1000;
fn events(apps: &[(&str, f64)]) -> String {
    let mut log = String::from("--------- beginning of events\n  990.000 1 1 I wm_pause: [0]\n");
    for (app, at) in apps {
        log += &format!("  {at:.3} 1 1 I wm_set_resumed_activity: [0,{app}/.Main,resume]\n");
    }
    log
}

struct Studio {
    recordings: Recordings,
    folder: tempfile::TempDir,
    lease: Arc<Lease>,
    /// The lease ends with the first command that has these words.
    lost_at: Arc<StdMutex<&'static str>>,
    shown: Arc<StdMutex<Vec<&'static str>>>,
    fake: Arc<Fake>,
}

impl Studio {
    fn new(history: String) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let shown = Arc::new(StdMutex::new(vec![NOTES]));
        let on_screen = shown.clone();
        let lease = Arc::new(Lease(
            AtomicBool::new(true),
            StdMutex::new(ScreenCheck::Clear),
        ));
        let lost_at = Arc::new(StdMutex::new("nowhere"));
        let (ending, at) = (lease.clone(), lost_at.clone());
        let fake = Fake::new(move |line| {
            if line.contains(*at.lock().unwrap()) {
                ending.0.store(false, Ordering::SeqCst);
            }
            Some(if line.contains("dumpsys window") {
                windows(&on_screen.lock().unwrap())
            } else if line.contains("date +%s") {
                START.to_string()
            } else if line.contains("-b events") {
                history.clone()
            } else {
                String::new()
            })
        });
        Self {
            recordings: Recordings::new(folder.path().join("films")),
            folder,
            lease,
            lost_at,
            shown,
            fake,
        }
    }

    fn call(&self) -> PhoneToolCall {
        PhoneToolCall {
            device_id: "emulator-5554".into(),
            control_epoch: Some(1),
            owner: "me".into(),
            fence: self.lease.clone(),
        }
    }

    async fn start(&self) -> Result<Value, PhoneToolError> {
        let source = Source::Android {
            serial: "emulator-5554".into(),
            denies: Arc::new(|app| app == BANK),
        };
        self.recordings
            .start(self.fake.clone(), source, self.call(), 60_000)
            .await
    }

    async fn stop(&self) -> Result<Value, PhoneToolError> {
        self.recordings.stop("emulator-5554", "me").await
    }

    fn files(&self) -> usize {
        std::fs::read_dir(self.folder.path().join("films"))
            .unwrap()
            .count()
    }

    /// Waits until the recorder looked at the screen `more` times again.
    async fn looks(&self, more: usize) {
        let goal = self.fake.ran("dumpsys window visible") + more;
        for _ in 0..500 {
            if self.fake.ran("dumpsys window visible") >= goal {
                return;
            }
            // discipline-allow: test-fixed-sleep bounded poll of a condition, never a sleep then read
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("the recorder stopped looking");
    }
}

#[tokio::test]
async fn a_clean_recording_ends_as_a_private_file_and_leaves_nothing_on_the_phone() {
    use std::os::unix::fs::PermissionsExt as _;
    let studio = Studio::new(events(&[(NOTES, 1001.0)]));
    studio.start().await.unwrap();
    assert_eq!(studio.start().await.unwrap_err().code, "recording_active");
    let other = studio.recordings.stop("emulator-5554", "somebody").await;
    assert_eq!(other.unwrap_err().code, "recording_not_found");
    let done = studio.stop().await.unwrap();
    let path = PathBuf::from(done["path"].as_str().unwrap());
    assert_eq!(std::fs::read(&path).unwrap(), b"a film");
    let mode = std::fs::metadata(&path).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    assert_eq!(done["endedBy"], "stopped");
    assert_eq!(studio.fake.ran("rm -f /data/local/tmp/goat-rec-"), 2);
    assert_eq!(studio.stop().await.unwrap_err().code, "recording_not_found");
}

#[tokio::test]
async fn a_protected_app_on_the_screen_ends_and_deletes_the_recording() {
    let studio = Studio::new(events(&[]));
    studio.start().await.unwrap();
    // The other half of a split screen.
    *studio.shown.lock().unwrap() = vec![NOTES, BANK];
    studio.looks(1).await;
    assert_eq!(studio.stop().await.unwrap_err().code, "hard_denied_app");
    assert_eq!(studio.files(), 0);
    assert_eq!(studio.start().await.unwrap_err().code, "hard_denied_app");
    assert_eq!(studio.fake.ran("screenrecord"), 1, "never started");
}

#[tokio::test]
async fn a_password_field_that_opens_later_deletes_the_recording() {
    let password = ScreenCheck::Refused("secure_element_blocked");
    let studio = Studio::new(events(&[]));
    studio.start().await.unwrap();
    *studio.lease.1.lock().unwrap() = password;
    for _ in 0..500 {
        if studio.fake.ran("kill -2") == 1 {
            break;
        }
        // discipline-allow: test-fixed-sleep bounded poll of a condition, never a sleep then read
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // It is gone again before anybody stops.
    *studio.lease.1.lock().unwrap() = ScreenCheck::Clear;
    assert_eq!(
        studio.stop().await.unwrap_err().code,
        "secure_element_blocked"
    );
    assert_eq!(studio.files(), 0);
    // Opened after the last look: the end of a recording looks once more.
    studio.start().await.unwrap();
    *studio.lease.1.lock().unwrap() = password;
    assert_eq!(
        studio.stop().await.unwrap_err().code,
        "secure_element_blocked"
    );
    assert_eq!(studio.files(), 0);
}

#[tokio::test]
async fn a_screen_nobody_can_read_starts_no_recording() {
    let studio = Studio::new(events(&[]));
    *studio.lease.1.lock().unwrap() = ScreenCheck::Unreadable;
    assert!(studio.start().await.is_err());
    assert_eq!(studio.fake.ran("screenrecord"), 0);
}

#[tokio::test]
async fn a_lease_lost_while_the_file_is_on_its_way_deletes_it() {
    let studio = Studio::new(events(&[]));
    *studio.lost_at.lock().unwrap() = " pull ";
    studio.start().await.unwrap();
    assert_eq!(studio.stop().await.unwrap_err().code, "control_locked");
    assert_eq!(studio.files(), 0);
}

#[tokio::test]
async fn a_stop_that_was_dropped_can_be_asked_again() {
    let studio = Studio::new(events(&[]));
    studio.start().await.unwrap();
    let mut dropped = Box::pin(studio.stop());
    assert!(futures_util::poll!(dropped.as_mut()).is_pending());
    drop(dropped);
    let done = studio.stop().await.unwrap();
    assert!(Path::new(done["path"].as_str().unwrap()).exists());
}

#[tokio::test]
async fn a_stop_that_returns_late_leaves_the_next_recording_alone() {
    let studio = Studio::new(events(&[]));
    studio.start().await.unwrap();
    let mut late = Box::pin(studio.stop());
    assert!(futures_util::poll!(late.as_mut()).is_pending());
    // Starts again as soon as the first one has finished.
    let mut again = studio.start().await;
    for _ in 0..500 {
        if again.is_ok() {
            break;
        }
        // discipline-allow: test-fixed-sleep bounded poll of a condition, never a sleep then read
        tokio::time::sleep(Duration::from_millis(20)).await;
        again = studio.start().await;
    }
    again.unwrap();
    assert_eq!(late.await.unwrap_err().code, "recording_failed");
    let done = studio.stop().await.unwrap();
    assert!(Path::new(done["path"].as_str().unwrap()).exists());
}

#[tokio::test]
async fn a_protected_app_between_two_looks_deletes_the_recording() {
    let studio = Studio::new(events(&[(BANK, 1001.2), (NOTES, 1001.4)]));
    studio.start().await.unwrap();
    assert_eq!(studio.stop().await.unwrap_err().code, "hard_denied_app");
    assert_eq!(studio.files(), 0);
}

#[tokio::test]
async fn a_recording_nobody_can_check_is_deleted() {
    let studio = Studio::new("  1003.000 1 1 I wm_pause: [0]\n".into());
    studio.start().await.unwrap();
    assert_eq!(
        studio.stop().await.unwrap_err().code,
        "recording_unverified"
    );
    assert_eq!(studio.files(), 0);
}

#[tokio::test]
async fn a_lost_lease_ends_the_recorder_without_any_further_call() {
    let studio = Studio::new(events(&[]));
    studio.start().await.unwrap();
    studio.lease.0.store(false, Ordering::SeqCst);
    for _ in 0..500 {
        if studio.fake.ran("rm -f /data/local/tmp/goat-rec-") == 2 && studio.files() == 0 {
            break;
        }
        // discipline-allow: test-fixed-sleep bounded poll of a condition, never a sleep then read
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(studio.fake.ran("kill -2"), 1);
    assert_eq!(studio.files(), 0);
    assert_eq!(studio.stop().await.unwrap_err().code, "control_locked");
}

#[tokio::test]
async fn the_next_start_removes_what_an_ended_host_left() {
    let studio = Studio::new(events(&[]));
    let films = studio.folder.path().join("films");
    std::fs::create_dir_all(&films).unwrap();
    std::fs::write(films.join("old.part"), b"x").unwrap();
    for n in 0..12 {
        std::fs::write(films.join(format!("{n}.mp4")), b"x").unwrap();
    }
    studio.start().await.unwrap();
    assert!(!films.join("old.part").exists());
    assert_eq!(studio.files(), 9);
    studio.stop().await.unwrap();
}

#[tokio::test]
async fn a_finished_recording_nobody_takes_does_not_stop_the_limits() {
    let studio = Studio::new(events(&[]));
    let source = || Source::Android {
        serial: "other".into(),
        denies: Arc::new(|_| false),
    };
    let other = PhoneToolCall {
        device_id: "other".into(),
        ..studio.call()
    };
    let begun = studio
        .recordings
        .start(studio.fake.clone(), source(), other, 1);
    begun.await.unwrap();
    // It ends by its own limit, and nobody calls stop.
    for _ in 0..500 {
        if studio.files() == 1 && studio.fake.ran("rm -f /data/local/tmp/goat-rec-") == 2 {
            break;
        }
        // discipline-allow: test-fixed-sleep bounded poll of a condition, never a sleep then read
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let films = studio.folder.path().join("films");
    for n in 0..12 {
        std::fs::write(films.join(format!("{n}.mp4")), b"x").unwrap();
    }
    studio.start().await.unwrap();
    assert_eq!(studio.files(), 9);
    studio.stop().await.unwrap();
}

#[tokio::test]
async fn a_change_runs_to_its_end_and_the_next_one_waits_for_it() {
    let changes = Changes::default();
    let (go, wait) = tokio::sync::oneshot::channel::<()>();
    let order = Arc::new(StdMutex::new(Vec::new()));
    let (first, second) = (order.clone(), order.clone());
    let mut call = Box::pin(changes.run("phone", async move {
        let _ = wait.await;
        first.lock().unwrap().push(1);
        Ok(Value::Null)
    }));
    assert!(futures_util::poll!(call.as_mut()).is_pending());
    tokio::task::yield_now().await;
    drop(call);
    let mut next = Box::pin(changes.run("phone", async move {
        second.lock().unwrap().push(2);
        Ok(Value::Null)
    }));
    assert!(futures_util::poll!(next.as_mut()).is_pending());
    // Another phone does not wait.
    changes
        .run("other", async { Ok(Value::Null) })
        .await
        .unwrap();
    assert!(order.lock().unwrap().is_empty());
    go.send(()).unwrap();
    next.await.unwrap();
    assert_eq!(*order.lock().unwrap(), [1, 2]);
}

#[tokio::test]
async fn a_person_who_stops_the_computer_before_the_write_keeps_the_setting() {
    let (phone, state) = settings_phone("a.b/.C", true, "");
    let before = state.lock().unwrap().clone();
    for setting in [PhoneSetting::DoNotDisturb, PhoneSetting::ScreenReader] {
        let late = settings::write_android(&*phone, "s", setting, true, &Held(false)).await;
        assert_eq!(late.unwrap_err().code, "control_locked");
    }
    assert_eq!(*state.lock().unwrap(), before);
}

#[tokio::test]
async fn a_recording_that_ends_on_an_unreadable_screen_is_deleted() {
    let studio = Studio::new(events(&[]));
    studio.start().await.unwrap();
    *studio.lease.1.lock().unwrap() = ScreenCheck::Unreadable;
    assert_eq!(
        studio.stop().await.unwrap_err().code,
        "recording_unverified"
    );
    assert_eq!(studio.files(), 0);
}

#[test]
fn old_files_of_phones_make_room() {
    let root = tempfile::tempdir().unwrap();
    for n in 0..104 {
        save_private(root.path(), &format!("{n:032}"), "a.txt", b"x").unwrap();
    }
    assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 100);
    assert!(
        root.path().join(format!("{:032}", 103)).exists(),
        "the new one"
    );
}

#[test]
fn the_app_history_has_to_reach_back_to_the_start() {
    let log = events(&[(BANK, 999.0), (NOTES, 1000.5)]);
    assert_eq!(fronted_since(&log, START), Some(vec![NOTES]));
    assert_eq!(fronted_since(&log, 990), None);
    assert_eq!(fronted_since("", START), None);
}

fn phone_with_log(uid: u32, log: &'static str) -> Arc<Fake> {
    Fake::new(move |line| {
        Some(if line.contains("list packages") {
            format!("package:{NOTES}.beta uid:10999\npackage:{NOTES} uid:{uid}\n")
        } else if line.contains("date") {
            "2000\n".into()
        } else {
            log.into()
        })
    })
}

#[tokio::test]
async fn a_log_holds_only_lines_of_the_app_also_after_its_crash() {
    let phone = phone_with_log(
        10123,
        "--------- beginning of main\n\
         1000.0 10123 5 5 I App: too old\n\
         1990.0 10123 5 5 I App: one\n\
         1991.0 10999 5 5 I Beta: another app with the same process number\n\
         1992.0 10123 6 6 E AndroidRuntime: crash\n\
         1992.0 10123 6 6 E AndroidRuntime: \tat com.example.Main\n\
         1992.5 radio 7 7 D Modem: a name in place of the number\n\
         1992.6 u0_a7 7 7 D Early: one of the first apps\n\
         no head at all\n\
         --------- beginning of crash\n\
         stray\n",
    );
    let all = log::android(&*phone, "s", NOTES, 10, Some(60_000))
        .await
        .unwrap();
    let lines: Vec<&str> = all["lines"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert_eq!(lines.len(), 3, "{lines:?}");
    assert!(lines[0].ends_with("one") && lines[1].ends_with("crash") && lines[2].contains("Main"));
    let last = log::android(&*phone, "s", NOTES, 1, Some(60_000))
        .await
        .unwrap();
    assert_eq!(last["lines"].as_array().unwrap().len(), 1);
    assert_eq!(last["truncated"], true);
}

#[tokio::test]
async fn one_of_the_first_apps_is_known_by_its_short_name() {
    let phone = phone_with_log(
        10007,
        "1999.0 u0_a7 1 1 I App: mine\n1999.0 u1_a7 1 1 I App: no\n",
    );
    let log = log::android(&*phone, "s", NOTES, 10, None).await.unwrap();
    assert_eq!(log["lines"].as_array().unwrap().len(), 1);
    assert_eq!(phone.ran("list packages -U --user current"), 1);
}

#[tokio::test]
async fn a_log_shared_with_the_system_or_of_no_app_is_refused() {
    let system = phone_with_log(1000, "");
    let err = log::android(&*system, "s", NOTES, 10, None)
        .await
        .unwrap_err();
    assert_eq!(err.code, "log_app_unsupported");
    assert_eq!(system.ran("logcat"), 0);
    let missing = log::android(&*system, "s", "com.example.note", 10, None).await;
    assert_eq!(missing.unwrap_err().code, "app_not_found");
}

#[tokio::test]
async fn a_simulator_log_is_chosen_by_the_folder_of_the_app() {
    let sim = Fake::new(|line| {
        Some(if line.contains("get_app_container") {
            "/Apps/A.app\n".into()
        } else {
            "Timestamp x\nline\n".into()
        })
    });
    let log = log::simulator(&*sim, "U", NOTES, 5, Some(1500))
        .await
        .unwrap();
    assert_eq!(log["lines"], json!(["line"]));
    assert_eq!(
        sim.ran("--last 2s --predicate processImagePath BEGINSWITH \"/Apps/A.app/\""),
        1
    );
    let odd = Fake::new(|_| Some("/Apps/A\" OR \"1.app\n".into()));
    let err = log::simulator(&*odd, "U", NOTES, 5, None)
        .await
        .unwrap_err();
    assert_eq!(err.code, "log_unavailable");
    assert_eq!(odd.ran("log show"), 0);
}

/// A phone that keeps its settings. `obeys` false ignores every change and still reports success.
fn settings_phone(
    services: &str,
    obeys: bool,
    forgets: &'static str,
) -> (Arc<Fake>, Arc<StdMutex<(String, String)>>) {
    let state = Arc::new(StdMutex::new((services.to_owned(), "0".to_owned())));
    let held = state.clone();
    let fake = Fake::new(move |line| {
        let mut held = held.lock().unwrap();
        let command = line.trim_start_matches("-s s shell ");
        if command == "settings get global zen_mode" {
            return Some(held.1.clone());
        }
        if command.starts_with("settings get secure enabled_") {
            return Some(held.0.clone());
        }
        if command.ends_with("list packages com.google.android.marvin.talkback") {
            return Some("package:com.google.android.marvin.talkback\n".into());
        }
        if obeys && let Some(mode) = command.strip_prefix("cmd notification set_dnd ") {
            held.1 = if mode == "off" { "0" } else { "1" }.into();
        }
        if obeys
            && let Some(list) =
                command.strip_prefix("settings put secure enabled_accessibility_services ")
        {
            let lost = !forgets.is_empty() && list.contains("TalkBack");
            held.0 = if lost {
                list.replace(forgets, "")
            } else {
                list.into()
            };
        }
        if obeys && command.starts_with("settings delete secure enabled_") {
            held.0 = "null".into();
        }
        Some(String::new())
    });
    (fake, state)
}

#[tokio::test]
async fn do_not_disturb_counts_only_once_the_phone_reads_it_back() {
    use PhoneSetting::DoNotDisturb;
    let (phone, _) = settings_phone("", true, "");
    let on = settings::write_android(&*phone, "s", DoNotDisturb, true, &Held(true))
        .await
        .unwrap();
    assert_eq!(on, json!({ "enabled": true, "changed": true }));
    let again = settings::write_android(&*phone, "s", DoNotDisturb, true, &Held(true))
        .await
        .unwrap();
    assert_eq!(again["changed"], false);
    assert_eq!(
        settings::read_android(&*phone, "s", DoNotDisturb)
            .await
            .unwrap()["enabled"],
        true
    );
    let (deaf, _) = settings_phone("", false, "");
    let ignored = settings::write_android(&*deaf, "s", DoNotDisturb, true, &Held(true))
        .await
        .unwrap_err();
    assert_eq!(ignored, PhoneToolError::refused("setting_not_applied"));
}

#[tokio::test]
async fn the_screen_reader_never_costs_another_service() {
    use PhoneSetting::ScreenReader;
    let ours = "ai.trygoat.bridge/.access.DeviceControlAccessibilityService";
    let (phone, state) = settings_phone(ours, true, "");
    settings::write_android(&*phone, "s", ScreenReader, true, &Held(true))
        .await
        .unwrap();
    assert_eq!(state.lock().unwrap().0, format!("{ours}:{TALKBACK}"));
    settings::write_android(&*phone, "s", ScreenReader, false, &Held(true))
        .await
        .unwrap();
    assert_eq!(state.lock().unwrap().0, ours);
    // Short and full names mean the same service.
    let short = "com.google.android.marvin.talkback/.TalkBackService";
    let (phone, state) = settings_phone(short, true, "");
    assert_eq!(
        settings::read_android(&*phone, "s", ScreenReader)
            .await
            .unwrap()["enabled"],
        true
    );
    settings::write_android(&*phone, "s", ScreenReader, false, &Held(true))
        .await
        .unwrap();
    assert_eq!(state.lock().unwrap().0, "null");
    let (losing, state) = settings_phone(
        ours,
        true,
        "ai.trygoat.bridge/.access.DeviceControlAccessibilityService:",
    );
    let err = settings::write_android(&*losing, "s", ScreenReader, true, &Held(true))
        .await
        .unwrap_err();
    assert_eq!(err.code, "setting_not_applied");
    assert_eq!(state.lock().unwrap().0, ours, "put back");
}

#[test]
fn a_file_of_a_phone_stays_in_its_own_folder() {
    let root = tempfile::tempdir().unwrap();
    let save = |name: &str| save_private(root.path(), "id", name, b"x").unwrap();
    for (name, leaf) in [
        ("../../x.txt", "x.txt"),
        ("..", "file"),
        (".env", "env"),
        ("a/b", "ab"),
    ] {
        let path = save(name);
        assert_eq!(path.parent().unwrap(), root.path().join("id"));
        assert_eq!(path.file_name().unwrap(), leaf, "{name}");
    }
}
