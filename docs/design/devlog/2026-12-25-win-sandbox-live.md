# Windows: host lists enforced live, and a sandbox test suite without failures

Follows [sandbox egress](./2026-12-25-w2-l6-sandbox-egress.md) (#7318), which left Windows refusing host lists, and
[part 2 of the Windows audit](./2026-12-25-win-perf-audit-2.md) (#7332), which left six failing tests without an owner.

## Goal

1. The six tests that fail on Windows pass, with every assertion kept.
2. A policy with a host list starts on Windows, and the system lets the program reach nothing but GOAT's proxy.
   One gap is left without elevation: UDP between ports of this same computer (Known limits).

Work class: C4 (sandbox, processes, file permissions).

## Baseline & Audit Evidence

Baseline `029408514e` (goat2, 2026-12-25), native Windows 11 build 26200, rustc 1.95.0, not elevated.

Observed: `cargo test -p goat2-sandbox -p goat2-host-projects --no-fail-fast` has 6 failures, the ones #7332 listed.

| Test | Cause | Kind |
|---|---|---|
| `container_bind_mount_revalidates_before_every_start_and_blocks_swaps`, `container_mounts_are_revalidated_before_a_start` (projects) | `container_mounts.rs` checks the target, a path inside the container, as a path of this computer. | product |
| `scratch_folders_are_exact_write_paths` | `policy/paths.rs` calls `\\?\C:\...`, the form `canonicalize` returns, not absolute. | product |
| `seatbelt_protects_an_existing_repository_...` | The same, and the test joins names with `/`. | product, test |
| `seatbelt_denies_control_files_after_every_allow_...` | A Unix path is joined with a backslash when it is planned on Windows. | product (planner) |
| `ordinary_commands_stay_as_the_caller_decided` | `read_link` answers error 4390 for a file that is no link. `follow` takes it for "not certain". | product |

### How a host list is wired

| Layer | macOS | Linux | Windows at the baseline | Windows, planned |
|---|---|---|---|---|
| Policy | `NetworkPolicy::Allowlist` | same | same | same |
| Proxy | `EgressRules`, `ProxyServer` in a helper process | same | `EgressProxy` exists, nothing starts it | `ProxyServer` in the launcher process, which stays outside |
| System boundary | Seatbelt opens the proxy's port | network namespace, Landlock, seccomp | filter plan that needs elevation, never applied | AppContainer without network capability, job for the process tree |
| Launcher | `broker::start` in `goat2-sandbox-exec` | same | refuses every launch | `windows_launch` in `goat2-sandbox-exec` |
| Host | `prepare_sandboxed_*_command` | same | refuses everything but `Deny` with a job | host lists go to the launcher |

No host setting on any system produces a host list yet, and the Windows packages carry no `goat2-sandbox-exec`
(`package-mac-release.test.ts:765` asserts it).

### What Windows enforces without elevation

Measured once with a throw-away probe on this build of Windows.

| From inside an AppContainer without capabilities | Result |
|---|---|
| TCP to a public IPv4 address, to the router | refused at once, error 10013 |
| TCP to a server of this computer on 127.0.0.1 and ::1 | no answer, the server accepts nothing |
| DNS lookup. DNS query over UDP to a public server | fails. No answer (outside the container the same query is answered) |
| UDP to a server of this computer, from a port nobody used with it | nothing arrives |
| The same from a port that a program outside had just used with that server, on 127.0.0.1 and on the computer's own LAN address | **arrives**. On 127.0.0.1 the answer comes back too |
| The same port reuse over TCP to 127.0.0.1, over TCP to a public address, and as a DNS query to a public server | no answer, refused (10013), no answer |
| TCP to a listener that the launcher opened while it acted with the container's token, v4 and v6 | connects |
| Another program of this user, or another container, to that listener | no answer |
| Opening a process of the same user or of another container | refused |
| Reading a file outside | refused |
| A deny entry for the container, for its capability or for all containers | **ignored**, the write goes through |
| A protected ACL that does not name the container's write capability | holds against overwrite, create, delete, rename and rename-over |
| Opening `NUL` in any mode. Creating an ordinary named pipe | refused |
| Reading `HKCU\Environment`, where variables of the user are stored | **works** |
| Opening an address whose handler is a program outside (`start name:...`) | the handler does not run (it does from outside) |
| The stricter container type, which ignores what all containers may do | cannot connect to the listener either (10013), so it is no option |

- Without a registered profile `CreateProcessW` fails with error 2, so each launch registers one (17 ms) and deletes it.
- An inheritable entry on a folder with 20,000 files takes 1.3 s, and as long again when it is already there.

## Decisions

Plan, before any product change.

### Tests

1. `container_mounts.rs`: the target is a path inside the container. On Windows a Unix path is accepted too, by text and without `..`.
   Windows targets stay refused on Unix. The source stays a path of this computer. Its checks for system folders, home
   and credentials only knew Unix paths, and the refused target hid that on Windows, so they are added there.
2. `\\?\C:\...` counts as an absolute drive path, except when a name in it ends with a dot or a blank, which means another file
   without the prefix. Device forms, `UNC` and the bare drive stay refused as they are.
   On Windows the workspace resolver works on one form: the real path without the prefix, compared without letter case. Otherwise
   a root in one form and a `gitdir:` in the other would hide a control file. The check of approved paths compares in the same way.
3. A Unix path is planned on Windows as text with `/` and not looked up on this disk. Only plans may do that: the Windows launcher
   refuses every path that is not on a drive.
4. `follow`: error 4390 says "not a link". All other unknown errors stay "not certain".
5. No test gets a platform mark and no assertion goes. The second Seatbelt test builds the names it expects with the
   separators of the system it runs on.

### Host lists on Windows

1. **Boundary.** The launcher starts the program in an AppContainer without any network capability, with a random name for
   each launch. What the system enforces is `Deny`. The way out is one listener, which the launcher opens on 127.0.0.1 and ::1
   while it acts with a token of that container. The token is made from the launcher's own (`CreateAppContainerToken`), so the port is known before the
   program's environment is fixed. It accepts there and serves `ProxyServer`, unchanged, with its own rights.
   This is what Linux does with its namespace. No helper runs inside, and no other program can reach the listener.
2. **No weaker mode.** Proxy variables and a job alone would let a program connect directly. Such a launch is not offered, and
   a machine where the container cannot be made refuses.
3. **Process tree.** The job from `JobObjectLimitsPlan`, attached in the same call that creates the process. The launcher holds the
   only handle: when it ends or is ended, everything in the job ends. Only three standard handles are inherited.
4. **Check before the start.** While the program is still suspended: its token is that container, holds no other capability than
   the file ones, and is in the job. Before that the launcher, with the container's token, tries a server of its own on loopback that
   it just reached without the token, and two documentation addresses. The first must stay silent for 100 ms. The others must
   be refused with 10013 or have no route, and without a route only the first counts. Anything else refuses the launch.
5. **Files.** The launch is refused when every container can already change a write path, a read path, a folder above them, or one on the way to a protected
   path: who can move such a folder can put another one in its place. The same goes for a git folder outside that a linked worktree shares, with the folders
   above it, its hooks and its config. The launcher tries to open the path and reads its access list as well, because opening always asks for two rights more.
   An AppContainer needs entries on the paths it may use. For each `(folder, access)` there is a capability SID. Its name is a hash of
   the path, the volume and the file ID, so it follows neither a renamed folder nor a new one in its place. It is granted once and stays, and only a
   launch whose policy names the folder carries it. The container's own SID is never on a file. A read path that all containers can read
   already (Windows, Program Files) is not touched. A grant that is not allowed, or a drive without permissions, refuses the launch and
   names the path. A second entry marks a grant as complete, so one that was cut off is repeated. The rights never include removing
   children, changing permissions or taking ownership. A grant that holds more than it should is set anew, or refuses the launch.
6. **Protected control files.** Because deny entries are ignored, these get a protected ACL in which every entry for containers is reduced to reading. Git cannot run in a
   container, so on Windows every git folder the resolver finds in a writable root is read-only as a whole, under any name. What git creates there
   inherits that. The settings folders are the same.
   Every file in them is looked at on each launch. `DenyDelete` folders outside `.git` lose the right to delete themselves. A missing `.git` or
   settings folder is created empty, as on Linux. A protected path that is a link refuses the launch, and so does a write path that is a git folder.
   A workspace of another launch inside a settings folder, such as `.claude/worktrees/x`, keeps its own grant and
   nothing else. A program can make a folder that looks like one, and that opens it to nobody else. A list whose inherited deny would end up
   behind an allow of the file refuses the launch: sorting it anew could change who has access. Entries with a condition are treated like
   those without. An entry of another type refuses the launch.
7. **Masked paths**, which include the credential stores with `mask_credentials`, refuse the launch when they lie in a granted path or a granted path
   lies in them. A masked path that is open to every container refuses it as well. That looks at the path itself, not at every file in it.
8. **Stored variables.** With `mask_credentials` the launch is refused when the user's or the computer's stored environment holds a variable with the
   name of a credential, because the container can read both. The error names the variables.
9. ACL changes run under a named mutex that spans sessions. A file without any access list refuses the launch, because a new list would lock others out.
10. **Launcher interface.** `goat2-sandbox-exec --policy-stdin -- <program> [args]` on Windows. The policy comes on standard input, bounded like
    on Unix. The program gets an empty input, and the launcher's output handles. Its exit code is passed on. Errors begin
    with `goat2-sandbox-exec:`. The program must be an absolute path to an `.exe` that the container itself can read: Windows
    would open it with the launcher's rights. Batch files are run by `cmd.exe`, whose
    quoting differs. `--policy-fd`, `--use-bwrap`, `--vault-fence` and `--self-check` stay refused there, and so are shell rules.
    Inherited proxy variables are removed, `SystemRoot` and `LOCALAPPDATA` are kept, and folders are handed on without `\\?\`.
11. **Modes.** The launcher takes `Allowlist` and `Deny`. `LoopbackOnly` and `ProxyOnly` stay refused.
12. **Host.** `validate_platform_plan` and `prepare_sandboxed_captured_tokio_command` accept `Allowlist` on Windows and start the launcher. Its callers read the
    launcher's error from the captured output and end the launcher, whose job ends the tree. The policy goes through a pipe that a thread fills, because overrides in it can be secret and it can be longer than the pipe.
    The other two builders keep refusing it: their callers drop the output, and Windows has no status channel, so a refused start would look like a started one.
13. **Leftovers.** A launcher that is ended leaves its container profile. The next launch deletes profiles of launchers that are gone.
14. **Not touched:** `goat2-host-core/src`, `apps`, `scripts/ratchets.json`, release packaging.

Tests first. In `tests/windows_egress.rs`, against the real launcher and kernel:

| Test | Proves |
|---|---|
| listed, unlisted, wrong port, private address, no credential | the proxy's answers, asked from inside |
| direct TCP to a server of this computer and to a public address, UDP to a server of this computer | the system refuses what goes around the proxy, and the server counts no connection. UDP arrives only from a port used outside before |
| another program connects to the proxy's port | not reachable from outside |
| a child of the program tries the same | the tree is confined |
| a write to `.git` and `.claude`, renames, and the same after `git config` ran outside | protected paths hold, ordinary files can be written, the user keeps access |
| a folder renamed after a grant, two overlapping workspaces, a masked path, a stored credential name | the capability of one folder does not open another |
| a workspace and a masked folder that are open to all containers, a second launch in `.claude/worktrees`, a list with a deny entry | the launch is refused or protection holds, the other launch goes on, no list loses its order |
| entries with a condition and of an unusual type, a read path and the git folder of a linked worktree that are open to all containers | protection holds or the launch is refused |
| the check is given a server that the container can reach | the check can fail |
| a profile of a launcher that is gone | it is deleted, and one of a running launcher stays |
| the launcher is killed while a grandchild runs | the tree ends |
| the environment, exit code, arguments with quotes and spaces, `cmd /c` | the launch is faithful |
| a listed public host, only with `GOAT2_LIVE_EGRESS=1` | the way out works end to end |

### Known limits, to be stated in the pull request

- **UDP inside this computer is not fully closed**, with `deny` as well as with a host list. Windows approves UDP by pair of address and port, and the
  approval outlives the program that got it. A program in the container that sends from the same port to the same server gets through. It worked at once
  and after 20 s, and no longer in a try that came at least 60 s later. The source port can be found by trying: in a stress run 3,158 of about 8,000
  datagrams arrived. So a UDP service on this computer that programs outside use, such as a local DNS resolver, can be reached, and a resolver that
  forwards names would carry data out. TCP to 127.0.0.1 and one public address did not open this way. Another computer on the local network was not tried.
  Closing it takes filters that need elevation (Open Gaps 1). The test prints whether the datagram arrived and fails only when one comes from another port.
  The LAN address, the times and the stress run come from probes that are not in the repository.
- Programs that need the null device or ordinary named pipes fail inside a container. Git does (observed), and so do programs that read
  a child's output through a named pipe (observed with Rust's `Command::output`). Node uses such pipes too, so npm scripts probably fail (inferred).
- What every container may read is readable without a policy entry: Windows, Program Files, much of the registry including the user's
  part, and files on drives without permissions. What every container may change can be changed too, when the policy does not name it. Of a read path only the
  path itself and the folders above it are checked for this, not every file in it.
- A file keeps its permissions when it is moved. Moved into a granted folder it stays closed, moved out it stays open to later launches
  for that folder, and moved by the user from the workspace into a protected folder it stays writable until the next launch. A program can also open what it creates in
  its workspace to other containers.
- A readable file in a masked folder that itself is closed is not noticed.
- A file that the user moves from a linked worktree into the hooks of the shared git folder outside stays writable for launches of that worktree.
- A workspace marked inside another marked one, in a protected folder, loses writing when the outermost one launches, until its own next launch.
- A launch that is refused after its paths were checked can leave empty `.git` and settings folders.
- That the check notices a stopped Windows Firewall service follows from how it works and was not tried.
- The limits on open files and file size have no counterpart in a job.
- The proxy checks the name in the request, not the one in the TLS handshake (as on macOS and Linux).

### Plan audit

Independent review by Claude Opus 5.6 (high), 2026-12-25. Round 1: FAIL, no P0 and five P1, all outside the network boundary, which held in
every probe. All five are resolved above: a control file that git replaces outside became writable (6), a capability followed a renamed folder (5),
placeholders in repositories (6), Unix paths in a live launch (Tests 3), and stored variables (8, after the stricter container was measured and ruled out).
Its P2 and P3 findings are folded in as well. Round 2: FAIL on one point, git folders under another name (6). The reviewer gave the sentence that fixes it and saw
no reason for another round. The two overstated claims it named are corrected.

## Active Branches/SHAs

| Branch | Owner | Scope | Tip |
|---|---|---|---|
| `goat/b090574b` | WIN-SANDBOX-LIVE lane | this entry | built on `029408514e` |

`goat2` at `039284051d` was merged into it once, before the pull request.

### Code review

Independent review by Claude Opus 5.6 (high), 2026-12-25. Round 1 of `2c13bc94d2`: FAIL, no P0, two P1, both reproduced: a workspace that is open to all
containers kept `.git` writable, and a masked path that is open to all containers could be read. Both are fixed, and so are its six smaller findings. One was solved in
another way than proposed: the launch is refused where sorting a list anew could change who has access. The new tests fail on the reviewed code (4 of 12).

Round 2 of `da10cf009f`: FAIL, three P1. Full rights for all containers on the workspace let the program replace
`.git`, rights on a folder above a protected one let it move that folder, and a forged mark of another workspace kept a folder writable after the user had moved it
into `.claude`. Such a launch is refused now, and a marked folder keeps nothing but the grant of its own launches. While testing one right at a time the check itself
turned out to miss some, because opening a file always asks for two rights more, so it reads the access list as well.

Before its verdict on these fixes the reviewer's model refused the request. A new reviewer (the same model) read the code at `0cbc081566` without running the launcher: FAIL,
two P1. Entries with a condition or of an unusual type were not seen as opening a file, and neither read paths nor the git folder a linked worktree shares were checked.
Both are fixed at `0056ac2ad1`, with live tests that fail on the code before. The same reviewer on that commit: **PASS**, no P0 or P1. Of its smaller
points the folders above a read path, two more control files, write-protected media and a comment were taken up afterwards, and nobody reviewed those lines again.

## Verification Proofs

All on native Windows 11 build 26200, rustc 1.95.0, not elevated.

| `cargo test -p goat2-sandbox -p goat2-host-projects --no-fail-fast` | Passed | Failed | Ignored |
|---|---|---|---|
| Before, `029408514e` | 240 | 6 | 2 |
| After, with `goat2` at `039284051d` merged | 272 | 0 | 4 |

The two new ignored ones are the program that the other tests start inside the container, and the chain from the host's builder, which needs the launcher's path. The
second passed on request: an unlisted host got 403, a listed one without an address 502, and curl without the proxy could not connect.

| The 14 crates of #7332, same command | Passed | Failed | Ignored |
|---|---|---|---|
| Before, as #7332 recorded it on `aa43d2b51b` | 3979 | 6 | not recorded |
| After, with `goat2` at `039284051d` merged | 4213 | 0 | 11 |

The totals differ by more than this change adds, because the base moved.

- The Windows live tests ran 21 times in a row at `32aff35430`, all green. In each run the datagram from a port that was used outside arrived, and no other did.
- With `GOAT2_LIVE_EGRESS=1` example.com answered over HTTPS and HTTP through the proxy, example.org got 403, and a DNS lookup and a direct connection
  to a public address failed.
- One launch, development build, median of 50: 173 ms with `deny`, 201 ms with a host list. 100 ms of it is the wait of the check on loopback. With 20,000 files in
  `.git` the first launch took 3.6 s and later ones about 1 s. Both were measured at `da10cf009f` and not again after the later fixes.
- `cargo clippy --all-targets -- -D warnings` and `cargo fmt --check` on both crates: clean. `check-ratchets`: pass, no cap changed. `check-surface-parity`:
  0 findings. `check-layers.py --manifests`: 0 violations. `check-discipline`: 0 findings.
- After the tests no container profile and no process of theirs was left.

NOT RUN: macOS and Linux tests and Clippy (no such target on this machine). `cargo fmt --all` (its command line is too long for Windows, so it ran for the two changed crates).
A stopped Windows Firewall service. Windows 10, Windows Server and Arm. An elevated launcher. The packaged app.

## Open Gaps

1. Git and other programs that open the null device or capture output through named pipes fail in a container. Without elevation Windows offers no other
   way to close the network. Next step: a mode for elevated hosts with the filter plan of `windows_wfp.rs`, which needs no container files. It would also close
   the UDP gap.
2. The Windows packages carry no `goat2-sandbox-exec`, and no host setting on any system makes a host list. Both belong to the change that adds such a setting.
3. `enforce` and `loopback` of `GOAT2_SANDBOX_MODE`, and dynamic workflows, are still refused on Windows. The launcher already starts programs with `deny`, so
   those are the next users. They need a decision on item 1 first.
4. The grants stay on the folders. Nothing removes them when a project is deleted from GOAT. They open nothing without a launch that names the folder.
5. Each launch looks at every file in `.git` and the settings folders, which costs about 40 µs per file.
6. The host makes the git folder of a linked worktree writable (`build_workspace_policy`), and the launcher refuses that. No setting reaches this yet. Whoever adds
   one has to leave that folder out on Windows.
