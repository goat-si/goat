use super::*;
use crate::service::windows_data_dir::Registration;
use std::{cell::RefCell, collections::VecDeque};

fn update_with(
    runner: &dyn Manager,
    dir: &Path,
    prefix: &Path,
    exe: &Path,
    version: &str,
    account: &str,
    sid: &str,
) -> Result<Value, String> {
    update::update_with(
        runner,
        &Registration::new(dir),
        prefix,
        exe,
        version,
        account,
        sid,
    )
}

fn status_for_update_with(
    runner: &dyn Manager,
    dir: &Path,
    prefix: &Path,
    account: &str,
    sid: &str,
) -> Result<Value, String> {
    update::status_for_update_with(runner, &Registration::new(dir), prefix, account, sid)
}

#[derive(Default)]
struct State {
    xml: Option<String>,
    pid: Option<u32>,
    pid_responses: VecDeque<Option<u32>>,
    calls: Vec<String>,
    host_pid: u32,
    last_pid: u32,
    version: String,
    fail_run: bool,
    run_failures: VecDeque<bool>,
    create_failures: VecDeque<bool>,
    new_version_override: Option<String>,
    refuse_stop: bool,
    stop_response_lost: bool,
    stopping_response: Option<Result<bool, String>>,
    exit_on_poll: bool,
    fail_inspection_after_stop: bool,
    stopped_once: bool,
    linger_pid_after_stop: bool,
    keep_pid: bool,
    scheduler_running: bool,
    loaded_exe: Option<PathBuf>,
    absence_results: VecDeque<Result<(), String>>,
    /// Replaces the scheduler state query's answer (exit code, stdout) when set.
    state_reply: Option<(Option<i32>, String)>,
    /// The task definition query fails for a task that exists (access denied).
    query_denied: bool,
    /// Scripted answers for the next task definition queries: true fails that query once.
    xml_query_failures: VecDeque<bool>,
    /// The host reports its data dir spelled in upper case (it was started with another
    /// spelling of the same folder, #4763).
    host_dir_upper: bool,
    /// The console's OEM code page is CP949 (a Korean Windows whose console is not UTF-8):
    /// every non-ASCII character a scheduler query prints arrives as CP949 bytes (#4763).
    oem_console: bool,
    /// Junctions by link path (the stable path's), and scripted failures to point one.
    links: std::collections::HashMap<PathBuf, PathBuf>,
    point_failures: VecDeque<bool>,
    /// The scheduler starts an instance (logon trigger, restart on failure, a person's /Run)
    /// at the moment the junction is repointed.
    start_on_point: bool,
    /// Someone else replaces the task definition when the next /Run is attempted, which fails.
    replace_xml_on_run: Option<String>,
}
#[derive(Default)]
struct Fake(RefCell<State>);
/// What a console in CP949 hands over for `text` when `oem` is set: non-ASCII characters
/// become double-byte CP949 sequences, which are not UTF-8.
fn oem_console_bytes(text: &str, oem: bool) -> Vec<u8> {
    if !oem {
        return text.as_bytes().to_vec();
    }
    let mut bytes = Vec::new();
    for c in text.chars() {
        if c.is_ascii() {
            bytes.push(c as u8);
        } else {
            bytes.extend([0xC7, 0xD1]);
        }
    }
    bytes
}
impl Runner for Fake {
    fn run(
        &self,
        program: &str,
        args: &[&str],
        _: Duration,
    ) -> Result<task::CommandOutput, String> {
        let mut state = self.0.borrow_mut();
        let verb = if program == "powershell.exe" {
            let script = base64::engine::general_purpose::STANDARD
                .decode(args[3])
                .unwrap();
            let units: Vec<u16> = script
                .chunks_exact(2)
                .map(|b| u16::from_le_bytes([b[0], b[1]]))
                .collect();
            let script = String::from_utf16(&units).unwrap();
            if script.contains("ToBase64String") {
                "xml"
            } else if script.contains(".GetTask(") {
                "state"
            } else {
                "pid"
            }
        } else {
            args[0]
        };
        // The state query replaced a schtasks /Query; keep its call name for the sequence checks.
        let call = match verb {
            "state" | "xml" => "/Query",
            other => other,
        };
        state.calls.push(call.to_owned());
        if verb == "xml" {
            if state.query_denied || state.xml_query_failures.pop_front().unwrap_or(false) {
                return Ok(task::CommandOutput {
                    code: Some(1),
                    stdout: Vec::new(),
                    stderr: b"Access is denied.\r\n".to_vec(),
                });
            }
            let answer = match &state.xml {
                Some(xml) => {
                    let utf16: Vec<u8> = xml.encode_utf16().flat_map(u16::to_le_bytes).collect();
                    format!(
                        "xml:{}",
                        base64::engine::general_purpose::STANDARD.encode(utf16)
                    )
                }
                None => "absent".to_owned(),
            };
            return Ok(task::CommandOutput {
                code: Some(0),
                stdout: oem_console_bytes(&format!("{answer}\r\n"), state.oem_console),
                stderr: Vec::new(),
            });
        }
        if verb == "pid" && state.stopped_once && state.fail_inspection_after_stop {
            return Err("scripted inspection failure".into());
        }
        if verb == "state"
            && let Some((code, stdout)) = state.state_reply.clone()
        {
            return Ok(task::CommandOutput {
                code,
                stdout: stdout.into_bytes(),
                stderr: Vec::new(),
            });
        }
        let text = match verb {
            "state" => format!(
                "{} True\r\n",
                if state.pid.is_some() || state.scheduler_running {
                    4
                } else {
                    3
                }
            ),
            "pid" => {
                let pid = state.pid_responses.pop_front().unwrap_or(state.pid);
                pid.map(|p| p.to_string()).unwrap_or_default()
            }
            "/Create" => {
                if state.create_failures.pop_front().unwrap_or(false) {
                    return Err("scripted registration failure".into());
                }
                let index = args.iter().position(|a| *a == "/XML").unwrap();
                let bytes = std::fs::read(args[index + 1]).unwrap();
                state.xml = Some(task::decode_output(&bytes).unwrap());
                String::new()
            }
            "/Run" => {
                if let Some(xml) = state.replace_xml_on_run.take() {
                    state.xml = Some(xml);
                    return Err("scripted run failure".into());
                }
                if state.fail_run || state.run_failures.pop_front().unwrap_or(false) {
                    return Err("scripted run failure".into());
                }
                let pid = if state.last_pid == 0 {
                    42
                } else {
                    state.last_pid + 1
                };
                state.pid = Some(pid);
                state.host_pid = pid;
                state.last_pid = pid;
                if let Some(xml) = &state.xml {
                    // The task starts its command; a stable path through its junction.
                    let exe = task::task_executable(xml).unwrap();
                    let folder = exe.parent().map(|link| {
                        state
                            .links
                            .get(link)
                            .cloned()
                            .unwrap_or_else(|| link.to_path_buf())
                    });
                    if let Some(version) = folder
                        .as_deref()
                        .and_then(Path::file_name)
                        .and_then(|v| v.to_str())
                        .map(str::to_owned)
                    {
                        state.version = if version == "new" {
                            state.new_version_override.clone().unwrap_or(version)
                        } else {
                            version
                        };
                    }
                }
                String::new()
            }
            "/End" => {
                state.pid = None;
                String::new()
            }
            "/Delete" => {
                state.xml = None;
                String::new()
            }
            _ => return Err(format!("unexpected {program} {args:?}")),
        };
        Ok(task::CommandOutput {
            code: Some(0),
            // Successful schtasks mutations can print a localized OEM-code-page message.
            stdout: if matches!(verb, "/Create" | "/Run" | "/Delete") {
                vec![0xbc, 0xba, 0xb0, 0xf8] // "success" in CP949
            } else {
                text.into_bytes()
            },
            stderr: Vec::new(),
        })
    }
}
impl Manager for Fake {
    fn ensure_host_absent(&self, _: &Path) -> Result<(), String> {
        let mut state = self.0.borrow_mut();
        state.calls.push("probe-host".into());
        if let Some(result) = state.absence_results.pop_front() {
            return result;
        }
        if state.host_pid != 0 {
            return Err("host may be running".into());
        }
        Ok(())
    }
    fn host_status(&self, dir: &Path, _: Duration) -> Value {
        let state = self.0.borrow();
        let dir = if state.host_dir_upper {
            json!(dir.to_string_lossy().to_uppercase())
        } else {
            json!(dir)
        };
        json!({"running":state.host_pid != 0,"owner":"service","pid":state.host_pid,"dataDir":dir,"version":state.version})
    }
    fn stop_host(&self, _: &Path, pid: u32, _: Duration) -> Result<Value, String> {
        let mut state = self.0.borrow_mut();
        state.calls.push("graceful-stop".into());
        state.stopped_once = true;
        if state.refuse_stop {
            return Err("pid accepted the stop but has not exited before timeout".into());
        }
        if state.stop_response_lost {
            if !state.linger_pid_after_stop {
                state.pid = None;
            }
            state.host_pid = 0;
            return Err("scripted lost stop response".into());
        }
        if !state.keep_pid {
            state.pid = None;
            state.host_pid = 0;
        }
        Ok(json!({"stopped": true, "pid": pid}))
    }
    fn host_stopping(&self, _: &Path, _: u32, _: Duration) -> Result<bool, String> {
        let mut state = self.0.borrow_mut();
        state.calls.push("stopping".into());
        state.stopping_response.clone().unwrap_or_else(|| {
            if state.stop_response_lost {
                Err("scripted no response".into())
            } else {
                Ok(false)
            }
        })
    }
    fn process_exited(&self, pid: u32, _: Duration) -> Result<bool, String> {
        let state = self.0.borrow();
        Ok(state.pid != Some(pid) && state.host_pid != pid)
    }
    fn wait_for_stop_poll(&self, _: Duration) {
        let mut state = self.0.borrow_mut();
        state.calls.push("wait".into());
        if state.exit_on_poll {
            state.pid = None;
            state.host_pid = 0;
        }
    }
    fn process_executable(&self, _: u32, _: Duration) -> Result<PathBuf, String> {
        let state = self.0.borrow();
        match &state.loaded_exe {
            Some(path) => Ok(path.clone()),
            None => task::task_executable(state.xml.as_ref().unwrap()),
        }
    }
    fn stop_timeout(&self) -> Duration {
        if self.0.borrow().keep_pid || self.0.borrow().linger_pid_after_stop {
            Duration::from_millis(20)
        } else {
            Duration::from_secs(5)
        }
    }
    fn junction_target(&self, link: &Path) -> Result<Option<PathBuf>, String> {
        Ok(self.0.borrow().links.get(link).cloned())
    }
    fn point_junction(&self, link: &Path, target: &Path) -> Result<(), String> {
        let mut state = self.0.borrow_mut();
        state.calls.push("point".into());
        if state.point_failures.pop_front().unwrap_or(false) {
            return Err("scripted junction failure".into());
        }
        state.links.insert(link.to_path_buf(), target.to_path_buf());
        if std::mem::take(&mut state.start_on_point) {
            let pid = state.last_pid + 1;
            state.pid = Some(pid);
            state.host_pid = pid;
            state.last_pid = pid;
            state.version = "mixed".into();
        }
        Ok(())
    }
    fn remove_junction(&self, link: &Path) -> Result<(), String> {
        let mut state = self.0.borrow_mut();
        state.calls.push("unlink".into());
        state.links.remove(link);
        Ok(())
    }
}
fn context<'a>(fake: &'a Fake, dir: &'a Path) -> Context<'a> {
    Context {
        runner: fake,
        dir,
        spec: Spec {
            exe: dir.join("goat2-host.exe"),
            data_dir: dir.into(),
            port: 0,
            path_env: "test".into(),
        },
        binary: dir.join("goat2-host.exe"),
        stable: None,
        source: None,
        name: super::super::windows_task_name(dir),
        account: "S-1-5-21-123".into(),
        sid: "S-1-5-21-123".into(),
        deadline: Instant::now() + Duration::from_secs(20),
    }
}
/// The command as the build in `prefix/versions/<version>` runs it (dispatch's managed case).
fn managed_context<'a>(fake: &'a Fake, dir: &'a Path, prefix: &Path, version: &str) -> Context<'a> {
    let prefix = canonical_prefix(prefix).unwrap();
    let binary = prefix.join("versions").join(version).join("goat2-host.exe");
    let (root, source) = windows_stable::managed_parts(&binary).unwrap();
    let stable = Stable::new(&root, dir);
    let mut ctx = context(fake, dir);
    ctx.spec.exe = stable.exe.clone();
    ctx.binary = binary;
    ctx.stable = Some(stable);
    ctx.source = Some(source);
    ctx
}
fn stable_of(prefix: &Path, dir: &Path) -> Stable {
    Stable::new(&canonical_prefix(prefix).unwrap(), dir)
}
fn temp() -> tempfile::TempDir {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/service-test-fixtures");
    std::fs::create_dir_all(&root).unwrap();
    tempfile::tempdir_in(root).unwrap()
}
fn install() -> ServiceCommand {
    ServiceCommand::Install {
        no_start: false,
        allow_dev_binary: true,
    }
}
fn mutations(fake: &Fake) -> Vec<String> {
    fake.0
        .borrow()
        .calls
        .iter()
        .filter(|v| matches!(v.as_str(), "/Create" | "/Run" | "/End" | "/Delete"))
        .cloned()
        .collect()
}
#[test]
fn foreign_tasks_never_mutate() {
    let tmp = temp();
    let fake = Fake::default();
    let ctx = context(&fake, tmp.path());
    let xml = super::super::render_task(&ctx.spec, &ctx.account).unwrap();
    for bad in [
        xml.replace("goat2-host.exe", "foreign.exe"),
        xml.replace("--wait", "--bad"),
    ] {
        fake.0.borrow_mut().xml = Some(bad);
        for command in [
            install(),
            ServiceCommand::Restart,
            ServiceCommand::Uninstall,
        ] {
            assert!(ctx.execute(command).is_err());
        }
        assert!(mutations(&fake).is_empty());
    }
}
#[test]
fn missing_and_install_fresh_and_existing() {
    let tmp = temp();
    let fake = Fake::default();
    let ctx = context(&fake, tmp.path());
    assert_eq!(
        ctx.execute(ServiceCommand::Status).unwrap()["installed"],
        false
    );
    assert_eq!(ctx.execute(install()).unwrap()["running"], true);
    assert_eq!(ctx.execute(install()).unwrap()["running"], true);
    // The second install finds the task it would register and leaves it alone.
    assert_eq!(mutations(&fake), ["/Create", "/Run", "/Run"]);
}
#[test]
fn a_failed_or_unknown_state_query_fails_closed_without_mutating() {
    let tmp = temp();
    let fake = Fake::default();
    let ctx = context(&fake, tmp.path());
    fake.0.borrow_mut().xml = Some(super::super::render_task(&ctx.spec, &ctx.account).unwrap());
    for (code, stdout) in [
        (Some(1), ""),
        (Some(0), "2 True\r\n"),
        (Some(0), ""),
        (Some(0), "4 True\r\n3 True\r\n"),
    ] {
        fake.0.borrow_mut().state_reply = Some((code, stdout.to_owned()));
        for command in [
            ServiceCommand::Status,
            ServiceCommand::Restart,
            ServiceCommand::Uninstall,
            install(),
        ] {
            assert!(
                ctx.execute(command).is_err(),
                "a state answer {code:?} {stdout:?} must fail the command"
            );
        }
        assert!(mutations(&fake).is_empty(), "{stdout:?}");
    }
}
#[test]
fn install_no_start_does_not_run_task() {
    let tmp = temp();
    let fake = Fake::default();
    let ctx = context(&fake, tmp.path());
    let report = ctx
        .execute(ServiceCommand::Install {
            no_start: true,
            allow_dev_binary: true,
        })
        .unwrap();
    assert_eq!(report["installed"], true);
    assert_eq!(report["running"], false);
    assert_eq!(mutations(&fake), ["/Create"]);
}
/// DESKTOP-7ITA50E: with its hand-made task deleted, every install refused "cannot inspect
/// scheduled task" because schtasks said "not found" in Korean. The COM API decides by HRESULT:
/// absent installs, and a task that exists but cannot be read still refuses.
#[test]
fn a_missing_task_is_read_through_the_com_api() {
    let tmp = temp();
    let fake = Fake::default();
    fake.0.borrow_mut().oem_console = true;
    let ctx = context(&fake, tmp.path());
    let report = ctx
        .execute(ServiceCommand::Install {
            no_start: true,
            allow_dev_binary: true,
        })
        .unwrap();
    assert_eq!(report["installed"], true);
    assert_eq!(mutations(&fake), ["/Create"]);

    fake.0.borrow_mut().query_denied = true;
    let refused = ctx.execute(ServiceCommand::Uninstall).unwrap_err();
    assert!(
        refused.contains("cannot inspect scheduled task"),
        "{refused}"
    );
    assert_eq!(mutations(&fake), ["/Create"]);
}
/// #4763: a task whose definition holds a non-ASCII path (a Korean profile folder) is read back
/// on a console whose OEM code page is not UTF-8; schtasks /Query /XML wrote it in that code page
/// and every later status, install or uninstall refused "invalid UTF-8 output".
#[test]
fn a_non_ascii_task_reads_back_under_an_oem_console() {
    let tmp = temp();
    let dir = tmp.path().join("사용자");
    std::fs::create_dir_all(&dir).unwrap();
    let fake = Fake::default();
    fake.0.borrow_mut().oem_console = true;
    let ctx = context(&fake, &dir);
    let installed = ctx.execute(install_no_start()).unwrap();
    assert_eq!(installed["installed"], true);
    let status = ctx.execute(ServiceCommand::Status).unwrap();
    assert_eq!(status["installed"], true, "{status}");
    let removed = ctx.execute(ServiceCommand::Uninstall).unwrap();
    assert_eq!(removed["installed"], false);
    assert_eq!(mutations(&fake), ["/Create", "/Delete"]);
}
/// #4763: Task Scheduler and people write a task's command and account in any case; a task that
/// names this executable and account in another case is still this service's.
#[test]
fn a_task_naming_the_exe_and_account_in_another_case_is_owned() {
    let tmp = temp();
    let fake = Fake::default();
    let ctx = context(&fake, tmp.path());
    ctx.execute(install_no_start()).unwrap();
    {
        let mut state = fake.0.borrow_mut();
        let exe = ctx.spec.exe.to_string_lossy().into_owned();
        let xml = state.xml.take().unwrap();
        state.xml = Some(
            xml.replace(
                &format!("<Command>{exe}</Command>"),
                &format!("<Command>{}</Command>", exe.to_uppercase()),
            )
            .replace(
                "<UserId>S-1-5-21-123</UserId>",
                "<UserId>s-1-5-21-123</UserId>",
            ),
        );
    }
    let status = ctx.execute(ServiceCommand::Status).unwrap();
    assert_eq!(status["installed"], true, "{status}");
    // Any other change (here the arguments) is still foreign.
    let other = fake
        .0
        .borrow()
        .xml
        .clone()
        .unwrap()
        .replace("serve", "SERVE");
    fake.0.borrow_mut().xml = Some(other);
    assert!(
        ctx.execute(ServiceCommand::Status)
            .unwrap_err()
            .contains("foreign")
    );
}
fn install_no_start() -> ServiceCommand {
    ServiceCommand::Install {
        no_start: true,
        allow_dev_binary: true,
    }
}
/// #4763: Windows paths ignore case. A host that records its data dir as C:\USERS\... serves
/// the task registered for c:\users\...: status says running and restart stops and starts it.
#[test]
fn a_host_reporting_another_case_of_the_data_dir_is_the_service() {
    let tmp = temp();
    let fake = Fake::default();
    let ctx = context(&fake, tmp.path());
    ctx.execute(install()).unwrap();
    fake.0.borrow_mut().host_dir_upper = true;
    let status = ctx.execute(ServiceCommand::Status).unwrap();
    assert_eq!(status["running"], true, "{status}");
    let restarted = ctx.execute(ServiceCommand::Restart).unwrap();
    assert_eq!(restarted["running"], true, "{restarted}");
    assert!(mutations(&fake).ends_with(&["/Run".to_owned(), "/Run".to_owned()]));
}
#[test]
fn mismatched_pid_is_not_running() {
    let tmp = temp();
    let fake = Fake::default();
    let ctx = context(&fake, tmp.path());
    fake.0.borrow_mut().xml = Some(super::super::render_task(&ctx.spec, &ctx.account).unwrap());
    {
        let mut state = fake.0.borrow_mut();
        state.pid = Some(42);
        state.host_pid = 99;
    }
    assert_eq!(
        ctx.execute(ServiceCommand::Status).unwrap()["running"],
        false
    );
}
#[test]
fn restart_waits_for_old_pid_and_uninstall_keeps_data() {
    let tmp = temp();
    let fake = Fake::default();
    let ctx = context(&fake, tmp.path());
    ctx.execute(install()).unwrap();
    std::fs::write(tmp.path().join("keep"), "data").unwrap();
    fake.0
        .borrow_mut()
        .pid_responses
        .extend([Some(42), Some(42), None]);
    {
        let mut state = fake.0.borrow_mut();
        state.pid = Some(42);
    }
    assert_eq!(
        ctx.execute(ServiceCommand::Restart).unwrap()["running"],
        true
    );
    let calls = fake.0.borrow().calls.clone();
    let run = calls.iter().rposition(|v| v == "/Run").unwrap();
    let stop = calls.iter().position(|v| v == "graceful-stop").unwrap();
    assert!(stop < run);
    assert!(calls[stop + 1..run].iter().filter(|v| *v == "pid").count() >= 2);
    assert!(!calls.iter().any(|v| v == "/End"));
    ctx.execute(ServiceCommand::Uninstall).unwrap();
    assert!(!fake.0.borrow().calls.iter().any(|v| v == "/End"));
    assert_eq!(
        std::fs::read_to_string(tmp.path().join("keep")).unwrap(),
        "data"
    );
}
#[test]
fn new_instance_before_restart_or_uninstall_is_not_mutated() {
    for command in [ServiceCommand::Restart, ServiceCommand::Uninstall] {
        let tmp = temp();
        let fake = Fake::default();
        let ctx = context(&fake, tmp.path());
        ctx.execute(install()).unwrap();
        let previous_calls = fake.0.borrow().calls.len();
        fake.0
            .borrow_mut()
            .pid_responses
            .extend([Some(42), None, Some(99)]);
        let err = ctx.execute(command).unwrap_err();
        assert!(err.contains("running instance"), "{err}");
        let state = fake.0.borrow();
        let subsequent = &state.calls[previous_calls..];
        assert!(subsequent.iter().any(|v| v == "graceful-stop"));
        assert!(
            !subsequent
                .iter()
                .any(|v| matches!(v.as_str(), "/End" | "/Run" | "/Delete"))
        );
    }
}
#[test]
fn timeout_or_foreign_host_never_ends_task() {
    let tmp = temp();
    let fake = Fake::default();
    let ctx = context(&fake, tmp.path());
    ctx.execute(install()).unwrap();
    fake.0.borrow_mut().refuse_stop = true;
    assert!(ctx.execute(ServiceCommand::Restart).is_err());
    assert!(!mutations(&fake).contains(&"/End".to_owned()));
    fake.0.borrow_mut().host_pid = 99;
    assert!(ctx.execute(ServiceCommand::Uninstall).is_err());
    assert!(!mutations(&fake).contains(&"/End".to_owned()));
    assert!(!mutations(&fake).contains(&"/Delete".to_owned()));
}
#[test]
fn lingering_scheduler_pid_refuses_end() {
    let tmp = temp();
    let fake = Fake::default();
    let ctx = context(&fake, tmp.path());
    ctx.execute(install()).unwrap();
    fake.0.borrow_mut().keep_pid = true;
    assert!(ctx.execute(ServiceCommand::Uninstall).is_err());
    assert!(!mutations(&fake).contains(&"/End".to_owned()));
    assert!(!mutations(&fake).contains(&"/Delete".to_owned()));
}

