# Windows-to-Windows SSH machine setup

## Goal

Settings, Machines, Add a machine works from a Windows computer to a Windows OpenSSH host without helper commands or
edited npm launchers, names a real cause when it fails, and does not report a timeout for a host that joined
(goat-si/goat2-releases#3).

## Baseline & Audit Evidence

Baseline `06c5e249e6` (2026-12-27). Paths are under `crates/goat2-host-service/src/ssh/`.

| Report | Finding | Source |
| --- | --- | --- |
| `true` on Windows | `host_key.rs:506` ended the host-key probe and the sign-in check with `true`. With only the Windows folders on PATH, cmd.exe and PowerShell answer 1, and the sign-in check read that as unreachable. A search of the tracked Rust, TypeScript, Go, shell and PowerShell files found no other place that sends `true` to a host. | observed |
| Constrained Language Mode | `host_prepare_windows.rs:141` kept the language mode in `$m`, and the launcher lookup embedded after it (`:48`) put a regex match into `$m`. A Full Language host with the `goat2-host.cmd` launcher printed the launcher's command line as its mode. | observed on Windows 11, PowerShell 5.1 |
| npm `.cmd` launcher | `Get-Command -CommandType Application` also lists npm's extensionless sh script. It comes first when an earlier PATH folder holds only that script, and alone when PATHEXT is unset. The diagnosis then showed the script as installed and healthy with no version. With both files in one folder and a normal PATHEXT, the `.cmd` already came first. | observed |
| 120 s timeout | `install_timeout` is 120 s. The installer starts the service and then joins Pen, and a timeout in between failed the run without asking the host or the fleet. | inferred from code |
| Work after the timeout | A process started over Windows OpenSSH finished after its ssh client was killed. | observed |

## Decisions

- Probes send `exit 0`, which sh, cmd.exe and PowerShell all know.
- The lookups use `$launcher`, the probe `$langMode` and the health check `$status`. A test compares the variables of
  every script with those of the lookup it embeds.
- Constrained Language Mode is named only when PowerShell reports `ConstrainedLanguage`. A lost value is its own error.
- The diagnosis counts only `.com`, `.exe`, `.bat` and `.cmd` files. Windows PowerShell shows an unset PATHEXT as `.CPL`,
  so that value gets the Windows default.
- After an install timeout, a first install on a host where nothing answered before is checked through `/health`. Health does
  not prove the Pen join, so with a join code the result stays a timeout with `serverHealthy`, and `connect.rs` looks for
  the host's own Pen identity in the fleet for up to 90 s before it reports the timeout.
- An installer error, an unhealthy host and an upgrade keep their own failure.
- A provider diagnosis that times out on a healthy, joined host does not fail the connection. The result keeps the diagnosis
  as failed, with its error, in `prepare` (review round 1). JSON and MCP answers show it.
- The 120 s limit itself is unchanged.

## Active Branches/SHAs

| Branch | Scope |
| --- | --- |
| `fix/windows-ssh-bootstrap-and-cmd-launchers` | the fix, its tests and this entry |

## Verification Proofs

- New tests on the unfixed code: 11 of 138 `ssh::` tests failed. With only `connect.rs` restored to the baseline, the three
  tests of the fleet check failed.
- `cargo test -p goat2-host-service --lib ssh::` on Windows: 139 passed. The probe and diagnosis tests run the generated
  scripts in Windows PowerShell 5.1, and the probe also in a session set to ConstrainedLanguage.
- `cargo test -p goat2-host-service` on Windows: one failure,
  `ocx_settings_paths_checks_opencodex_home_and_fails_closed_when_empty_or_relative`, in a file this change does not touch.
  It takes `/var/ocx-home` for an absolute path, which it is not on Windows.
- `cargo clippy -p goat2-host-service --all-targets -- -D warnings` and `cargo fmt -p goat2-host-service -- --check`: clean.
- A private OpenSSH for Windows 9.5 server on the loopback address: sign-in, probe and diagnosis over the real transport ended
  Ready on a host with the real launcher installed.
- Independent review (`gpt-6.1-terra`, xhigh), round 1: 0 P0, 1 P1. The P1 was the diagnosis timeout above, which the first
  version reported as a complete setup.
- Round 2 on `3d5d8114c4`: 0 P0, 0 P1, 1 P2 (first open gap below).
- `check:ratchets` on `3d5d8114c4`: pass, no limit raised. `check-discipline`: 0 findings.

NOT RUN: a complete install and Pen join between two Windows machines. NOT RUN: macOS and Linux tests.

## Open Gaps

- The Add a machine screen and the CLI's text output do not show a provider diagnosis that timed out on a connected machine.
  Next step: a warning in `AddMachineSshTab.tsx` and in the `goat2-host-cli` output, with its translations.
- A download that needs more than the 120 s limit and the 60 s health wait still reports the timeout, although the host may
  finish later. Adding the machine again then finds it. Next step: measure install times on slow links before changing the limit.
