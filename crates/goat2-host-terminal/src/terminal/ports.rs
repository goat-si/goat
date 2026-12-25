//! The TCP ports the programs of a terminal listen on, read from the operating system.
//!
//! herdr-core knows the first process of each terminal. Its programs are that process, everything in its session and all
//! descendants. A program that left both (a daemon) is not counted. Linux reads /proc, macOS asks ps and lsof for
//! ids and ports only, never for arguments. On other systems the ports are not known.

use std::collections::HashMap;
#[cfg(any(target_os = "linux", target_os = "macos", test))]
use std::collections::HashSet;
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
    if roots.is_empty() {
        return HashMap::new();
    }
    let found = tokio::time::timeout(LIMIT, system::listening(roots)).await;
    let mut found = found.ok().flatten().unwrap_or_default();
    for ports in found.values_mut() {
        ports.sort_unstable();
        ports.dedup();
        ports.truncate(MAX_PORTS);
    }
    found
}

#[cfg(target_os = "linux")]
mod system {
    use super::*;

    pub(super) async fn listening(roots: Vec<u32>) -> Option<HashMap<u32, Vec<u16>>> {
        tokio::task::spawn_blocking(move || read(&roots))
            .await
            .ok()?
    }

    fn read(roots: &[u32]) -> Option<HashMap<u32, Vec<u16>>> {
        let mut sockets = listeners(&std::fs::read_to_string("/proc/net/tcp").ok()?);
        // Without IPv6 there is no such file.
        if let Ok(v6) = std::fs::read_to_string("/proc/net/tcp6") {
            sockets.extend(listeners(&v6));
        }
        let table = processes()?;
        let known = roots.iter().filter_map(|root| {
            let mut ports = Vec::new();
            for pid in programs(&table, *root) {
                ports.extend(
                    sockets_of(pid)?
                        .iter()
                        .filter_map(|inode| sockets.get(inode)),
                );
            }
            Some((*root, ports))
        });
        Some(known.collect())
    }

    /// Socket inode to port for each listening socket of a /proc/net/tcp table.
    pub(super) fn listeners(table: &str) -> HashMap<u64, u16> {
        table
            .lines()
            .skip(1)
            .filter_map(|line| {
                let columns: Vec<&str> = line.split_whitespace().collect();
                let (_, port) = columns.get(1)?.rsplit_once(':')?;
                // 0A is TCP_LISTEN.
                (*columns.get(3)? == "0A").then_some((
                    columns.get(9)?.parse().ok()?,
                    u16::from_str_radix(port, 16).ok()?,
                ))
            })
            .collect()
    }

    fn processes() -> Option<Vec<Process>> {
        let entries = std::fs::read_dir("/proc").ok()?;
        let process = |entry: std::fs::DirEntry| {
            let pid = entry.file_name().to_str()?.parse().ok()?;
            stat(
                pid,
                &std::fs::read_to_string(entry.path().join("stat")).ok()?,
            )
        };
        Some(entries.flatten().filter_map(process).collect())
    }

    /// "pid (name) state parent group session ...": the name can hold spaces and brackets.
    pub(super) fn stat(pid: u32, line: &str) -> Option<Process> {
        let mut fields = line.rsplit_once(')')?.1.split_whitespace();
        // A program that ended and waits for its parent has no sockets and no children, and Linux lets nobody look.
        if matches!(fields.next()?, "Z" | "X") {
            return None;
        }
        Some(Process {
            pid,
            parent: fields.next()?.parse().ok()?,
            session: fields.nth(1)?.parse().ok(),
        })
    }

    /// The sockets a process has open. None when this user may not see them.
    fn sockets_of(pid: u32) -> Option<Vec<u64>> {
        let files = match std::fs::read_dir(format!("/proc/{pid}/fd")) {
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

    pub(super) async fn listening(roots: Vec<u32>) -> Option<HashMap<u32, Vec<u16>>> {
        let table = parse_ps(&run(Command::new("/bin/ps"), &["-axo", "pid=,ppid="]).await?);
        let trees: Vec<(u32, HashSet<u32>)> = roots
            .iter()
            .map(|root| (*root, programs(&table, *root)))
            .collect();
        let all: HashSet<u32> = trees.iter().flat_map(|(_, pids)| pids).copied().collect();
        if all.is_empty() {
            return Some(roots.into_iter().map(|root| (root, Vec::new())).collect());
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
            pids.iter()
                .filter_map(|pid| ports.get(pid))
                .flatten()
                .copied()
                .collect()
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

    pub(super) async fn listening(_: Vec<u32>) -> Option<HashMap<u32, Vec<u16>>> {
        None
    }
}

/// Lines of "pid parent".
#[cfg(any(test, target_os = "macos"))]
fn parse_ps(text: &str) -> Vec<Process> {
    let process = |line: &str| {
        let mut fields = line.split_whitespace();
        Some(Process {
            pid: fields.next()?.parse().ok()?,
            parent: fields.next()?.parse().ok()?,
            session: None,
        })
    };
    text.lines().filter_map(process).collect()
}

/// lsof -F pn: a line "p<pid>", then "n<address>:<port>" for each of its sockets.
#[cfg(any(test, target_os = "macos"))]
fn parse_lsof(text: &str) -> HashMap<u32, Vec<u16>> {
    let mut found: HashMap<u32, Vec<u16>> = HashMap::new();
    let mut pid = None;
    for line in text.lines() {
        if let Some(id) = line.strip_prefix('p') {
            pid = id.parse().ok();
        } else if let (Some(name), Some(pid)) = (line.strip_prefix('n'), pid)
            && let Some(port) = name
                .rsplit_once(':')
                .and_then(|(_, port)| port.parse().ok())
        {
            found.entry(pid).or_default().push(port);
        }
    }
    found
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
        assert_eq!(found[&10], [3000, 3001]);
        assert_eq!(found[&11], [8080]);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn proc_tables_are_read_by_column() {
        let table = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n   0: 0100007F:0BB8 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 555 1 0 100 0 0 10 0\n   1: 0100007F:0BB9 0100007F:0BB8 01 00000000:00000000 00:00000000 00000000  1000        0 556 1 0 100 0 0 10 0\n";
        assert_eq!(system::listeners(table), HashMap::from([(555, 3000)]));
        let process = system::stat(42, "42 (a) b (c) S 7 42 40 34816 42 4194304").unwrap();
        assert_eq!((process.parent, process.session), (7, Some(40)));
        assert!(system::stat(42, "42 (sh) Z 7 42 40 0 -1 4194304").is_none());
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