fn update_fixture(tmp: &Path, fake: &Fake) -> (PathBuf, PathBuf, PathBuf) {
    let prefix = tmp.join("prefix");
    let old = prefix.join("versions/old/goat2-host.exe");
    let new = prefix.join("versions/new/goat2-host.exe");
    for path in [&old, &new] {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, b"binary").unwrap();
    }
    let old = std::fs::canonicalize(old).unwrap();
    let new = std::fs::canonicalize(new).unwrap();
    let mut ctx = context(fake, tmp);
    ctx.spec.exe = old.clone();
    let mut state = fake.0.borrow_mut();
    state.xml = Some(super::super::render_task(&ctx.spec, &ctx.account).unwrap());
    state.pid = Some(42);
    state.host_pid = 42;
    state.last_pid = 42;
    state.version = "old".into();
    (prefix, old, new)
}

/// The old task's command may be the verbatim canonical path (written by older builds) or the
/// plain one (written by this build, the installer or a person, as on DESKTOP-7ITA50E, whose
/// every update failed "installed executable path is not canonical"): both update, and the new
/// task gets the plain path.
#[test]
fn update_replaces_only_owned_task_and_verifies_new_pid_and_version() {
    for plain_old_command in [false, true] {
        update_replaces_owned_task(plain_old_command);
    }
}

