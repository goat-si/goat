//! CPU while the app is hidden: the browser under the runner's Playwright process (renderers and
//! the browser's other processes, main included) plus the host, as PRD perf.md asks for the
//! hidden-window streaming budget ("렌더러+메인+호스트").
//!
//! Samples cumulative CPU time (user + system) of each process, so the number is a rate over the
//! window, never ps's decaying `%cpu`. On Linux the time comes from `/proc/<pid>/stat` (ps rounds
//! it to seconds there).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::metrics::now_ms;

#[derive(Debug, Clone, PartialEq)]
pub struct Proc {
    pub pid: u32,
    pub ppid: u32,
    pub cpu_secs: f64,
    pub command: String,
}

/// `[dd-][hh:]mm:ss[.ff]` as ps prints `time`.
pub fn parse_cpu_time(s: &str) -> Option<f64> {
    let (days, rest) = match s.split_once('-') {
        Some((d, r)) => (d.parse::<f64>().ok()?, r),
        None => (0.0, s),
    };
    let mut total = 0.0;
    for part in rest.split(':') {
        total = total * 60.0 + part.parse::<f64>().ok()?;
    }
    Some(days * 86_400.0 + total)
}

/// One line of `ps -A -o pid=,ppid=,time=,command=`.
pub fn parse_ps_line(line: &str) -> Option<Proc> {
    let mut it = line.split_whitespace();
    let pid = it.next()?.parse().ok()?;
    let ppid = it.next()?.parse().ok()?;
    let cpu_secs = parse_cpu_time(it.next()?)?;
    let command = it.collect::<Vec<_>>().join(" ");
    Some(Proc {
        pid,
        ppid,
        cpu_secs,
        command,
    })
}

fn clock_ticks() -> f64 {
    crate::locked::output(std::process::Command::new("getconf").arg("CLK_TCK"))
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(100.0)
}

fn proc_stat_secs(pid: u32, ticks: f64) -> Option<f64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let after = &stat[stat.rfind(')')? + 1..];
    let fields: Vec<&str> = after.split_whitespace().collect();
    // Field 3 (state) is index 0 here; utime and stime are fields 14 and 15.
    let utime: f64 = fields.get(11)?.parse().ok()?;
    let stime: f64 = fields.get(12)?.parse().ok()?;
    Some((utime + stime) / ticks)
}

pub struct Lister {
    proc_ticks: Option<f64>,
}

impl Lister {
    pub fn new() -> Self {
        let proc_ticks = std::path::Path::new("/proc/self/stat")
            .exists()
            .then(clock_ticks);
        Self { proc_ticks }
    }

    pub fn list(&self) -> std::io::Result<Vec<Proc>> {
        let out = crate::locked::output(std::process::Command::new("ps").args([
            "-A",
            "-o",
            "pid=,ppid=,time=,command=",
        ]))?;
        let mut procs: Vec<Proc> = String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter_map(parse_ps_line)
            .collect();
        if let Some(ticks) = self.proc_ticks {
            for p in &mut procs {
                if let Some(secs) = proc_stat_secs(p.pid, ticks) {
                    p.cpu_secs = secs;
                }
            }
        }
        Ok(procs)
    }
}

impl Default for Lister {
    fn default() -> Self {
        Self::new()
    }
}

/// Every process under `root` (not `root` itself).
pub fn descendants(procs: &[Proc], root: u32) -> HashSet<u32> {
    let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
    for p in procs {
        children.entry(p.ppid).or_default().push(p.pid);
    }
    let mut out = HashSet::new();
    let mut stack = vec![root];
    while let Some(pid) = stack.pop() {
        for &child in children.get(&pid).into_iter().flatten() {
            if child != root && out.insert(child) {
                stack.push(child);
            }
        }
    }
    out
}

pub fn is_renderer(command: &str) -> bool {
    command.contains("--type=renderer")
}

