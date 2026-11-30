# Screen cell process isolation gap

The per-thread screen-cell child is not yet implemented. The evaluation core is
not an OS sandbox and must not be run with untrusted code in the host process.
The operating-system isolation work awaits the owner's dependency decision.

- Linux: no `no_new_privs`, seccomp or Landlock policy is applied; inherited
  file descriptors and environment variables are not cleared by a child.
- macOS: no sandbox profile or other OS isolation is applied; inherited file
  descriptors and environment variables are not cleared by a child.
- Windows: no restricted token, job or other OS isolation is applied; inherited
  handles and environment variables are not cleared by a child.

The dependency map currently approves no OS interface for this crate. A future
implementation must document and test its actual controls on each platform.
