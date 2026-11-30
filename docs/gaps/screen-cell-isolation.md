# Screen cell process isolation

The child invokes `isolation::apply()` once in its dedicated, single-threaded
process after boot and before accepting untrusted code. If it returns an error, it terminates the
child immediately: restrictions are irreversible and may have been applied
only partially. The parent must enforce a wall-clock deadline and kill the
child on timeout. This helper does not replace QuickJS heap, stack, or per-cell
limits. It must never run in the host process.

The child must start with stdin, stdout and stderr connected only to trusted
protocol pipes, without secrets in process memory or inherited mappings. Other
file descriptors are closed and the environment is emptied. CPU time is 60 seconds cumulative over the child lifetime,
open descriptors are limited to three, process count to zero, and core dumps to
zero; stricter inherited limits are retained. Process limits are per real user
on Unix, not a dedicated per-child quota, and may not be enforced for a
privileged process. Run the child unprivileged. Resource ceilings require
validation with the actual long-lived child and workload.

- Linux x86-64 and aarch64: requires `close_range`, `no_new_privs` and seccomp
  filter support. The address-space limit is 512 MiB. A default-deny syscall filter allows reads only on fd 0,
  writes only on fds 1 and 2, polling, memory management, futex, entropy, clocks, signals and
  exit. Other calls (including open, socket, exec and clone) fail with EPERM;
  an architecture mismatch kills the process. Unknown architectures fail
  closed. This is not a namespace, filesystem mount, or Landlock sandbox;
  trusted stdio pipes and the single-threaded startup contract are essential.
- macOS: inherited descriptors are enumerated with `proc_pidinfo`, then the
  system sandbox denies network, file writes, process execution and forks.
  The child clears its environment and applies CPU, open-file, process-count and
  core-dump limits as described above, preserving stricter inherited limits.
  macOS aliases `RLIMIT_AS` to `RLIMIT_RSS` and rejects the 512 MiB limit with
  `EINVAL` on the tested system, so no address-space or resident-memory ceiling
  is imposed by this helper on macOS. The QuickJS heap and stack limits still apply;
  native allocation is not bounded by those limits. macOS has no Linux
  `no_new_privs` or seccomp policy here.
  The profile permits filesystem reads and other operations; it is weaker than
  the Linux syscall policy and is not a boundary for arbitrary native code.
  Sandbox initialization, descriptor enumeration or limit failure is fatal.
  The startup and child protocol are exercised on macOS; behavior across supported
  macOS versions still requires validation.
- Windows and other platforms: unsupported; the helper returns an error. A
  restricted token, job, handle cleanup, environment cleanup and appropriate
  filesystem/network restrictions remain to be implemented and verified.

Linux tests exercise the integrated child's restrictions and QuickJS protocol.
