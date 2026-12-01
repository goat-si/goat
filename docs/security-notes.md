# Security notes

Known limits of GOAT 2's local protections, kept next to the code that enforces them. Each note says
what is guaranteed, what is best-effort, and what is a known residual.

## No Node inspector in children the host starts

Owner decision 2026-11-30. Electron's `EnableNodeCliInspectArguments` fuse turns the inspector off in the
installed Dev app's main process, but it does not cover run-as-node mode (`ELECTRON_RUN_AS_NODE=1`),
which is how the host starts the engine helper. So the host itself removes inspector options from
every child it starts (`crates/goat2-engine-api/src/node_inspector.rs`), whoever started the host.
Only a debugging build keeps them (`GOAT2_DEV_INSPECT=1` in the host's own environment, set by the
Dev app for such a build alone; a child's or a provider instance's environment cannot switch it on).

- **Guaranteed:** `NODE_OPTIONS` stripping for every child. When the value a child would get mentions
  `inspect`, `debug-port` or `debug_port` (after quotes and backslashes are deleted, in any case),
  the whole variable is removed and the host logs it once. Wired into every engine spawn
  (goat2-engine-sdk, -codex, -claude and -acp `ChildProcess::spawn`), the ACP probe runners, the
  Claude probe and sign-in terminal, the Pi probe, the registry installer, and the host's own children
  (git, worktree setup scripts, 1Password, the terminal core, the terminal TUI launcher).
- **Best-effort:** argv detection. Inspector flags (and Node's `inspect` debugger-client subcommand)
  are removed from argv only when the child is recognised as the Node runtime: the program, the file
  it resolves to (an exec-like search of the child's PATH, relative paths against the child's working
  directory, symlinks followed) is `node`, `node.exe` or `nodejs`, or `ELECTRON_RUN_AS_NODE=1` is set
  for it or inherited. Other programs keep their arguments, since there argv belongs to the program.
- **Residuals:** a renamed copy of the Node binary is not identified by its path, so inspector flags
  in its argv stay; it still gets an inspector-free `NODE_OPTIONS`. In a recognised Node child, a
  post-script argument that reads exactly like an inspector flag, or is exactly `inspect`, is removed
  too; no Node child the host starts passes one.
  The PATH search counts a file with any execute bit, without checking that this user may run it,
  so an earlier PATH entry the user cannot execute, followed by a differently named Node symlink, is
  missed (follow-up: use the effective access check the ACP resolver uses). The engine helper (an
  absolute path with ELECTRON_RUN_AS_NODE set), the ACP probe runners, the TUI and the provider CLIs
  are unaffected, and NODE_OPTIONS stripping still covers that child.
- **Tests:** `crates/goat2-engine-sdk/tests/no_inspector.rs` and `crates/goat2-engine-acp/tests/no_inspector.rs`
  start real Node children (direct, a symlink under another name, a relative symlink in the child's
  directory, a non-executable earlier PATH match, the probe runners, `node inspect`) from a host
  environment with `NODE_OPTIONS=--inspect-brk`; each pauses and fails when its guard is disabled.

## Worktree cleanup removal

Owner decision 2026-12-01. Cleanup never deletes a worktree in place: it saves and verifies a snapshot,
renames the folder into `<data dir>/trash/worktrees` (same filesystem only), prunes git's entry, re-hashes
the moved folder and deletes it only when it still equals the snapshot (`crates/goat2-host/src/worktree/removal.rs`,
`docs/parity/worktree-removal.md`).

- **Guaranteed:** nothing is moved without a verified snapshot ref; a process with a file open under the
  folder at the final check keeps it; a moved folder that changed is kept in trash and reported; a failure
  after the move is reported as unknown and never retried automatically.
- **Best-effort:** `lsof` lists this user's processes only; an incomplete listing keeps a worktree with
  changes but not a clean one (v1).
- **Known residual (accepted):** a file descriptor opened before the rename can still write into the moved
  folder; a write between the re-hash and the delete is lost; ignored files are not in the snapshot.
