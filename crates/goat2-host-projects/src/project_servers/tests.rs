//! The servers run for real, under a stand-in for herdr-core. The test program is the server.

use std::collections::HashSet;
use std::net::{TcpListener, TcpStream};

use goat2_contracts::{ProjectServerStatus as Status, ProjectText, ThreadId};
use goat2_host_terminal::TerminalConfig;
use goat2_host_terminal::fake_core::FakeCore;

use super::*;
use crate::projects::{ProjectCreate, ProjectThreads, ProjectsOptions};

mod recovery;

const MODE: &str = "PROJECT_SERVER_TEST_MODE";
const WAIT: Duration = Duration::from_secs(20);

/// The server programs of these tests. Without the variable this is an empty test.
#[test]
fn server_program() {
    let Ok(mode) = std::env::var(MODE) else {
        return;
    };
    let port = std::env::var("PORT").unwrap();
    println!("host={} port={port}", std::env::var("HOST").unwrap());
    println!("token=ghp_0123456789abcdefghijABCDEFGHIJ012345");
    let listen = |address: &str| {
        let listener = TcpListener::bind(address).unwrap();
        println!("ready");
        for stream in listener.incoming() {
            drop(stream);
        }
    };
    match mode.as_str() {
        "loopback" => listen(&format!("127.0.0.1:{port}")),
        "everywhere" => listen(&format!("0.0.0.0:{port}")),
        "other-port" => listen("127.0.0.1:0"),
        // A child in a group of its own that goes on when this one has ended.
        "child" => {
            use std::os::unix::process::CommandExt as _;
            let sleep = |seconds: &str| {
                let mut command = std::process::Command::new("sleep");
                goat2_engine_api::spawn_guard::spawn_locked(|| {
                    command.arg(seconds).process_group(0).spawn()
                })
                .unwrap()
            };
            println!("child={}", sleep("600").id());
            listen(&format!("127.0.0.1:{port}"));
        }
        // Its first thread ends, and another one goes on. The state of the process is then that of an ended one.
        #[cfg(target_os = "linux")]
        "first-thread-ends" => {
            // SAFETY: the child goes on with this thread as its first one.
            let child = unsafe { libc::fork() };
            if child != 0 {
                println!("child={child}");
                std::thread::sleep(Duration::from_secs(600));
            }
            std::thread::spawn(move || {
                let listener = TcpListener::bind(("127.0.0.1", port.parse().unwrap())).unwrap();
                listener.incoming().for_each(drop);
            });
            // SAFETY: ends this thread only, and nothing of it is used afterwards.
            unsafe { libc::syscall(libc::SYS_exit, 0) };
        }
        "fail" => std::process::exit(3),
        "finish" => std::process::exit(0),
        other => panic!("{other}"),
    }
}

fn command(mode: &str) -> String {
    let exe = std::env::current_exe().unwrap();
    // The word at the end makes two commands of one mode different.
    format!(
        "{MODE}={} exec '{}' --exact project_servers::tests::server_program --nocapture",
        mode.split('#').next().unwrap(),
        exe.display(),
    ) + &mode
        .split_once('#')
        .map(|(_, word)| format!(" # {word}"))
        .unwrap_or_default()
}

struct NoThreads;

impl ProjectThreads for NoThreads {
    fn thread_ids(&self, _: &ProjectId) -> std::result::Result<Vec<ThreadId>, String> {
        Ok(Vec::new())
    }
    fn delete_thread(&self, _: &ProjectId, _: &ThreadId) -> std::result::Result<(), String> {
        Ok(())
    }
}

struct Fixture {
    core: FakeCore,
    dir: tempfile::TempDir,
    projects: Arc<Projects>,
    tuning: Tuning,
}