fn update_replaces_owned_task(plain_old_command: bool) {
    let tmp = temp();
    let fake = Fake::default();
    let (prefix, old, new) = update_fixture(tmp.path(), &fake);
    if plain_old_command {
        let mut ctx = context(&fake, tmp.path());
        ctx.spec.exe = task::plain_windows_path(&old);
        let xml = super::super::render_task(&ctx.spec, &ctx.account).unwrap();
        fake.0.borrow_mut().xml = Some(xml);
    }
    let report = update_with(
        &fake,
        tmp.path(),
        &prefix,
        &new,
        "new",
        "S-1-5-21-123",
        "S-1-5-21-123",
    )
    .unwrap();
    assert_eq!(report["mainPid"], 43);
    assert_eq!(report["server"]["version"], "new");
    let state = fake.0.borrow();
    // The versioned task moved to the stable path, which points at the new version.
    let stable = stable_of(&prefix, tmp.path());
    assert_eq!(
        task::task_executable(state.xml.as_ref().unwrap()).unwrap(),
        stable.exe
    );
    assert_eq!(
        state.links.get(&stable.link),
        Some(&task::plain_windows_path(new.parent().unwrap()))
    );
    let stop = state
        .calls
        .iter()
        .position(|v| v == "graceful-stop")
        .unwrap();
    let point = state.calls.iter().position(|v| v == "point").unwrap();
    let create = state.calls.iter().position(|v| v == "/Create").unwrap();
    let run = state.calls.iter().position(|v| v == "/Run").unwrap();
    assert!(stop < point && point < create && create < run);
    assert!(!state.calls.iter().any(|v| v == "/End"));
}

