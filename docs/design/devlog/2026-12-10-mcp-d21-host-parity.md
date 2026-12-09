# 2026-12-10 · MCP-D21: catalog `host` and dispatch agree (P5-16 follow-up)

Base `origin/goat2` `bc9ea28a25d`. `MCP-D21` is the lane brief's id for asymmetry between the catalog's `host`
argument and what dispatch does with it; it has no backlog entry.

## Audit (what had landed, what drifted)

- P5-16 slice 1 (`2026-12-07-mcp-catalog-codegen.md`) had landed: generated allowlists, `SOURCES` and
  `MCP_CATALOG_GROUPS` checks, run by Repo Hygiene and `pnpm check:ratchets`. No manual sync gap remained in the
  lists it covers.
- Argument structs against catalog schemas: `registry_schema_fields_match_structs` (goat2-host-mcp `mcp/tests.rs`)
  covers every path and panics on an unlisted one, so field drift was already caught at the struct layer. It runs
  in cargo tests only, which fast PR CI does not run.
- GOAT 1 rule lost in GOAT 2: a tool takes `host` exactly when it is `hostRoutable`, plus a reasoned list of `host`
  arguments that name something else (`packages/v1/contracts/src/agentSurface/hosts.ts` `HOST_ARGUMENTS`). GOAT 2
  had 19 entries with `host` in the schema and no `hostRoutable`, unchecked:
  - 10 route `host` to that machine (static trace of each handler, Codex gpt-6.1-terra xhigh, read-only): `thread.wait`,
    `decision.{list,read,answer}`, `pending_request.{list,read,respond}`, `task.cancel`, `thread.search`,
    `host.diagnostics`. GOAT 1 marks `decision.*`, `pending_request.*`, `thread.wait` and `thread.search` `hostRoutable`.
  - 8 use `host` for something else: `artifact.{pull,push}` (the machine a file moves to or from),
    `machine.decommission`/`_status` (the machine retired), `pull_request.list` (the forge; its machine argument is
    `machine`), `ssh.host_{status,prepare,add}` (an SSH alias or a machine to check).
  - `surface.describe` advertised `host` and refused every value with `not_available`.
- Dispatch drift (red test below): `handoff.create`, `decision.escalate` and `review_findings.record` have no `host` in
  their schemas, but their contract structs accept unknown fields, so `host` was dropped and the call ran on this
  machine while the caller believed it reached another.

## Change

- Router (`crates/goat2-host-mcp/src/mcp/call_pipeline.rs`): before decoding, a path whose catalog schema has no
  `host` refuses one with `invalid_params` (`host is not supported: <path> runs on this machine only`). This
  replaces the `project.create`/`project.update` special case and keeps its message. Contract structs are unchanged.
- Catalog: `hostRoutable: true` on the 10 routing paths; `surface.describe` drops `host` from its schema, allowed keys
  and guide (remote describe can add it back with `hostRoutable` when it is routed).
- `crates/goat2-host-mcp-catalog/codegen/host-arguments.json`: the 8 non-routing `host` arguments, each with what
  `host` names there.
- `scripts/lib/mcp-catalog-codegen.ts` `checkHostRouting` (fast CI through Repo Hygiene and `check:ratchets`):
  `host` in the schema without `hostRoutable` or a listed meaning; `hostRoutable` without `host`; a listed path that is
  `hostRoutable`, missing from the catalog, without `host`, or with an empty meaning; a non-boolean `hostRoutable`; a
  `hostRoutable` path whose reconcile is not `hostRoutable` (mirrors `registry_contract.rs`).
- `crates/goat2-host-mcp/src/mcp/tests/host_parity.rs`: every canonical path without `host` is called through the real
  router with its example plus `host` and must answer `invalid_params` with no handler reached.

`crates/goat2-host-core/src` is untouched.

## Verification

- Red first: `host_parity` failed on the base code naming `handoff.create`, `decision.escalate` and
  `review_findings.record` (each reached its handler); `node scripts/mcp-catalog-codegen.ts --check` with an empty
  `host-arguments.json` reported the 19 entries. Both green after the change.
- `node --test scripts/lib/mcp-catalog-codegen.test.ts`: 17/17 (2 new fixture tests for every rule above).
- `cargo test -p goat2-host-mcp-catalog -p goat2-host-mcp`: 10 and 226 passed.
- `cargo fmt --all --check`, `pnpm check:ratchets`, `python3 scripts/v1-lift.py --check`: clean.
- Workspace clippy, goat2-host-core lib tests and `check-discipline`: results and the PR head are in the PR description.
