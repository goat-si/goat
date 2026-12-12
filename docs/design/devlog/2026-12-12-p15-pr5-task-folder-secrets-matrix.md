# P15-PR5: multi-repo task folders and the host-bound secrets matrix

## Goal

A project can be a task folder of several repositories (member roots) without changing how its
existing threads and worktrees work, and its scripts can get secrets from 1Password or AWS Secrets
Manager on the machine that runs them: read when the script starts, passed only through that
process's environment, never written to a file, and redacted from anything GOAT stores while they are
live. A per-host check reports, per key, whether each secret can be read on that machine, never the value.

## Baseline & Audit Evidence

Baseline: `origin/goat2` at `de9d57ba47c` (2026-12-12), rebased onto `d85132c38a` before review. Observed by
reading code at the baseline:

- The project row is `goat2_contracts::Project` (`crates/goat2-contracts/src/project.rs:600`), stored in
  `projects.json`; there is no separate record type. Updates go `ProjectUpdateInput`
  (`crates/goat2-contracts/src/project_ops.rs:372`) -> `ProjectPatch`
  (`crates/goat2-host-projects/src/projects/commands.rs:42`) -> `plan` under the service's op lock. Host-core
  decodes the `update_project` frame JSON straight into `ProjectUpdateInput`
  (`crates/goat2-host-core/src/projects/frames.rs:121`), so new optional input fields need no host-core logic.
- No project-level secrets existed, and no `aws://` reader. Reference reads all pass the process-wide gate
  (`crates/goat2-host-secrets/src/requests.rs:368`, eight running, 128 waiting); `admitted_reader` was typed to
  the concrete 1Password reader so a forwarding reader cannot hand back an ungated one (`requests.rs:354`).
- The 1Password reader had a 45 s timeout and no cache (`crates/goat2-host-secrets/src/one_password.rs:25`).
- `Host::run_project_script` (`crates/goat2-host-core/src/projects/scripts.rs:21`) has no production caller: the
  app runs a project script by typing it into a drawer terminal. Settle and check scripts run through
  `run_shell_script` (found by review; `crates/goat2-host-core/src/projects/scripts.rs`).
- Ratchets at the first baseline: host-core production lines 119793 of 119810, prompt budget 15029 of 15129 B;
  `project.update` is not in the resident tool listing.

## Decisions

- Member roots live on `Project` as `memberRoots` (omitted when empty, so single-folder rows and payloads are
  unchanged). The primary member is always the project's `workspaceRoot`: threads and worktree leases keep using
  that folder, so upgrading never moves them. An upgrade that names no primary gets the workspace root added as
  the primary member. Moving `workspaceRoot` of a task folder needs `memberRoots` in the same update. A member left
  in an update without its scripts or secrets keeps them; an empty override ends it.
- Members inherit project scripts and secrets; a member's own script (by id) or secret (by key) wins.
- Project secrets are references only (`op://...` or `aws://<region>/<secret-id>[#<json-key>]`) with optional
  AWS profile and 1Password account and default vault. Agents cannot set them over MCP, and once a project has
  secrets agents cannot change its scripts or member folders either (a rewritten script would hand the values
  on); phones need `settings:write` for any of these edits.
- AWS reads run the local `aws` CLI under the shared read gate with a 3.5 s timeout and a 1 MiB output cap; GOAT
  stores no AWS keys. 1Password keeps 45 s for explicit fills and gets a 3.5 s budget for process starts, with a
  60 s in-memory cache of zeroizing values used only by process starts. A check clears the cache and reads fresh.