#[test]
fn update_inspects_a_lost_stop_response_before_replacing() {
    let tmp = temp();
    let fake = Fake::default();
    let (prefix, _, new) = update_fixture(tmp.path(), &fake);
    fake.0.borrow_mut().stop_response_lost = true;
    let report = update_with(
        &fake,
        tmp.path(),
        &prefix,
        &new,
        "new",
        "S-1-5-21-123",
        "S-1-5-21-123",
    )
    .unwrap();
    assert_eq!(report["server"]["version"], "new");
    assert_eq!(report["mainPid"], 43);
    assert_eq!(mutations(&fake), ["/Create", "/Run"]);
}

#[test]
fn update_reports_uncertain_stop_when_inspection_fails_or_pid_lingers() {
    for inspection_failure in [true, false] {
        let tmp = temp();
        let fake = Fake::default();
        let (prefix, _, new) = update_fixture(tmp.path(), &fake);
        let original = fake.0.borrow().xml.clone();
        {
            let mut state = fake.0.borrow_mut();
            state.stop_response_lost = true;
            state.fail_inspection_after_stop = inspection_failure;
            state.linger_pid_after_stop = !inspection_failure;
        }
        let err = update_with(
            &fake,
            tmp.path(),
            &prefix,
            &new,
            "new",
            "S-1-5-21-123",
            "S-1-5-21-123",
        )
        .unwrap_err();
        assert!(
            err.contains("stop outcome is uncertain")
                && err.contains("goat2-host service status --data-dir '")
                && err.contains("schtasks.exe /Query /TN '")
                && err.contains("FromBase64String")
                && err.contains("schtasks.exe /Create")
                && err.contains("schtasks.exe /Run"),
            "{err}"
        );
        assert_eq!(fake.0.borrow().xml, original);
        assert!(mutations(&fake).is_empty());
    }
}

#[test]
fn recovery_commands_quote_powershell_arguments() {
    let commands = recovery_commands(
        Path::new("C:\\Users\\O'Brien\\goat data"),
        "task's name",
        "xml",
        true,
        None,
    );
    assert!(
        commands.contains("goat2-host service status --data-dir 'C:\\Users\\O''Brien\\goat data'")
    );
    assert!(commands.contains("schtasks.exe /Query /TN 'task''s name' /V"));
    assert!(commands.contains("schtasks.exe /Run /TN 'task''s name'"));
    // A task on the stable path is restored by the old build pointing it back; it is never
    // re-registered.
    let commands = recovery_commands(
        Path::new("C:\\Users\\O'Brien\\goat data"),
        "task's name",
        "xml",
        true,
        Some(Path::new("C:\\p\\versions\\v'1\\goat2-host.exe")),
    );
    assert!(commands.contains(
        "& 'C:\\p\\versions\\v''1\\goat2-host.exe' service install --no-start --data-dir 'C:\\Users\\O''Brien\\goat data'\nschtasks.exe /Run /TN 'task''s name'"
    ));
    assert!(!commands.contains("/Create"));
}

#[test]
fn update_aborts_when_old_service_remains_running_after_stop_error() {
    let tmp = temp();
    let fake = Fake::default();
    let (prefix, _, new) = update_fixture(tmp.path(), &fake);
    fake.0.borrow_mut().refuse_stop = true;
    let err = update_with(
        &fake,
        tmp.path(),
        &prefix,
        &new,
        "new",
        "S-1-5-21-123",
        "S-1-5-21-123",
    )
    .unwrap_err();
    assert!(
        err.contains("nothing was replaced, but the stop may still be pending")
            && err.contains("schtasks"),
        "{err}"
    );
    assert!(fake.0.borrow().calls.iter().any(|v| v == "stopping"));
    assert!(mutations(&fake).is_empty());
}

#[test]
fn update_waits_for_a_stopping_host_even_while_health_answers() {
    let tmp = temp();
    let fake = Fake::default();
    let (prefix, _, new) = update_fixture(tmp.path(), &fake);
    {
        let mut state = fake.0.borrow_mut();
        state.refuse_stop = true;
        state.stopping_response = Some(Ok(true));
        state.exit_on_poll = true;
    }
    let report = update_with(
        &fake,
        tmp.path(),
        &prefix,
        &new,
        "new",
        "S-1-5-21-123",
        "S-1-5-21-123",
    )
    .unwrap();
    assert_eq!(report["server"]["version"], "new");
    assert!(fake.0.borrow().calls.iter().any(|v| v == "wait"));
    assert_eq!(mutations(&fake), ["/Create", "/Run"]);
}

#[test]
fn update_waits_for_exit_when_stopping_probe_has_no_response() {
    let tmp = temp();
    let fake = Fake::default();
    let (prefix, _, new) = update_fixture(tmp.path(), &fake);
    {
        let mut state = fake.0.borrow_mut();
        state.refuse_stop = true;
        state.stopping_response = Some(Err("no response".into()));
        state.exit_on_poll = true;
    }
    let report = update_with(
        &fake,
        tmp.path(),
        &prefix,
        &new,
        "new",
        "S-1-5-21-123",
        "S-1-5-21-123",
    )
    .unwrap();
    assert_eq!(report["server"]["version"], "new");
    assert!(fake.0.borrow().calls.iter().any(|v| v == "wait"));
    assert_eq!(mutations(&fake), ["/Create", "/Run"]);
}

#[test]
fn update_stopped_task_probes_and_starts_without_stopping_any_host() {
    let tmp = temp();
    let fake = Fake::default();
    let (prefix, _, new) = update_fixture(tmp.path(), &fake);
    {
        let mut state = fake.0.borrow_mut();
        state.pid = None;
        state.host_pid = 0;
    }
    let report = update_with(
        &fake,
        tmp.path(),
        &prefix,
        &new,
        "new",
        "S-1-5-21-123",
        "S-1-5-21-123",
    )
    .unwrap();
    assert_eq!(report["mainPid"], 43);
    assert_eq!(report["server"]["version"], "new");
    let state = fake.0.borrow();
    let create = state.calls.iter().position(|v| v == "/Create").unwrap();
    let run = state.calls.iter().position(|v| v == "/Run").unwrap();
    assert!(state.calls[..create].iter().any(|v| v == "probe-host"));
    assert!(
        state.calls[create + 1..run]
            .iter()
            .any(|v| v == "probe-host")
    );
    assert!(
        !state
            .calls
            .iter()
            .any(|v| v == "graceful-stop" || v == "/End")
    );
}

#[test]
fn status_for_update_reports_only_verified_registered_executable() {
    let tmp = temp();
    let fake = Fake::default();
    let (prefix, old, new) = update_fixture(tmp.path(), &fake);
    let status = |fake: &Fake| {
        status_for_update_with(fake, tmp.path(), &prefix, "S-1-5-21-123", "S-1-5-21-123")
    };
    assert_eq!(
        status(&fake).unwrap()["registeredExe"],
        json!(task::plain_windows_path(&old))
    );
    fake.0.borrow_mut().loaded_exe = Some(new);
    assert!(
        status(&fake)
            .unwrap_err()
            .contains("does not match registration")
    );
    {
        let mut state = fake.0.borrow_mut();
        state.pid = None;
        state.host_pid = 0;
    }
    assert_eq!(
        status(&fake).unwrap()["registeredExe"],
        json!(task::plain_windows_path(&old))
    );
    fake.0.borrow_mut().xml = Some("<Task/>".into());
    assert!(status(&fake).is_err());
}