impl Fixture {
    async fn new() -> Self {
        let core = FakeCore::start(Vec::new()).await;
        core.run_programs();
        let dir = tempfile::tempdir().unwrap();
        let projects = Arc::new(Projects::open(ProjectsOptions::for_data_dir(dir.path())).unwrap());
        let fixture = Self {
            core,
            dir,
            projects,
            tuning: Tuning {
                look: Duration::from_millis(100),
                first_look: Duration::from_millis(50),
                start_wait: WAIT,
                memory_sample: Duration::from_millis(150),
                limits: Some(Limits {
                    idle: Duration::from_secs(600),
                    per_project: 3,
                    global: 4,
                    memory: 6 << 30,
                    memory_total: 24 << 30,
                }),
                ..Tuning::default()
            },
        };
        fixture.project("prj_1");
        fixture
    }

    fn project(&self, id: &str) {
        let root = self.work(id);
        std::fs::create_dir_all(&root).unwrap();
        self.projects
            .create(ProjectCreate {
                project_id: ProjectId::from(id),
                title: ProjectText::parse(id).unwrap(),
                workspace_root: root.display().to_string(),
                create_workspace_root_if_missing: false,
                scripts: None,
                key: None,
            })
            .unwrap();
    }

    fn work(&self, project: &str) -> PathBuf {
        self.dir.path().join("work").join(project)
    }

    fn limits(&mut self) -> &mut Limits {
        self.tuning.limits.as_mut().unwrap()
    }

    /// The service of a host that just started.
    fn host(&self) -> Arc<ProjectServers> {
        let terminals = TerminalService::new(TerminalConfig {
            data_dir: self.dir.path().to_path_buf(),
            socket: self.core.socket.clone(),
            hc_program: None,
            history_lines: 100,
            history_bytes: 10_000,
        });
        let servers = ProjectServers::with_tuning(
            self.dir.path(),
            Arc::new(terminals),
            Arc::new(SettingsStore::open(self.dir.path())),
            Some(self.projects.clone()),
            self.tuning.clone(),
        );
        servers.start_looks();
        servers
    }

    fn request(&self, project: &str, mode: &str) -> StartRequest {
        StartRequest {
            project_id: ProjectId::from(project),
            thread_id: ThreadId::from("thr_1"),
            workspace: self.work(project),
            cwd: None,
            command: command(mode),
            name: Some("web".into()),
        }
    }

    fn live_pids(&self) -> Vec<u32> {
        let records = self.core.records().into_iter();
        records
            .filter(|record| record["state"] == "live")
            .filter_map(|record| u32::try_from(record["pid"].as_u64()?).ok())
            .collect()
    }
}

/// Nothing of a failed test may go on running.
impl Drop for Fixture {
    fn drop(&mut self) {
        for pid in self.live_pids() {
            let pid = libc::pid_t::try_from(pid).unwrap();
            // SAFETY: the group of a program these tests started and that was not waited for.
            unsafe { libc::kill(-pid, libc::SIGKILL) };
        }
    }
}

