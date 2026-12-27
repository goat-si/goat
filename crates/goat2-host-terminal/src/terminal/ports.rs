//! The TCP ports the programs of a terminal listen on, read from the operating system.
//!
//! herdr-core knows the first process of each terminal. Its programs are that process, everything in its session and all
//! descendants. A program that left both (a daemon) is not counted. Linux reads /proc, macOS asks ps and lsof for
//! ids and ports only, never for arguments. On other systems the ports are not known.

use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
#[cfg(any(target_os = "linux", target_os = "macos", test))]
use std::net::{IpAddr, Ipv4Addr};
use std::time::Duration;

/// Ports reported for one terminal, lowest first.
const MAX_PORTS: usize = 64;
/// A machine that cannot answer in this time has no answer.
const LIMIT: Duration = Duration::from_secs(5);

#[cfg(any(target_os = "linux", target_os = "macos", test))]
struct Process {
    pid: u32,
    parent: u32,
    /// The session's first process, where the system says.
    session: Option<u32>,
    /// Resident memory in bytes, where the list of processes has it.
    rss: u64,
    #[cfg(target_os = "linux")]
    start: Option<u64>,
}

/// A process with its start time, so that another one with the same id is not taken for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SeenProcess {
    pub(super) pid: u32,
    pub(super) start: u64,
}

impl SeenProcess {
    pub fn now(pid: u32) -> Option<Self> {
        let start = goat2_host_kit::wait_probe::process_start(pid).ok()??;
        Some(Self { pid, start })
    }

    /// It still runs, and its id was not given to another one.
    pub fn is_running(&self) -> bool {
        Self::now(self.pid).as_ref() == Some(self) && !has_ended(self.pid)
    }
}

/// A terminal to look at.
#[cfg_attr(
    not(any(target_os = "linux", target_os = "macos")),
    allow(dead_code, reason = "no other system tells the ports")
)]
pub(super) struct Root {
    /// Its first process.
    pub(super) pid: u32,
    /// The value of [MARKER] that its programs inherited. It also finds one that left the terminal.
    pub(super) marker: Option<String>,
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
const MARKER: &str = super::service::SERVER_ID_ENV;

/// What the programs of a terminal are and do.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Programs {
    pub processes: Vec<SeenProcess>,
    pub rss_bytes: u64,
    /// The TCP addresses they listen on. None when they are not known.
    pub listeners: Option<Vec<SocketAddr>>,
}

/// The processes of the terminal whose first process is root.
#[cfg(any(target_os = "linux", target_os = "macos", test))]
fn programs(table: &[Process], root: u32) -> HashSet<u32> {
    let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
    for process in table {
        children
            .entry(process.parent)
            .or_default()
            .push(process.pid);
    }
    let mut found = HashSet::new();
    let mut open: Vec<u32> = table
        .iter()
        .filter(|process| process.pid == root || process.session == Some(root))
        .map(|process| process.pid)
        .collect();
    while let Some(pid) = open.pop() {
        if found.insert(pid) {
            open.extend(children.get(&pid).into_iter().flatten());
        }
    }
    found
}

/// The listening ports of each terminal, by its first process. A terminal whose ports are not known is missing.
pub(super) async fn listening(roots: Vec<u32>) -> HashMap<u32, Vec<u16>> {
    let roots = roots.into_iter().map(|pid| Root { pid, marker: None });
    let found = listening_with_addr(roots.collect()).await;
    let ports = |programs: Programs| {
        let mut ports: Vec<u16> = programs.listeners?.iter().map(SocketAddr::port).collect();
        ports.sort_unstable();
        ports.dedup();
        ports.truncate(MAX_PORTS);
        Some(ports)
    };
    (found.into_iter())
        .filter_map(|(root, programs)| Some((root, ports(programs)?)))
        .collect()
}

/// The programs of each terminal and the addresses they listen on, by its first process.
pub(super) async fn listening_with_addr(roots: Vec<Root>) -> HashMap<u32, Programs> {
    if roots.is_empty() {
        return HashMap::new();
    }
    let found = tokio::time::timeout(LIMIT, system::listening(roots)).await;
    found.ok().flatten().unwrap_or_default()
}

