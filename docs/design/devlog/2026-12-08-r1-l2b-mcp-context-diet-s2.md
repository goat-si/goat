# 2026-12-08 · R1-L2b: MCP resident context diet, step 2

Lane R1-L2b, branch `goat2_r1_l2b_mcp_diet_s2`, based on `origin/goat2` `71ff7ddfb22`. Follows
[R1-L2](./2026-12-08-r1-l2-mcp-context-diet.md), which left three resident sources untouched.

## Measured before (prompt-budget ratchet, `scripts/lib/ratchets-prompt-budget.ts`)

| Source | Bytes |
|---|---|
| instructions.rs string literals | 11,830 |
| `SCREEN_CODE_SKILL_CORE` | 232 |
| `CODE_MODE_SKILL_CORE` | 229 |
| `browser_skill_core` | 393 |
| `computer_use_skill_core` (format literal) | 947 |
| `CORE_SIGNATURE_PATHS` (23 paths) | 325 |
| goat_describe listed | 928 |
| goat_call listed | 676 |
| goat_screen_run listed (2,059 B of it is the generated input schema) | 2,342 |
| goat_run listed (1,802 B schema) | 2,145 |
| **total (ratchet max)** | **20,047** |

`prompt_budget.json` (host-core): codex profile 4,845 B, `computerUseCoreMax` 818 B. The rendered goat_call
"Common paths" line is about 1,350 UTF-16 units (cap 1,500).

## Plan

1. **Listed contract schemas (goat2-contracts, goat2-host-mcp-catalog).**
   - goat2-contracts: the struct docs of `ScreenRunRequest` / `CodeRunRequest` describe Rust Debug redaction, not
     the request; they become plain comments, so the schema root has no description. The `code` field doc of
     `ScreenRunRequest` keeps "JavaScript source, at most 65536 UTF-8 bytes." and its serde-vs-JSON-Schema caveat
     moves to a plain comment and to the `screen.run` guide (`goat_describe {path:"screen.run"}`). Regenerate
     `packages/contracts-rs` (schema + TS) with the contracts codegen.
   - goat2-host-mcp-catalog: new `pub fn listed_contract_schema` = existing `inline_schema_defs` (drops `$schema`,
     inlines `$defs`) plus dropping the root `title` and every `format` annotation. Applied to `screen.run` and
     `code.run` at registry load. Every property, type, `minimum`/`maximum`, length, `pattern`/`not`,
     `required` and `additionalProperties:false` stays, so the listed schema accepts exactly what it accepted
     before (`format` on integers is an annotation in draft 2020-12). The checked-in contract files stay complete.
   - Ratchet: `ratchets-prompt-budget.ts` applies the same `listedContractSchema` to the checked-in files.
     `instructions_budget_tests.rs` asserts listed == `listed_contract_schema(checked-in file)`, and a new TS test
     asserts the ratchet's goat_screen_run / goat_run bytes equal `prompt_budget.json` `tools` (the Rust run-time
     bytes), so the two compactions cannot drift.
2. **Resident skill cores (goat2-host-skills `builtin.rs`).** Drop the `## GOAT browser` / `## GOAT computer use`
   headers (the XML tag already names the block; the Codex splitter cuts only at `\n\n## `), move the OS tag to the
   first line, merge repeated wording. Every rule stays: Tier 1 Hard-Block list (with the OS items), Tier 2 codes
   and DO NOT STOP, RefusedResult `nextStep`/`playbook`, `verdict: "unverifiable"` NEVER confirmation, observe
   before numeric refs, `{bundleId,windowId}`, `app.bringToFront()`, `web=screen.tab()`, `never screen.app() on
   web`, other browsers only if named or failed twice, claim unclaimed tabs, secrets only via
   `tab.fillSecret`/`tab.fillLogin`, `unverifiable` observe-never-resend. `COMPUTER_USE_SKILL_CORE` (OS-neutral
   const) gets the same text. The existing token tests stay unchanged and must pass.
3. **goat_call Common paths (goat2-host-mcp `CORE_SIGNATURE_PATHS`).** Remove `review_findings.record`,
   `ssh.thread_launch` and `computer_use.request`: each is used in one narrow flow whose brief or skill already
   names the path (review tasks; ssh launches; the computer-use skill and screen.run guide name
   `computer_use.request`), and `goat_describe {query}` finds them. All `thread.*`, `task.*`, `pull_request.*`,
   `origin.report`, `decision.request`, `handoff.create`, plus `host.status`, `provider.list` (named by the
   resident orchestration rules) and `schedule.create` (named by the Antigravity rule, pinned by
   `goat2-host/tests/mcp_schedule.rs`) stay. Update the pinned list in `tests/registry_contract.rs`.