/// A server that no scheduled task runs (started by hand or over SSH): the updater
/// restarts it only when the status names it. Without it `update --yes --restart-unmanaged` reported success
/// and left the old server running.
#[test]
fn status_for_update_without_a_task_names_the_running_server() {
    let tmp = temp();
    let fake = Fake::default();
    let (prefix, _, _) = update_fixture(tmp.path(), &fake);
    {
        let mut state = fake.0.borrow_mut();
        state.xml = None;
        state.pid = None;
    }
    let status = |fake: &Fake| {
        status_for_update_with(fake, tmp.path(), &prefix, "S-1-5-21-123", "S-1-5-21-123").unwrap()
    };
    let running = status(&fake);
    assert_eq!(running["installed"], false);
    assert_eq!(running["running"], false, "no service runs");
    assert_eq!(running["server"]["running"], true);
    assert_eq!(running["server"]["owner"], "service");
    assert_eq!(running["server"]["pid"], 42);
    assert_eq!(running["server"]["version"], "old");
    assert!(crate::update::restarts_unmanaged(true, &running));
    assert!(!crate::update::restarts_unmanaged(false, &running));
    // The GOAT app's own server, kept in the background: the app replaces it with the one it ships.
    let mut kept = running.clone();
    kept["server"]["ownerId"] = "app-1".into();
    assert!(!crate::update::restarts_unmanaged(true, &kept));

    fake.0.borrow_mut().host_pid = 0;
    let stopped = status(&fake);
    assert_eq!(stopped["server"]["running"], false);
    assert!(!crate::update::restarts_unmanaged(true, &stopped));
}
#[test]
fn update_stopped_task_restores_exact_definition_after_start_failure() {
    let tmp = temp();
    let fake = Fake::default();
    let (prefix, _, new) = update_fixture(tmp.path(), &fake);
    let original = fake.0.borrow().xml.clone();
    {
        let mut state = fake.0.borrow_mut();
        state.pid = None;
        state.host_pid = 0;
        state.run_failures.push_back(true);
    }
    let err = update_with(
        &fake,
        tmp.path(),
        &prefix,
        &new,
        "new",
        "S-1-5-21-123",
        "S-1-5-21-123",
    )
    .unwrap_err();
    assert!(
        err.contains(
            "update failed: scripted run failure; rolled back to old; service remains stopped"
        ),
        "{err}"
    );
    let state = fake.0.borrow();
    assert_eq!(state.xml, original);
    assert_eq!(state.pid, None);
    assert_eq!(state.host_pid, 0);
    assert_eq!(state.calls.iter().filter(|v| *v == "/Run").count(), 1);
    assert_eq!(state.calls.iter().filter(|v| *v == "/Create").count(), 2);
}

#[test]
fn update_stopped_task_reports_restore_failure_and_exact_recovery() {
    let tmp = temp();
    let fake = Fake::default();
    let (prefix, _, new) = update_fixture(tmp.path(), &fake);
    let original = fake.0.borrow().xml.clone().unwrap();
    {
        let mut state = fake.0.borrow_mut();
        state.pid = None;
        state.host_pid = 0;
        state.run_failures.push_back(true);
        state.create_failures.extend([false, true]);
    }
    let err = update_with(
        &fake,
        tmp.path(),
        &prefix,
        &new,
        "new",
        "S-1-5-21-123",
        "S-1-5-21-123",
    )
    .unwrap_err();
    let encoded =
        base64::engine::general_purpose::STANDARD.encode(super::super::task_xml_utf16(&original));
    let path = tmp
        .path()
        .join("goat2-recovery-task.xml")
        .to_string_lossy()
        .replace('\'', "''");
    let name = super::super::windows_task_name(tmp.path()).replace('\'', "''");
    assert!(err.contains("update failed: scripted run failure; rollback refused or failed: scripted registration failure"), "{err}");
    assert!(err.contains(&format!("[IO.File]::WriteAllBytes('{path}', [Convert]::FromBase64String('{encoded}'))\nschtasks.exe /Create /TN '{name}' /XML '{path}' /F")), "{err}");
    assert!(!err.contains("schtasks.exe /Run"));
}

#[test]
fn update_stopped_task_refuses_ambiguous_or_foreign_state() {
    for scenario in 0..4 {
        let tmp = temp();
        let fake = Fake::default();
        let (prefix, _, new) = update_fixture(tmp.path(), &fake);
        {
            let mut state = fake.0.borrow_mut();
            state.pid = None;
            state.host_pid = 0;
            match scenario {
                0 => state.host_pid = 99,
                1 => state.scheduler_running = true,
                2 => state
                    .absence_results
                    .push_back(Err("store lock held or host record unreadable".into())),
                _ => state.pid_responses.extend([None, Some(99)]),
            }
        }
        assert!(
            update_with(
                &fake,
                tmp.path(),
                &prefix,
                &new,
                "new",
                "S-1-5-21-123",
                "S-1-5-21-123"
            )
            .is_err()
        );
        let state = fake.0.borrow();
        assert!(
            !state
                .calls
                .iter()
                .any(|v| matches!(v.as_str(), "graceful-stop" | "/Create" | "/Run" | "/End"))
        );
    }
}

#[test]
fn update_stopped_task_refuses_start_and_rollback_if_host_appears() {
    let tmp = temp();
    let fake = Fake::default();
    let (prefix, _, new) = update_fixture(tmp.path(), &fake);
    {
        let mut state = fake.0.borrow_mut();
        state.pid = None;
        state.host_pid = 0;
        state.absence_results.extend([
            Ok(()),
            Ok(()),
            Ok(()),
            Err("store lock held".into()),
            Err("store lock held".into()),
        ]);
    }
    let err = update_with(
        &fake,
        tmp.path(),
        &prefix,
        &new,
        "new",
        "S-1-5-21-123",
        "S-1-5-21-123",
    )
    .unwrap_err();
    assert!(err.contains("rollback refused"), "{err}");
    let state = fake.0.borrow();
    assert_eq!(state.calls.iter().filter(|v| *v == "/Create").count(), 1);
    assert!(
        !state
            .calls
            .iter()
            .any(|v| matches!(v.as_str(), "graceful-stop" | "/Run" | "/End"))
    );
}

#[test]
fn update_refuses_foreign_task_host_and_changed_pid_before_stop() {
    for scenario in 0..4 {
        let tmp = temp();
        let fake = Fake::default();
        let (prefix, _, new) = update_fixture(tmp.path(), &fake);
        {
            let mut state = fake.0.borrow_mut();
            match scenario {
                0 => state.xml = Some(state.xml.as_ref().unwrap().replace("--wait", "--evil")),
                1 => state.host_pid = 99,
                2 => state.pid_responses.extend([Some(42), Some(99)]),
                _ => {
                    state.xml = Some(
                        state
                            .xml
                            .as_ref()
                            .unwrap()
                            .replace("goat2-host.exe", "foreign.exe"),
                    )
                }
            }
        }
        assert!(
            update_with(
                &fake,
                tmp.path(),
                &prefix,
                &new,
                "new",
                "S-1-5-21-123",
                "S-1-5-21-123"
            )
            .is_err()
        );
        let state = fake.0.borrow();
        assert!(
            !state
                .calls
                .iter()
                .any(|v| matches!(v.as_str(), "graceful-stop" | "/Create" | "/Run" | "/End"))
        );
    }
}

#[test]
fn update_restores_old_definition_after_failed_start_if_idle() {
    let tmp = temp();
    let fake = Fake::default();
    let (prefix, old, new) = update_fixture(tmp.path(), &fake);
    fake.0.borrow_mut().run_failures.extend([true, false]);
    let err = update_with(
        &fake,
        tmp.path(),
        &prefix,
        &new,
        "new",
        "S-1-5-21-123",
        "S-1-5-21-123",
    )
    .unwrap_err();
    assert!(err.contains("rolled back to old"), "{err}");
    let state = fake.0.borrow();
    assert_eq!(
        task::task_executable(state.xml.as_ref().unwrap()).unwrap(),
        old
    );
    assert_eq!(state.calls.iter().filter(|v| *v == "/Create").count(), 2);
}

#[test]
fn update_wrong_version_stops_verified_replacement_and_restores_old() {
    let tmp = temp();
    let fake = Fake::default();
    let (prefix, _, new) = update_fixture(tmp.path(), &fake);
    fake.0.borrow_mut().new_version_override = Some("other".into());
    let err = update_with(
        &fake,
        tmp.path(),
        &prefix,
        &new,
        "new",
        "S-1-5-21-123",
        "S-1-5-21-123",
    )
    .unwrap_err();
    assert!(
        err.contains("unexpected version") && err.contains("rolled back to old"),
        "{err}"
    );
    let state = fake.0.borrow();
    assert_eq!(
        state.calls.iter().filter(|v| *v == "graceful-stop").count(),
        2
    );
    assert_eq!(
        task::task_executable(state.xml.as_ref().unwrap())
            .unwrap()
            .parent()
            .unwrap()
            .file_name()
            .unwrap(),
        "old"
    );
}
#[test]
fn update_registration_failure_restarts_original_service() {
    let tmp = temp();
    let fake = Fake::default();
    let (prefix, _, new) = update_fixture(tmp.path(), &fake);
    let original = fake.0.borrow().xml.clone();
    fake.0.borrow_mut().create_failures.push_back(true);
    let err = update_with(
        &fake,
        tmp.path(),
        &prefix,
        &new,
        "new",
        "S-1-5-21-123",
        "S-1-5-21-123",
    )
    .unwrap_err();
    assert!(
        err.contains("scripted registration failure") && err.contains("rolled back to old"),
        "{err}"
    );
    let state = fake.0.borrow();
    assert_eq!(state.xml, original);
    assert_eq!(state.pid, Some(43));
    assert_eq!(state.version, "old");
}