/// The processes that inherited this [MARKER].
pub(super) fn marked(marker: &str) -> HashSet<SeenProcess> {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    return markers().remove(marker).unwrap_or_default();
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = marker;
        HashSet::new()
    }
}

/// This user's processes by the [MARKER] in their environment. Nothing else of an environment is kept.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn markers() -> HashMap<String, HashSet<SeenProcess>> {
    let mut found: HashMap<String, HashSet<SeenProcess>> = HashMap::new();
    for pid in system::pids().unwrap_or_default() {
        let Some(process) = SeenProcess::now(pid) else {
            continue;
        };
        let marker = system::environment(pid).and_then(|all| {
            let value = |one: &[u8]| {
                let value = one.strip_prefix(MARKER.as_bytes())?.strip_prefix(b"=")?;
                String::from_utf8(value.to_vec()).ok()
            };
            all.split(|byte| *byte == 0).find_map(value)
        });
        // The id could have gone to another process between the two reads.
        if let Some(marker) = marker
            && SeenProcess::now(pid) == Some(process)
        {
            found.entry(marker).or_default().insert(process);
        }
    }
    found
}

/// The environment in what macOS tells about a process: the number of arguments, the path of the program, padding, the
/// arguments, then the environment. An argument that looks like a variable is none.
#[cfg(any(test, target_os = "macos"))]
fn environment_of(arguments: &[u8]) -> Option<&[u8]> {
    let (count, rest) = arguments.split_first_chunk::<4>()?;
    let path_end = rest.iter().position(|byte| *byte == 0)?;
    let rest = &rest[path_end..];
    let mut rest = &rest[rest.iter().position(|byte| *byte != 0)?..];
    for _ in 0..i32::from_ne_bytes(*count) {
        let end = rest.iter().position(|byte| *byte == 0)?;
        rest = &rest[end + 1..];
    }
    Some(rest)
}

/// It ended and only waits for its parent.
pub(super) fn has_ended(pid: u32) -> bool {
    #[cfg(target_os = "linux")]
    return system::process(pid).is_none();
    #[cfg(not(target_os = "linux"))]
    {
        let _ = pid;
        false
    }
}

#[cfg(target_os = "linux")]
mod system {
    use super::*;

    pub(super) async fn listening(roots: Vec<Root>) -> Option<HashMap<u32, Programs>> {
        tokio::task::spawn_blocking(move || read(&roots))
            .await
            .ok()?
    }

    fn read(roots: &[Root]) -> Option<HashMap<u32, Programs>> {
        // The processes first: whatever one of them opens until the sockets are read is seen.
        let table = processes()?;
        let mut sockets = listeners(&std::fs::read_to_string("/proc/net/tcp").ok()?);
        // Without IPv6 there is no such file.
        if let Ok(v6) = std::fs::read_to_string("/proc/net/tcp6") {
            sockets.extend(listeners(&v6));
        }
        let any_marker = roots.iter().any(|root| root.marker.is_some());
        let markers = any_marker.then(super::markers).unwrap_or_default();
        let known = roots.iter().map(|root| {
            let mut pids = programs(&table, root.pid);
            let own = table.iter().filter(|process| pids.contains(&process.pid));
            let seen = |process: &Process| {
                let (pid, start) = (process.pid, process.start?);
                Some(SeenProcess { pid, start })
            };
            let mut processes: HashSet<SeenProcess> = own.filter_map(seen).collect();
            let marked = (root.marker.as_ref()).and_then(|marker| markers.get(marker));
            processes.extend(marked.into_iter().flatten().copied());
            pids.extend(processes.iter().map(|process| process.pid));
            let listeners = pids.iter().try_fold(Vec::new(), |mut found, pid| {
                let open = sockets_of(*pid)?;
                found.extend(open.iter().filter_map(|inode| sockets.get(inode)).copied());
                Some(found)
            });
            let rss = |process: &&Process| pids.contains(&process.pid);
            let programs = Programs {
                rss_bytes: table.iter().filter(rss).map(|process| process.rss).sum(),
                processes: processes.into_iter().collect(),
                listeners,
            };
            (root.pid, programs)
        });
        Some(known.collect())
    }