async fn until<T>(what: &str, mut check: impl FnMut() -> Option<T>) -> T {
    let wait = async {
        loop {
            if let Some(found) = check() {
                return found;
            }
            // discipline-allow: test-fixed-sleep polls real processes until they show what the test waits for
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    tokio::time::timeout(WAIT, wait)
        .await
        .unwrap_or_else(|_| panic!("never: {what}"))
}

fn port_answers(port: u16) -> bool {
    TcpStream::connect(("127.0.0.1", port)).is_ok()
}

async fn status(servers: &Arc<ProjectServers>, id: &str, wanted: Status) -> ProjectServerRow {
    until(&format!("{id} is {wanted:?}"), || {
        servers
            .store
            .get(id)
            .unwrap()
            .filter(|row| row.status == wanted)
    })
    .await
}

#[tokio::test]
async fn a_server_gets_its_port_and_loopback_and_belongs_to_the_project_only() {
    let fixture = Fixture::new().await;
    let servers = fixture.host();
    let started = servers
        .start(fixture.request("prj_1", "loopback"))
        .await
        .unwrap();
    let server = started.server;
    assert!(!started.deduplicated);
    assert_eq!(server.server.status, Status::Running, "{server:?}");
    assert!((19_000..=28_999).contains(&server.port));
    assert_eq!(
        server.server.url,
        format!("http://127.0.0.1:{}/", server.port)
    );
    assert!(port_answers(server.port));

    let record = &fixture.core.records()[0];
    let labels: HashSet<&str> = record["labels"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    let expected = [
        "goat2.data",
        "goat2.role",
        "goat2.server_id",
        "goat2.project",
        "goat2.creator_thread",
    ];
    assert_eq!(labels, expected.into());
    assert_eq!(record["labels"]["goat2.role"], "project_server");
    let env = &fixture.core.run_envs()[0];
    for name in ["HOST", "HOSTNAME", "BIND_HOST"] {
        assert_eq!(env[name], "127.0.0.1");
    }
    assert_eq!(env["PORT"], server.port.to_string());
    assert_eq!(env["GOAT_SERVER_PORT"], server.port.to_string());
    assert_eq!(env["GOAT_SERVER_ID"], server.server.server_id);

    let (_, logs) = servers.logs(&server.server.server_id, None).await.unwrap();
    assert!(logs.contains("ready"), "{logs}");
    assert!(
        !logs.contains("ghp_0123456789"),
        "the output is redacted: {logs}"
    );
    let other = ProjectId::from("prj_other");
    assert_eq!(
        servers
            .open(&server.server.server_id, Some(&other))
            .unwrap_err()
            .code,
        "not_found"
    );
}

/// V3
#[tokio::test]
async fn a_new_host_finds_the_same_process_address_and_output() {
    let fixture = Fixture::new().await;
    let first = fixture.host();
    let before = first
        .start(fixture.request("prj_1", "loopback"))
        .await
        .unwrap()
        .server;
    let pids = fixture.live_pids();
    first.shutdown();
    drop(first);

    let second = fixture.host();
    let id = &before.server.server_id;
    let after = second.open(id, None).unwrap();
    assert_eq!(after.server, before.server);
    // A few looks of the new host go by.
    let mut looks = 0;
    until("the new host sampled the memory", || {
        looks += 1;
        second.store.get(id).unwrap().unwrap().rss_bytes
    })
    .await;
    assert_eq!(second.open(id, None).unwrap().server, before.server);
    assert_eq!(fixture.live_pids(), pids);
    assert!(port_answers(before.port));
    let (_, logs) = second.logs(id, None).await.unwrap();
    assert!(logs.contains("ready"));
    let again = second
        .start(fixture.request("prj_1", "loopback"))
        .await
        .unwrap();
    assert!(again.deduplicated);
    assert_eq!(again.server.server, before.server);
}

/// V4
#[tokio::test]
async fn stopping_all_leaves_no_process_and_no_port() {
    let fixture = Fixture::new().await;
    fixture.project("prj_2");
    let servers = fixture.host();
    let one = servers
        .start(fixture.request("prj_1", "child"))
        .await
        .unwrap()
        .server;
    let two = servers
        .start(fixture.request("prj_1", "loopback"))
        .await
        .unwrap()
        .server;
    let other = servers
        .start(fixture.request("prj_2", "loopback"))
        .await
        .unwrap()
        .server;
    servers
        .set_keep_running(&two.server.server_id, true)
        .await
        .unwrap();
    let (_, logs) = servers.logs(&one.server.server_id, None).await.unwrap();
    let child = logs
        .lines()
        .find_map(|line| line.strip_prefix("child="))
        .unwrap();
    let child = SeenProcess::now(child.parse().unwrap()).expect("the child runs");
    let project = ProjectId::from("prj_1");

    let agent = servers.stop_all(Some(&project), false).await.unwrap();
    assert_eq!(
        agent.skipped_keep_running,
        std::slice::from_ref(&two.server.server_id)
    );
    assert_eq!(agent.stopped.len(), 1);
    assert!(!child.is_running(), "a child in another group ends as well");
    assert!(!port_answers(one.port));
    assert!(port_answers(two.port) && port_answers(other.port));

    let person = servers.stop_all(None, true).await.unwrap();
    assert_eq!(person.stopped.len(), 2);
    assert_eq!(fixture.live_pids(), [] as [u32; 0]);
    for port in [one.port, two.port, other.port] {
        until("the port is released", || port::is_free(port).then_some(())).await;
    }
    assert!(
        fixture.core.records().is_empty(),
        "the terminals are removed"
    );
    let list = servers.list(None).unwrap();
    assert!(
        list.iter()
            .all(|server| server.server.status == Status::Stopped)
    );
    let (_, logs) = servers.logs(&one.server.server_id, None).await.unwrap();
    assert!(logs.contains("ready") && !logs.contains("ghp_0123456789"));
}

/// A program that left the terminal and whose parent has ended is found by what it inherited.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_daemon_of_a_server_ends_with_it() {
    let fixture = Fixture::new().await;
    let servers = fixture.host();
    let mut request = fixture.request("prj_1", "loopback");
    let daemon = "setsid sh -c 'setsid sleep 600 & echo daemon=$!; sleep 0.2'; ";
    request.command = format!("{daemon}{}", request.command);
    let server = servers.start(request).await.unwrap().server;
    let (_, logs) = servers.logs(&server.server.server_id, None).await.unwrap();
    let pid = logs
        .lines()
        .find_map(|line| line.strip_prefix("daemon="))
        .unwrap();
    let daemon = SeenProcess::now(pid.parse().unwrap()).expect("the daemon runs");
    servers.stop(&server.server.server_id, None).await.unwrap();
    assert!(!daemon.is_running());
}

/// It ends before anybody looked at it, so only what the daemon inherited tells whose it is.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_daemon_of_a_server_that_crashed_at_once_ends_too() {
    let mut fixture = Fixture::new().await;
    fixture.tuning.first_look = Duration::from_millis(500);
    let servers = fixture.host();
    let mut request = fixture.request("prj_1", "fail");
    let file = fixture.dir.path().join("pid");
    request.command = format!("setsid sleep 600 & echo $! > '{}'; exit 3", file.display());
    let server = servers.start(request).await.unwrap().server;
    assert_eq!(server.server.status, Status::Crashed);
    let pid = std::fs::read_to_string(file).unwrap();
    let left = SeenProcess::now(pid.trim().parse().unwrap());
    assert!(!left.is_some_and(|process| process.is_running()));
}

/// V5
#[tokio::test]
async fn starts_at_the_same_time_make_one_server() {
    let fixture = Fixture::new().await;
    let servers = fixture.host();
    let mut starts = tokio::task::JoinSet::new();
    for spaces in 0..8 {
        let (servers, mut request) = (servers.clone(), fixture.request("prj_1", "loopback"));
        request.command = format!("{}{}", " ".repeat(spaces), request.command);
        starts.spawn(async move { servers.start(request).await.unwrap() });
    }
    let started = starts.join_all().await;
    let ids: HashSet<_> = started
        .iter()
        .map(|one| &one.server.server.server_id)
        .collect();
    assert_eq!(ids.len(), 1);
    assert_eq!(started.iter().filter(|one| !one.deduplicated).count(), 1);
    assert_eq!(fixture.core.run_envs().len(), 1);
}

/// V6
#[tokio::test]
async fn a_foreign_listener_is_left_alone() {
    let mut fixture = Fixture::new().await;
    fixture.tuning.port_wait = Duration::from_millis(100);
    let servers = fixture.host();
    let request = fixture.request("prj_1", "loopback");
    let cwd = request.workspace.canonicalize().unwrap();
    let key = policy::dedup_key(&cwd, &request.command);
    let seed = port::candidates(&key).next().unwrap();
    let foreign = port::listen(([127, 0, 0, 1], seed).into()).unwrap();
    let server = servers.start(request.clone()).await.unwrap().server;
    assert_ne!(server.port, seed, "the next port is taken");
    assert_eq!(server.server.status, Status::Running);

    // Another program takes the server's own port while it is stopped.
    let id = server.server.server_id.clone();
    servers.stop(&id, None).await.unwrap();
    let thief = port::listen(([127, 0, 0, 1], server.port).into()).unwrap();
    for refused in [
        servers.restart(&id, None).await.unwrap_err(),
        servers.start(request.clone()).await.unwrap_err(),
    ] {
        assert_eq!(refused.code, "port_occupied_by_foreign_process");
    }
    for listener in [&foreign, &thief] {
        let port = listener.local_addr().unwrap().port();
        assert!(port_answers(port), "the listener still works");
    }
    drop(thief);
    let again = servers.start(request).await.unwrap();
    assert!(!again.deduplicated);
    assert_eq!(again.server.server.server_id, id);
    assert_eq!(again.server.port, server.port);
}

/// V7
#[tokio::test]
async fn a_server_that_opens_other_addresses_is_ended() {
    let fixture = Fixture::new().await;
    let servers = fixture.host();
    let mut request = fixture.request("prj_1", "loopback");
    request.command += " --host 0.0.0.0";
    let refused = servers.start(request).await.unwrap_err();
    assert_eq!(refused.code, "loopback_only_policy");
    assert!(servers.list(None).unwrap().is_empty());

    let server = servers
        .start(fixture.request("prj_1", "everywhere"))
        .await
        .unwrap()
        .server;
    assert_eq!(server.server.status, Status::Crashed, "{server:?}");
    assert_eq!(server.exit_reason.as_deref(), Some("loopback_violation"));
    assert!(port::is_free(server.port));
    assert_eq!(fixture.live_pids(), [] as [u32; 0]);
    let refused = servers.open(&server.server.server_id, None).unwrap_err();
    assert_eq!(refused.code, "not_running");
}

#[tokio::test]
async fn a_program_that_ignores_its_port_is_reached_where_it_listens() {
    let fixture = Fixture::new().await;
    let servers = fixture.host();
    let server = servers
        .start(fixture.request("prj_1", "other-port"))
        .await
        .unwrap()
        .server;
    assert_eq!(server.server.status, Status::Running);
    assert_ne!(server.server.url, port::url(server.port));
}

/// V9
#[tokio::test]
async fn a_crash_stays_listed_with_its_code_and_output_until_a_restart_or_removal() {
    let fixture = Fixture::new().await;
    let servers = fixture.host();
    let server = servers
        .start(fixture.request("prj_1", "fail"))
        .await
        .unwrap()
        .server;
    let id = server.server.server_id.clone();
    assert_eq!(server.server.status, Status::Crashed);
    assert_eq!(
        (server.exit_code, server.exit_reason.as_deref()),
        (Some(3), Some("exited"))
    );
    let next_host = fixture.host();
    assert_eq!(next_host.list(None).unwrap(), std::slice::from_ref(&server));
    let (_, logs) = next_host.logs(&id, None).await.unwrap();
    assert!(
        logs.contains("host=127.0.0.1") && !logs.contains("ghp_0123456789"),
        "{logs}"
    );
    let again = next_host.restart(&id, None).await.unwrap();
    assert_eq!(
        (again.server.server_id.as_str(), again.port),
        (id.as_str(), server.port)
    );
    next_host.remove(&id).await.unwrap();
    assert!(next_host.list(None).unwrap().is_empty());
    // Two hosts never share the servers. The other one would tell nobody here of an end it saw first.
    drop(next_host);

    let finished = servers
        .start(fixture.request("prj_1", "finish"))
        .await
        .unwrap()
        .server;
    assert_eq!(finished.server.status, Status::Stopped);
    assert_eq!(finished.exit_reason.as_deref(), Some("exited"));
}

/// V9
#[tokio::test]
async fn an_idle_server_stops_unless_a_person_keeps_it_or_it_is_used() {
    let mut fixture = Fixture::new().await;
    fixture.limits().idle = Duration::from_millis(1_500);
    let servers = fixture.host();
    let start = async |mode| {
        let started = servers.start(fixture.request("prj_1", mode)).await.unwrap();
        started.server.server.server_id
    };
    let (kept, used, idle) = (
        start("loopback").await,
        start("loopback#2").await,
        start("loopback#3").await,
    );
    servers.set_keep_running(&kept, true).await.unwrap();
    let row = until("the idle one stops", || {
        servers.open(&used, None).unwrap();
        // Reading the list is no use.
        servers.list(None).unwrap();
        servers
            .store
            .get(&idle)
            .unwrap()
            .filter(|row| !row.is_active())
    })
    .await;
    assert_eq!(
        (row.status, row.exit_reason.as_deref()),
        (Status::Stopped, Some("idle_timeout"))
    );
    assert!(servers.store.get(&kept).unwrap().unwrap().is_active());
    // The time starts again when it is let go.
    servers.set_keep_running(&kept, false).await.unwrap();
    status(&servers, &kept, Status::Stopped).await;
}

/// V9
#[tokio::test]
async fn the_limits_count_running_servers_only() {
    let mut fixture = Fixture::new().await;
    fixture.project("prj_2");
    fixture.limits().per_project = 1;
    fixture.limits().global = 2;
    let servers = fixture.host();
    let first = servers
        .start(fixture.request("prj_1", "loopback"))
        .await
        .unwrap()
        .server;
    let refused = servers
        .start(fixture.request("prj_1", "loopback#2"))
        .await
        .unwrap_err();
    assert_eq!(refused.code, "project_limit_reached");
    servers
        .start(fixture.request("prj_2", "loopback"))
        .await
        .unwrap();
    fixture.project("prj_3");
    let refused = servers
        .start(fixture.request("prj_3", "loopback"))
        .await
        .unwrap_err();
    assert_eq!(refused.code, "global_limit_reached");
    servers.stop(&first.server.server_id, None).await.unwrap();
    servers
        .start(fixture.request("prj_1", "loopback#2"))
        .await
        .unwrap();
    let refused = servers
        .restart(&first.server.server_id, None)
        .await
        .unwrap_err();
    assert_eq!(refused.code, "project_limit_reached");
}

/// V9
#[tokio::test]
async fn two_samples_over_the_memory_limit_end_a_server() {
    for total in [false, true] {
        let mut fixture = Fixture::new().await;
        match total {
            true => fixture.limits().memory_total = 1,
            false => fixture.limits().memory = 1,
        }
        let servers = fixture.host();
        let id = servers
            .start(fixture.request("prj_1", "loopback"))
            .await
            .unwrap()
            .server
            .server
            .server_id;
        let row = status(&servers, &id, Status::Crashed).await;
        assert_eq!(row.exit_reason.as_deref(), Some("memory_limit_exceeded"));
        assert_eq!(fixture.live_pids(), [] as [u32; 0]);
    }
}

#[tokio::test]
async fn the_servers_of_a_deleted_project_end_and_go() {
    let fixture = Fixture::new().await;
    fixture.project("prj_2");
    let servers = fixture.host();
    let gone = servers
        .start(fixture.request("prj_1", "loopback"))
        .await
        .unwrap()
        .server;
    let stays = servers
        .start(fixture.request("prj_2", "loopback"))
        .await
        .unwrap()
        .server;
    fixture
        .projects
        .delete(&ProjectId::from("prj_1"), false, None, &NoThreads)
        .unwrap();
    until("its servers are gone", || {
        servers
            .list(Some(&ProjectId::from("prj_1")))
            .unwrap()
            .is_empty()
            .then_some(())
    })
    .await;
    assert!(!port_answers(gone.port));
    assert!(port_answers(stays.port));
    let refused = servers
        .start(fixture.request("prj_1", "loopback"))
        .await
        .unwrap_err();
    assert_eq!(refused.code, "project_not_found");
}

#[tokio::test]
async fn a_server_whose_terminal_is_lost_counts_as_crashed() {
    let fixture = Fixture::new().await;
    let servers = fixture.host();
    let id = servers
        .start(fixture.request("prj_1", "loopback"))
        .await
        .unwrap()
        .server
        .server
        .server_id;
    servers
        .store
        .update(&id, |row| row.terminal = Some("t999".into()))
        .unwrap();
    let row = status(&servers, &id, Status::Crashed).await;
    assert_eq!(row.exit_reason.as_deref(), Some("terminal_lost"));
}

/// No server: no database, no terminal call and no look, however long the host runs.
#[tokio::test]
async fn without_servers_nothing_happens() {
    let fixture = Fixture::new().await;
    let servers = fixture.host();
    // discipline-allow: test-fixed-sleep shows that nothing happens over several look periods
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(servers.list(None).unwrap().is_empty());
    assert_eq!(fixture.core.log(), [] as [String; 0]);
    let database = goat2_host_store::project_servers::PROJECT_SERVERS_FILE;
    assert!(!fixture.dir.path().join(database).exists());
}

/// GOAT2_HC_SMOKE_BIN=/path/to/hc cargo test -p goat2-host-projects --lib real_hc -- --ignored
#[tokio::test]
#[ignore = "needs a herdr-core binary in GOAT2_HC_SMOKE_BIN"]
async fn real_hc_keeps_a_server_over_hosts_and_ends_all_of_it() {
    let hc = std::env::var_os("GOAT2_HC_SMOKE_BIN").expect("GOAT2_HC_SMOKE_BIN");
    let root = tempfile::Builder::new()
        .prefix("hcs")
        .tempdir_in("/tmp")
        .unwrap();
    let socket = root.path().join("c.sock");
    let run = |args: &[&str]| {
        std::process::Command::new(&hc)
            .args(args)
            .env("XDG_STATE_HOME", root.path().join("state"))
            .env("XDG_CONFIG_HOME", root.path().join("config"))
            .env("HC_SOCKET", &socket)
            .env("HC_SESSION", "s")
            .output()
            .is_ok_and(|out| out.status.success())
    };
    assert!(run(&["server", "start"]));
    let mut fixture = Fixture::new().await;
    fixture.core.socket.clone_from(&socket);
    let first = fixture.host();
    let mut request = fixture.request("prj_1", "child");
    request.command = format!("(setsid sleep 600 & echo daemon=$!); {}", request.command);
    let server = first.start(request).await.unwrap().server;
    let id = server.server.server_id.clone();
    assert_eq!(server.server.status, Status::Running, "{server:?}");
    let (_, logs) = first.logs(&id, None).await.unwrap();
    let pid = |name: &str| {
        let line = logs
            .lines()
            .find_map(|line| line.trim().strip_prefix(name))
            .unwrap();
        SeenProcess::now(line.parse().unwrap()).expect("it runs")
    };
    let outside = [pid("child="), pid("daemon=")];
    let crash = first
        .start(fixture.request("prj_1", "fail"))
        .await
        .unwrap()
        .server;
    assert_eq!(
        (crash.server.status, crash.exit_code),
        (Status::Crashed, Some(3))
    );
    first.shutdown();
    drop(first);

    let second = fixture.host();
    until("the new host looked", || {
        second.store.get(&id).unwrap().unwrap().rss_bytes
    })
    .await;
    assert_eq!(second.open(&id, None).unwrap().server, server.server);
    assert!(port_answers(server.port));
    let wide = second
        .start(fixture.request("prj_1", "everywhere"))
        .await
        .unwrap()
        .server;
    assert_eq!(wide.exit_reason.as_deref(), Some("loopback_violation"));
    second.stop_all(None, true).await.unwrap();
    assert!(
        !outside.iter().any(SeenProcess::is_running),
        "nothing of it is left"
    );
    assert!(port::is_free(server.port));
    let (_, logs) = second.logs(&id, None).await.unwrap();
    assert!(
        logs.contains("ready") && !logs.contains("ghp_0123456789"),
        "{logs}"
    );
    assert!(run(&["server", "stop"]));
}
