# Windows nightly follow-up

Base: `5f162926ca24e12033923397bbe133a2a664d2cd`.

## Plan

- Exercise the published desktop and service installers on the authorized nightly update. Verify installed desktop metadata and the executable of the running scheduled host independently.
- Count Pen processes and compare creation times with parent lifetimes. Identify ownership of supervisor and mesh children before changing teardown. Add a failing-first child-lifetime regression. Test the fleet timeout independently of the process count.
- Trace first-thread engine selection, fx release assembly and PowerShell launches. Verify packaged file presence and observe visible windows from a scratch host. Record netsh, icacls, curl and console-host roles from source and runtime.
- Normalize shell working directories at the Windows terminal boundary. Cover drive, UNC and non-verbatim inputs. Correct Unix-only tests and compile the affected Windows targets.
- Record installer signing and download provenance observations for the signing owner. Preserve the pre-24H2 startup-flash P1.
- Run Terra review, local checks and exact-head fast CI. Keep the PR open if an unrelated private dependency blocks CI.

## Deployment observations

The initial Windows service ran nightly 20261207.2 and was the ancestor of this agent. There were 23 Pen processes from that release and one from 20261207.1. The signed-in user's desktop uninstall entry reports 20261207.3 after the checksum-verified official installer exited successfully. The official server script installed the checked archive for 20261207.3. That published release predates #4136 and #4150.

Terra plan review at `b8f46dc3e4` identified two distinct lifetimes. Check the supervised daemon separately from the mesh client before and after its ready handshake. Verify half-close, stream drop, repeated reconnect, host termination and survival of an external Pen. Windows candidate runtime checks include first-thread launch, open/restart cwd and visible windows. Source review alone cannot establish the cause of a remote timeout.

Live inspection classified 21 children of the running host as Pen pipe clients. A separate Pen was running the up command. The official signed-archive host update rolled back to .2 after Task Scheduler returned exit 1. A .3 registration attempt refused the existing .2 action as foreign or changed. The restored host was verified from its process image.

The fx provider uses the configured binary path or PATH. The upstream v0.0.18 release publishes four Linux/macOS archives and no Windows executable. Its missing-binary probe still returns a model catalog, which the desktop send-time check previously accepted. [Upstream release](https://github.com/vercel-labs/fx/releases/tag/v0.0.18)

The memory model manager runs netsh WLAN queries to determine metered connection cost before downloading a model. Both commands set CREATE_NO_WINDOW. A conhost process alone does not establish window visibility.

The live task's DACL grants this session read access (0x120089). Administrators and SYSTEM have write access. The session is not elevated. A scratch task registration and removal succeeded. An administrator then applied the official updater. Independent verification found the task Running, its action and the live host executable in the 20261207.3 version folder, and the desktop uninstall entry at 20261207.3. No task permissions were changed. The coordinator counted 13 Pen processes immediately after the restart. Nine minutes later this lane counted 21, including 20 children of the active host. These counts are from the published nightly, which predates the candidate.

The Windows mesh regression failed with WAIT_TIMEOUT after the ready pipe was dropped. After assigning owned children to a non-inheritable kill-on-close job, the Windows tests pass for repeated ready-stream drops, half-close with a final response, cancellation before ready and abrupt owner termination while a separately owned pipe survives. The supervisor attaches only the child it spawns. A mesh process count alone cannot establish why a particular fleet request timed out. The fleet updater emits the 30-second message for a target probe that exceeded its deadline.

A detached scratch host opened a project, ran Git status, refreshed fx, accepted first-thread input and opened, restarted and closed an internal terminal. The returned working directory matched the ordinary drive path at open and restart. A system-wide visible-window sampler counted zero new terminal windows over the workload and three minutes. This observation did not identify the creator of the original PowerShell window. Windows tests for availability gating passed, including a missing CLI with a nonempty catalog. The Authenticode and Edge observations are recorded with the release signing owner in the backlog.

Terra round two identified a launch race on `3fd4873578`: a child could execute before assignment. The revised Windows path requests CREATE_SUSPENDED with CREATE_NO_WINDOW, assigns the kill-on-close job, opens and verifies the suspended thread, then resumes it. Failure drops the owned job and child. The ready-pipe crash test launches a descendant as its first command and verifies both process handles signal after owner death while an independently owned pipe survives. This sequence prevents execution before assignment. A host forcibly killed between CreateProcess and assignment could still leave a suspended process. Atomic job-list creation would remove that interval. Terra cleared the executing-child race on `75ed083ba5` and classified the pre-assignment suspended-child interval as a P2 follow-up.

NOT RUN: installation of the development build over the live service, a native Windows fx session, an instrumented replay of the original Mac timeout, pre-24H2 flash verification, release or full CI.
