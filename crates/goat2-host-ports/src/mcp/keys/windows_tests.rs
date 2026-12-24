use super::*;
use goat2_host_kit::owner_acl::is_owner_only;
use serde_json::json;

fn key(id: &str) -> Key {
    ("thread".into(), "thread.start".into(), id.into())
}

fn icacls(path: &Path, args: &[&str]) {
    use goat2_engine_api::spawn_guard::NoConsoleWindow;
    let out = std::process::Command::new("icacls")
        .no_console_window()
        .arg(path)
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "icacls {args:?} failed");
}

fn junction(link: &Path, target: &Path) {
    use goat2_engine_api::spawn_guard::NoConsoleWindow;
    let out = std::process::Command::new("cmd")
        .no_console_window()
        .args(["/C", "mklink", "/J"])
        .arg(link)
        .arg(target)
        .output()
        .unwrap();
    assert!(out.status.success(), "mklink /J failed");
}

/// This user's SID (S-1-5-21-...), read with whoami.
fn user_sid() -> String {
    use goat2_engine_api::spawn_guard::NoConsoleWindow;
    let out = std::process::Command::new("whoami")
        .no_console_window()
        .args(["/user", "/fo", "csv", "/nh"])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    text.trim()
        .rsplit(',')
        .next()
        .unwrap()
        .trim_matches('"')
        .to_string()
}

fn untrusted_folders(data: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(data)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| {
            p.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("mcp-keys.untrusted-")
        })
        .collect()
}

/// A completed key ("done") and an unsettled one ("open", a call a stopped host never
/// answered), written by an earlier start.
fn write_outcomes(data: &Path) -> (Value, SurfaceResult, i64) {
    let handle = open_handle(Some(data.to_path_buf()));
    write_outcomes_in(handle.durable().expect("durable keys on Windows"))
}

fn write_outcomes_in(store: &KeyStore) -> (Value, SurfaceResult, i64) {
    let args = json!({"task": "t", "clientRequestId": "done"});
    let ok = SurfaceResult::ok(json!({"threadId": "t1"}));
    let t0 = now_ms();
    assert!(matches!(
        store.reserve(&key("done"), &args, t0).unwrap(),
        Found::Reserved
    ));
    store.complete(&key("done"), &ok, t0).unwrap();
    assert!(matches!(
        store.reserve(&key("open"), &args, t0).unwrap(),
        Found::Reserved
    ));
    (args, ok, t0)
}

/// The earlier start's outcomes are all still there: the completed key replays, the
/// unsettled one is unknown (never run again).
fn assert_outcomes_kept(data: &Path, args: &Value, ok: &SurfaceResult, t0: i64) {
    let handle = open_handle(Some(data.to_path_buf()));
    let store = handle.durable().expect("durable keys once private again");
    match store.reserve(&key("done"), args, t0 + 1).unwrap() {
        Found::Replay(result) => assert_eq!(&*result, ok),
        _ => panic!("the completed key would run again"),
    }
    assert!(matches!(
        store.reserve(&key("open"), args, t0 + 1).unwrap(),
        Found::Unknown
    ));
}

/// Refused: keyed calls cannot run (no store), and nothing was renamed, reset or created.
fn assert_fails_closed(data: &Path) {
    for _ in 0..2 {
        let handle = open_handle(Some(data.to_path_buf()));
        assert!(
            matches!(handle.0, Keys::Unavailable),
            "keyed calls accepted"
        );
    }
    assert!(
        untrusted_folders(data).is_empty(),
        "the store was set aside"
    );
}

/// R2 P1: an existing store whose folder permissions changed (backup/restore, a permissions
/// change) fails closed: keyed calls are refused and nothing is set aside, reset or
/// reused, so no completed or unsettled clientRequestId can run as new; the store stays on
/// disk until a person resets it on purpose (decision (b)).
#[test]
fn a_changed_folder_acl_fails_closed() {
    let data = tempfile::tempdir().unwrap();
    write_outcomes(data.path());
    let dir = data.path().join(DIR);
    icacls(&dir, &["/grant", "*S-1-1-0:(OI)(CI)R"]);
    assert_fails_closed(data.path());
    assert!(dir.join(FILE).exists(), "the store was removed");
}

/// R2 P1 (and R1 P1-2): a leftover rollback journal with its own protected, permissive DACL
/// fails closed before SQLite opens (or replays) anything; the store is kept on disk.
#[test]
fn a_permissive_leftover_journal_fails_closed() {
    let data = tempfile::tempdir().unwrap();
    write_outcomes(data.path());
    let journal = data.path().join(DIR).join(format!("{FILE}-journal"));
    std::fs::write(&journal, b"").unwrap();
    let me = format!("*{}:F", user_sid());
    icacls(
        &journal,
        &["/inheritance:r", "/grant:r", "*S-1-1-0:F", "/grant:r", &me],
    );
    assert!(!is_owner_only(&journal).unwrap());
    assert_fails_closed(data.path());
    assert!(journal.exists(), "the journal was moved or replayed away");
    assert!(data.path().join(DIR).join(FILE).exists());
}

