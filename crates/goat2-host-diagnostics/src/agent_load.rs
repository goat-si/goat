//! What each live agent's processes use: CPU and resident memory per thread, for the fleet sample's
//! `topAgents`.
//!
//! The process table is read with the system's own calls (no `ps`), off the async workers, and only
//! while someone reads the fleet: [AgentLoads::rows] answers what is known and starts the next
//! reading when the last one is older than [REFRESH]. CPU needs two readings, so an agent appears
//! with the second one and no figure is ever made up.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use goat2_contracts::{HOST_TOP_AGENTS_MAX, HostAgentLoad, ThreadId};

/// A reading is reused this long.
const REFRESH: Duration = Duration::from_secs(5);
/// Two readings closer than this give no CPU figure worth showing.
const MIN_INTERVAL: Duration = Duration::from_secs(1);
/// Nobody read for this long: the kept rows are history, not a current load.
const STALE: Duration = Duration::from_secs(30);
/// Longest title sent, in characters.
const TITLE_MAX: usize = 120;

/// One live agent and the process its session started.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentProcess {
    pub thread_id: ThreadId,
    pub title: String,
    pub provider_id: String,
    pub root_pid: u32,
    /// A run is active now.
    pub running: bool,
    pub movable: bool,
}

/// One row of the process table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ProcessUsage {
    pid: u32,
    parent: u32,
    /// The process group; 0 where there is none (Windows).
    group: u32,
    /// Start time in the system's own unit. With the pid it names one process.
    started: u64,
    cpu: Duration,
    rss: u64,
}

type CpuTimes = HashMap<(u32, u64), Duration>;

/// The processes of the agent rooted at `root`: its group and every descendant. A child is only
/// followed when it started no earlier than its parent, since a parent's pid can be reused.
fn tree(rows: &[ProcessUsage], children: &HashMap<u32, Vec<usize>>, root: u32) -> HashSet<usize> {
    let mut found: HashSet<usize> = rows
        .iter()
        .enumerate()
        .filter(|(_, row)| row.pid == root || (row.group == root && row.group != 0))
        .map(|(at, _)| at)
        .collect();
    let mut next: Vec<usize> = found.iter().copied().collect();
    while let Some(at) = next.pop() {
        let parent = rows[at];
        for &child in children.get(&parent.pid).into_iter().flatten() {
            if rows[child].started >= parent.started && found.insert(child) {
                next.push(child);
            }
        }
    }
    found
}

/// The agents ordered by memory, then CPU. A process shared by several threads (one server for many
/// sessions) counts for the only one that runs, and for none when that is not clear.
fn measure(
    agents: &[AgentProcess],
    rows: &[ProcessUsage],
    before: &CpuTimes,
    elapsed: Duration,
) -> Vec<HostAgentLoad> {
    let mut children: HashMap<u32, Vec<usize>> = HashMap::new();
    for (at, row) in rows.iter().enumerate() {
        if row.parent != row.pid {
            children.entry(row.parent).or_default().push(at);
        }
    }
    let mut by_root: HashMap<u32, Vec<&AgentProcess>> = HashMap::new();
    for agent in agents {
        by_root.entry(agent.root_pid).or_default().push(agent);
    }
    let mut loads: Vec<HostAgentLoad> = by_root
        .into_iter()
        .filter_map(|(root, sharing)| {
            let agent = match sharing.as_slice() {
                [only] => *only,
                many => {
                    let mut running = many.iter().filter(|agent| agent.running);
                    let first = running.next()?;
                    if running.next().is_some() {
                        return None;
                    }
                    *first
                }
            };
            let members = tree(rows, &children, root);
            if members.is_empty() {
                return None;
            }
            let mut rss = 0u64;
            let mut cpu = Duration::ZERO;
            for at in members {
                let row = rows[at];
                rss = rss.saturating_add(row.rss);
                // A process the last reading did not have started since: all its time counts.
                let past = before.get(&(row.pid, row.started)).copied();
                cpu += row.cpu.saturating_sub(past.unwrap_or_default());
            }
            let percent = cpu.as_secs_f64() / elapsed.as_secs_f64() * 100.0;
            Some(HostAgentLoad {
                thread_id: agent.thread_id.clone(),
                title: agent.title.trim().chars().take(TITLE_MAX).collect(),
                provider_id: agent.provider_id.clone(),
                cpu_percent: percent.round() as f32,
                memory_rss_bytes: rss,
                movable: agent.movable,
            })
        })
        .collect();
    loads.sort_by(|a, b| {
        b.memory_rss_bytes
            .cmp(&a.memory_rss_bytes)
            .then_with(|| b.cpu_percent.total_cmp(&a.cpu_percent))
            .then_with(|| a.thread_id.as_str().cmp(b.thread_id.as_str()))
    });
    loads.truncate(HOST_TOP_AGENTS_MAX);
    loads
}