#[test]
fn update_reports_both_failures_and_recovery_commands() {
    let tmp = temp();
    let fake = Fake::default();
    let (prefix, _, new) = update_fixture(tmp.path(), &fake);
    fake.0.borrow_mut().run_failures.extend([true, true]);
    let err = update_with(
        &fake,
        tmp.path(),
        &prefix,
        &new,
        "new",
        "S-1-5-21-123",
        "S-1-5-21-123",
    )
    .unwrap_err();
    assert!(
        err.contains("update failed: scripted run failure")
            && err.contains("rollback refused or failed: scripted run failure"),
        "{err}"
    );
    assert!(
        err.contains("FromBase64String")
            && err.contains("schtasks.exe /Create")
            && err.contains("schtasks.exe /Run"),
        "{err}"
    );
    assert_eq!(
        fake.0
            .borrow()
            .calls
            .iter()
            .filter(|v| *v == "/Run")
            .count(),
        2
    );
}
/// A prefix holding the versions old, new and third (each a goat2-host.exe file).
fn versions(tmp: &Path) -> PathBuf {
    let prefix = tmp.join("prefix");
    for version in ["old", "new", "third"] {
        let dir = prefix.join("versions").join(version);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("goat2-host.exe"), b"binary").unwrap();
    }
    prefix
}
fn version_dir(prefix: &Path, version: &str) -> PathBuf {
    canonical_prefix(prefix)
        .unwrap()
        .join("versions")
        .join(version)
}
/// The task the old build installs: the stable path pointed at old, running as pid 42.
fn stable_fixture(tmp: &Path, fake: &Fake) -> PathBuf {
    let prefix = versions(tmp);
    managed_context(fake, tmp, &prefix, "old")
        .execute(install())
        .unwrap();
    prefix
}
fn calls_of(fake: &Fake, call: &str) -> usize {
    fake.0.borrow().calls.iter().filter(|c| *c == call).count()
}
const S: &str = "S-1-5-21-123";

/// #4763: a first install that registered its task and pointed the stable path, then failed,
/// returned early from its undo and left both behind ("the previous service was left as it
/// was"). It now deletes exactly the task it registered and removes the junction it made.
#[test]
fn a_failed_first_install_removes_its_task_and_junction() {
    let tmp = temp();
    let fake = Fake::default();
    let prefix = versions(tmp.path());
    // Queries: original, before /Create, the created readback, then the check that fails.
    fake.0
        .borrow_mut()
        .xml_query_failures
        .extend([false, false, false, true]);
    let err = managed_context(&fake, tmp.path(), &prefix, "old")
        .execute(install())
        .unwrap_err();
    assert!(err.contains("cannot inspect scheduled task"), "{err}");
    let state = fake.0.borrow();
    assert_eq!(state.xml, None, "{err}");
    assert_eq!(state.links.get(&stable_of(&prefix, tmp.path()).link), None);
    assert!(
        state.calls.iter().filter(|c| *c == "/Delete").count() == 1,
        "{:?}",
        state.calls
    );
}

/// #4763: uninstall left `<prefix>\current\<unit>` behind; it removes the install's junction, and an
/// uninstall that finds no task still removes a junction a failed earlier uninstall left.
#[test]
fn uninstall_removes_the_stable_path_junction() {
    let tmp = temp();
    let fake = Fake::default();
    let prefix = stable_fixture(tmp.path(), &fake);
    let link = stable_of(&prefix, tmp.path()).link;
    assert!(fake.0.borrow().links.contains_key(&link));
    let ctx = managed_context(&fake, tmp.path(), &prefix, "old");
    let report = ctx.execute(ServiceCommand::Uninstall).unwrap();
    assert_eq!(report["installed"], false);
    assert!(!fake.0.borrow().links.contains_key(&link));

    fake.0
        .borrow_mut()
        .links
        .insert(link.clone(), version_dir(&prefix, "old"));
    ctx.execute(ServiceCommand::Uninstall).unwrap();
    assert!(!fake.0.borrow().links.contains_key(&link));

    // A junction that points outside this install is never removed.
    fake.0
        .borrow_mut()
        .links
        .insert(link.clone(), tmp.path().join("elsewhere"));
    assert!(ctx.execute(ServiceCommand::Uninstall).is_err());
    assert!(fake.0.borrow().links.contains_key(&link));
}

/// #4263: the task one build of an install registered was "foreign or changed" to every other
/// build, so goat2-host service status from the next release refused it. Every build of the
/// install recognizes its task, on the stable path or on a version folder of the same install;
/// another install's task stays foreign.
#[test]
fn every_build_of_one_install_recognizes_its_task() {
    let tmp = temp();
    let fake = Fake::default();
    let prefix = stable_fixture(tmp.path(), &fake);
    let newer = managed_context(&fake, tmp.path(), &prefix, "new");
    let report = newer.execute(ServiceCommand::Status).unwrap();
    assert_eq!(report["installed"], true);
    assert_eq!(report["running"], true);
    assert_eq!(
        report["registeredExe"],
        json!(stable_of(&prefix, tmp.path()).exe)
    );
    assert_eq!(report["problems"], json!([]));

    // A task an older build registered on its version folder: ours, to be moved once.
    let mut legacy = context(&fake, tmp.path());
    legacy.spec.exe = version_dir(&prefix, "old").join("goat2-host.exe");
    fake.0.borrow_mut().xml =
        Some(super::super::render_task(&legacy.spec, &legacy.account).unwrap());
    let report = newer.execute(ServiceCommand::Status).unwrap();
    assert_eq!(report["installed"], true);
    assert_eq!(report["problems"], json!(["service-versioned-path"]));

    // Another install's version folder is not this install's task.
    let other = versions(&tmp.path().join("elsewhere"));
    legacy.spec.exe = version_dir(&other, "old").join("goat2-host.exe");
    fake.0.borrow_mut().xml =
        Some(super::super::render_task(&legacy.spec, &legacy.account).unwrap());
    for command in [
        ServiceCommand::Status,
        ServiceCommand::Restart,
        ServiceCommand::Uninstall,
        install(),
    ] {
        let err = newer.execute(command).unwrap_err();
        assert!(err.contains("foreign or changed"), "{err}");
    }
    assert_eq!(mutations(&fake), ["/Create", "/Run"]);
}

#[test]
fn a_managed_install_registers_the_stable_path_pointed_at_its_version() {
    let tmp = temp();
    let fake = Fake::default();
    let prefix = stable_fixture(tmp.path(), &fake);
    let stable = stable_of(&prefix, tmp.path());
    let state = fake.0.borrow();
    assert_eq!(
        task::task_executable(state.xml.as_ref().unwrap()).unwrap(),
        stable.exe
    );
    assert_eq!(
        state.links.get(&stable.link),
        Some(&version_dir(&prefix, "old"))
    );
    assert_eq!(state.version, "old");
    let at = |call: &str| state.calls.iter().position(|c| c == call).unwrap();
    assert!(at("point") < at("/Create") && at("/Create") < at("/Run"));
}

/// A standard token may not rewrite a task an administrator session registered (scripted here
/// as a /Create that always fails): installing another build of the install stops the service,
/// repoints the junction and starts it again without registering the task.
#[test]
fn installing_another_build_repoints_without_registering_the_task() {
    let tmp = temp();
    let fake = Fake::default();
    let prefix = stable_fixture(tmp.path(), &fake);
    let before = fake.0.borrow().xml.clone();
    fake.0.borrow_mut().create_failures.extend([true; 4]);
    let report = managed_context(&fake, tmp.path(), &prefix, "new")
        .execute(install())
        .unwrap();
    assert_eq!(report["server"]["version"], "new");
    assert_eq!(mutations(&fake), ["/Create", "/Run", "/Run"]);
    let state = fake.0.borrow();
    assert_eq!(state.xml, before);
    assert_eq!(
        state.links.get(&stable_of(&prefix, tmp.path()).link),
        Some(&version_dir(&prefix, "new"))
    );
    let stop = state
        .calls
        .iter()
        .position(|c| c == "graceful-stop")
        .unwrap();
    let point = state.calls.iter().rposition(|c| c == "point").unwrap();
    let run = state.calls.iter().rposition(|c| c == "/Run").unwrap();
    assert!(stop < point && point < run);
}

