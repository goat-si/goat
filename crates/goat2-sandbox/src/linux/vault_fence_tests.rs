//! Filter decisions on both CPUs, and the layers that need no namespace against the real kernel.

use super::*;
use crate::linux::tests::eval_seccomp_data;
use crate::linux::{SECCOMP_RET_ERRNO_EPERM, SECCOMP_RET_KILL_PROCESS};

const ARCHES: [SeccompArch; 2] = [SeccompArch::X86_64, SeccompArch::Aarch64];

#[test]
fn the_filter_denies_its_list_and_nothing_an_agent_needs() {
    // ptrace, process_vm_readv/writev, keyctl, add_key, request_key, open_by_handle_at, setns, mount, umount2,
    // pivot_root. Then kill, clone, unshare, execve, tgkill, chroot, connect.
    let own = [
        (
            SeccompArch::X86_64,
            [101, 310, 311, 250, 248, 249, 304, 308, 165, 166, 155],
            [62, 56, 272, 59, 234, 161, 42],
        ),
        (
            SeccompArch::Aarch64,
            [117, 270, 271, 219, 217, 218, 265, 268, 40, 39, 41],
            [129, 220, 97, 221, 131, 51, 203],
        ),
    ];
    for (arch, denied, allowed) in own {
        let plan = build_vault_fence_seccomp(arch);
        let decide = |nr| eval_seccomp_data(&plan.instructions, arch.audit_arch(), nr, [0; 4]);
        // io_uring_setup/enter/register, open_tree .. fspick, pidfd_open, pidfd_getfd, mount_setattr, open_tree_attr.
        let shared = (425..=434).chain([438, 442, 467]);
        let mut listed: Vec<u32> = denied.into_iter().chain(shared).collect();
        listed.sort_unstable();
        assert_eq!(plan.denied_syscalls, listed, "{arch:?}");
        for nr in listed {
            assert_eq!(decide(nr), SECCOMP_RET_ERRNO_EPERM, "{arch:?} {nr}");
        }
        // clone3 is 435 on both.
        for nr in allowed.into_iter().chain([435]) {
            assert_eq!(decide(nr), SECCOMP_RET_ALLOW, "{arch:?} {nr}");
        }
        assert_eq!(decide(0x4000_0000 | 101), SECCOMP_RET_KILL_PROCESS);
        let i386 = eval_seccomp_data(&plan.instructions, 0x4000_0003, 26, [0; 4]);
        assert_eq!(i386, SECCOMP_RET_KILL_PROCESS);
    }
}

#[test]
fn sockets_that_reach_tcp_listeners_around_landlock_are_refused() {
    const AF_UNIX: u64 = 1;
    const AF_NETLINK: u64 = 16;
    const STREAM: u64 = 1;
    let refused = |errno: u32| SECCOMP_RET_ERRNO | errno;
    for arch in ARCHES {
        let plan = build_vault_fence_seccomp(arch);
        let decide = |nr, args| eval_seccomp_data(&plan.instructions, arch.audit_arch(), nr, args);
        let socket = syscalls::socket_syscall(arch);
        for (domain, protocol, expected) in [
            (AF_UNIX, 0, SECCOMP_RET_ALLOW),
            (u64::from(AF_INET), 0, SECCOMP_RET_ALLOW),
            (u64::from(AF_INET), 6, SECCOMP_RET_ALLOW),
            (u64::from(AF_INET6), 17, SECCOMP_RET_ALLOW),
            (AF_NETLINK, 0, SECCOMP_RET_ALLOW),
            (u64::from(AF_INET), 262, refused(EPROTONOSUPPORT)),
            (u64::from(AF_INET6), 262, refused(EPROTONOSUPPORT)),
            (u64::from(AF_INET6), 256, refused(EPROTONOSUPPORT)),
            (u64::from(AF_SMC), 0, refused(EAFNOSUPPORT)),
            (u64::from(AF_SMC), 1, refused(EAFNOSUPPORT)),
            // The kernel reads only the low half of each argument.
            (1 << 32 | u64::from(AF_SMC), 0, refused(EAFNOSUPPORT)),
            (2, 1 << 32 | 262, refused(EPROTONOSUPPORT)),
        ] {
            let answer = decide(socket, [domain, STREAM, protocol, 0]);
            assert_eq!(answer, expected, "{arch:?} {domain} {protocol}");
        }
        for (call, at) in syscalls::fast_open_send_syscalls(arch) {
            let mut args = [0u64; 4];
            args[at as usize] = u64::from(libc_msg_nosignal());
            assert_eq!(decide(call, args), SECCOMP_RET_ALLOW, "{arch:?} {call}");
            args[at as usize] |= u64::from(MSG_FASTOPEN);
            assert_eq!(decide(call, args), refused(EOPNOTSUPP), "{arch:?} {call}");
        }
    }
}