#[derive(Default)]
struct State {
    /// When the last reading was started.
    asked: Option<Instant>,
    reading: bool,
    before: Option<(Instant, CpuTimes)>,
    rows: Vec<HostAgentLoad>,
}

/// The agents' load on this machine, refreshed by its readers.
#[derive(Clone, Default)]
pub struct AgentLoads {
    state: Arc<Mutex<State>>,
}

impl AgentLoads {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The heaviest agents as last measured. Never waits: a due reading runs on its own thread, and
    /// `agents` is asked only then.
    pub fn rows(&self, agents: impl FnOnce() -> Vec<AgentProcess>) -> Vec<HostAgentLoad> {
        let mut state = self.lock();
        let age = state.asked.map(|asked| asked.elapsed());
        let rows = if age.is_some_and(|age| age < STALE) {
            state.rows.clone()
        } else {
            Vec::new()
        };
        if state.reading || age.is_some_and(|age| age < REFRESH) {
            return rows;
        }
        state.asked = Some(Instant::now());
        state.reading = true;
        drop(state);
        let agents = agents();
        let loads = self.clone();
        let started = std::thread::Builder::new()
            .name("agent-load".to_owned())
            .spawn(move || loads.take(&agents, read_processes(), Instant::now()));
        if started.is_err() {
            self.lock().reading = false;
        }
        rows
    }

    /// Takes one reading in. A failed one clears the rows: an old load is not a current one.
    fn take(&self, agents: &[AgentProcess], table: Option<Vec<ProcessUsage>>, at: Instant) {
        let mut state = self.lock();
        state.reading = false;
        let Some(table) = table else {
            state.rows.clear();
            state.before = None;
            return;
        };
        let elapsed = state
            .before
            .as_ref()
            .map(|(before, _)| at.saturating_duration_since(*before));
        state.rows = match (&state.before, elapsed) {
            (Some((_, before)), Some(elapsed)) if (MIN_INTERVAL..STALE).contains(&elapsed) => {
                measure(agents, &table, before, elapsed)
            }
            _ => Vec::new(),
        };
        let times = table
            .iter()
            .map(|row| ((row.pid, row.started), row.cpu))
            .collect();
        state.before = Some((at, times));
    }
}

/// Whether this process was started by `ancestor` or anything below it, as an agent's tool shell or a terminal is
/// by the host (`goat2 host restart`, #7237). None when the system does not say.
pub fn this_process_descends_from(ancestor: u32) -> Option<bool> {
    let me = std::process::id();
    let rows = read_processes().filter(|rows| rows.iter().any(|row| row.pid == me))?;
    Some(descends(&rows, me, ancestor))
}

/// A parent that started after its child is another process with a reused pid.
fn descends(rows: &[ProcessUsage], pid: u32, ancestor: u32) -> bool {
    let by_pid: HashMap<u32, &ProcessUsage> = rows.iter().map(|row| (row.pid, row)).collect();
    let mut row = by_pid.get(&pid);
    for _ in 0..rows.len() {
        let Some(child) = row else { return false };
        row = by_pid
            .get(&child.parent)
            .filter(|parent| parent.pid != child.pid && parent.started <= child.started);
        if row.is_some_and(|parent| parent.pid == ancestor) {
            return true;
        }
    }
    false
}

