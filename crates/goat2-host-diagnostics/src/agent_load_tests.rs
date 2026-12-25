use super::*;

fn agent(id: &str, root_pid: u32, running: bool) -> AgentProcess {
    AgentProcess {
        thread_id: ThreadId::from(id),
        title: format!("Thread {id}"),
        provider_id: "codex".to_owned(),
        root_pid,
        running,
        movable: true,
    }
}

fn row(pid: u32, parent: u32, group: u32, cpu_ms: u64, rss: u64) -> ProcessUsage {
    ProcessUsage {
        pid,
        parent,
        group,
        started: u64::from(pid),
        cpu: Duration::from_millis(cpu_ms),
        rss,
    }
}

fn times(rows: &[ProcessUsage]) -> CpuTimes {
    rows.iter().map(|r| ((r.pid, r.started), r.cpu)).collect()
}

fn ids(loads: &[HostAgentLoad]) -> Vec<&str> {
    loads.iter().map(|load| load.thread_id.as_str()).collect()
}

#[test]
fn an_agent_is_its_group_and_every_descendant() {
    let before = [row(10, 1, 10, 1000, 0), row(11, 10, 10, 500, 0)];
    let now = [
        row(10, 1, 10, 2000, 100),
        row(11, 10, 10, 1500, 20),
        // A tool shell in its own group, and what it started since the last reading.
        row(12, 11, 12, 0, 3),
        row(13, 12, 12, 2000, 4),
        // Someone else's process.
        row(20, 1, 20, 9000, 5000),
    ];
    let loads = measure(
        &[agent("a", 10, true)],
        &now,
        &times(&before),
        Duration::from_secs(4),
    );
    assert_eq!(loads.len(), 1);
    assert_eq!(loads[0].memory_rss_bytes, 127);
    // 1 s + 1 s + 2 s of CPU in 4 s.
    assert_eq!(loads[0].cpu_percent, 100.0);
}

#[test]
fn the_heaviest_come_first_by_memory_then_cpu_and_the_list_is_bounded() {
    let rows: Vec<_> = (0..12)
        .map(|i| row(100 + i, 1, 100 + i, u64::from(i) * 10, u64::from(i / 2)))
        .collect();
    let agents: Vec<_> = (0..12)
        .map(|i| agent(&format!("t{i:02}"), 100 + i, true))
        .collect();
    let loads = measure(&agents, &rows, &CpuTimes::new(), Duration::from_secs(1));
    assert_eq!(
        ids(&loads),
        ["t11", "t10", "t09", "t08", "t07", "t06", "t05", "t04"]
    );
}

#[test]
fn a_shared_process_counts_for_the_only_running_thread_or_for_none() {
    let rows = [row(10, 1, 10, 0, 7)];
    let load = |a, b| {
        let agents = [agent("a", 10, a), agent("b", 10, b)];
        measure(&agents, &rows, &CpuTimes::new(), Duration::from_secs(1))
    };
    assert_eq!(ids(&load(false, true)), ["b"]);
    assert!(load(true, true).is_empty());
    assert!(load(false, false).is_empty());
}

#[test]
fn a_reused_parent_pid_brings_in_no_older_process() {
    let mut older = row(5, 10, 5, 0, 1000);
    older.started = 1;
    let rows = [row(10, 1, 10, 0, 7), older];
    let loads = measure(
        &[agent("a", 10, true)],
        &rows,
        &CpuTimes::new(),
        Duration::from_secs(1),
    );
    assert_eq!(loads[0].memory_rss_bytes, 7);
}

#[test]
fn a_gone_process_gives_no_row_and_a_long_title_is_cut() {
    let mut named = agent("a", 10, true);
    named.title = "가".repeat(500);
    let rows = [row(10, 1, 10, 0, 7)];
    let loads = measure(
        &[named, agent("gone", 99, true)],
        &rows,
        &CpuTimes::new(),
        Duration::from_secs(1),
    );
    assert_eq!(ids(&loads), ["a"]);
    assert_eq!(loads[0].title.chars().count(), TITLE_MAX);
}