/// Coordinator decision (b) after R2: the refusal tells the person only how to reset (quit,
/// move the store folders out, start again; outcomes not carried over), never to restore
/// permissions and retry (a foreign handle opened while the store was permissive survives
/// an ACL change). Once both folders are moved away, the next open makes a fresh owner-only
/// store.
#[test]
fn a_refused_store_says_how_to_reset_and_a_reset_starts_fresh() {
    let data = tempfile::tempdir().unwrap();
    let (args, _, t0) = write_outcomes(data.path());
    let dir = data.path().join(DIR);
    icacls(&dir, &["/grant", "*S-1-1-0:(OI)(CI)R"]);
    let untrusted = data.path().join(format!("{DIR}.untrusted-1-0"));
    std::fs::create_dir(&untrusted).unwrap();
    let (handle, reason) = open_handle_explained(Some(data.path().to_path_buf()));
    assert!(matches!(handle.0, Keys::Unavailable));
    let reason = reason.expect("a reason");
    let lower = reason.to_lowercase();
    for needed in [
        "not owner-only",
        "will not open it",
        "quit goat",
        "mcp-keys.untrusted-",
        "mcp-keys.refused",
        "out of the data folder",
        "not carried over",
    ] {
        assert!(lower.contains(needed), "missing {needed:?}: {reason}");
    }
    for banned in ["restore", "retry", "try again"] {
        assert!(!lower.contains(banned), "recommends {banned:?}: {reason}");
    }
    // The reset the text describes: all three moved out of the data folder.
    let away = tempfile::tempdir().unwrap();
    std::fs::rename(&dir, away.path().join(DIR)).unwrap();
    std::fs::rename(&untrusted, away.path().join("untrusted")).unwrap();
    std::fs::rename(marker(data.path()), away.path().join("refused")).unwrap();
    let handle = open_handle(Some(data.path().to_path_buf()));
    let store = handle.durable().expect("a fresh store after the reset");
    assert!(is_owner_only(&dir).unwrap() && is_owner_only(&dir.join(FILE)).unwrap());
    assert!(matches!(
        store.reserve(&key("done"), &args, t0 + 1).unwrap(),
        Found::Reserved
    ));
}
fn marker(data: &Path) -> PathBuf {
    data.join(format!("{DIR}.refused"))
}

/// Coordinator decision (b) + refusal marker: the first refusal writes an owner-only
/// mcp-keys.refused; while it exists the store stays refused even after its ACL reads exact
/// again (handles opened while it was permissive may survive). Reset = move mcp-keys, any
/// mcp-keys.untrusted-* and mcp-keys.refused out of the data folder: the next open makes a
/// fresh owner-only store.
#[test]
fn a_refusal_is_recorded_and_holds_after_the_acl_is_exact_again() {
    let data = tempfile::tempdir().unwrap();
    let (args, _, t0) = write_outcomes(data.path());
    let dir = data.path().join(DIR);
    icacls(&dir, &["/grant", "*S-1-1-0:(OI)(CI)R"]);
    let (handle, _) = open_handle_explained(Some(data.path().to_path_buf()));
    assert!(matches!(handle.0, Keys::Unavailable));
    let mark = marker(data.path());
    assert!(mark.exists(), "the refusal was not recorded");
    assert!(
        is_owner_only(&mark).unwrap(),
        "the marker is not owner-only"
    );
    // Someone makes the ACL exact again outside GOAT.
    icacls(&dir, &["/remove:g", "*S-1-1-0"]);
    assert!(is_owner_only(&dir).unwrap());
    for _ in 0..2 {
        let (handle, reason) = open_handle_explained(Some(data.path().to_path_buf()));
        assert!(
            matches!(handle.0, Keys::Unavailable),
            "reopened after the ACL fix"
        );
        assert!(reason.unwrap().contains("mcp-keys.refused"));
    }
    // The reset: all three moved out of the data folder.
    let away = tempfile::tempdir().unwrap();
    std::fs::rename(&dir, away.path().join(DIR)).unwrap();
    std::fs::rename(&mark, away.path().join("refused")).unwrap();
    let handle = open_handle(Some(data.path().to_path_buf()));
    let store = handle.durable().expect("a fresh store after the reset");
    assert!(is_owner_only(&dir).unwrap() && is_owner_only(&dir.join(FILE)).unwrap());
    assert!(matches!(
        store.reserve(&key("done"), &args, t0 + 1).unwrap(),
        Found::Reserved
    ));
}