/// This machine's processes, or None when the system does not say.
#[cfg(target_os = "linux")]
fn read_processes() -> Option<Vec<ProcessUsage>> {
    // SAFETY: sysconf has no preconditions.
    let (hz, page) = unsafe {
        (
            libc::sysconf(libc::_SC_CLK_TCK),
            libc::sysconf(libc::_SC_PAGESIZE),
        )
    };
    let hz = u64::try_from(hz).ok().filter(|hz| *hz > 0)?;
    let page = u64::try_from(page).ok()?;
    let rows = std::fs::read_dir("/proc")
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let pid: u32 = entry.file_name().to_str()?.parse().ok()?;
            // A process that ends between the listing and the read is left out.
            let stat = std::fs::read(format!("/proc/{pid}/stat")).ok()?;
            parse_stat(pid, &stat, hz, page)
        })
        .collect();
    Some(rows)
}

/// `/proc/<pid>/stat` (proc_pid_stat(5)). The name in parentheses may itself hold `)` and spaces.
#[cfg(target_os = "linux")]
fn parse_stat(pid: u32, stat: &[u8], hz: u64, page: u64) -> Option<ProcessUsage> {
    let close = stat.iter().rposition(|b| *b == b')')?;
    let fields = std::str::from_utf8(stat.get(close + 2..)?).ok()?;
    let fields: Vec<&str> = fields.split_ascii_whitespace().collect();
    // The first of these is field 3, the state.
    let number = |field: usize| fields.get(field - 3)?.parse::<u64>().ok();
    let ticks = number(14)?.checked_add(number(15)?)?;
    Some(ProcessUsage {
        pid,
        parent: u32::try_from(number(4)?).ok()?,
        group: u32::try_from(number(5)?).ok()?,
        started: number(22)?,
        cpu: Duration::from_millis(ticks.saturating_mul(1000) / hz),
        rss: number(24)?.saturating_mul(page),
    })
}

/// This machine's processes, or None when the system does not say. Those of other accounts are
/// refused by the system and left out.
#[cfg(target_os = "macos")]
fn read_processes() -> Option<Vec<ProcessUsage>> {
    #[repr(C)]
    struct Timebase {
        numer: u32,
        denom: u32,
    }
    unsafe extern "C" {
        fn mach_timebase_info(info: *mut Timebase) -> libc::c_int;
    }
    fn info<T>(pid: libc::c_int, flavor: libc::c_int) -> Option<T> {
        // SAFETY: T is one of libc's proc_* records, plain old data; all zeroes is a valid value.
        let mut info: T = unsafe { std::mem::zeroed() };
        let size = libc::c_int::try_from(std::mem::size_of::<T>()).ok()?;
        // SAFETY: proc_pidinfo writes at most `size` bytes into `info`.
        let read = unsafe { libc::proc_pidinfo(pid, flavor, 0, (&raw mut info).cast(), size) };
        (read == size).then_some(info)
    }

    // Task times are in Mach ticks, which are not nanoseconds on Apple silicon.
    let mut base = Timebase { numer: 0, denom: 0 };
    // SAFETY: `base` has the layout of mach_timebase_info_data_t.
    if unsafe { mach_timebase_info(&mut base) } != 0 || base.denom == 0 {
        return None;
    }
    // SAFETY: a null buffer asks only for the number of pids.
    let count = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
    // Room for processes started between the two calls.
    let mut pids: Vec<libc::c_int> = vec![0; usize::try_from(count).ok()? + 64];
    let bytes = libc::c_int::try_from(std::mem::size_of_val(pids.as_slice())).ok()?;
    // SAFETY: proc_listallpids writes at most `bytes` bytes into `pids` and returns the count.
    let listed = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), bytes) };
    pids.truncate(usize::try_from(listed).ok()?);
    let rows = pids
        .into_iter()
        .filter_map(|pid| {
            let bsd = info::<libc::proc_bsdinfo>(pid, libc::PROC_PIDTBSDINFO)?;
            let task = info::<libc::proc_taskinfo>(pid, libc::PROC_PIDTASKINFO)?;
            let ticks = u128::from(task.pti_total_user) + u128::from(task.pti_total_system);
            let nanos = ticks * u128::from(base.numer) / u128::from(base.denom);
            Some(ProcessUsage {
                pid: bsd.pbi_pid,
                parent: bsd.pbi_ppid,
                group: bsd.pbi_pgid,
                started: bsd
                    .pbi_start_tvsec
                    .saturating_mul(1_000_000)
                    .saturating_add(bsd.pbi_start_tvusec),
                cpu: Duration::from_nanos(u64::try_from(nanos).unwrap_or(u64::MAX)),
                rss: task.pti_resident_size,
            })
        })
        .collect();
    Some(rows)
}

