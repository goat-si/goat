# P15-PR5: multi-repo task folders and the host-bound secrets matrix

## Goal

A project can be a task folder of several repositories (member roots) without changing how its
existing threads and worktrees work, and its processes can get secrets from 1Password or AWS Secrets
Manager on the machine that runs them: read when the process starts, passed only through the child's
environment, never written to a file, and redacted from anything GOAT stores while they are live. A
per-host check reports, per key, whether each secret can be read on that machine, never the value.

## Baseline & Audit Evidence

Baseline: `origin/goat2` at `de9d57ba47c` (2026-12-12). Observed by reading code at that commit:

- The project row is `goat2_contracts::Project` (`crates/goat2-contracts/src/project.rs:600`), stored in
  `projects.json`; there is no separate record type. Updates go `ProjectUpdateInput`
  (`crates/goat2-contracts/src/project_ops.rs:372`) -> `ProjectPatch`
  (`crates/goat2-host-projects/src/projects/commands.rs:42`) -> `plan` under the service's op lock. Host-core
  decodes the `update_project` frame JSON straight into `ProjectUpdateInput`
  (`crates/goat2-host-core/src/projects/frames.rs:121`), so new optional input fields need no host-core logic.
- No project-level secrets existed, and no `aws://` reader. Reference reads all pass the process-wide gate
  (`crates/goat2-host-secrets/src/requests.rs:368`, eight running, 128 waiting); `admitted_reader` is typed to
  the concrete 1Password reader so a forwarding reader cannot hand back an ungated one (`requests.rs:354`).
- The 1Password reader has a 45 s timeout and no cache (`crates/goat2-host-secrets/src/one_password.rs:25`).
- Ratchets at baseline (`node scripts/check-ratchets.ts`): host-core production lines 119793 of 119810,
  prompt budget 15029 of 15129 B; `project.update` is not in the resident tool listing.
- Projects reach other machines through `redact_project` (`crates/goat2-host-core/src/ws/remote_projects.rs:104`),
  and phone clients need `settings:write` to edit scripts (`crates/goat2-host-ws/src/ws/phone_policy.rs:248`).

## Decisions

- Member roots live on `Project` as `memberRoots` (omitted when empty, so single-repo rows and payloads are
  unchanged). The primary member is always the project's `workspaceRoot`: threads and worktree leases keep
  using that folder, so upgrading never moves them. An upgrade that names no primary gets the workspace root
  added as the primary member. Moving `workspaceRoot` of a task folder needs `memberRoots` in the same update.
- Members inherit project scripts and secrets; a member's own script (by id) or secret (by key) wins.
- Project secrets are references only (`op://...` or `aws://<region>/<secret-id>[#<json-key>]`) with optional
  AWS profile and 1Password account and default vault. Agents cannot set them over MCP (an agent could
  otherwise bind any vault item into a script it also writes); people set them through the client frame,
  which needs `settings:write` on a phone.
- AWS reads run the local `aws` CLI under the shared read gate with a 3.5 s timeout and a 1 MiB output
  cap; GOAT stores no AWS keys. 1Password keeps 45 s for explicit fills and gets a 3.5 s budget for process
  start, with a 60 s in-memory cache of zeroizing values used only by process start. Check clears the cache
  and reads fresh.
- Injected values register with a live-value list in `goat2-secret-redaction`, so every `redact_text` call
  (stored tool output, script log lines, diagnostics) removes them while the process that got them runs.
- Host-core gets only glue: the composite reader at host open, the script-run injection, and the remote
  redaction moved into `goat2-host-projects` (net fewer host-core lines).

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_p15_pr5_task_folder_secrets | P15-PR5 lane | this entry | `40aa95b617` pushed for review (2026-12-12), rebased on `origin/goat2` `d85132c38a` |

## Verification Proofs

All observed on this lane's Linux machine at `40aa95b617` unless noted (later fix-forward commits are re-run below).

