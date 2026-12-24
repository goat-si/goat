# Sandbox workspace git protection and granular policy (P1-03)

A program running in the OS sandbox can write to its worktree. Today that includes `.git/hooks`,
`.git/config` and agent settings folders, so it can leave code that GOAT, git or another agent later
runs outside the sandbox. This unit makes those paths read-only inside the sandbox, adds
port-scoped loopback and one-time path approvals to the policy, and redacts secrets in captured
output while it streams.

## Goal

- A sandboxed program cannot change, replace or create repository control files or
  `.goat2`/`.claude`/`.cursor` in a writable root. Ordinary `git add`, `commit`, `checkout` and
  `status` keep working in a main checkout. The limits listed below remain and need the owner's acceptance.
- `workflow.run` can ask a person for up to 16 extra paths and can name the loopback ports it needs.
- Secrets split across pipe reads are not stored or returned.

Work class C4 (security). One worktree, one P-A-B-C-D cycle. Merge authority: none.

## Baseline & Audit Evidence

Baseline `0d6a765007` (`goat2`, includes #7044), 2026-12-22. Observed on Linux 6.12, git 2.43.

| Finding | Source |
|---|---|
| The host starts `goat2-sandbox-exec` without `--use-bwrap`, so Linux production runs use Landlock. Hardening only the bubblewrap planner would protect no live run. | read: `crates/goat2-host-projects/src/sandbox.rs`, `sandbox_capture.rs`, `crates/goat2-sandbox/src/bin/goat2-sandbox-exec.rs` |
| Landlock only adds permissions, so it cannot carve a read-only path out of a writable root. | read: `crates/goat2-sandbox/src/linux.rs` |
| Read-only mounts on `.git/hooks` alone are bypassed by renaming `.git` and making a new one. Binding `.git` onto itself makes the rename fail with EBUSY. | observed |
| An empty `.git/commondir` stops git ("failed to read .git/commondir"). One containing `.` works for status, commit, worktree add/list/remove, gc and fsck. | observed |
| A planted `.git/commondir` makes host git run hooks from the folder it names. | observed |
| `open_tree` + `mount_setattr` + `move_mount` can cover a symlink, which then cannot be replaced. | observed |
| This sandbox crate creates no AppContainer process or path ACL, and the host refuses Windows filesystem sandboxing. Screen cells have a separate AppContainer that does not use this policy. | read: `crates/goat2-sandbox/src/windows_runtime.rs`, `sandbox.rs`, `crates/goat2-host-screen/src/screen/win_sandbox/platform.rs:332` |
| The checkpoint, worktree, mesh and GitHub git runners set `safe.bareRepository=explicit`. The checkpoint and GitHub runners also turn off hooks and fsmonitor. The worktree runner, which reads `git status`, does not. | read: `crates/goat2-host-checkpoint/src/checkpoint/git.rs:52-58`, `crates/goat2-host-worktree/src/worktree/git/hardening.rs:18-24` |
| Four calls lack `safe.bareRepository`: `goat2-engine-claude/src/project_mcp.rs:273` and `gh pr create` (`goat2-host-forge/src/forge/host/gh_cli.rs:866`) ran a planted `core.fsmonitor`. `goat2-host-assets/src/files/ignore_rules.rs:79` and `goat2-host-forge/src/forge/native/providers/gitlab/checkout.rs:182` ran nothing. | observed (audit) |
| When git outside the sandbox renames a new file over `.git/config`, the kernel drops the read-only mount in the running sandbox. A watcher that kills the program on that change still lost 2 of 50 races. | observed |
| `mount_setattr` is not in the seccomp deny list and can clear read-only for a program that keeps CAP_SYS_ADMIN. | observed (audit) |
| Captured workflow output is already redacted once as a whole. Project script output goes to /dev/null. | read: `workflow_sandbox.rs`, `projects/scripts/mod.rs` |

## Decisions

D1. **One resolver**, `crates/goat2-sandbox/src/workspace_protect.rs`, used by all three systems. For each
writable root it returns read-only paths and pinned folders (folders between a writable root and a
read-only path, which must not be renamed or removed).

- `.git` folder: `hooks`, `config`, `config.worktree`, `info/attributes`, `commondir`, and for each
  `worktrees/<entry>` (at most 512, more is an error) `commondir`, `gitdir`, `config.worktree`. `objects` and
  `refs` are pinned so they cannot be moved away.
- `.git` file: the file itself. If its git folder or common folder is inside a writable root, the same
  names there.
- No `.git`: `.git` itself, so no repository can be created at the root.
- Every writable root gets `.goat2`, `.claude` and `.cursor` and its `.git` entry. A root that looks like a git folder also gets
  the git rules for its own files. Only a root inside a folder named `.git` skips the first set, because a program can make its
  workspace look like a git folder.
- Symlinks: for every protected name, each link and its final target (when writable) are read-only, and the
  target's parents are pinned. A dangling link is refused.
- Pins cover every folder from a protected path up to the outermost writable root, including inner roots.
- A writable root that names a protected path, or lies in one belonging to another root, is refused.
- `scratch_paths` is a new policy list of exact folders the host deletes after the run. They are skipped. Each must
  also be a write path and must hold none of the protected names at launch, otherwise the policy is refused.

D2. **macOS**: after every allow rule, deny `file-write*`, `file-link` and `file-clone` on each path, existing or
not, with firmlink variants. Deny `file-write-unlink` on pinned folders. Add a case-insensitive regex per
path, because APFS usually ignores case and `.GOAT2` would otherwise be a way around.

D3. **Linux, Landlock path (production)**: before Landlock, the launcher makes a private mount namespace (with a
user namespace when it lacks the privilege), then creates placeholders, binds pinned folders onto
themselves and read-only mounts onto protected paths through file descriptors, and re-enters its working
directory. Seccomp also denies the newer mount calls (428-433, 442, 467) and `open_by_handle_at`. CAP_SYS_ADMIN is
removed from the bounding set before exec. If the kernel refuses any step, the launch fails with stage
`linux_workspace_protect` and the message names the user namespace restriction. Effect: hosts that block
unprivileged user namespaces (Ubuntu 24.04 defaults, some containers) can no longer run a sandbox that writes
to a workspace. Runs that only write scratch are unaffected.

D4. **Linux, missing paths**: a mount needs something to sit on, so the launcher leaves neutral placeholders on
disk: empty `hooks`, `info/attributes`, `config.worktree` and settings folders, `commondir` containing `.`, and an empty
`.git` folder where there is none (git ignores it). They are created relative to a descriptor opened without
following symlinks. `commondir` is written to a temporary name and renamed without replacing. The
PRD's empty `commondir` is not used because it breaks git. Placeholders survive a rollback, which departs from the
PRD's "zero persistent disk state".

D5. **Linux, bubblewrap**: same paths as `--bind`/`--ro-bind` (or fd forms) after the worktree binds and before
explicit masks. Placeholders are created before planning. A symlinked protected path is refused here.

D6. **Windows**: `PathAccessMask::DenyWrite` entries precede allow entries in the plan, with the exact access
mask as data. No code writes ACLs yet: there is no AppContainer process to apply them to, and the host still
refuses Windows filesystem sandboxing. This departs from the PRD.

D7. **Ports**: `LoopbackOnly { allow_local_ports }` and the same field on `ProxyOnly`. Wire name
`allow_local_ports`, alias `allowLocalPorts`. Port 0, duplicates and more than 64 are refused. An empty list keeps
today's meaning. macOS emits per-port rules, Windows per-port filter permits, Linux refuses because it has no
forwarder.

D8. **`filesystem.ask`**: rules of path, access and `recursive`, at most 64. Refused when they touch a credential
store (or contain one), a protected path, or a root. `evaluate_filesystem_access` returns allow, ask or deny. Only
a grant built from a person's approval adds the one requested path. A folder needs `recursive: true`,
because the kernel rules always cover the whole folder.
`workflow.run` takes `filesystemAsk` and `allowLocalPorts`. With `filesystemAsk`, the gate has no full-access bypass
and no "always allow". Paths are resolved before asking. The card lists every resolved path, access and port, and says
that write includes read. The approval is bound to a full SHA-256 over length-prefixed fields including
`clientRequestId`, so another call needs another approval. A path that resolves elsewhere between the request and
the approval is denied. The launcher opens an approved path without following symlinks and refuses it if it no longer
resolves to itself. No rule may name a path anywhere inside a folder named `.git` or an agent settings folder. Paths under
`.goat2/worktrees` are the exception, in any `.goat2` folder. A git folder with another name can still be asked for.

D9. **Output**: `stream_redact.rs` takes literal secrets and a redaction function. It emits only up to a line end
that is at least one window (longest secret, minimum 4096 bytes) before the end of the buffer, and only if redacting both
sides separately equals redacting them together. A line over 1 MiB is withheld. Buffers are zeroed. The
existing whole-output pass stays. The PRD caps the window at 4096, which would leak longer secrets, so it is
a minimum here.

D10. The safety gate refuses `protect_workspace_control_paths = false` with no test exception.

D11. The four git calls above get `safe.bareRepository=explicit`, as an argument or, for `gh`, through
`GIT_CONFIG_COUNT` after its environment is cleared.

D12. An approved path stays listed in `filesystem_ask` next to its entry in `read_paths` or `write_paths`. That is how the
launcher knows to refuse symlinks in every part of it and to build the Landlock rule from the descriptor it checked.

D13. Found while testing: git never worked in the Linux sandbox, because `/dev/null` was read-only and project scripts
could not read `/dev/urandom`. Landlock now allows writing `/dev/null` where the policy lists it, and project scripts may read
`/dev/urandom`. The macOS profile already allowed both.

## Audit

Round 1 (independent reviewer, 2026-12-22): FAIL, two P0 and eight P1. Folded: invalid `.git` (pins, existing git
runner setting), roots without `.git`, nested roots, symlinks, seccomp and capability gaps, placeholder safety,
approval strength, approved path re-check, CI on restricted runners, exact scratch paths. Answered with
evidence and recorded as a limit: host rename over `.git/config`. Not adopted: a supervisor process, because the
launcher replaces itself with the program and the host tracks that process.

Round 2 (same reviewer): GO-WITH-FIXES. The four git calls became D11, the limits below were corrected, and the
report-only points on capabilities, placeholder parents and approved paths were folded in.

Diff review, round 1 (another independent reviewer, 2026-12-22): FAIL, two P0 and two P1, all fixed:

- P0: a planted `HEAD` and `objects` at a writable root switched its protection off at the next launch. Now part of D1.
- P0: the crate did not compile for Windows, because helpers used by the bubblewrap planner were exported on Unix only.
- P1: a path swapped for a symlink during the approval wait moved the grant to the new target. Now part of D8.
- P1: ask rules could name files inside agent settings folders, `.git/info` and `.git/worktrees`. Now part of D8.

From its report-only points: a missing write path is an error again and is not created, a linked `objects` folder counts, macOS
matches existing names without regard to case too (see the limit for managed worktrees), and redaction work no longer grows with
the square of the input after an unfinished `-----BEGIN` block.

Round 2 (same reviewer, `4ee957289c`): PASS, no P0 or P1. Its P2 and P3 points are in the known limits and are not fixed here, so
the reviewed code is the delivered code.

PR CI (#7056, a non-root Ubuntu 24.04 runner whose AppArmor blocks user namespaces) then failed three `goat2-sandbox` tests. Neither the
reviews nor the runs here had covered such a host, because `/root` is readable and user namespaces work on this machine.

- `landlock_write_paths_reject_forbidden_roots_and_symlinks` found a real mistake. The resolver looked for `.git` in a write root before
  the forbidden roots were refused. An ordinary user cannot look into `/root`, so the plan failed with an inspection error in place of
  the `write_paths` refusal. Nothing was allowed that should not be. The resolver now refuses forbidden roots first, on every planner.
- `write_roots_that_are_or_contain_home_or_its_secret_stores_are_refused` and
  `rejects_home_dir_and_symlink_to_home_in_write_paths_even_without_home_env` expected a workspace to be usable there. The refusal is D3
  and stays, also for a folder without `.git`, because a program could create a repository in it. The tests now require exactly that
  refusal where a separate probe finds no user namespaces, and a normal run elsewhere. The first one also runs its allowed folders
  as scratch, which must work on every host.

The macOS job then failed `seatbelt_denies_control_files_after_every_allow_even_when_they_do_not_exist`. The plain deny rules named every
alias of a path, but the rule that ignores letter case named only the resolved one, which for `/tmp/ws` on a Mac is `/private/tmp/ws`. Both
now use the same list of names. One regex holds all names of a path, so the number of rules is unchanged. A test with a linked
workspace shows the same difference on Linux.

## File change map

| File | Change |
|---|---|
| `goat2-sandbox/src/workspace_protect.rs` (new, + tests) | resolver, refusal of protected write roots, scratch checks |
| `goat2-sandbox/src/linux/protect_ns.rs` (new) | placeholders, namespace, mounts |
| `goat2-sandbox/src/linux.rs`, `linux/bwrap.rs`, `linux/bwrap_exec.rs` | call it, overlays, byte paths without `.to_str()`, canonical non-UTF-8 home masks |
| `goat2-sandbox/src/macos_workspace.rs` (new), `macos.rs`, `windows.rs`, `windows_wfp.rs` | D2, D6, D7 |
| `goat2-sandbox/src/policy.rs`, `policy/ask.rs` (new), `exec_approval.rs`, `safety_gate.rs`, `credentials.rs` | D7, D8, D10 |
| `goat2-sandbox/src/stream_redact.rs` (new, + tests) | D9 |
| `goat2-host-projects/src/{sandbox,sandbox_capture,workflow_sandbox}.rs` | scratch paths, ports, ask grants, streaming redaction |
| `goat2-host-projects/src/workflow_access.rs` (new) | which asked paths a workflow may get |
| `goat2-host-control-runtime/src/control/exec_approval.rs` | turn approval outcome into grants |
| `goat2-engine-claude/src/project_mcp.rs`, `goat2-host-assets/src/files/ignore_rules.rs`, `goat2-host-forge/src/forge/{host/gh_cli.rs,native/providers/gitlab/checkout.rs}` | D11 |
| `goat2-host-ports`, `goat2-host-mcp-dispatch`, `goat2-host-mcp-catalog` (`workflow.run`) | `filesystemAsk`, `allowLocalPorts`, always-ask gate |

Known limits, recorded for the owner:

- If git outside the sandbox replaces a protected file (`git push -u` rewrites `.git/config`, sparse checkout rewrites
  `config.worktree`) while a sandboxed program runs in that main checkout, the file is writable to the program until the
  next launch. GOAT's own `git status` could then run what the program wrote. A watcher was rejected: it still loses
  races, and it would kill a running script on every `git push -u`. In managed worktrees the shared `.git/config` is not
  in a writable root.
- A program can delete `.git/HEAD` and lay out a bare repository at the root. GOAT's git calls refuse it (D11). A person's
  own git, and git run by agent CLIs and project scripts, refuse it only with `safe.bareRepository=explicit` in their config.
- GOAT code that treats any `.git` entry as a repository sees the empty placeholder. In a subfolder this can change which
  settings count as the project's, stop checkpoints there, or make `git clone .` fail.
- New `.git/worktrees/<entry>` folders are protected from the next launch. `core.hooksPath` folders and included config
  files inside the worktree stay writable, like any other source file.

- `mv` of a folder such as `.git/objects` out of `.git` falls back to copy and delete, so its content moves although the folder stays.
  A program could always delete those files.
- An approved folder that may be written gets the same placeholders as a workspace.
- `git branch -m`, `git config` and `git worktree remove` fail inside the sandbox.

- A nested repository in the workspace is not protected. A host `git status` that descends into it can run its `core.fsmonitor`.
- A symlink inside a protected hooks or settings folder can point at a file the program may write.
- A program can cause later launches to be refused, with more than 512 `.git/worktrees` entries, or with a look-alike git folder that
  has a looping `hooks` link or `commondir`. They work again once a person removes those files.
- P2: a run that may write the repository can replace a subfolder with a link to `.claude`, `.git/info` or `.git/worktrees`. A later run
  whose only writable root is that subfolder can then write there. Write roots followed links before this change too. From reading,
  `workflow.run` refuses the `.claude` case. Fix: refuse a root that resolves into a protected folder when the path as given does not.
- macOS: the rule that ignores letter case is skipped for existing names below any `worktrees` folder, which includes managed
  worktrees under `.goat2/worktrees`. Fix: skip it only below `.git/worktrees`.
- Linux: a missing write root whose parent folder is named `info` makes the launcher create that parent.
- `.git/rebase-merge/git-rebase-todo` is writable, and its `exec` lines run when a person continues a rebase.

Out of scope: submodule git folders (`.git/modules`), nested repositories, a Linux port forwarder, Windows ACL
writing, and removing placeholders.

## Acceptance and activation

| Check | How it is triggered |
|---|---|
| Linux protection | real launcher on a repository, a linked worktree, a folder without `.git`, nested roots and symlinked names: write, create, rename, hard link, replace, from inside the protected folder, and as uid 0. Host files unchanged. `git add` and `commit` succeed in a main checkout. In a linked worktree shared objects are already read-only, so only `status` is checked |
| Fail closed | seccomp filter in the test refuses `unshare` and `mount_setattr`. The program never runs. Where the kernel blocks user namespaces (CI's lidge runners), write tests check that with their own namespace probe and assert the refusal instead |
| Git calls | a planted bare layout with `core.fsmonitor` runs nothing through each of the four calls |
| Byte paths | a home that links to a non-UTF-8 folder gets both credential masks |
| Bubblewrap | plan tests, plus a run with a `bwrap` binary unpacked in scratch if it can be fetched |
| macOS, Windows | profile and plan text tests only |
| Ask | gate spec in full access, digest changes with path, access, port and request id, unapproved run refused, approved run reads only that path, path swapped to a symlink refused |
| Streaming | every split offset and 1-byte chunks, multi-byte neighbours, long lines |
| Repository gates | crate tests, clippy, fmt, layers, ratchets, regex-linear |

NOT RUN here: any macOS or Windows kernel enforcement.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/p1-03-sandbox-git-policy` | Wave 2 lane P1-03 | all of the above | reviewed code `4ee957289c`, PR #7056, CI fixes on top of `dc50caf192`, not merged (2026-12-22) |

## Verification Proofs

All on Linux 6.12 x86_64, git 2.43, 2026-12-22.

| Check | Result |
|---|---|
| Baseline `cargo test -p goat2-sandbox` on `0d6a765007` | 102 passed |
| `cargo test -p goat2-sandbox` | 140 passed |
| `tests/workspace_protect.rs` with the protection call removed | 8 of the 11 tests at that time fail, so the attacks work without it |
| Real bubblewrap 0.9.0 through `goat2-sandbox-exec --use-bwrap`, twice on one repository | 11 attacks refused, `git add` and `commit` work |
| The four git calls of D11 before and after the change | 4 fail, then 4 pass |
| Diff review fixes: the new tests before and after | look-alike git folder, missing write path, ask rules and swapped path each fail, then pass |
| `cargo test -p goat2-host-projects` | 162 passed, 2 ignored |
| Before the diff review fixes: `goat2-host-mcp`, `goat2-host-mcp-catalog`, `goat2-host-ports`, `goat2-host-control-runtime` | 360, 36, 557 and 17 passed |
| Live host `part2_mcp_events_policy_sandbox` and `sandbox_launch` | 6 and 6 passed, with `PATH` limited to system folders. With this machine's own `PATH`, 8 of the 12 fail, because the existing PATH check refuses its world-writable `/usr/local/cargo/bin` |
| `cargo check -p goat2-sandbox --all-targets` for `x86_64-pc-windows-msvc`, `aarch64-apple-darwin` and `aarch64-unknown-linux-gnu` | no errors or warnings. Types only, nothing was linked or run |
| `check-layers.py --manifests`, `check-regex-linear.ts`, `check-ratchets.ts` | pass, no cap raised |
| `cargo clippy --all-targets -- -D warnings` for every changed crate, `cargo fmt --all -- --check` | pass |

The same `goat2-sandbox` suite was also run as a hardened host shows it to an ordinary user: no user namespaces, no capabilities and an
unreadable `/root`, made with `unshare`, `setpriv` and a private mount. Before the fix exactly the three CI failures appeared. Afterwards
140 tests pass, as they do on the ordinary host.

NOT RUN:

- Seatbelt enforcement on macOS from this machine. The profile text is tested, including the case-insensitive regex and
  `file-write-unlink` rules. The macOS job of PR CI ran 93 library tests before the last fix. Its launcher tests load the profile into
  the kernel and must pass before merging, because a profile that macOS cannot parse would refuse every sandboxed launch.
- Any test on Windows or aarch64 Linux. Only the types of this crate were checked there, and no host crate was.
- A host whose AppArmor blocks user namespaces, outside of PR CI. There the namespace is made and then refused its id maps. In the
  imitation above it is refused at once.
- `cxc` loop state and receipts: the command is not installed on this machine.

## Open Gaps

1. Owner decision: hosts that block unprivileged user namespaces refuse sandboxed runs that write to a workspace. An AppArmor
   profile with `userns,` for `goat2-sandbox-exec` would lift that on Ubuntu, and lidge would then run the write tests in full.
2. Owner decision: accept the known limits above, first of all the `.git/config` one. Setting `core.fsmonitor=false` in the worktree git
   runner would keep GOAT itself out of it, at the cost of ignoring a person's fsmonitor there.
3. Windows path ACLs, once the sandbox starts AppContainer processes.
4. The P2 and P3 points of diff review round 2, listed in the known limits.
5. Submodule git folders (`.git/modules`) and nested repositories in the workspace.
6. A loopback forwarder for `allow_local_ports` on Linux.