/// A Chromium process: a child process (`--type=...`) or the browser's main process, which
/// Playwright starts with a remote-debugging pipe or port. The Playwright test runner itself
/// (node) is not one.
pub fn is_browser(command: &str) -> bool {
    command.contains("--type=")
        || command.contains("--remote-debugging-pipe")
        || command.contains("--remote-debugging-port")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Role {
    Renderer,
    /// The browser's main process (Playwright starts it with a remote-debugging pipe or port and
    /// no `--type=`; in an Electron run, the Electron main process).
    BrowserMain,
    /// Any other browser child process (GPU, network, utility).
    Browser,
    Host,
}

/// The role of `p` in a sample, or None when it is not measured.
pub fn role(p: &Proc, under_root: &HashSet<u32>, host_pid: Option<u32>) -> Option<Role> {
    if Some(p.pid) == host_pid {
        Some(Role::Host)
    } else if !under_root.contains(&p.pid) {
        None
    } else if is_renderer(&p.command) {
        Some(Role::Renderer)
    } else if p.command.contains("--type=") {
        Some(Role::Browser)
    } else if is_browser(&p.command) {
        Some(Role::BrowserMain)
    } else {
        None
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProcessCpu {
    pub pid: u32,
    pub role: Role,
    pub cpu_seconds: f64,
    pub command: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowReport {
    pub phase: String,
    pub started_at: f64,
    pub ended_at: f64,
    pub seconds: f64,
    /// Samples taken in the window (the one that closed it included).
    pub samples: u64,
    /// Sum over every measured process (renderers, other browser processes, host), percent of
    /// one core. This is the gated number.
    pub cpu_percent: f64,
    pub renderer_cpu_percent: f64,
    /// The browser's main process and its other child processes (GPU, network, utility).
    pub browser_cpu_percent: f64,
    pub host_cpu_percent: f64,
    pub processes: Vec<ProcessCpu>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostCpu {
    pub pid: u32,
    pub seconds: f64,
    pub cpu_seconds: f64,
    pub cpu_percent: f64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CpuReport {
    pub phase: String,
    pub root_pid: u32,
    #[serde(default)]
    pub host_pid: Option<u32>,
    pub windows: Vec<WindowReport>,
    pub host: Option<HostCpu>,
    pub samples: u64,
    /// True only when the sampler ended normally (its root exited). A sampler that failed leaves
    /// the last report it wrote with `complete: false`, which the gate refuses.
    #[serde(default)]
    pub complete: bool,
}

/// One open sampling window: first and last CPU time seen per measured process.
#[derive(Debug)]
pub struct Window {
    phase: String,
    started_at: f64,
    started: Instant,
    first: BTreeMap<u32, f64>,
    last: BTreeMap<u32, f64>,
    commands: BTreeMap<u32, (Role, String)>,
    opened: bool,
    samples: u64,
}

impl Window {
    pub fn new(phase: &str, started_at: f64, started: Instant) -> Self {
        Self {
            phase: phase.to_owned(),
            started_at,
            started,
            first: BTreeMap::new(),
            last: BTreeMap::new(),
            commands: BTreeMap::new(),
            opened: false,
            samples: 0,
        }
    }

    /// One sample. A process first seen after the window opened counts from zero (all its CPU
    /// falls in the window), which can only raise the number.
    pub fn observe(&mut self, procs: &[(&Proc, Role)]) {
        for (p, role) in procs {
            let base = if self.opened { 0.0 } else { p.cpu_secs };
            self.first.entry(p.pid).or_insert(base);
            self.last.insert(p.pid, p.cpu_secs);
            self.commands
                .entry(p.pid)
                .or_insert_with(|| (*role, p.command.chars().take(160).collect()));
        }
        self.opened = true;
        self.samples += 1;
    }

    pub fn close(self, ended_at: f64, ended: Instant) -> WindowReport {
        let seconds = ended.duration_since(self.started).as_secs_f64();
        let processes: Vec<ProcessCpu> = self
            .last
            .iter()
            .map(|(pid, last)| {
                let (role, command) = self
                    .commands
                    .get(pid)
                    .cloned()
                    .unwrap_or((Role::Browser, String::new()));
                ProcessCpu {
                    pid: *pid,
                    role,
                    cpu_seconds: (last - self.first.get(pid).copied().unwrap_or(0.0)).max(0.0),
                    command,
                }
            })
            .collect();
        let percent = |pick: &dyn Fn(Role) -> bool| {
            let secs: f64 = processes
                .iter()
                .filter(|p| pick(p.role))
                .map(|p| p.cpu_seconds)
                .sum();
            if seconds > 0.0 {
                secs / seconds * 100.0
            } else {
                0.0
            }
        };
        let cpu_percent = percent(&|_| true);
        let renderer_cpu_percent = percent(&|r| r == Role::Renderer);
        let browser_cpu_percent = percent(&|r| matches!(r, Role::Browser | Role::BrowserMain));
        let host_cpu_percent = percent(&|r| r == Role::Host);
        WindowReport {
            phase: self.phase,
            started_at: self.started_at,
            ended_at,
            seconds,
            samples: self.samples,
            cpu_percent,
            renderer_cpu_percent,
            browser_cpu_percent,
            host_cpu_percent,
            processes,
        }
    }
}

#[derive(Debug, Clone)]
pub struct SampleArgs {
    pub root_pid: u32,
    pub host_pid: Option<u32>,
    pub control: String,
    pub phase: String,
    pub out: PathBuf,
    pub interval: Duration,
}

fn current_phase(control: &str) -> Option<String> {
    let (status, body) = super::http::request(
        "GET",
        &format!("{control}/phase"),
        None,
        Duration::from_secs(2),
    )
    .ok()?;
    if status != 200 {
        return None;
    }
    let v: serde_json::Value = serde_json::from_str(&body).ok()?;
    v.get("name")?.as_str().map(str::to_owned)
}

fn write_report(path: &PathBuf, report: &CpuReport) -> std::io::Result<()> {
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(report)?)?;
    std::fs::rename(tmp, path)
}

/// Sample until `root_pid` exits; the report is rewritten after every window and at the end.
pub fn run(args: &SampleArgs) -> std::io::Result<CpuReport> {
    let lister = Lister::new();
    let mut report = CpuReport {
        phase: args.phase.clone(),
        root_pid: args.root_pid,
        host_pid: args.host_pid,
        ..CpuReport::default()
    };
    let started = Instant::now();
    let host_start = match args.host_pid {
        Some(pid) => lister
            .list()?
            .into_iter()
            .find(|p| p.pid == pid)
            .map(|p| p.cpu_secs),
        None => None,
    };
    let mut host_last = host_start;
    let mut open: Option<Window> = None;
    loop {
        let procs = lister.list()?;
        report.samples += 1;
        if let Some(pid) = args.host_pid
            && let Some(p) = procs.iter().find(|p| p.pid == pid)
        {
            host_last = Some(p.cpu_secs);
        }
        let alive = procs.iter().any(|p| p.pid == args.root_pid);
        let under = descendants(&procs, args.root_pid);
        let measured: Vec<(&Proc, Role)> = procs
            .iter()
            .filter_map(|p| role(p, &under, args.host_pid).map(|r| (p, r)))
            .collect();
        let in_phase = alive && current_phase(&args.control).as_deref() == Some(&args.phase);
        if in_phase {
            open.get_or_insert_with(|| Window::new(&args.phase, now_ms(), Instant::now()))
                .observe(&measured);
        } else if let Some(window) = open.take() {
            window_closed(&mut report, window, &measured, args)?;
        }
        if !alive {
            break;
        }
        std::thread::sleep(args.interval);
    }
    if let Some(window) = open.take() {
        report.windows.push(window.close(now_ms(), Instant::now()));
    }
    if let (Some(pid), Some(first), Some(last)) = (args.host_pid, host_start, host_last) {
        let seconds = started.elapsed().as_secs_f64();
        report.host = Some(HostCpu {
            pid,
            seconds,
            cpu_seconds: last - first,
            cpu_percent: if seconds > 0.0 {
                (last - first) / seconds * 100.0
            } else {
                0.0
            },
        });
    }
    report.complete = true;
    write_report(&args.out, &report)?;
    Ok(report)
}

fn window_closed(
    report: &mut CpuReport,
    mut window: Window,
    measured: &[(&Proc, Role)],
    args: &SampleArgs,
) -> std::io::Result<()> {
    // The processes' times at the moment the phase ended close the window.
    window.observe(measured);
    report.windows.push(window.close(now_ms(), Instant::now()));
    write_report(&args.out, report)
}

/// Stop `root` and every process under it: TERM, then KILL whatever is left after `grace`.
/// Used by the runner on a timeout or an interrupt, so Chromium is never left behind.
pub fn kill_tree(root: u32, grace: Duration) -> std::io::Result<usize> {
    let lister = Lister::new();
    let procs = lister.list()?;
    let mut pids: Vec<u32> = descendants(&procs, root).into_iter().collect();
    pids.push(root);
    let send = |signal: &str, pids: &[u32]| {
        if pids.is_empty() {
            return;
        }
        let _ = crate::locked::status(
            std::process::Command::new("kill")
                .arg(signal)
                .args(pids.iter().map(u32::to_string))
                .stderr(std::process::Stdio::null()),
        );
    };
    let alive = |lister: &Lister| -> std::io::Result<Vec<u32>> {
        Ok(lister
            .list()?
            .iter()
            .filter(|p| pids.contains(&p.pid))
            .map(|p| p.pid)
            .collect())
    };
    send("-TERM", &pids);
    let mut deadline = Instant::now() + grace;
    let mut killed = false;
    loop {
        let left = alive(&lister)?;
        if left.is_empty() {
            break;
        }
        if Instant::now() >= deadline {
            if killed {
                break;
            }
            send("-KILL", &left);
            killed = true;
            // Give the kernel a moment to take them away.
            deadline = Instant::now() + Duration::from_secs(1);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Ok(pids.len())
}