/// The installer registers with --no-start while the service runs: the junction under a
/// running host is left alone and the result says how to switch.
#[test]
fn install_no_start_never_repoints_a_running_service() {
    let tmp = temp();
    let fake = Fake::default();
    let prefix = stable_fixture(tmp.path(), &fake);
    let report = managed_context(&fake, tmp.path(), &prefix, "new")
        .execute(ServiceCommand::Install {
            no_start: true,
            allow_dev_binary: true,
        })
        .unwrap();
    assert_eq!(report["running"], true);
    let warning = report["warnings"][0].as_str().unwrap();
    assert!(
        warning.contains("keeps its version") && warning.contains("service install"),
        "{warning}"
    );
    assert_eq!(calls_of(&fake, "point"), 1);
    assert_eq!(mutations(&fake), ["/Create", "/Run"]);
    assert_eq!(
        fake.0
            .borrow()
            .links
            .get(&stable_of(&prefix, tmp.path()).link),
        Some(&version_dir(&prefix, "old"))
    );
}

/// --no-start over a running versioned task moves it to the stable path (as it re-registered
/// the task before), pointed at the new version for its next start; the host keeps running.
#[test]
fn install_no_start_moves_a_running_versioned_task_to_the_stable_path() {
    let tmp = temp();
    let fake = Fake::default();
    let prefix = versions(tmp.path());
    let mut legacy = context(&fake, tmp.path());
    legacy.spec.exe = version_dir(&prefix, "old").join("goat2-host.exe");
    {
        let mut state = fake.0.borrow_mut();
        state.xml = Some(super::super::render_task(&legacy.spec, &legacy.account).unwrap());
        state.pid = Some(42);
        state.host_pid = 42;
        state.last_pid = 42;
        state.version = "old".into();
    }
    let report = managed_context(&fake, tmp.path(), &prefix, "new")
        .execute(ServiceCommand::Install {
            no_start: true,
            allow_dev_binary: true,
        })
        .unwrap();
    assert_eq!(report["mainPid"], 42);
    assert_eq!(report["problems"], json!([]));
    let stable = stable_of(&prefix, tmp.path());
    let state = fake.0.borrow();
    assert_eq!(
        task::task_executable(state.xml.as_ref().unwrap()).unwrap(),
        stable.exe
    );
    assert_eq!(
        state.links.get(&stable.link),
        Some(&version_dir(&prefix, "new"))
    );
    assert!(!state.calls.iter().any(|c| c == "graceful-stop"));
    drop(state);
    assert_eq!(mutations(&fake), ["/Create"]);
}

/// The unelevated update #4263 needed: a task on the stable path is updated by repointing its
/// junction, release after release; Task Scheduler is never asked for a new definition.
#[test]
fn update_of_a_stable_task_repoints_and_never_registers() {
    let tmp = temp();
    let fake = Fake::default();
    let prefix = stable_fixture(tmp.path(), &fake);
    let before = fake.0.borrow().xml.clone();
    fake.0.borrow_mut().create_failures.extend([true; 4]);
    for (version, pid) in [("new", 43), ("third", 44)] {
        let exe = prefix.join("versions").join(version).join("goat2-host.exe");
        let report = update_with(&fake, tmp.path(), &prefix, &exe, version, S, S).unwrap();
        assert_eq!(report["server"]["version"], version);
        assert_eq!(report["mainPid"], pid);
        assert_eq!(
            fake.0
                .borrow()
                .links
                .get(&stable_of(&prefix, tmp.path()).link),
            Some(&version_dir(&prefix, version))
        );
    }
    assert_eq!(fake.0.borrow().xml, before);
    assert_eq!(mutations(&fake), ["/Create", "/Run", "/Run", "/Run"]);
    let status = status_for_update_with(&fake, tmp.path(), &prefix, S, S).unwrap();
    assert_eq!(
        status["registeredExe"],
        json!(stable_of(&prefix, tmp.path()).exe)
    );
    assert_eq!(
        status["versionExe"],
        json!(version_dir(&prefix, "third").join("goat2-host.exe"))
    );
    fake.0.borrow_mut().loaded_exe = Some(version_dir(&prefix, "new").join("goat2-host.exe"));
    let err = status_for_update_with(&fake, tmp.path(), &prefix, S, S).unwrap_err();
    assert!(err.contains("does not match registration"), "{err}");
}

/// A versioned task is moved to the stable path by its first update; later updates only
/// repoint the junction.
#[test]
fn update_moves_a_versioned_task_to_the_stable_path_once() {
    let tmp = temp();
    let fake = Fake::default();
    let (prefix, _, new) = update_fixture(tmp.path(), &fake);
    update_with(&fake, tmp.path(), &prefix, &new, "new", S, S).unwrap();
    let third = prefix.join("versions/third/goat2-host.exe");
    std::fs::create_dir_all(third.parent().unwrap()).unwrap();
    std::fs::write(&third, b"binary").unwrap();
    let report = update_with(&fake, tmp.path(), &prefix, &third, "third", S, S).unwrap();
    assert_eq!(report["server"]["version"], "third");
    assert_eq!(calls_of(&fake, "/Create"), 1);
    assert_eq!(calls_of(&fake, "point"), 2);
}

/// Task Scheduler refuses to move a task an administrator session registered: the update rolls
/// back to the untouched old task (the junction it made is removed again) and names the one
/// elevated step.
#[test]
fn a_refused_move_to_the_stable_path_rolls_back_and_names_the_elevated_step() {
    let tmp = temp();
    let fake = Fake::default();
    let (prefix, _, new) = update_fixture(tmp.path(), &fake);
    let original = fake.0.borrow().xml.clone();
    fake.0.borrow_mut().create_failures.push_back(true);
    let err = update_with(&fake, tmp.path(), &prefix, &new, "new", S, S).unwrap_err();
    assert!(
        err.contains("rolled back to old")
            && err.contains("elevated PowerShell")
            && err.contains("service install --data-dir"),
        "{err}"
    );
    let state = fake.0.borrow();
    assert_eq!(state.xml, original);
    assert_eq!(state.links.get(&stable_of(&prefix, tmp.path()).link), None);
    assert!(state.calls.iter().any(|c| c == "unlink"));
    assert_eq!(state.version, "old");
    assert_eq!(state.pid, Some(43));
}

/// A replacement that reports another version is stopped and the junction points back at the
/// old version, which runs again; the task is never registered.
#[test]
fn a_failed_stable_update_points_the_junction_back() {
    let tmp = temp();
    let fake = Fake::default();
    let prefix = stable_fixture(tmp.path(), &fake);
    let before = fake.0.borrow().xml.clone();
    fake.0.borrow_mut().new_version_override = Some("wrong".into());
    let new = prefix.join("versions/new/goat2-host.exe");
    let err = update_with(&fake, tmp.path(), &prefix, &new, "new", S, S).unwrap_err();
    assert!(err.contains("rolled back to old"), "{err}");
    let state = fake.0.borrow();
    assert_eq!(state.xml, before);
    assert_eq!(
        state.links.get(&stable_of(&prefix, tmp.path()).link),
        Some(&version_dir(&prefix, "old"))
    );
    assert_eq!(state.version, "old");
    drop(state);
    assert_eq!(mutations(&fake), ["/Create", "/Run", "/Run", "/Run"]);
}

/// The stable path is replaced by something other than its junction: the update refuses to
/// touch it and restarts the old service.
#[test]
fn a_stable_path_that_changed_refuses_the_switch() {
    let tmp = temp();
    let fake = Fake::default();
    let prefix = stable_fixture(tmp.path(), &fake);
    let new = prefix.join("versions/new/goat2-host.exe");
    fake.0.borrow_mut().links.clear();
    let err = update_with(&fake, tmp.path(), &prefix, &new, "new", S, S).unwrap_err();
    assert!(err.contains("points at no version"), "{err}");
    assert_eq!(calls_of(&fake, "graceful-stop"), 0);
    assert_eq!(mutations(&fake), ["/Create", "/Run"]);
}
/// Review R1 P1: installing over a running versioned task registers before it stops anything,
/// so a refused registration (a task an administrator session registered) leaves the service
/// running as it was and removes the junction the install made.
#[test]
fn a_refused_install_leaves_the_running_service_alone() {
    let tmp = temp();
    let fake = Fake::default();
    let (prefix, _, _) = update_fixture(tmp.path(), &fake);
    let original = fake.0.borrow().xml.clone();
    fake.0.borrow_mut().create_failures.push_back(true);
    let err = managed_context(&fake, tmp.path(), &prefix, "new")
        .execute(install())
        .unwrap_err();
    assert!(
        err.contains("elevated PowerShell") && err.contains("left as it was"),
        "{err}"
    );
    let state = fake.0.borrow();
    assert_eq!(state.xml, original);
    assert_eq!(state.pid, Some(42));
    assert_eq!(state.links.get(&stable_of(&prefix, tmp.path()).link), None);
    assert!(!state.calls.iter().any(|c| c == "graceful-stop"));
}