    pub(super) fn environment(pid: u32) -> Option<Vec<u8>> {
        std::fs::read(folder(pid).join("environ")).ok()
    }

    /// Where a process shows what it has: its own folder, or that of a thread that goes on when the first one has ended.
    fn folder(pid: u32) -> std::path::PathBuf {
        let own = std::path::PathBuf::from(format!("/proc/{pid}"));
        let has_ended = |folder: &std::path::Path| {
            let line = std::fs::read_to_string(folder.join("stat")).unwrap_or_default();
            let state = line.rsplit_once(')').map(|(_, rest)| rest.trim_start());
            state.is_none_or(|state| state.starts_with(['Z', 'X']))
        };
        if !has_ended(&own) {
            return own;
        }
        let threads = std::fs::read_dir(own.join("task")).into_iter().flatten();
        let mut threads = threads.flatten().map(|thread| thread.path());
        threads.find(|thread| !has_ended(thread)).unwrap_or(own)
    }

    /// Socket inode to address for each listening socket of a /proc/net/tcp table.
    pub(super) fn listeners(table: &str) -> HashMap<u64, SocketAddr> {
        table
            .lines()
            .skip(1)
            .filter_map(|line| {
                let columns: Vec<&str> = line.split_whitespace().collect();
                let (ip, port) = columns.get(1)?.rsplit_once(':')?;
                // 0A is TCP_LISTEN.
                if *columns.get(3)? != "0A" {
                    return None;
                }
                let port = u16::from_str_radix(port, 16).ok()?;
                let inode = columns.get(9)?.parse().ok()?;
                Some((inode, SocketAddr::new(address(ip)?, port)))
            })
            .collect()
    }

    /// The kernel prints an address as numbers of 32 bits in the byte order of the machine.
    pub(super) fn address(hex: &str) -> Option<IpAddr> {
        let word = |at: usize| u32::from_str_radix(hex.get(at..at + 8)?, 16).ok();
        match hex.len() {
            8 => Some(Ipv4Addr::from(word(0)?.to_ne_bytes()).into()),
            32 => {
                let mut bytes = [0; 16];
                for (index, part) in bytes.chunks_exact_mut(4).enumerate() {
                    part.copy_from_slice(&word(index * 8)?.to_ne_bytes());
                }
                Some(std::net::Ipv6Addr::from(bytes).into())
            }
            _ => None,
        }
    }

    pub(super) fn pids() -> Option<Vec<u32>> {
        let entries = std::fs::read_dir("/proc").ok()?.flatten();
        Some(
            entries
                .filter_map(|entry| entry.file_name().to_str()?.parse().ok())
                .collect(),
        )
    }

    fn processes() -> Option<Vec<Process>> {
        Some(pids()?.into_iter().filter_map(process).collect())
    }

    pub(super) fn process(pid: u32) -> Option<Process> {
        stat(
            pid,
            &std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?,
        )
    }

    fn page_size() -> u64 {
        // SAFETY: reads a constant of the system.
        u64::try_from(unsafe { libc::sysconf(libc::_SC_PAGESIZE) }).unwrap_or(4096)
    }

    /// "pid (name) state parent group session ...": the name can hold spaces and brackets.
    pub(super) fn stat(pid: u32, line: &str) -> Option<Process> {
        let mut fields = line.rsplit_once(')')?.1.split_whitespace();
        let has_ended = matches!(fields.next()?, "Z" | "X");
        let parent = fields.next()?.parse().ok()?;
        let session = fields.nth(1)?.parse().ok();
        // Fields 20, 22 and 24 of the line, counted on from the session (field 6).
        let threads: Option<u32> = fields.nth(13).and_then(|threads| threads.parse().ok());
        // A program that ended and waits for its parent has no sockets and no children, and Linux lets nobody look. The
        // same state with more threads means that only the first one ended.
        if has_ended && threads.is_none_or(|threads| threads <= 1) {
            return None;
        }
        Some(Process {
            pid,
            parent,
            session,
            start: fields.nth(1).and_then(|start| start.parse().ok()),
            rss: (fields.nth(1).and_then(|pages| pages.parse::<u64>().ok())).unwrap_or(0)
                * page_size(),
        })
    }