- Settle scripts, check scripts and `Host::run_project_script` get the secrets of the member their folder belongs
  to (worktrees and the project root are the primary's). A secret that cannot be read skips the settle script,
  ends the check as interrupted and refuses a script run, by key and without the value.
- Injected values of 8 bytes or more register with a live-value list in `goat2-secret-redaction`, so every
  `redact_text` call (stored tool output, script output lines, diagnostics) removes them while the script runs.
  Shorter values are not registered (they would rewrite unrelated text host-wide).
- Lane scope (the brief): stay in `goat2-host-secrets`, `goat2-host-projects` and minimal glue, and add as few
  host-core lines as possible. The terminal drawer, worktree setup scripts, agents and a client RPC for the check
  are therefore follow-ups (Open Gaps), stated in the pull request.
- Trust model (review B round 2): a check script runs repository code the agent may have written, so that code
  sees the project's secrets; the person who sets secrets on a project accepts that for its settle and check
  scripts. Values are redacted from stored text only while the script runs, so a value a test writes to a file
  and an agent reads later is not. Making check injection opt-in per script is a follow-up (Open Gaps).

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_p15_pr5_task_folder_secrets | P15-PR5 lane | this entry | review round 1 on `40aa95b617`; fixes on top (2026-12-12) |

## Verification Proofs

Observed on this lane's Linux machine on `9133887aa6` (settle/check wiring and review A fixes) unless noted; the
last commit changes only validation text, a read-time key check and comments, and its suites were re-run.

- `cargo test -p goat2-host-secrets -p goat2-host-projects -p goat2-secret-redaction -p goat2-contracts` -> 152 test
  binaries, 1155 tests, 0 failures (generated TypeScript and schemas current).
- `cargo test -p goat2-host-core projects` -> 19 pass, including
  `run_project_script_injects_project_secrets_in_memory_and_refuses_unready_ones`: env injection, live redaction
  while the script runs, no file under the data dir, repository or worktree holds the value, a failed key refuses
  the start, and the settle script gets the secret too. `cargo test -p goat2-host-ws phone` -> 54 pass.
- `cargo test -p goat2-host --test mcp_project_write --test dev_import --test mcp_projects --test mcp_client_tokens
  --test worktree_restore --test secret_answer --test secrets_canary --test projects_lifecycle` -> all pass
  (agents refused for secrets, and for scripts and folders once a person set secrets; renames still work).
- RED -> GREEN, observed: the zeroize canary fails with 2 unzeroed frees when a cache insert leaks a plain copy and
  passes without it; the live-redaction test fails with the `redact_with` hook removed; `mcp_project_write` fails
  (an agent stored `secrets`) with the `person_only` refusal disabled.
- Fake-child deadline proof (AGENTS.md), on `40aa95b617`: 50 sequential runs of the AWS fake-CLI tests, the fake-CLI
  check test and the 1Password process-containment tests (15 tests per run) with `RUST_TEST_THREADS=4` and a busy
  loop on every core: 50/50 passed in 354 s, load average 24 on 16 cores at the end; the busy loops were reaped.
  Same harness on `2f60db2558` for the host-core script-run tests (injection, settle injection): 50/50 in 86 s.
- `cargo fmt --all --check` clean; `cargo clippy -p goat2-host-secrets -p goat2-host-projects --all-targets -- -D warnings`
  clean, also clean for goat2-secret-redaction, goat2-contracts, goat2-host-ws and goat2-host-core.
- `cargo metadata --format-version 1 --no-deps | python3 scripts/check-layers.py` -> ok, 0 violations.
- `pnpm check:ratchets` -> pass (host-core production lines 119792 of 119810; files over 1000 lines and
  unwrap/expect at their ceilings). `node scripts/check-discipline.ts origin/goat2 HEAD` -> 0 findings.
- `cargo clippy -p goat2-host-mcp-dispatch` fails on `mcp_ops/repo_map.rs`, a file this slice does not touch (#5504).
  `cargo test -p goat2-host-mcp-dispatch` on the first base (`de9d57ba47c`) had 3 failures this slice does not touch
  (a settings count fixed upstream by #5507, two headless-browser tests).
- Reviews: round 1 on `40aa95b617`. codex `xai/grok-4.7` xhigh: PASS, P2s (fixed here: agents and scripts of a
  project with secrets, kept member overrides, symlinked cwd, cache expiry on insert, 8-byte live floor; noted:
  stderr line in failures, Command env copies, Windows group kill). codex `anthropic/claude-opus-5-5` xhigh: FAIL on
  one P1 (no live injection path, check not callable) that it rated P2 if deferred in the devlog and PR; settle
  and check scripts are wired now and the rest is listed below. Round 2 (same reviewer, `2f60db2558`): PASS, no
  P0/P1; its P2s on multi-line values (each line is now registered) and credential-shaped variable names (now
  refused) are fixed in the last commit, the trust model is recorded above, the rest is in Open Gaps.
- NOT RUN: `cargo test --workspace` (targeted suites above instead), macOS and Windows runs, a real `aws` or `op` CLI
  against a live account (fake CLIs only), `pnpm -r typecheck` beyond `@goat2/contracts-rs` generation.

## Open Gaps

1. CheckProjectSecrets is a host-side service (`task_folder::check_secrets` over `check_project_secrets`) with no
   client RPC yet: a client frame or MCP tool needs host-core and MCP layers outside this slice's crates and line
   budget. Next: one `project.secrets_check` path routed per host like `project.read`, with a host-handler test.
2. Not injected yet: the drawer terminal a person types a script into, worktree setup scripts (host-worktree, out
   of this brief), terminals in general and agents. Agents' terminal access has to be settled before secrets go into
   shells they can read.
3. Settle and check scripts run in the worktree or the project root, so they use the primary member's
   configuration; a thread that works in another member folder without a worktree does not get that member's
   overrides yet.
4. Copies outside GOAT's zeroing: the `Command` env map and the OS copy at spawn, and `serde_json`'s unescape
   scratch for AWS JSON answers. A `ReadFailure` keeps the CLI's last error line, redacted.
5. No host-wide lock signal exists, so the 1Password cache is cleared by checks (and expires after 60 s); a lock
   event can call `ReferenceReader::forget_cached_values` when one exists.
6. No settings UI for member roots or secrets (desktop and mobile were out of scope).
7. Check injection is not opt-in per script, and values injected into an agent's worktree are unregistered when
   the script ends (see Trust model). Round-2 P3s left: default `op` account / AWS credentials when none is set,
   no one-read-per-reference dedup or cache priming by a check, AWS numbers through `f64`, `cli_history` in a
   person's AWS config storing answers on disk, Windows verbatim paths in member matching.

