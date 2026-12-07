# Windows background consoles

Baseline for the symptom comparison is `48779df28a`. The implementation starts at
`cf3d0b0499`. The owner reported visible Terminal windows at startup and during polling.

1. Build the baseline host and exercise it with a disposable project, data directory and port.
   Record helper process ancestry and visible top-level windows separately.
2. Cover background Rust, Node and Go command construction. Preserve pseudoconsole
   ownership for interactive terminals, updater job flags and process lifetime.
3. Test a headless scheduled action using a uniquely named disposable task. Check both
   legacy and wrapped ownership before migrating a task. Reject unrelated actions.
4. Add source ratchets with positive and negative fixtures. Run the Windows build and
   repeat the desktop and task probes, observing each for three minutes.
5. Obtain Terra review, verify fast CI at the PR head and record the landed squash.

### Windows evidence and decisions

- Terra's plan review at `a68573736d` called out scheduler management commands,
  local and SSH fleet commands, updater lifetime and legacy task identity. These
  paths use the shared spawn guard. Updaters retain new-process-group and job
  breakaway flags. GOAT 1 at `905c3e48af` detaches a private console after startup
  in `apps/pen/internal/cli/console_windows.go`.
- A disposable headless conhost task reported the wrapper PID as EnginePID. The
  existing stop, update and rollback checks authenticate the host PID. The editor
  shim experiment with that wrapper also failed to deliver a quoted filename.
  The original scheduled action and its ownership checks stay in use.
- The MSVC host has the Windows detached console-allocation manifest. The
  Windows SDK manifest tool confirmed the embedded setting in the built binary.
  On older Windows a scheduled host detaches its own private console at startup.
  The backlog records the remaining initial flash and GUI-launcher work.
  [Microsoft's console allocation policy](https://learn.microsoft.com/en-us/windows/console/console-allocation-policy)
- A Windows 11 detached desktop-style scratch host on `48779df28a` completed
  project creation, Git status, provider refresh, thread creation, and embedded
  terminal open/close. Over the workload and three subsequent minutes, the monitor
  counted 22 newly visible top-level terminal window handles across the desktop.
  This is a system-wide observation. The monitor enumerated visible windows and
  sampled process names, IDs, parent IDs and creation times.
- Repeating those operations with the patched host yielded zero new visible
  terminal windows. A legacy registration created against a scratch data directory
  started the patched host, kept the same authenticated host PID for three minutes
  and uninstalled successfully. Zero new terminal windows were observed. During
  development this uncovered an invalid UTF-8 error decoding successful localized
  schtasks output. Scheduler mutations now check the exit status and queries still
  validate their payloads.
- The real editor launch delivered a filename containing spaces and the requested
  position through a disposable cmd shim. A disposable update helper returned its
  own PID, preserved its arguments and completed after its parent exited.
- `cargo build --locked -p goat2-host` passed on Windows. `pnpm check:ratchets`
  passed with `windows-visible-child` at 0/0. The Windows run used the installed
  Python runtime and Node 22's experimental type-stripping option.

Terra reviewed `4b9632b866` against the integration branch and cleared the
conditional older-Windows P1 for this interim delivery. The full scratch workload
on that code again counted zero new visible windows. The Windows service tests
passed 135 with one ignored, and the focused Node tests passed 33. Fast TypeScript
CI identified an incomplete ratchet fixture and two unchecked-index type errors
in the scanner. The follow-up completes the fixture and guards both lookups.

NOT RUN: older Windows desktop observation, full CI, release or live installation.