    /// The sockets a process has open. None when this user may not see them.
    fn sockets_of(pid: u32) -> Option<Vec<u64>> {
        let files = match std::fs::read_dir(folder(pid).join("fd")) {
            Ok(files) => files,
            Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => return None,
            // It ended.
            Err(_) => return Some(Vec::new()),
        };
        let inode = |file: std::fs::DirEntry| {
            let target = std::fs::read_link(file.path()).ok()?;
            let inode = target
                .to_str()?
                .strip_prefix("socket:[")?
                .strip_suffix(']')?;
            inode.parse().ok()
        };
        Some(files.flatten().filter_map(inode).collect())
    }
}

#[cfg(target_os = "macos")]
mod system {
    use super::*;
    use tokio::process::Command;

    async fn run(mut command: Command, args: &[&str]) -> Option<String> {
        command.args(args).kill_on_drop(true);
        let output = goat2_engine_api::spawn_guard::tokio_output(&mut command)
            .await
            .ok()?;
        // lsof ends with 1 when one of the processes listens nowhere.
        matches!(output.status.code(), Some(0 | 1))
            .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
    }

    pub(super) fn pids() -> Option<Vec<u32>> {
        // SAFETY: without a buffer it only answers how many there are.
        let count = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
        // Some more, for those that start meanwhile.
        let mut pids = vec![0_i32; usize::try_from(count).ok()? + 64];
        let size = i32::try_from(std::mem::size_of_val(pids.as_slice())).ok()?;
        // SAFETY: a buffer of this size, which it fills at most.
        let count = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), size) };
        pids.truncate(usize::try_from(count).ok()?);
        Some(
            pids.into_iter()
                .filter_map(|pid| u32::try_from(pid).ok())
                .collect(),
        )
    }

    /// None for processes of other users and for those the system protects.
    pub(super) fn environment(pid: u32) -> Option<Vec<u8>> {
        let mut name = [
            libc::CTL_KERN,
            libc::KERN_PROCARGS2,
            i32::try_from(pid).ok()?,
        ];
        let mut size: libc::size_t = 0;
        // SAFETY: a name of three parts. Without a buffer it only answers the size.
        let asked = unsafe {
            libc::sysctl(
                name.as_mut_ptr(),
                3,
                std::ptr::null_mut(),
                &mut size,
                std::ptr::null_mut(),
                0,
            )
        };
        if asked != 0 {
            return None;
        }
        let mut all = vec![0_u8; size];
        // SAFETY: a buffer of this size. The size becomes what was written.
        let read = unsafe {
            libc::sysctl(
                name.as_mut_ptr(),
                3,
                all.as_mut_ptr().cast(),
                &mut size,
                std::ptr::null_mut(),
                0,
            )
        };
        all.truncate(size);
        (read == 0).then(|| environment_of(&all).map(<[u8]>::to_vec))?
    }

    pub(super) async fn listening(roots: Vec<Root>) -> Option<HashMap<u32, Programs>> {
        let before = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?
            .as_micros();
        let any_marker = roots.iter().any(|root| root.marker.is_some());
        let markers = match any_marker {
            true => tokio::task::spawn_blocking(super::markers).await.ok()?,
            false => HashMap::new(),
        };
        let table = parse_ps(&run(Command::new("/bin/ps"), &["-axo", "pid=,ppid=,rss="]).await?);
        let trees: Vec<(u32, HashSet<u32>)> = roots
            .iter()
            .map(|root| {
                let mut pids = programs(&table, root.pid);
                let marked = root.marker.as_ref().and_then(|marker| markers.get(marker));
                pids.extend(marked.into_iter().flatten().map(|process| process.pid));
                (root.pid, pids)
            })
            .collect();
        let all: HashSet<u32> = trees.iter().flat_map(|(_, pids)| pids).copied().collect();
        if all.is_empty() {
            let nothing = || Programs {
                listeners: Some(Vec::new()),
                ..Programs::default()
            };
            return Some(roots.iter().map(|root| (root.pid, nothing())).collect());
        }
        let pids = all.iter().map(u32::to_string).collect::<Vec<_>>().join(",");
        let args = [
            "-w",
            "-n",
            "-P",
            "-a",
            "-p",
            &pids,
            "-iTCP",
            "-sTCP:LISTEN",
            "-F",
            "pn",
        ];
        // lsof leaves out programs of other users, which a terminal of this user starts only through sudo.
        let ports = parse_lsof(&run(Command::new("/usr/sbin/lsof"), &args).await?);
        let of = |pids: HashSet<u32>| {
            let open = pids.iter().filter_map(|pid| ports.get(pid)).flatten();
            let own = table.iter().filter(|process| pids.contains(&process.pid));
            Programs {
                listeners: Some(open.copied().collect()),
                rss_bytes: own.map(|process| process.rss).sum(),
                // One that started after the list was asked for has got the id of one in it.
                processes: (pids.into_iter().filter_map(SeenProcess::now))
                    .filter(|process| u128::from(process.start) <= before)
                    .collect(),
            }
        };
        Some(
            trees
                .into_iter()
                .map(|(root, pids)| (root, of(pids)))
                .collect(),
        )
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
mod system {
    use super::*;

    pub(super) async fn listening(_: Vec<Root>) -> Option<HashMap<u32, Programs>> {
        None
    }
}

/// Lines of "pid parent", and the memory in KiB behind them when it was asked for.
#[cfg(any(test, target_os = "macos"))]
fn parse_ps(text: &str) -> Vec<Process> {
    let process = |line: &str| {
        let mut fields = line.split_whitespace();
        Some(Process {
            pid: fields.next()?.parse().ok()?,
            parent: fields.next()?.parse().ok()?,
            session: None,
            #[cfg(target_os = "linux")]
            start: None,
            rss: fields
                .next()
                .and_then(|kib| kib.parse::<u64>().ok())
                .unwrap_or(0)
                * 1024,
        })
    };
    text.lines().filter_map(process).collect()
}

/// lsof -F pn: a line "p<pid>", then "n<address>:<port>" for each of its sockets.
#[cfg(any(test, target_os = "macos"))]
fn parse_lsof(text: &str) -> HashMap<u32, Vec<SocketAddr>> {
    let mut found: HashMap<u32, Vec<SocketAddr>> = HashMap::new();
    let mut pid = None;
    for line in text.lines() {
        if let Some(id) = line.strip_prefix('p') {
            pid = id.parse().ok();
        } else if let (Some(name), Some(pid)) = (line.strip_prefix('n'), pid)
            && let Some(address) = lsof_address(name)
        {
            found.entry(pid).or_default().push(address);
        }
    }
    found
}

/// "*" stands for every address. One that cannot be read counts as that too.
#[cfg(any(test, target_os = "macos"))]
fn lsof_address(name: &str) -> Option<SocketAddr> {
    let (host, port) = name.rsplit_once(':')?;
    let ip = host
        .trim_start_matches('[')
        .trim_end_matches(']')
        .parse::<IpAddr>();
    Some(SocketAddr::new(
        ip.unwrap_or(Ipv4Addr::UNSPECIFIED.into()),
        port.parse().ok()?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sorted(found: HashSet<u32>) -> Vec<u32> {
        let mut found: Vec<u32> = found.into_iter().collect();
        found.sort_unstable();
        found
    }

    #[test]
    fn programs_are_the_session_and_all_descendants() {
        let process = |pid, parent, session| Process {
            pid,
            parent,
            session,
            rss: 0,
            #[cfg(target_os = "linux")]
            start: None,
        };
        let table = [
            process(10, 1, Some(10)),
            process(11, 10, Some(10)),
            // Its shell ended, and it is still in the session.
            process(12, 1, Some(10)),
            // A session of its own under the terminal's shell.
            process(13, 11, Some(13)),
            process(14, 13, Some(13)),
            process(20, 1, Some(20)),
        ];
        assert_eq!(sorted(programs(&table, 10)), [10, 11, 12, 13, 14]);
        assert_eq!(sorted(programs(&table, 99)), [] as [u32; 0]);
        let table = parse_ps("  10     1\n  11    10\nPID PPID\n  20 1\n");
        assert_eq!(sorted(programs(&table, 10)), [10, 11]);
    }

    #[test]
    fn lsof_lines_belong_to_the_process_above_them() {
        let found = parse_lsof("p10\nf3\nn*:3000\nf4\nn[::1]:3001\np11\nf9\nn127.0.0.1:8080\n");
        let addresses = |all: &[&str]| -> Vec<SocketAddr> {
            all.iter().map(|one| one.parse().unwrap()).collect()
        };
        assert_eq!(found[&10], addresses(&["0.0.0.0:3000", "[::1]:3001"]));
        assert_eq!(found[&11], addresses(&["127.0.0.1:8080"]));
        assert_eq!(parse_ps("10 1 2048\n")[0].rss, 2048 * 1024);
    }

    #[test]
    fn an_argument_is_no_variable() {
        let mut all = 3_i32.to_ne_bytes().to_vec();
        all.extend(
            b"/bin/x\0\0\0\0x\0\0GOAT_SERVER_ID=srv_argument\0GOAT_SERVER_ID=srv_1\0HOME=/h\0",
        );
        let environment = environment_of(&all).unwrap();
        assert_eq!(environment, b"GOAT_SERVER_ID=srv_1\0HOME=/h\0");
        assert_eq!(environment_of(b"\x01\0\0\0/bin/x"), None);
        assert_eq!(environment_of(b""), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn proc_tables_are_read_by_column() {
        let table = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n   0: 0100007F:0BB8 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 555 1 0 100 0 0 10 0\n   1: 0100007F:0BB9 0100007F:0BB8 01 00000000:00000000 00:00000000 00000000  1000        0 556 1 0 100 0 0 10 0\n";
        let address = "127.0.0.1:3000".parse().unwrap();
        assert_eq!(system::listeners(table), HashMap::from([(555, address)]));
        let ip = |hex| system::address(hex).unwrap().to_string();
        assert_eq!(ip("00000000"), "0.0.0.0");
        assert_eq!(ip("00000000000000000000000001000000"), "::1");
        assert_eq!(ip("0000000000000000FFFF00000100007F"), "::ffff:127.0.0.1");
        let process = system::stat(42, "42 (a) b (c) S 7 42 40 34816 42 4194304").unwrap();
        assert_eq!((process.parent, process.session), (7, Some(40)));
        let own = system::process(std::process::id()).unwrap();
        assert_eq!(own.start, SeenProcess::now(own.pid).map(|seen| seen.start));
        assert!(own.rss > 0);
        assert!(system::stat(42, "42 (sh) Z 7 42 40 0 -1 4194304").is_none());
        let ended = |threads: u32| {
            format!("42 (sh) Z 7 42 40 0 -1 4 0 0 0 0 0 0 0 0 20 0 {threads} 0 99 0 0")
        };
        assert!(system::stat(42, &ended(1)).is_none());
        let process = system::stat(42, &ended(2)).unwrap();
        assert_eq!((process.session, process.start), (Some(40), Some(99)));
    }

    /// This test process listens itself: the first process of a terminal can be any process.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_listening_program_shows_its_port_until_it_closes_it() {
        let own = std::process::id();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let v6 = std::net::TcpListener::bind("[::1]:0").ok();
        let port = listener.local_addr().unwrap().port();
        let found = listening(vec![own, u32::MAX]).await;
        assert!(found[&own].contains(&port), "{found:?}");
        if let Some(v6) = v6 {
            assert!(found[&own].contains(&v6.local_addr().unwrap().port()));
        }
        assert_eq!(found[&u32::MAX], [] as [u16; 0]);
        // A child that ended and was not waited for.
        let mut child = std::process::Command::new("true").spawn().unwrap();
        let stat = format!("/proc/{}/stat", child.id());
        let ended = async {
            while !std::fs::read_to_string(&stat).unwrap().contains(") Z ") {
                tokio::task::yield_now().await;
            }
        };
        tokio::time::timeout(Duration::from_secs(10), ended)
            .await
            .unwrap();
        assert!(listening(vec![own]).await[&own].contains(&port));
        child.wait().unwrap();
        drop(listener);
        assert!(!listening(vec![own]).await[&own].contains(&port));
    }
}