/// A marker with no mcp-keys folder is still a refusal (the folder may have been moved
/// while the marker stayed): nothing is created and the reason names the marker.
#[test]
fn a_marker_without_a_store_still_refuses() {
    let data = tempfile::tempdir().unwrap();
    std::fs::write(marker(data.path()), b"").unwrap();
    let (handle, reason) = open_handle_explained(Some(data.path().to_path_buf()));
    assert!(matches!(handle.0, Keys::Unavailable), "a store was opened");
    assert!(reason.unwrap().contains("mcp-keys.refused"));
    assert!(!data.path().join(DIR).exists(), "an empty store was made");
}

/// When the marker cannot be written (here: this user may not add files to the data
/// folder), the store is still refused for this run and the reason says the refusal was
/// not recorded.
#[test]
fn a_refusal_that_cannot_be_recorded_still_refuses_and_says_so() {
    let data = tempfile::tempdir().unwrap();
    write_outcomes(data.path());
    icacls(&data.path().join(DIR), &["/grant", "*S-1-1-0:(OI)(CI)R"]);
    let deny = format!("*{}:(WD)", user_sid());
    icacls(data.path(), &["/deny", &deny]);
    let (handle, reason) = open_handle_explained(Some(data.path().to_path_buf()));
    icacls(data.path(), &["/remove:d", &format!("*{}", user_sid())]);
    assert!(matches!(handle.0, Keys::Unavailable));
    let reason = reason.unwrap();
    assert!(reason.contains("could not be recorded"), "{reason}");
    assert!(!marker(data.path()).exists());
}

/// R2 P1: a junction where the database file should be fails closed; its target is never
/// opened as the store.
#[test]
fn a_junction_in_place_of_the_file_fails_closed() {
    let data = tempfile::tempdir().unwrap();
    write_outcomes(data.path());
    let dir = data.path().join(DIR);
    let elsewhere = data.path().join("elsewhere");
    std::fs::create_dir(&elsewhere).unwrap();
    std::fs::rename(dir.join(FILE), data.path().join("moved.sqlite")).unwrap();
    junction(&dir.join(FILE), &elsewhere);
    assert_fails_closed(data.path());
    assert!(std::fs::read_dir(&elsewhere).unwrap().next().is_none());
}

/// R2 P1 (interrupted): a store folder without its database (reset by hand, or made by
/// something other than this host, which creates folder and file before the folder gets
/// its name) fails closed.
#[test]
fn a_folder_without_its_database_fails_closed() {
    let data = tempfile::tempdir().unwrap();
    let dir = data.path().join(DIR);
    drop(
        goat2_host_kit::owner_acl::Pinned::create(&dir, goat2_host_kit::owner_acl::Kind::Dir)
            .unwrap(),
    );
    assert_fails_closed(data.path());
    assert!(!dir.join(FILE).exists(), "a fresh database was made");
}

/// R2 P1 (interrupted): a store that was set aside (mcp-keys.untrusted-*, by an earlier
/// build of this branch or by hand) and not replaced fails closed: the next start does not
/// begin empty.
#[test]
fn a_set_aside_store_without_a_replacement_fails_closed() {
    let data = tempfile::tempdir().unwrap();
    write_outcomes(data.path());
    std::fs::rename(
        data.path().join(DIR),
        data.path().join(format!("{DIR}.untrusted-1-0")),
    )
    .unwrap();
    for _ in 0..2 {
        let handle = open_handle(Some(data.path().to_path_buf()));
        assert!(
            matches!(handle.0, Keys::Unavailable),
            "keyed calls accepted"
        );
    }
    assert!(!data.path().join(DIR).exists(), "an empty store was made");
}

/// A first creation that was interrupted leaves only a staging folder (the store never had
/// a name, so it held no outcome): the next start creates the store.
#[test]
fn an_interrupted_first_creation_starts_the_store() {
    let data = tempfile::tempdir().unwrap();
    std::fs::create_dir(data.path().join(format!("{DIR}.creating-left"))).unwrap();
    let handle = open_handle(Some(data.path().to_path_buf()));
    handle.durable().expect("durable keys on Windows");
    assert!(is_owner_only(&data.path().join(DIR).join(FILE)).unwrap());
}

/// The folder this host made is reused on the next start (the outcomes replay), and a
/// leftover journal that inherited the folder's entry is secured too.
#[test]
fn the_hosts_own_folder_is_reused_and_its_side_files_secured() {
    let data = tempfile::tempdir().unwrap();
    let (args, ok, t0) = write_outcomes(data.path());
    let journal = data.path().join(DIR).join(format!("{FILE}-journal"));
    std::fs::write(&journal, b"").unwrap();
    assert_outcomes_kept(data.path(), &args, &ok, t0);
    assert!(untrusted_folders(data.path()).is_empty());
    assert!(is_owner_only(&journal).unwrap());
}

