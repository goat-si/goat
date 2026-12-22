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
- `workflow.run` can ask a person for one extra path and can name the loopback ports it needs.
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
- A writable root that is itself a git folder gets the git rules. Other roots also get `.goat2`, `.claude`
  and `.cursor`.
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
`clientRequestId`, so another call needs another approval. The launcher opens an approved path without following
symlinks and refuses it if it no longer resolves to itself.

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

## Audit

Round 1 (independent reviewer, 2026-12-22): FAIL, two P0 and eight P1. Folded: invalid `.git` (pins, existing git
runner setting), roots without `.git`, nested roots, symlinks, seccomp and capability gaps, placeholder safety,
approval strength, approved path re-check, CI on restricted runners, exact scratch paths. Answered with
evidence and recorded as a limit: host rename over `.git/config`. Not adopted: a supervisor process, because the
launcher replaces itself with the program and the host tracks that process.

Round 2 (same reviewer): GO-WITH-FIXES. The four git calls became D11, the limits below were corrected, and the
report-only points on capabilities, placeholder parents and approved paths were folded in.

## File change map

| File | Change |
|---|---|
| `goat2-sandbox/src/workspace_protect.rs` (new, + tests) | resolver, refusal of protected write roots, scratch checks |
| `goat2-sandbox/src/linux/protect_ns.rs` (new) | placeholders, namespace, mounts |
| `goat2-sandbox/src/linux.rs`, `linux/bwrap.rs`, `linux/bwrap_exec.rs` | call it, overlays, byte paths without `.to_str()`, canonical non-UTF-8 home masks |
| `goat2-sandbox/src/macos.rs`, `windows.rs`, `windows_wfp.rs` | D2, D6, D7 |
| `goat2-sandbox/src/policy.rs`, `policy/ask.rs` (new), `exec_approval.rs`, `safety_gate.rs`, `credentials.rs` | D7, D8, D10 |
| `goat2-sandbox/src/stream_redact.rs` (new, + tests) | D9 |
| `goat2-host-projects/src/{sandbox,sandbox_capture,workflow_sandbox}.rs` | scratch paths, ports, ask grants, streaming redaction |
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

- `git branch -m`, `git config` and `git worktree remove` fail inside the sandbox.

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
| `feat/p1-03-sandbox-git-policy` | Wave 2 lane P1-03 | all of the above | in progress (2026-12-22) |

## Verification Proofs

Pending.

## Open Gaps

Pending.
