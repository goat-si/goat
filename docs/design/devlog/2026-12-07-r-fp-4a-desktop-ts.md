# R-FP-4a: desktop TS cross-OS traps (fuck-powershell batch 4a)

## Goal
Four corpus traps (fuck-powershell `328df8a`) no longer hurt the desktop app: when Node has no `O_NOFOLLOW` (Windows) a log line is not written through a symlink at the live name and no file is created through one (best effort: a link swapped in between the checks can be opened but receives nothing), the supervisor never signals a Windows host pid after the host's exit was seen, a desktop opened over SSH on macOS does not present itself as an SSH session to the host and its login shell, and the shell environment never leaves both `Path` and `PATH` in a Windows environment.

## Baseline & Audit Evidence
Base `origin/goat2` `2d7cd84b0a`. Read from source (inferred unless marked):

1. `node-windows-no-nofollow-flag`: `apps/desktop/src/app/RotatingLogFile.ts:61-66` (base) opens the live log with `O_NOFOLLOW | O_NONBLOCK`; both are undefined on Windows, so the mask has no no-follow bit. A symlink made at the live name after startup is followed and `fstat` (line 68) sees the target as a regular file with one link. GOAT 1 (`origin/dev` `apps/desktop/src/app/DesktopObservability.ts:326-337`) appends without any link guard, so there is nothing to lift (Terra audit).
2. `windows-fast-pid-reuse`: `apps/desktop/src/hostSupervisor.ts` (base) `#recover` -> `#endGroup(pid)` -> `killGroup` after the owned host's `exit`; on win32 `groupAlive` is `process.kill(pid, 0)` and `signalGroup` runs `taskkill /PID pid /T [/F]` (lines 166-191), so a pid Windows already gave to another process could be killed with its tree. Same when the host exits during `stop()`/`restart()`'s grace wait before SIGKILL. The attached-host replacement (line 701) is unreachable on win32: `hostOwnership.ts:119-124` refuses a record without identity, and the host records none on Windows.
3. `macos-open-over-ssh-inherits-ssh-environment` (goat-si/goat#3710): nothing in `apps/desktop` removed `SSH_CLIENT`/`SSH_CONNECTION`/`SSH_TTY`; `hostEnv` is `{...process.env}` (`main.ts:402`), the login-shell probe and the helpers get the inherited env. GOAT 1 has no desktop scrub either (Terra audit).
4. `env-path-vs-PATH-casing`: `DesktopShellEnvironment.ts` (base) read and wrote `env.PATH` and the other shell-owned names by exact key (lines 253-264, 388-393, 454-458, 473-481). Latent on Windows today: the default runner answers nothing there and no cache is written, so the shell environment is a no-op; a runner or a Windows-keyed cache that answers reaches it.

## Plan (as amended by the Terra plan audit, REQUEST_CHANGES with 2 P1 and 2 P2)
One branch, one PR; per item a red test commit (a behaviour-preserving seam plus failing assertions) and a fix commit.
- P1 (pid reuse): the guard stands on Node's handle. Node sets `exitCode`/`signalCode` in the native exit callback; until then libuv holds the process handle open and Windows does not reuse that pid; no JS runs between libuv handling the exit and the callback, and `taskkill` is synchronous right after the check. The claim is narrowed to that, and two limits are stated (below).
- P1 (log): without `O_NOFOLLOW`, a missing name is created only with `O_CREAT|O_EXCL` and an existing one opened without `O_CREAT`, so a link swapped in between cannot create a file elsewhere; the after-open lstat must match the fd's device and file id. Still best effort, not an atomic no-follow open.
- P2 (SSH): red tests for the probe env, the publish into the host env, the cache path and Linux. Antigravity's adapter sets a loopback `SSH_CONNECTION` on purpose for browser auth (`crates/goat2-engine-acp/src/agents/antigravity_auth.rs:569-576`, GOAT 1 `antigravityAuthSupport.ts:248`); that is provider policy and stays.
- P2 (casing): the cache write is included; the win32 tests give the runner a `SHELL` candidate and go through public methods.

## Decisions
- SSH variables are dropped on macOS only; Linux keeps them (an app started over SSH there may be displayed remotely). `SSH_AUTH_SOCK` stays.
- POSIX process-group kills are unchanged: the group outlives its leader while agents remain, and that cleanup is wanted.
- Windows env names: the existing spelling is kept and duplicates removed on write (forge-helper `apps/forge-helper/src/host/process.ts:36` pattern).

## Active Branches/SHAs
| Branch | Owner | Scope | Tip |
|---|---|---|---|
| `goat2_r_fp_4a_desktop_ts` | lane R-FP-4a | the four items | see PR |

## Verification Proofs
Red -> green, each `node --test` on the named file in `apps/desktop` (macOS, Node 26):
| Item | Red commit (failing assertions) | Green commit |
|---|---|---|
| log no-follow | `e0c8297f63`: 2 failed ("the line followed the symlink", "the write created the link's target") | `795c79e1c9` 21 passed; `16bd351541` (O_EXCL) 21 passed |
| pid reuse | `2d4d9ddcfc`: 3 failed (signal sent after exit, SIGKILL after exit in grace, supervisor passes no exit state); POSIX control passed | `7ed1b46be5` 28 passed |
| SSH env | `2c8eb2da11`: 1 failed ("the host env kept the SSH session"); Linux control passed | `bcc43fdec8` |
| Path casing | `894778560f`: 2 failed ("a second PATH key sits next to Path") | `78a8e40f24` 24 passed |

On the final code: `pnpm --filter @goat2/desktop test` 1110 tests, 1109 pass, 0 fail, 1 skipped; `pnpm --filter @goat2/desktop typecheck` clean; `pnpm check:ratchets` exit 0; `node scripts/check-discipline.ts origin/goat2 HEAD` 0 findings.
Windows host (Node 22.14.0, libuv 1.49.2; isolated scratch checkout, no live host touched), reported by the remote task:
- Probe: `fs.constants.O_NOFOLLOW` and `O_NONBLOCK` undefined, `O_EXCL` 1024 (observed: the corpus trap is real there). For one file, `lstat`/`stat` report `dev` 0 while `fstat` of the open handle reports the volume serial; `ino` and `birthtimeNs` match.
- At `a1a233488d` RotatingLogFile had 13 failures, 6 of them logging assertions that pass at base `2d7cd84b0a`: the fallback's identity check required equal `dev` and refused every write. Fixed in the next commit (same `ino` and `birthtimeNs`, `dev` only when both report one).
- Pre-existing on Windows at base and head alike (not this PR): symlink tests fail with EPERM (no Developer Mode), the FIFO test (`mkfifo`), three hostSupervisor tests and the run not exiting, six DesktopShellEnvironment POSIX-shell tests.
NOT RUN: the Windows-specific tests on a real Windows machine (they inject Windows flags, process ops and platform on macOS); an `open -a` launch over SSH of a packaged app.

## Open Gaps
- Windows: agents of a host that already exited cannot be reached by pid tree; a Job Object for the host (as WA-3 did for Rust children) is the follow-up.
- Windows: `taskkill /T` walks parent pids, so a process whose recorded parent pid equals the live host's pid (reused from an earlier process) would be included.
- Log fallback on a file system without stable file ids proves less (documented in the header).
- The O_EXCL / no-O_CREAT race protection (`16bd351541`) has no targeted fail-before test: the existing tests place the link before the first lstat, so they pass without it; a test needs a hook between the lstat and the open (Terra review r1 P2, fix forward).
- Terra review r1 (exact head `97be3aa638`): APPROVE, no P0/P1; reran every red/green commit in a scratch archive with the same counts.
- `SSH_AUTH_SOCK` from a forwarded agent is kept and goes stale when that SSH session ends.