4. Refresh `prompt_budget.json`, lower `scripts/ratchets.json` `prompt-budget.max` to the new measured total.

## Verification floor (C3: shared contract schema + catalog)

`cargo test -p goat2-contracts`, `-p goat2-host-core --lib core::instructions`, `-p goat2-host-skills`,
`-p goat2-host-mcp-catalog`, `-p goat2-host-mcp --lib`, `-p goat2-host --test session_instructions`;
`cargo clippy --tests --no-deps -- -D warnings` on those crates; `cargo fmt --all --check`;
`node scripts/mcp-catalog-codegen.ts --check`; `pnpm --filter @goat2/web typecheck`; `pnpm check:ratchets`;
`node scripts/check-discipline.ts`; `python3 scripts/check-layers.py --manifests`; contracts codegen check.

## Result

| Measure | Before | After |
|---|---|---|
| goat_screen_run listed (B) | 2,342 | 1,733 |
| goat_run listed (B) | 2,145 | 1,694 |
| `browser_skill_core` literal (B) | 393 | 373 |
| `computer_use_skill_core` literal (B) / longest rendered (`computerUseCoreMax`) | 947 / 818 | 894 / 768 |
| `SCREEN_CODE_SKILL_CORE` (B) | 232 | 223 |
| `CORE_SIGNATURE_PATHS` (B) / paths | 325 / 23 | 266 / 20 |
| goat_call rendered "Common paths" (UTF-16 units) | 1,310 | 1,104 |
| codex profile (`prompt_budget.json`, B) | 4,845 | 4,819 |
| **prompt-budget ratchet max** | **20,047** | **18,846** (-1,201, -6.0%) |

Per Codex session with screen and code tools listed, the tool listing drops 1,060 B of schema and the goat_call
description about 206 characters; the composed instructions drop 26 B (browser) and, with computer use on, 50 B more.

Drift guards: `prompt_budget.json` now pins `listedContractSchemaSha256` (canonical sorted-key JSON of each listed
schema, computed in Rust from the live catalog); `scripts/lib/ratchets.test.ts` recomputes it and the byte counts from
the checked-in contract files with `listedContractSchema`. The first run caught a real divergence: a dependency turns
on serde_json `preserve_order`, so the Rust side sorts keys explicitly. `listed_contract_schemas_accept_what_the_full_schemas_accept`
(goat2-host-mcp) runs 14 accept/reject cases (nested limits bounds, integer type, unknown keys, title newline,
blank and over-length title, null reset) through both the full and the listed schema for both tools.

## Review

- Plan audit (Terra gpt-6.1-terra xhigh): APPROVE, no P0/P1. P2s taken: equality (hash) guard instead of byte
  counts, accept/reject cases, Pi adapter and Codex splitter coverage in the verification floor.
- Code review r1 (Terra gpt-6.1-terra xhigh): APPROVE, no P0/P1. P2 fixed forward: the compaction is exact only for
  `$ref`s without sibling assertions and `format`s on bounded integers; goat2-host-mcp-catalog
  `generated_request_schemas_fit_the_shape_listed_contract_schema_keeps_exact` fails when a contract change leaves
  that shape. Noted: GOAT 1 named SSH launch in its resident orchestration text; here `ssh.thread_launch` stays in the
  catalog and is found with `goat_describe`.

## Verification (head of this branch)

- `cargo test` -p goat2-contracts, -p goat2-host-skills, -p goat2-host-mcp-catalog: pass; -p goat2-host-core --lib
  core::instructions: pass; -p goat2-host-mcp --lib: 182 passed; -p goat2-host --test session_instructions and
  --test mcp_schedule (12): pass; -p goat2-engine-codex --test context (4) and -p goat2-engine-sdk --test
  pi_extension_stdio_mcp: pass.
- `cargo clippy --tests --no-deps -- -D warnings` on the five touched crates, `cargo fmt --all --check`,
  `node scripts/mcp-catalog-codegen.ts --check`, `pnpm check:ratchets` (prompt-budget 18,846 / 18,846),
  `node --test scripts/lib/ratchets.test.ts`, `node scripts/check-discipline.ts` (0), `python3 scripts/check-layers.py
  --manifests`, `pnpm --filter @goat2/web typecheck`, `pnpm --filter @goat2/contracts-rs typecheck`, engine-helper
  tests (655): pass.
- NOT RUN: external MCP clients' own schema validators against the compact listing (no harness here).