/// This machine's processes, or None when the system does not say. Those this account may not open
/// are left out.
#[cfg(windows)]
fn read_processes() -> Option<Vec<ProcessUsage>> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::Foundation::{FILETIME, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::ProcessStatus::{
        K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
    };
    use windows_sys::Win32::System::Threading::{
        GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };

    fn units(time: FILETIME) -> u64 {
        (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime)
    }

    fn usage(pid: u32, parent: u32) -> Option<ProcessUsage> {
        // SAFETY: OpenProcess takes no buffers; a null handle is checked before it is owned.
        let raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if raw.is_null() {
            return None;
        }
        // SAFETY: `raw` is a live handle nothing else owns.
        let process = unsafe { OwnedHandle::from_raw_handle(raw) };
        let zero = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
        // SAFETY: the handle is open and the four outputs are valid.
        let timed = unsafe {
            GetProcessTimes(
                process.as_raw_handle(),
                &mut created,
                &mut exited,
                &mut kernel,
                &mut user,
            )
        };
        let mut memory = PROCESS_MEMORY_COUNTERS {
            cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
            ..Default::default()
        };
        // SAFETY: the handle is open and `memory` is writable for `cb` bytes.
        let sized =
            unsafe { K32GetProcessMemoryInfo(process.as_raw_handle(), &mut memory, memory.cb) };
        if timed == 0 || sized == 0 {
            return None;
        }
        // Both are in units of 100 ns.
        let cpu = units(kernel)
            .saturating_add(units(user))
            .saturating_mul(100);
        Some(ProcessUsage {
            pid,
            parent,
            group: 0,
            started: units(created),
            cpu: Duration::from_nanos(cpu),
            rss: memory.WorkingSetSize as u64,
        })
    }

    // SAFETY: the snapshot takes no buffers.
    let raw = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if raw == INVALID_HANDLE_VALUE {
        return None;
    }
    // SAFETY: `raw` is a live handle nothing else owns.
    let snapshot = unsafe { OwnedHandle::from_raw_handle(raw) };
    let size = std::mem::size_of::<PROCESSENTRY32W>() as u32;
    let mut entry = PROCESSENTRY32W {
        dwSize: size,
        ..Default::default()
    };
    let mut rows = Vec::new();
    // SAFETY: the snapshot is open and `entry` carries its size.
    let mut found = unsafe { Process32FirstW(snapshot.as_raw_handle(), &mut entry) };
    while found != 0 {
        rows.extend(usage(entry.th32ProcessID, entry.th32ParentProcessID));
        entry.dwSize = size;
        // SAFETY: as above.
        found = unsafe { Process32NextW(snapshot.as_raw_handle(), &mut entry) };
    }
    Some(rows)
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn read_processes() -> Option<Vec<ProcessUsage>> {
    None
}

#[cfg(test)]
#[path = "agent_load_tests.rs"]
mod tests;