/// R1 P1-1: the data dir itself must not be a junction (its target is not what was checked).
#[test]
fn a_data_dir_that_is_a_junction_leaves_keys_unavailable() {
    let root = tempfile::tempdir().unwrap();
    let target = root.path().join("target");
    std::fs::create_dir(&target).unwrap();
    let link = root.path().join("data");
    junction(&link, &target);
    let handle = open_handle(Some(link));
    assert!(matches!(handle.0, Keys::Unavailable), "junction accepted");
    assert!(
        !target.join(DIR).exists(),
        "store made through the junction"
    );
}

/// Privacy that cannot be verified fails closed: a keys folder that is a junction to another
/// folder, or a file where the folder should be, leaves keyed calls refused.
#[test]
fn an_unverifiable_folder_leaves_keys_unavailable() {
    let data = tempfile::tempdir().unwrap();
    let elsewhere = data.path().join("elsewhere");
    std::fs::create_dir(&elsewhere).unwrap();
    junction(&data.path().join(DIR), &elsewhere);
    let handle = open_handle(Some(data.path().to_path_buf()));
    assert!(matches!(handle.0, Keys::Unavailable), "junction accepted");
    assert!(
        !elsewhere.join(FILE).exists(),
        "store written through the junction"
    );

    let data = tempfile::tempdir().unwrap();
    std::fs::write(data.path().join(DIR), b"not a folder").unwrap();
    let handle = open_handle(Some(data.path().to_path_buf()));
    assert!(
        matches!(handle.0, Keys::Unavailable),
        "a file accepted as the folder"
    );
}

/// R1 P1-1: while the store is open the verified data dir, folder and file cannot be
/// renamed or deleted (so not replaced by a junction either).
#[test]
fn the_verified_objects_cannot_be_moved_while_the_store_is_open() {
    let root = tempfile::tempdir().unwrap();
    let data = root.path().join("data");
    std::fs::create_dir(&data).unwrap();
    let handle = open_handle(Some(data.clone()));
    handle.durable().expect("durable keys on Windows");
    let dir = data.join(DIR);
    let file = dir.join(FILE);
    assert!(std::fs::rename(&file, dir.join("moved.sqlite")).is_err());
    assert!(std::fs::remove_file(&file).is_err());
    assert!(std::fs::rename(&dir, data.join("moved")).is_err());
    assert!(std::fs::rename(&data, root.path().join("moved-data")).is_err());
    drop(handle);
    // Control: once the store is closed the folder moves (the refusals came from its handles).
    std::fs::rename(&dir, data.join("moved")).unwrap();
}

/// R1 P1-1: between the checks and SQLite's open (a test hook runs there), the verified data
/// dir, folder and file cannot be renamed or deleted, so no junction or other file can take
/// their place; SQLite opens the verified file.
#[test]
fn nothing_can_be_swapped_between_the_check_and_sqlites_open() {
    let root = tempfile::tempdir().unwrap();
    let data = root.path().join("data");
    std::fs::create_dir(&data).unwrap();
    let moved = root.path().join("moved");
    let attempts = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let seen = attempts.clone();
    windows::BEFORE_SQLITE_OPEN.with(|hook| {
        *hook.borrow_mut() = Some(Box::new(move |dir: &Path| {
            let file = dir.join(FILE);
            let mut seen = seen.borrow_mut();
            seen.push((
                "rename file",
                std::fs::rename(&file, dir.join("swapped")).is_ok(),
            ));
            seen.push(("delete file", std::fs::remove_file(&file).is_ok()));
            seen.push(("rename folder", std::fs::rename(dir, &moved).is_ok()));
            seen.push((
                "rename data dir",
                std::fs::rename(dir.parent().unwrap(), &moved).is_ok(),
            ));
        }));
    });
    let handle = open_handle(Some(data.clone()));
    windows::BEFORE_SQLITE_OPEN.with(|hook| hook.borrow_mut().take());
    let attempts = attempts.borrow().clone();
    assert_eq!(attempts.len(), 4, "the hook ran");
    for (what, done) in attempts {
        assert!(!done, "{what} succeeded between the check and the open");
    }
    let store = handle.durable().expect("durable keys on Windows");
    store
        .reserve(&key("s"), &json!({"x": 1}), now_ms())
        .unwrap();
    assert!(is_owner_only(&data.join(DIR).join(FILE)).unwrap());
}

/// A keyed outcome survives a host restart on Windows (it was kept in memory only).
#[test]
fn a_keyed_outcome_survives_a_restart() {
    let data = tempfile::tempdir().unwrap();
    let args = json!({"task": "t", "clientRequestId": "a"});
    let ok = SurfaceResult::ok(json!({"threadId": "t1"}));
    // open_handle prunes against the real clock, so the calls use it too.
    let t0 = now_ms();
    {
        let handle = open_handle(Some(data.path().to_path_buf()));
        let store = handle.durable().expect("durable keys on Windows");
        assert!(matches!(
            store.reserve(&key("a"), &args, t0).unwrap(),
            Found::Reserved
        ));
        store.complete(&key("a"), &ok, t0).unwrap();
        assert!(matches!(
            store.reserve(&key("b"), &args, t0).unwrap(),
            Found::Reserved
        ));
    }
    let handle = open_handle(Some(data.path().to_path_buf()));
    let store = handle.durable().expect("durable keys on Windows");
    match store.reserve(&key("a"), &args, t0 + 1).unwrap() {
        Found::Replay(result) => assert_eq!(*result, ok),
        _ => panic!("not replayed after restart"),
    }
    assert!(matches!(
        store.reserve(&key("b"), &args, t0 + 1).unwrap(),
        Found::Unknown
    ));
}