#[test]
fn rows_need_two_readings_and_a_failed_one_clears_them() {
    let loads = AgentLoads::default();
    let agents = [agent("a", 10, true)];
    let table = |cpu| Some(vec![row(10, 1, 10, cpu, 7)]);
    let start = Instant::now();
    loads.take(&agents, table(0), start);
    assert!(
        loads.lock().rows.is_empty(),
        "one reading has no CPU figure"
    );
    loads.take(&agents, table(1000), start + Duration::from_secs(2));
    assert_eq!(loads.lock().rows[0].cpu_percent, 50.0);
    loads.take(&agents, None, start + Duration::from_secs(4));
    assert!(loads.lock().rows.is_empty());
    // After a gap the old reading is no base for a rate.
    loads.take(&agents, table(1000), start + Duration::from_secs(5));
    loads.take(&agents, table(9000), start + Duration::from_secs(500));
    assert!(loads.lock().rows.is_empty());
}

#[test]
fn a_reader_starts_one_reading_and_is_not_asked_for_agents_again_until_it_is_due() {
    let loads = AgentLoads::default();
    let asked = std::cell::Cell::new(0);
    for _ in 0..3 {
        let rows = loads.rows(|| {
            asked.set(asked.get() + 1);
            Vec::new()
        });
        assert!(rows.is_empty());
    }
    assert_eq!(asked.get(), 1);
}

/// The system's own reading knows this process and a child it started.
#[test]
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
fn the_native_reading_finds_this_process_and_its_child() {
    let mut command = if cfg!(windows) {
        let mut command = std::process::Command::new("ping");
        command.args(["-n", "30", "127.0.0.1"]);
        command
    } else {
        let mut command = std::process::Command::new("sleep");
        command.arg("30");
        command
    };
    let mut child = command
        .stdout(std::process::Stdio::null())
        .spawn()
        .expect("child");
    let table = read_processes();
    let me = std::process::id();
    let pid = child.id();
    let _ = child.kill();
    let _ = child.wait();
    let table = table.expect("process table");
    let mine = table
        .iter()
        .find(|row| row.pid == me)
        .expect("this process");
    assert!(mine.rss > 0 && mine.started > 0);
    let child = table.iter().find(|row| row.pid == pid).expect("the child");
    assert_eq!(child.parent, me);
    assert!(child.started >= mine.started);
}

#[test]
#[cfg(target_os = "linux")]
fn a_stat_line_with_a_bracket_in_its_name_is_read() {
    let stat = b"42 (a) b (c)) S 7 40 40 0 -1 4194304 1 0 0 0 150 50 0 0 20 0 1 0 987 4096 3 1 2";
    assert_eq!(
        parse_stat(42, stat, 100, 4096),
        Some(ProcessUsage {
            pid: 42,
            parent: 7,
            group: 40,
            started: 987,
            cpu: Duration::from_secs(2),
            rss: 3 * 4096,
        })
    );
}

#[test]
fn a_process_descends_from_every_parent_above_it_and_from_no_reused_pid() {
    let mut rows = vec![
        row(10, 1, 10, 0, 0),
        row(20, 10, 20, 0, 0),
        row(30, 20, 30, 0, 0),
        row(40, 1, 40, 0, 0),
    ];
    assert!(descends(&rows, 30, 20));
    assert!(descends(&rows, 30, 10));
    assert!(!descends(&rows, 30, 40));
    assert!(!descends(&rows, 30, 30));
    assert!(!descends(&rows, 99, 10));
    // Pid 20 was given to a process that started after 30 did.
    rows[1].started = 31;
    assert!(!descends(&rows, 30, 10));
}

#[test]
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn this_process_descends_from_its_parent_and_not_from_itself() {
    // SAFETY: getppid has no preconditions.
    let parent = u32::try_from(unsafe { libc::getppid() }).unwrap();
    assert_eq!(this_process_descends_from(parent), Some(true));
    assert_eq!(this_process_descends_from(std::process::id()), Some(false));
}