/// Review R1 P1: a new build that does not start after the switch is undone: the junction
/// points back and the version that ran before runs again.
#[test]
fn a_failed_start_after_install_restores_the_previous_service() {
    let tmp = temp();
    let fake = Fake::default();
    let prefix = stable_fixture(tmp.path(), &fake);
    fake.0.borrow_mut().run_failures.push_back(true);
    let err = managed_context(&fake, tmp.path(), &prefix, "new")
        .execute(install())
        .unwrap_err();
    assert!(err.contains("restored and restarted"), "{err}");
    let state = fake.0.borrow();
    assert_eq!(
        state.links.get(&stable_of(&prefix, tmp.path()).link),
        Some(&version_dir(&prefix, "old"))
    );
    assert_eq!(state.version, "old");
    assert!(state.pid.is_some());
}

/// Review R1 P1: Task Scheduler starts an instance while the junction is being repointed. The
/// checks after the switch find it; the rollback stops it, points the junction back and starts
/// the old version, so no host keeps running with another version's helpers.
#[test]
fn a_scheduler_start_during_the_switch_is_stopped_and_rolled_back() {
    let tmp = temp();
    let fake = Fake::default();
    let prefix = stable_fixture(tmp.path(), &fake);
    fake.0.borrow_mut().start_on_point = true;
    let new = prefix.join("versions/new/goat2-host.exe");
    let err = update_with(&fake, tmp.path(), &prefix, &new, "new", S, S).unwrap_err();
    assert!(err.contains("rolled back to old"), "{err}");
    assert_eq!(calls_of(&fake, "graceful-stop"), 2);
    let state = fake.0.borrow();
    assert_eq!(
        state.links.get(&stable_of(&prefix, tmp.path()).link),
        Some(&version_dir(&prefix, "old"))
    );
    assert_eq!(state.version, "old");
}

/// Review R1 P2: a junction at the stable path that points outside this install is not GOAT's:
/// install, update and status refuse it and never repoint or remove it.
#[test]
fn a_junction_pointing_outside_the_install_is_refused() {
    let tmp = temp();
    let fake = Fake::default();
    let prefix = stable_fixture(tmp.path(), &fake);
    let link = stable_of(&prefix, tmp.path()).link;
    let elsewhere = canonical_prefix(tmp.path()).unwrap().join("elsewhere");
    fake.0
        .borrow_mut()
        .links
        .insert(link.clone(), elsewhere.clone());
    let points = calls_of(&fake, "point");
    let err = managed_context(&fake, tmp.path(), &prefix, "new")
        .execute(install())
        .unwrap_err();
    assert!(err.contains("points outside this installation"), "{err}");
    let new = prefix.join("versions/new/goat2-host.exe");
    let err = update_with(&fake, tmp.path(), &prefix, &new, "new", S, S).unwrap_err();
    assert!(err.contains("points outside this installation"), "{err}");
    assert!(status_for_update_with(&fake, tmp.path(), &prefix, S, S).is_err());
    assert_eq!(calls_of(&fake, "point"), points);
    assert_eq!(calls_of(&fake, "graceful-stop"), 0);
    assert_eq!(fake.0.borrow().links.get(&link), Some(&elsewhere));
}
/// Review R2 P1: the original service's stop is refused or its response is lost after the
/// host exited. Install changes nothing else, never stops a second time and never calls the
/// original a replacement; it says how to check and restart.
#[test]
fn an_unconfirmed_stop_switches_nothing_and_never_stops_twice() {
    for lost_response in [false, true] {
        let tmp = temp();
        let fake = Fake::default();
        let prefix = stable_fixture(tmp.path(), &fake);
        {
            let mut state = fake.0.borrow_mut();
            state.refuse_stop = !lost_response;
            state.stop_response_lost = lost_response;
        }
        let err = managed_context(&fake, tmp.path(), &prefix, "new")
            .execute(install())
            .unwrap_err();
        assert!(
            err.contains("stop is unconfirmed") && err.contains("service restart"),
            "{err}"
        );
        assert_eq!(calls_of(&fake, "graceful-stop"), 1);
        assert_eq!(calls_of(&fake, "point"), 1);
        assert_eq!(mutations(&fake), ["/Create", "/Run"]);
        assert_eq!(
            fake.0
                .borrow()
                .links
                .get(&stable_of(&prefix, tmp.path()).link),
            Some(&version_dir(&prefix, "old"))
        );
    }
}

/// Review R2 P1: --no-start never repoints a task already on the stable path, running or not:
/// the scheduler may start it between any check and the switch, and --no-start has no later
/// check. The switch is left to install or update.
#[test]
fn install_no_start_never_repoints_a_stable_task() {
    let tmp = temp();
    let fake = Fake::default();
    let prefix = stable_fixture(tmp.path(), &fake);
    {
        let mut state = fake.0.borrow_mut();
        state.pid = None;
        state.host_pid = 0;
    }
    let report = managed_context(&fake, tmp.path(), &prefix, "new")
        .execute(ServiceCommand::Install {
            no_start: true,
            allow_dev_binary: true,
        })
        .unwrap();
    assert!(
        report["warnings"][0]
            .as_str()
            .unwrap()
            .contains("keeps its version")
    );
    assert_eq!(calls_of(&fake, "point"), 1);
    assert_eq!(
        fake.0
            .borrow()
            .links
            .get(&stable_of(&prefix, tmp.path()).link),
        Some(&version_dir(&prefix, "old"))
    );
}

/// Review R2 P2: a task someone replaced after the install registered its own is not
/// overwritten by the rollback.
#[test]
fn undo_never_replaces_a_task_changed_since_the_install() {
    let tmp = temp();
    let fake = Fake::default();
    let (prefix, _, _) = update_fixture(tmp.path(), &fake);
    // Another build of this install registered its own version folder meanwhile: still this
    // install's task, but not the definition the install made.
    let third = prefix.join("versions/third/goat2-host.exe");
    std::fs::create_dir_all(third.parent().unwrap()).unwrap();
    std::fs::write(&third, b"binary").unwrap();
    let mut other = context(&fake, tmp.path());
    other.spec.exe = version_dir(&prefix, "third").join("goat2-host.exe");
    let replaced = super::super::render_task(&other.spec, &other.account).unwrap();
    fake.0.borrow_mut().replace_xml_on_run = Some(replaced.clone());
    let err = managed_context(&fake, tmp.path(), &prefix, "new")
        .execute(install())
        .unwrap_err();
    assert!(err.contains("refusing to restore it"), "{err}");
    assert_eq!(fake.0.borrow().xml.as_deref(), Some(replaced.as_str()));
    assert_eq!(calls_of(&fake, "/Create"), 1);
}

#[test]
fn original_default_keeps_its_task_and_junction_when_the_profile_changes() {
    use crate::service::{MARKER, render_named_task, windows_data_dir::select};
    let tmp = temp();
    let dir = tmp.path();
    let record = format!("goat2-host\0{MARKER}: data-dir={}", dir.display());
    let registered = select(dir, std::slice::from_ref(&record)).unwrap();
    assert_eq!(registered.name(), r"\GOAT 2\goat2-host");
    let hashed = format!(
        "{}\0{MARKER}: data-dir={}",
        crate::service::unit_base(dir),
        dir.display()
    );
    assert_eq!(
        select(dir, std::slice::from_ref(&hashed)).unwrap().unit,
        crate::service::unit_base(dir)
    );
    assert!(select(dir, &[record.clone(), hashed]).is_err());
    assert!(select(dir, &[record.replace("goat2-host\0", "..\0")]).is_err());
    let profile = crate::config::home_dir().unwrap().join(".goat2");
    assert_ne!(select(&profile, &[record]).unwrap().unit, "goat2-host");

    let fake = Fake::default();
    let mut ctx = context(&fake, dir);
    ctx.name = registered.name();
    ctx.execute(install()).unwrap();
    assert_eq!(
        ctx.execute(ServiceCommand::Status).unwrap()["installed"],
        true
    );
    ctx.execute(install()).unwrap();
    assert_eq!(mutations(&fake), ["/Create", "/Run", "/Run"]);
    ctx.execute(ServiceCommand::Uninstall).unwrap();
    assert!(fake.0.borrow().calls.iter().any(|s| s == "graceful-stop"));

    let fake = Fake::default();
    let (prefix, old, new) = update_fixture(dir, &fake);
    ctx.spec.exe = old;
    fake.0.borrow_mut().xml = Some(render_named_task(&ctx.spec, &ctx.account, &ctx.name).unwrap());
    update::update_with(
        &fake,
        &registered,
        &prefix,
        &new,
        "new",
        &ctx.account,
        &ctx.sid,
    )
    .unwrap();
    let stable = Stable::for_unit(&canonical_prefix(&prefix).unwrap(), "goat2-host");
    let state = fake.0.borrow();
    let xml = state.xml.as_ref().unwrap();
    assert_eq!(task::task_executable(xml).unwrap(), stable.exe);
    assert!(state.links.contains_key(&stable.link));
    assert!(xml.contains(&registered.name()));
}