/// Writes the exact owner-only descriptor on `path` without reading the old one (icacls and
/// SetNamedSecurityInfo need READ_CONTROL, which the test denies): a handle opened with
/// WRITE_DAC | WRITE_OWNER only, then SetKernelObjectSecurity, through PowerShell so the
/// test does not use the module it checks.
fn write_exact_acl_blind(path: &Path) {
    let script = r#"
param([string]$Path, [string]$Sid)
$ErrorActionPreference = 'Stop'
Add-Type @'
using System; using System.Runtime.InteropServices;
public static class BlindAcl {
  [DllImport("advapi32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
  static extern bool ConvertStringSecurityDescriptorToSecurityDescriptorW(string s, uint r, out IntPtr sd, IntPtr n);
  [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
  static extern IntPtr CreateFileW(string n, uint a, uint s, IntPtr sa, uint c, uint f, IntPtr t);
  [DllImport("advapi32.dll", SetLastError = true)]
  static extern bool SetKernelObjectSecurity(IntPtr h, uint info, IntPtr sd);
  [DllImport("kernel32.dll")] static extern bool CloseHandle(IntPtr h);
  public static int Set(string path, string sddl) {
    IntPtr sd; if (!ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl, 1, out sd, IntPtr.Zero)) return -1;
    IntPtr h = CreateFileW(path, 0x00040000u | 0x00080000u, 7, IntPtr.Zero, 3, 0x02000000u | 0x00200000u, IntPtr.Zero);
    if (h == new IntPtr(-1)) return -2;
    bool ok = SetKernelObjectSecurity(h, 0x80000000u | 0x4u | 0x1u, sd);
    CloseHandle(h); return ok ? 0 : Marshal.GetLastWin32Error();
  }
}
'@
exit [BlindAcl]::Set($Path, "O:${Sid}D:P(A;OICI;FA;;;${Sid})")
"#;
    // Closed before PowerShell reads it (an open NamedTempFile is not shared); removed on drop.
    let file = tempfile::Builder::new()
        .suffix(".ps1")
        .tempfile()
        .unwrap()
        .into_temp_path();
    std::fs::write(&file, script).unwrap();
    use goat2_engine_api::spawn_guard::NoConsoleWindow;
    let out = std::process::Command::new("powershell")
        .no_console_window()
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
        .arg(&file)
        .arg(path)
        .arg(user_sid())
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "blind ACL write failed: {:?} {} {}",
        out.status,
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

/// Last reopen (marker delta check P1): an existing mcp-keys folder that cannot even be
/// opened or read (READ_CONTROL denied, including to the owner through OWNER RIGHTS, or
/// FILE_READ_DATA denied) is refused through record_refusal: the marker is written and the
/// reason names the underlying error. Once the ACL is exact again it stays refused.
#[test]
fn an_unreadable_store_folder_is_refused_and_recorded() {
    let me = user_sid();
    for (deny, owner_rights) in [("(RC)", true), ("(RD)", false)] {
        let data = tempfile::tempdir().unwrap();
        write_outcomes(data.path());
        let dir = data.path().join(DIR);
        icacls(&dir, &["/deny", &format!("*{me}:{deny}")]);
        if owner_rights {
            icacls(&dir, &["/deny", &format!("*S-1-3-4:{deny}")]);
        }
        // Does the deny bind the store's own open (FILE_FLAG_BACKUP_SEMANTICS)? An account
        // with backup privilege (an elevated CI runner) still opens the folder, and then
        // the store is refused by its non-exact ACL instead of by the open error.
        let denied = goat2_host_kit::owner_acl::Pinned::open_readonly(
            &dir,
            goat2_host_kit::owner_acl::Kind::Dir,
        )
        .is_err();
        let (handle, reason) = open_handle_explained(Some(data.path().to_path_buf()));
        let reason = reason.unwrap_or_default();
        // Restore an exact ACL before asserting, so a failure leaks no deny entry.
        write_exact_acl_blind(&dir);
        assert!(matches!(handle.0, Keys::Unavailable), "{deny}: opened");
        assert!(
            marker(data.path()).exists(),
            "{deny}: refusal not recorded: {reason}"
        );
        let expected = if denied {
            "could not be opened or checked"
        } else {
            "not owner-only"
        };
        assert!(
            reason.contains(expected),
            "{deny} (denied={denied}): {reason}"
        );
        if denied {
            assert!(reason.contains("os error 5"), "{deny}: {reason}");
        }
        assert!(is_owner_only(&dir).unwrap(), "{deny}: ACL not exact again");
        let (handle, reason) = open_handle_explained(Some(data.path().to_path_buf()));
        assert!(matches!(handle.0, Keys::Unavailable), "{deny}: reopened");
        assert!(reason.unwrap().contains("mcp-keys.refused"));
    }
}

use goat2_host_kit::owner_acl::{Kind, Pinned, Verdict};

fn verdict(path: &Path) -> Verdict {
    Pinned::open_readonly(path, Kind::File)
        .unwrap()
        .verdict()
        .unwrap()
}

fn side_file(data: &Path, suffix: &str) -> PathBuf {
    data.join(DIR).join(format!("{FILE}{suffix}"))
}

/// A side file as SQLite leaves it: this user's, with the one entry inherited from the folder.
/// (An elevated test process would make Administrators the owner.)
fn leave_side_file(path: &Path, content: &[u8]) {
    std::fs::write(path, content).unwrap();
    icacls(path, &["/setowner", &format!("*{}", user_sid())]);
    assert_eq!(verdict(path), Verdict::Inherited);
}

/// The outcomes of [write_outcomes], then the files a host that was killed leaves: the database and the log as
/// they were while the store was open.
fn write_outcomes_and_crash(data: &Path) -> (Value, SurfaceResult, i64) {
    let handle = open_handle(Some(data.to_path_buf()));
    let written = write_outcomes_in(handle.durable().expect("durable keys on Windows"));
    let db = std::fs::read(data.join(DIR).join(FILE)).unwrap();
    let wal = std::fs::read(side_file(data, "-wal")).unwrap();
    assert!(!wal.is_empty(), "the outcomes are in the log");
    drop(handle);
    assert!(!side_file(data, "-wal").exists(), "closed cleanly");
    std::fs::write(data.join(DIR).join(FILE), db).unwrap();
    leave_side_file(&side_file(data, "-wal"), &wal);
    written
}

/// #7004: side files left by a killed host, with the inherited entry or with a second one for
/// the same user, are made exact before SQLite opens them, and every outcome is still there.
#[test]
fn side_files_left_by_a_crash_are_made_exact_and_the_store_opens() {
    for second_entry in [false, true] {
        let data = tempfile::tempdir().unwrap();
        let (args, ok, t0) = write_outcomes_and_crash(data.path());
        leave_side_file(&side_file(data.path(), "-shm"), b"");
        if second_entry {
            for suffix in ["-wal", "-shm"] {
                let file = side_file(data.path(), suffix);
                icacls(&file, &["/grant", &format!("*{}:F", user_sid())]);
                assert_eq!(verdict(&file), Verdict::Other, "two entries");
            }
        }
        let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let in_hook = seen.clone();
        let root = data.path().to_path_buf();
        windows::BEFORE_SQLITE_OPEN.with(|hook| {
            *hook.borrow_mut() = Some(Box::new(move |_: &Path| {
                for suffix in ["-wal", "-shm"] {
                    in_hook
                        .borrow_mut()
                        .push(verdict(&side_file(&root, suffix)));
                }
            }));
        });
        let (handle, reason) = open_handle_explained(Some(data.path().to_path_buf()));
        windows::BEFORE_SQLITE_OPEN.with(|hook| hook.borrow_mut().take());
        assert!(handle.durable().is_some(), "refused: {reason:?}");
        assert_eq!(*seen.borrow(), [Verdict::Exact, Verdict::Exact]);
        assert!(!marker(data.path()).exists());
        drop(handle);
        assert_outcomes_kept(data.path(), &args, &ok, t0);
    }
}

/// The side files SQLite makes are exact as soon as the store is open, so a crash from then on
/// leaves nothing the next start has to judge.
#[test]
fn the_side_files_of_an_open_store_are_exact() {
    let data = tempfile::tempdir().unwrap();
    let handle = open_handle(Some(data.path().to_path_buf()));
    handle.durable().expect("durable keys on Windows");
    for suffix in ["-wal", "-shm"] {
        assert_eq!(verdict(&side_file(data.path(), suffix)), Verdict::Exact);
    }
}

/// A side file that lets another account in, or denies one, is still refused for good, and
/// nothing else in the store is changed first.
#[test]
fn a_side_file_with_a_foreign_or_deny_entry_is_refused_and_recorded() {
    for (args, reason, sid) in [
        (["/grant", "*S-1-1-0:R"], "foreign_account", "S-1-1-0"),
        (
            ["/grant", "*S-1-5-32-545:R"],
            "foreign_account",
            "S-1-5-32-545",
        ),
        (["/grant", "*S-1-5-18:F"], "foreign_account", "S-1-5-18"),
        (
            ["/grant", "*S-1-5-32-544:F"],
            "foreign_account",
            "S-1-5-32-544",
        ),
        (["/deny", "*S-1-5-32-546:W"], "deny_entry", "S-1-5-32-546"),
    ] {
        let data = tempfile::tempdir().unwrap();
        write_outcomes_and_crash(data.path());
        let shm = side_file(data.path(), "-shm");
        leave_side_file(&shm, b"");
        icacls(&shm, &args);
        let line = Pinned::open_readonly(&shm, Kind::File)
            .unwrap()
            .describe_acl()
            .unwrap();
        assert!(line.starts_with(&format!("reason={reason} ")), "{line}");
        assert!(line.contains(&format!("sid={sid})")), "{line}");
        assert_fails_closed(data.path());
        assert!(marker(data.path()).exists(), "{sid}: not recorded");
        assert_eq!(
            verdict(&side_file(data.path(), "-wal")),
            Verdict::Inherited,
            "{sid}: the good side file was changed"
        );
    }
}

#[test]
fn a_junction_in_place_of_a_side_file_is_refused_and_recorded() {
    let data = tempfile::tempdir().unwrap();
    write_outcomes(data.path());
    let elsewhere = data.path().join("elsewhere");
    std::fs::create_dir(&elsewhere).unwrap();
    junction(&side_file(data.path(), "-wal"), &elsewhere);
    assert_fails_closed(data.path());
    assert!(marker(data.path()).exists(), "not recorded");
}

/// A database or side file another program holds is no refusal: nothing is recorded, the reason
/// does not ask for a reset, and the store opens once the file is free.
#[test]
fn a_file_in_use_is_not_recorded_and_the_store_opens_later() {
    use std::os::windows::fs::OpenOptionsExt as _;
    for suffix in ["", "-wal"] {
        let data = tempfile::tempdir().unwrap();
        let (args, ok, t0) = write_outcomes_and_crash(data.path());
        // Read and write: an exclusive open that only reads may be shared with other readers.
        let held = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(0)
            .open(side_file(data.path(), suffix))
            .unwrap();
        let (handle, reason) = open_handle_explained(Some(data.path().to_path_buf()));
        assert!(matches!(handle.0, Keys::Unavailable), "{suffix}: opened");
        let reason = reason.unwrap();
        assert!(reason.contains("another program is using"), "{reason}");
        assert!(!reason.contains("quit GOAT"), "{reason}");
        assert!(!marker(data.path()).exists(), "{suffix}: recorded");
        drop(held);
        assert_outcomes_kept(data.path(), &args, &ok, t0);
    }
}

/// A recorded refusal holds, whatever the side files look like now, and they are left alone.
#[test]
fn a_recorded_refusal_holds_with_owner_only_side_files() {
    let data = tempfile::tempdir().unwrap();
    write_outcomes_and_crash(data.path());
    std::fs::write(marker(data.path()), b"").unwrap();
    assert_fails_closed(data.path());
    assert!(marker(data.path()).exists());
    assert_eq!(verdict(&side_file(data.path(), "-wal")), Verdict::Inherited);
}

/// A side file that appears between the checks and SQLite's open and lets another account in is
/// not taken for SQLite's own: the store is refused, and the refusal is recorded and holds.
#[test]
fn a_foreign_side_file_that_appears_after_the_check_fails_the_open() {
    let data = tempfile::tempdir().unwrap();
    write_outcomes(data.path());
    let wal = side_file(data.path(), "-wal");
    windows::BEFORE_SQLITE_OPEN.with(|hook| {
        *hook.borrow_mut() = Some(Box::new(move |_: &Path| {
            std::fs::write(&wal, b"").unwrap();
            icacls(&wal, &["/grant", "*S-1-1-0:R"]);
        }));
    });
    let handle = open_handle(Some(data.path().to_path_buf()));
    windows::BEFORE_SQLITE_OPEN.with(|hook| hook.borrow_mut().take());
    assert!(matches!(handle.0, Keys::Unavailable), "opened");
    assert!(marker(data.path()).exists(), "not recorded");
    assert_fails_closed(data.path());
}

/// Marks the store refused as an older build did: the owner-only marker, made last, and some time
/// after the host that left the files was gone.
fn record_as_an_older_build(data: &Path) {
    // discipline-allow: test-fixed-sleep the file system's clock has to move on (it ticks every 1 to 16 ms)
    std::thread::sleep(std::time::Duration::from_millis(100));
    drop(Pinned::create(&marker(data), Kind::File).unwrap());
}

/// A log only this user can reach, in a shape older builds refused: two entries for this user.
fn leave_a_log_older_builds_refused(data: &Path) -> PathBuf {
    let wal = side_file(data, "-wal");
    icacls(&wal, &["/grant", &format!("*{}:F", user_sid())]);
    assert_eq!(verdict(&wal), Verdict::Other);
    wal
}

/// #7004: a refusal an older build recorded for a log that was private all along is lifted, and
/// every outcome is still there.
#[test]
fn a_false_refusal_from_an_older_build_is_lifted() {
    let data = tempfile::tempdir().unwrap();
    let (args, ok, t0) = write_outcomes_and_crash(data.path());
    leave_a_log_older_builds_refused(data.path());
    record_as_an_older_build(data.path());
    let (handle, reason) = open_handle_explained(Some(data.path().to_path_buf()));
    assert!(handle.durable().is_some(), "still refused: {reason:?}");
    assert!(!marker(data.path()).exists(), "the marker is left");
    drop(handle);
    assert_outcomes_kept(data.path(), &args, &ok, t0);
}

/// A refusal of a store another account could reach holds after the permissions are repaired, also
/// when a log explains why an older build could have refused it: what is there now is not what was
/// refused.
#[test]
fn a_true_refusal_holds_after_a_repair_even_beside_a_log_older_builds_refused() {
    type Exposed = fn(&Path) -> PathBuf;
    let exposed: [(&str, Exposed); 3] = [
        ("the log", |data| side_file(data, "-wal")),
        ("the database", |data| data.join(DIR).join(FILE)),
        ("the folder", |data| data.join(DIR)),
    ];
    for (what, path) in exposed {
        let data = tempfile::tempdir().unwrap();
        write_outcomes_and_crash(data.path());
        let path = path(data.path());
        leave_a_log_older_builds_refused(data.path());
        icacls(&path, &["/grant", "*S-1-1-0:R"]);
        record_as_an_older_build(data.path());
        icacls(&path, &["/remove:g", "*S-1-1-0"]);
        assert_eq!(
            verdict(&side_file(data.path(), "-wal")),
            Verdict::Other,
            "{what}: the log no longer explains the refusal"
        );
        assert_fails_closed(data.path());
        assert!(
            marker(data.path()).exists(),
            "{what}: the marker was removed"
        );
    }
}

/// The marker must be the one the refusal wrote. One that was changed since is newer than it
/// looks, and could make a later repair look older than the refusal.
#[test]
fn a_refusal_whose_marker_was_changed_holds() {
    let data = tempfile::tempdir().unwrap();
    write_outcomes_and_crash(data.path());
    leave_a_log_older_builds_refused(data.path());
    record_as_an_older_build(data.path());
    // discipline-allow: test-fixed-sleep the file system's clock has to move on (it ticks every 1 to 16 ms)
    std::thread::sleep(std::time::Duration::from_millis(100));
    let file = std::fs::OpenOptions::new()
        .write(true)
        .open(marker(data.path()))
        .unwrap();
    file.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(60))
        .unwrap();
    drop(file);
    assert_fails_closed(data.path());
    assert!(marker(data.path()).exists());
}

/// A side file removed after the refusal may have been the one that let others in.
#[test]
fn a_refusal_holds_when_a_side_file_was_removed_since() {
    let data = tempfile::tempdir().unwrap();
    write_outcomes_and_crash(data.path());
    leave_a_log_older_builds_refused(data.path());
    let shm = side_file(data.path(), "-shm");
    leave_side_file(&shm, b"");
    icacls(&shm, &["/grant", "*S-1-1-0:R"]);
    record_as_an_older_build(data.path());
    std::fs::remove_file(&shm).unwrap();
    assert_fails_closed(data.path());
    assert!(marker(data.path()).exists());
}

/// #7004: a log left by an elevated GOAT names this user alone, but Administrators own it (icacls
/// does not show that). It is taken over and every outcome is still there. Only an elevated process
/// can make such a file, so a standard one checks the rule on descriptors alone (owner_acl's tests).
#[test]
fn a_log_left_by_an_elevated_host_is_taken_over() {
    let data = tempfile::tempdir().unwrap();
    let (args, ok, t0) = write_outcomes_and_crash(data.path());
    let wal = side_file(data.path(), "-wal");
    use goat2_engine_api::spawn_guard::NoConsoleWindow;
    let owned = std::process::Command::new("icacls")
        .no_console_window()
        .arg(&wal)
        .args(["/setowner", "*S-1-5-32-544"])
        .output()
        .unwrap();
    if !owned.status.success() {
        eprintln!("NOT RUN: this process is not elevated and cannot give a file to Administrators");
        return;
    }
    let line = Pinned::open_readonly(&wal, Kind::File)
        .unwrap()
        .describe_acl()
        .unwrap();
    assert!(line.contains(" owner=S-1-5-32-544 "), "{line}");
    let (handle, reason) = open_handle_explained(Some(data.path().to_path_buf()));
    assert!(handle.durable().is_some(), "refused: {reason:?}");
    assert!(!marker(data.path()).exists());
    drop(handle);
    assert_outcomes_kept(data.path(), &args, &ok, t0);
}