- `cargo test -p goat2-host-secrets` -> 180 unit tests and the `value_cache_zeroize` canary pass.
- `cargo test -p goat2-host-projects` -> 141 pass, 1 ignored (pre-existing).
- `cargo test -p goat2-secret-redaction` -> 8 pass. `cargo test -p goat2-contracts` -> all pass, generated
  TypeScript and schemas current (`GOAT2_CONTRACTS_BLESS=1 ... --test generated` regenerated them).
- `cargo test -p goat2-host-core projects` / `remote_projects`, `-p goat2-host-ws phone` -> pass, including
  `run_project_script_injects_project_secrets_in_memory_and_refuses_unready_ones` (env injection, live redaction while
  the script runs, no file under the data dir, repository or worktree holds the value, a failed key refuses the start).
- `cargo test -p goat2-host --test mcp_project_write --test dev_import --test mcp_projects --test mcp_client_tokens
  --test worktree_restore --test secret_answer --test secrets_canary --test projects_lifecycle` -> all pass.
- RED -> GREEN, observed: the zeroize canary fails with 2 unzeroed frees when a cache insert leaks a plain copy and
  passes without it; the live-redaction test fails with the `redact_with` hook removed; `mcp_project_write` fails
  (an agent stored `secrets`) with the `person_only` refusal disabled. The other new tests cover code that did not
  exist at the baseline (the AWS reader, `read_with`, member roots), so they could not pass before it.
- Fake-child deadline proof (AGENTS.md): 50 sequential runs of the AWS fake-CLI tests, the fake-CLI check test and the
  1Password process-containment tests (15 tests per run) with `RUST_TEST_THREADS=4` and a busy loop on every core:
  50/50 passed in 354 s, load average 24 on 16 cores at the end; the busy loops were reaped.
- `cargo fmt --all --check` clean; `cargo clippy -p goat2-host-secrets -p goat2-host-projects --all-targets -- -D warnings`
  clean, also clean for goat2-secret-redaction, goat2-contracts, goat2-host-ws and goat2-host-core.
- `cargo metadata --format-version 1 --no-deps | python3 scripts/check-layers.py` -> ok, 0 violations.
- `pnpm check:ratchets` -> pass (host-core production lines 119766 of 119810; files over 1000 lines 134 of 134;
  unwrap/expect 1943 of 1943). `node scripts/check-discipline.ts origin/goat2 HEAD` -> 0 findings.
- `cargo clippy -p goat2-host-mcp-dispatch` fails on `mcp_ops/repo_map.rs`, a file this slice does not touch (it
  arrived with #5504 on `origin/goat2`). `cargo test -p goat2-host-mcp-dispatch` on the first base (`de9d57ba47c`) had 3
  failures this slice does not touch (a settings count fixed upstream by #5507, two headless-browser tests).
- NOT RUN: `cargo test --workspace` (targeted suites above instead), macOS and Windows runs, a real `aws` or `op` CLI
  against a live account (fake CLIs only), `pnpm -r typecheck` beyond `@goat2/contracts-rs` generation.

## Open Gaps

1. CheckProjectSecrets is a host-side service (`task_folder::check_secrets` over `check_project_secrets`) with no client
   RPC yet: a client frame or MCP tool needs host-core and MCP layers outside this slice's crates and line budget.
   Next: one `project.secrets_check` path routed per host like `project.read`.
2. Injection reaches the person-started project script path (`Host::run_project_script`). Settle/check scripts
   (`run_shell_script`), worktree setup scripts, terminals and agents do not inject yet; each is a call site in
   host-core, host-worktree or the engines.
3. No host-wide lock signal exists, so the 1Password cache is cleared by checks (and expires after 60 s); a lock
   event can call `ReferenceReader::forget_cached_values` when one exists.
4. AWS JSON answers with escapes are unescaped in serde_json's scratch buffer, which GOAT does not zero.
5. No settings UI for member roots or secrets (desktop and mobile were out of scope).