fn libc_msg_nosignal() -> u32 {
    0x4000
}

#[cfg(target_os = "linux")]
mod live {
    use std::ffi::OsStr;
    use std::io::{self, Read};
    use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream};
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::linux::net::SocketAddrExt;
    use std::os::unix::net::{SocketAddr as UnixAddr, UnixListener, UnixStream};
    use std::os::unix::process::{CommandExt, ExitStatusExt};
    use std::process::{Child, Command, Stdio};

    use super::super::enter::{
        KernelLayers, can_start, landlock_abi, landlock_ruleset, namespace_refusal_for,
    };
    use crate::vault_fence::FenceUnavailable;

    const PROBE: &str = "GOAT2_TEST_VAULT_FENCE_PROBE";
    const PROC_ENTRIES: [&str; 5] = ["root", "fd", "environ", "mem", "maps"];

    /// Stops the process when a test ends, also when it fails.
    struct Victim(Child);

    impl Victim {
        fn new() -> Self {
            Self(Command::new("sleep").arg("120").spawn().unwrap())
        }
    }

    impl Drop for Victim {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    fn outcome<T>(result: io::Result<T>) -> String {
        match result {
            Ok(_) => "ok".into(),
            Err(err) => err
                .raw_os_error()
                .map_or_else(|| err.to_string(), |code| code.to_string()),
        }
    }

    fn syscall(rc: libc::c_long) -> io::Result<libc::c_long> {
        if rc < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(rc)
        }
    }

    fn connect_raw(domain: i32, protocol: i32, port: u16) -> io::Result<()> {
        // SAFETY: plain integers.
        let fd = unsafe { libc::socket(domain, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, protocol) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: a new descriptor this function owns.
        let socket = unsafe { OwnedFd::from_raw_fd(fd) };
        let address = loopback(port);
        // SAFETY: `address` is a complete `sockaddr_in` of the size given.
        syscall(libc::c_long::from(unsafe {
            libc::connect(
                socket.as_raw_fd(),
                (&raw const address).cast(),
                std::mem::size_of::<libc::sockaddr_in>() as u32,
            )
        }))?;
        Ok(())
    }

    fn loopback(port: u16) -> libc::sockaddr_in {
        libc::sockaddr_in {
            sin_family: libc::AF_INET as u16,
            sin_port: port.to_be(),
            sin_addr: libc::in_addr {
                s_addr: u32::from(Ipv4Addr::LOCALHOST).to_be(),
            },
            sin_zero: [0; 8],
        }
    }

    fn fast_open(port: u16) -> io::Result<()> {
        // SAFETY: plain integers.
        let fd = unsafe { libc::socket(libc::AF_INET, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0) };
        // SAFETY: a new descriptor this function owns.
        let socket = unsafe { OwnedFd::from_raw_fd(fd) };
        let address = loopback(port);
        // SAFETY: the byte and `address` are readable for the sizes given.
        syscall(unsafe {
            libc::sendto(
                socket.as_raw_fd(),
                c"x".as_ptr().cast(),
                1,
                libc::MSG_FASTOPEN,
                (&raw const address).cast(),
                std::mem::size_of::<libc::sockaddr_in>() as u32,
            )
        } as libc::c_long)?;
        Ok(())
    }

    fn open_proc(pid: &str, entry: &str) -> io::Result<()> {
        let path = format!("/proc/{pid}/{entry}");
        match entry {
            "root" => std::fs::read_dir(path).map(drop),
            // The numbers can be listed, but no descriptor can be followed.
            "fd" => std::fs::read_link(format!("{path}/0")).map(drop),
            // One byte is enough, and nothing read is kept.
            "environ" | "maps" => std::fs::File::open(path)?.read(&mut [0u8; 1]).map(drop),
            _ => std::fs::File::open(path).map(drop),
        }
    }

    /// Not a test of its own: the program the tests below start, fenced or not.
    #[test]
    #[ignore = "started by the other tests"]
    fn probe() {
        let Ok(input) = std::env::var(PROBE) else {
            return;
        };
        let input: Vec<&str> = input.split(' ').collect();
        let [fenced, denied, second, open, host, victim, name] = input[..] else {
            panic!("bad probe input");
        };
        let (denied, open): (u16, u16) = (denied.parse().unwrap(), open.parse().unwrap());
        let say = |what: &str, answer: String| println!("\nprobe {what}={answer}");

        say(
            "tcp4",
            outcome(TcpStream::connect((Ipv4Addr::LOCALHOST, denied))),
        );
        let second: u16 = second.parse().unwrap();
        say(
            "second",
            outcome(TcpStream::connect((Ipv4Addr::LOCALHOST, second))),
        );
        let mapped = SocketAddr::from((Ipv4Addr::LOCALHOST.to_ipv6_mapped(), denied));
        say("mapped", outcome(TcpStream::connect(mapped)));
        say(
            "open4",
            outcome(TcpStream::connect((Ipv4Addr::LOCALHOST, open))),
        );
        let mapped = SocketAddr::from((Ipv4Addr::LOCALHOST.to_ipv6_mapped(), open));
        say("open-mapped", outcome(TcpStream::connect(mapped)));
        say(
            "mptcp",
            outcome(connect_raw(libc::AF_INET, libc::IPPROTO_MPTCP, denied)),
        );
        if fenced == "1" {
            // Unfenced, these would make the kernel load its SMC module.
            say("smc", outcome(connect_raw(libc::AF_INET, 256, denied)));
            say("af-smc", outcome(connect_raw(43, 0, denied)));
            say("fast-open", outcome(fast_open(denied)));
            // SAFETY: this request takes no pointers.
            say(
                "ptrace",
                outcome(syscall(unsafe {
                    libc::ptrace(libc::PTRACE_TRACEME, 0, 0, 0)
                })),
            );
        }
        // SAFETY: KEYCTL_GET_KEYRING_ID (0) of the session keyring (-3), without creating one.
        let key = unsafe { libc::syscall(libc::SYS_keyctl, 0, -3, 0) };
        say("keyctl", outcome(syscall(key)));
        // SAFETY: with a null parameter block the kernel can only fail.
        let ring = unsafe { libc::syscall(libc::SYS_io_uring_setup, 1, std::ptr::null::<u8>()) };
        say("io_uring", outcome(syscall(ring)));
        // SAFETY: a new descriptor for this process itself, which ends with it.
        let own = unsafe { libc::syscall(libc::SYS_pidfd_open, std::process::id(), 0) };
        say("pidfd_open", outcome(syscall(own)));
        // SAFETY: without a valid descriptor the kernel can only fail.
        let taken = unsafe { libc::syscall(libc::SYS_pidfd_getfd, -1, 0, 0) };
        say("pidfd_getfd", outcome(syscall(taken)));

        for (who, pid) in [("host", host), ("victim", victim), ("own", "self")] {
            for entry in PROC_ENTRIES {
                say(&format!("{who}-{entry}"), outcome(open_proc(pid, entry)));
            }
        }

        let outside = UnixAddr::from_abstract_name(name).unwrap();
        say(
            "abstract-outside",
            outcome(UnixStream::connect_addr(&outside)),
        );
        let own = UnixAddr::from_abstract_name(format!("{name}-{fenced}")).unwrap();
        let _listener = UnixListener::bind_addr(&own).unwrap();
        say("abstract-inside", outcome(UnixStream::connect_addr(&own)));

        // SAFETY: a signal to the process the test started for this.
        let killed = unsafe { libc::kill(victim.parse().unwrap(), libc::SIGTERM) };
        say("kill", outcome(syscall(killed.into())));
    }

    struct Answers(Vec<(String, String)>);

    impl Answers {
        fn get(&self, what: &str) -> &str {
            let found = self.0.iter().find(|(name, _)| name == what);
            &found.unwrap_or_else(|| panic!("no answer for {what}")).1
        }
    }

    fn run_probe(fenced: bool) -> Answers {
        // Both listen on IPv6 as well, so a mapped address has somewhere to go.
        let denied = TcpListener::bind((Ipv6Addr::UNSPECIFIED, 0)).unwrap();
        let second = TcpListener::bind((Ipv6Addr::UNSPECIFIED, 0)).unwrap();
        let open = TcpListener::bind((Ipv6Addr::UNSPECIFIED, 0)).unwrap();
        let denied_port = denied.local_addr().unwrap().port();
        let second_port = second.local_addr().unwrap().port();
        let mut victim = Victim::new();
        let name = format!("goat2-fence-test-{}-{fenced}", std::process::id());
        let address = UnixAddr::from_abstract_name(&name).unwrap();
        let _outside = UnixListener::bind_addr(&address).unwrap();

        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "--exact",
                "linux::vault_fence::tests::live::probe",
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(
                PROBE,
                format!(
                    "{} {denied_port} {second_port} {} {} {} {name}",
                    u8::from(fenced),
                    open.local_addr().unwrap().port(),
                    std::process::id(),
                    victim.0.id(),
                ),
            )
            .stdin(Stdio::null());
        if fenced {
            let mut layers = KernelLayers::prepare(&[denied_port, second_port]).unwrap();
            // SAFETY: only plain syscalls on memory made ready before the fork.
            unsafe {
                command.pre_exec(move || {
                    if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0 {
                        return Err(io::Error::last_os_error());
                    }
                    layers.restrict_processes_and_ports()?;
                    layers.install_filter()
                });
            }
        }
        let output = command.output().unwrap();
        let text = String::from_utf8_lossy(&output.stdout).into_owned();
        assert!(
            output.status.success(),
            "{text}{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            victim.0.wait().unwrap().signal(),
            Some(libc::SIGTERM),
            "kill must reach a process outside"
        );
        Answers(
            text.lines()
                .filter_map(|line| line.strip_prefix("probe ")?.split_once('='))
                .map(|(what, answer)| (what.to_owned(), answer.to_owned()))
                .collect(),
        )
    }

    /// Landlock's port rules came with version 4.
    fn kernel_is_new_enough() -> bool {
        let abi = landlock_abi();
        if abi < 4 {
            eprintln!("Landlock version {abi}: only the refusal can be checked here");
            assert_eq!(
                KernelLayers::prepare(&[]).err().unwrap().reason,
                FenceUnavailable::KernelTooOld
            );
        }
        abi >= 4
    }

    #[test]
    fn a_fenced_program_cannot_reach_the_host_and_an_unfenced_one_can() {
        if !kernel_is_new_enough() {
            return;
        }
        let errno = |code: i32| code.to_string();
        let (fenced, control) = (run_probe(true), run_probe(false));

        for (what, expected) in [
            ("tcp4", errno(libc::EACCES)),
            ("second", errno(libc::EACCES)),
            ("mapped", errno(libc::EACCES)),
            ("mptcp", errno(libc::EPROTONOSUPPORT)),
            ("smc", errno(libc::EPROTONOSUPPORT)),
            ("af-smc", errno(libc::EAFNOSUPPORT)),
            ("fast-open", errno(libc::EOPNOTSUPP)),
            ("ptrace", errno(libc::EPERM)),
            ("keyctl", errno(libc::EPERM)),
            ("io_uring", errno(libc::EPERM)),
            ("pidfd_open", errno(libc::EPERM)),
            ("pidfd_getfd", errno(libc::EPERM)),
        ] {
            assert_eq!(fenced.get(what), expected, "{what}");
        }
        for what in ["open4", "open-mapped", "abstract-inside", "kill"] {
            assert_eq!(fenced.get(what), "ok", "{what}");
            assert_eq!(control.get(what), "ok", "unfenced {what}");
        }
        for what in ["tcp4", "second", "mapped"] {
            assert_eq!(control.get(what), "ok", "unfenced {what}");
        }
        // With a null parameter block an allowed io_uring_setup fails otherwise.
        assert_ne!(control.get("keyctl"), errno(libc::EPERM));
        assert_eq!(control.get("pidfd_open"), "ok");
        assert_eq!(control.get("pidfd_getfd"), errno(libc::EBADF));
        assert_ne!(control.get("mptcp"), errno(libc::EACCES));

        // Yama (ptrace_scope) can refuse `mem` on its own.
        let yama = std::fs::read_to_string("/proc/sys/kernel/yama/ptrace_scope")
            .is_ok_and(|scope| scope.trim() != "0");
        for entry in PROC_ENTRIES {
            for who in ["host", "victim"] {
                let what = format!("{who}-{entry}");
                let answer = fenced.get(&what);
                assert!(
                    [errno(libc::EACCES), errno(libc::EPERM)].contains(&answer.to_owned()),
                    "{what}: {answer}"
                );
                if entry != "mem" || !yama {
                    assert_eq!(control.get(&what), "ok", "unfenced {what}");
                }
            }
            assert_eq!(fenced.get(&format!("own-{entry}")), "ok", "own {entry}");
        }

        assert_eq!(control.get("abstract-outside"), "ok");
        if landlock_abi() >= 6 {
            assert_eq!(fenced.get("abstract-outside"), errno(libc::EPERM));
        }
    }

    #[test]
    fn an_old_kernel_gives_its_own_reason() {
        for abi in [0, 1, 3] {
            let refusal = landlock_ruleset(abi, &[1]).unwrap_err();
            assert_eq!(refusal.reason, FenceUnavailable::KernelTooOld, "{abi}");
        }
    }

    /// A program can use up the user's namespaces. The next agent must not start without the fence for that.
    #[test]
    fn a_shortage_is_no_reason_to_start_without_the_fence() {
        let reason = |code, turned_off| {
            namespace_refusal_for(&io::Error::from_raw_os_error(code), turned_off)
        };
        for code in [libc::EPERM, libc::EACCES, libc::EINVAL, libc::ENOSYS] {
            assert_eq!(reason(code, false), FenceUnavailable::UserNamespaceBlocked);
        }
        assert_eq!(
            reason(libc::ENOSPC, true),
            FenceUnavailable::UserNamespaceBlocked
        );
        for code in [libc::ENOSPC, libc::ENOMEM, libc::EAGAIN, libc::EUSERS] {
            let reason = reason(code, false);
            assert_eq!(reason, FenceUnavailable::Unsupported);
            assert!(!reason.allows_unfenced_start());
        }
    }

    #[test]
    fn a_program_is_looked_up_as_exec_does() {
        let path = Some(OsStr::new("/nonexistent:/bin"));
        assert!(can_start(OsStr::new("sh"), path));
        assert!(can_start(OsStr::new("/bin/sh"), None));
        assert!(!can_start(
            OsStr::new("sh"),
            Some(OsStr::new("/nonexistent"))
        ));
        assert!(!can_start(OsStr::new("/nonexistent/sh"), path));
        assert!(!can_start(OsStr::new("/etc/hostname"), path));
        assert!(!can_start(OsStr::new("/bin"), path));
    }
}
