# Screen cell process isolation

The child invokes `isolation::apply()` once in its dedicated process after boot
and before accepting untrusted code (on Unix the process is single-threaded at
that point; on Windows the protocol's stdin and stdout threads already run and
use only the standard handles). If it returns an error, it terminates the
child immediately: restrictions are irreversible and may have been applied
only partially. The parent must enforce a wall-clock deadline and kill the
child on timeout. This helper does not replace QuickJS heap, stack, or per-cell
limits. It must never run in the host process.

The child must start with stdin, stdout and stderr connected only to trusted
protocol pipes, without secrets in process memory or inherited mappings, and
the environment is emptied on every platform. The rest of this paragraph is
Unix; the Windows bullet below lists its own limits. Other file descriptors are
closed. CPU time is 60 seconds cumulative over the child lifetime,
open descriptors are limited to three, process count to zero, and core dumps to
zero; stricter inherited limits are retained. Process limits are per real user
on Unix, not a dedicated per-child quota, and may not be enforced for a
privileged process. Run the child unprivileged. Resource ceilings require
validation with the actual long-lived child and workload.

- Linux x86-64 and aarch64: requires `close_range`, `no_new_privs` and seccomp
  filter support with `SECCOMP_FILTER_FLAG_TSYNC` (Linux 3.17). The address-space limit is 512 MiB.
  A default-deny syscall filter allows reads only on fd 0,
  writes only on fds 1 and 2, polling, memory management without executable
  memory (`mmap` and `mprotect` with `PROT_EXEC` fail with EPERM, the Linux
  counterpart of the Windows dynamic code prohibition; an inherited
  `READ_IMPLIES_EXEC` personality is cleared first, and mappings made before
  `apply()`, such as the loaded program and libraries, keep their protection),
  futex, entropy, clocks, signals and exit. Other calls (including open, socket,
  exec and clone) fail with EPERM;
  an architecture mismatch kills the process. Unknown architectures fail
  closed. The filter is installed on every thread of the process at once, so a
  thread started before `apply()` cannot keep running unfiltered; descriptor
  closing and environment clearing are still process-wide steps that assume
  the single-threaded startup. This is not a namespace, filesystem mount, or
  Landlock sandbox; trusted stdio pipes and the single-threaded startup
  contract are essential.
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
- Windows: the parent (`goat2-host-screen` `win_sandbox::spawn_sandboxed`)
  starts the child suspended in a per-spawn AppContainer with no capabilities,
  inside a Job Object without breakaway, with only the three stdio handles
  inherited (`PROC_THREAD_ATTRIBUTE_HANDLE_LIST`), an environment of
  `SystemRoot`, `LOCALAPPDATA`, `TEMP` and `TMP`, and creation-time mitigations
  (dynamic code, strict handle checks, win32k system calls, extension points,
  non-system fonts, remote and low-label images, child processes). The parent
  checks the token, job and two of those mitigations before it resumes the
  child. The child's `isolation::apply()` then enforces its own floor and fails
  closed at the first unmet step:
  1. The token is an AppContainer token with zero capabilities.
  2. Every environment variable name is on the allowlist above; then all are
     deleted and the environment block must be empty. The C runtime keeps its
     own startup copy of those four non-secret paths. Windows on arm64 adds
     `PROCESSOR_ARCHITECTURE` to every process itself, so arm64 builds also
     accept that name, only with the value `ARM64`.
  3. The process's own job (`QueryInformationJobObject` on the calling process;
     the child never nests a job, since Windows refuses nested jobs whose
     hierarchy has UI restrictions) allows no breakaway and limits the process
     to one active process, at most 512 MiB of committed memory and 60 seconds
     of user CPU time, ends it on an unhandled exception and when the job is
     closed, and sets all eight UI
     restrictions (desktop, display settings, exit windows, global atoms, user
     handles, clipboard read and write, system parameters).
  4. The child-process mitigation (no child processes, no secure-process
     exception) is active. It is only checked: `SetProcessMitigationPolicy`
     does not document it, so only the parent can set it.
  5. Dynamic code prohibition (without thread opt-out or remote downgrade),
     strict handle checks (permanent) and extension point disabling are active;
     the child turns on any that are missing and reads them back. Win32k system
     call disabling stays with the parent, which has an opt-out
     (`GOAT2_WIN_SANDBOX_DISABLE_WIN32K_MITIGATION=1`) for security products
     that inject win32k-calling DLLs.
  6. Every inheritable handle is closed except stdin, stdout, stderr and the
     console and current-directory handles from the process parameters; those
     are made non-inheritable, and no inheritable handle may remain.

  Preferring System32 images and Microsoft-signed images are then requested on
  a best-effort basis. Network, filesystem and registry access are limited by
  the AppContainer: no capabilities means no network access, and only objects
  granted to AppContainers or to this container's SID are reachable. There is
  no system-call filter equivalent to the Linux seccomp policy, and the process
  can still read files that grant read access to all application packages
  (most of `%SystemRoot%`). The job's memory limit counts committed memory, so
  it differs from the Linux address-space limit. Unit tests check the job,
  mitigation and environment rules on every platform. The Windows test in
  `crates/goat2-screen-cell/tests/isolation.rs` runs the steps that need no
  AppContainer, and goat2-host-screen's Windows tests run the full helper under
  the real sandbox. Neither crate is in CI's Windows unit test list yet, so
  those tests run only when invoked natively on Windows.
- Other platforms: unsupported; the helper returns an error.

Linux tests exercise the integrated child's restrictions and QuickJS protocol.
`crates/goat2-screen-cell/tests/isolation.rs` runs `apply()` in children of the
test binary to check a thread started before `apply()`, executable mappings and
an inherited `READ_IMPLIES_EXEC` personality.
