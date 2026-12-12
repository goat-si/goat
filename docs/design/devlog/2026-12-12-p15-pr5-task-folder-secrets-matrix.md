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
| goat/e9f3d5c8 | P15-PR5 lane | this entry | pending |

## Verification Proofs

Pending.

## Open Gaps

Pending.

