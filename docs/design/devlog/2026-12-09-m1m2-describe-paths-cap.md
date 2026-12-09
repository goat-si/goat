# 2026-12-09 · M1-M2: MCP context diet audit, batched goat_describe under Antigravity's 8 KiB cap

Lane Part 2 Wave M1-M2, branch `goat2_m1m2_describe_paths_cap`, based on `origin/goat2` `4d22122afc`. Follows
[R1-L2](./2026-12-08-r1-l2-mcp-context-diet.md) and [R1-L2b](./2026-12-08-r1-l2b-mcp-context-diet-s2.md).

## Audit (measured on the base)

Composed instructions, rendered through `compose_session_instructions` by the prompt-budget test
(`PROMPT_BUDGET_DUMP`):

| Profile | Bytes |
|---|---|
| minimal (no GOAT tools) | 983 |
| codex | 5,195 |
| claude-code-mode | 5,477 |
| antigravity | 5,409 |
| bot | 5,041 |
| listed tools (goat_describe 851, goat_call 651, goat_screen_run 1,733, goat_run 1,733) | 8,310 (pretty JSON dump) |
| prompt-budget ratchet | 15,403 / max 15,403 |

- No duplicated block is left in any profile: development discipline, orchestration, pull requests, the
  skill cores, `<runtime_info>` and `<goat_memory>` each appear once. The Antigravity profile differs from Codex
  only by its native `schedule` rule. `first_message_preamble` is always `None` from the host, so Claude's
  append + preamble join and the ACP preamble path do not double the text.
- Codex's 4,000 B per-entry truncation: `goat2-engine-codex` `context.rs` splits at `## ` sections, then
  paragraphs, lines and characters, so no entry exceeds the limit, `<goat_memory>` included.
- Single `goat_describe` entries, with and without `includeOutputSchema`, are already pinned under 7,500 B
  (`tier1_describe_full_fits_under_antigravity_8kib_cap_for_all_entries`).

## Gap fixed

`goat_describe {paths:[...]}` (up to 10 paths) had no fit to the caller's tool-result cap. On Antigravity
(8,192 B) `{"paths":["project.update","project.create","thread.read"],"detail":"full","includeOutputSchema":true}`
answered 14,648 B, which the outbound cap replaced by a 1 KB preview with the hint "re-read with a smaller
limit/maxBytes", which `paths` cannot follow: the agent lost every entry.

`goat2-host-mcp` `describe::fit_described_paths_to_cap` (wired in `server_handler.rs` before the screen topic
refusal) keeps the entries that fit, whole and in request order, and lists the rest under `deferred` with a
`next` hint to describe them in another call. An answer that fits, a non-`paths` answer, or one where no single
entry fits is returned unchanged. `deferred` is a new key, so existing readers are unaffected. The same request
now answers 7,146 B: `project.update` whole, `project.create` and `thread.read` deferred. Default-cap engines
(32 KiB) still get all three entries.

`crates/goat2-host-core/src` is untouched; the resident prompt bytes are unchanged (ratchet 15,403).

## Follow-ups (not in this slice)

- ACP appends "With tool search (Grok), `search_tool` finds ..." (about 75 B) to every ACP flavor, Antigravity
  included, which has no `search_tool`; making it per flavor needs a flavor capability flag across agents.
- Codex receives GOAT's instructions as `turn/start.additionalContext` on every turn (GOAT 1 parity; the P0-01.8
  memory send gate relies on it). Whether Codex keeps each copy in its history needs a measured Codex run.

## Review

- Terra gpt-6.1-terra xhigh, one round (plan audit and code review together, on `03e7beff78`): APPROVE, no P0/P1.
  Confirmed the size measure equals the outbound check (token redaction only shrinks, `surface.describe` is not
  framed), the screen topic refusal is intact, and `goat_run` cells are unaffected (only the cell's final output is
  capped). GOAT 1 (`apps/server/src/mcp/toolkits/agentSurface/describe.ts:284-301`) returned every entry with no
  describe-level fit.
- P2, fix forward: `missing` echoes each unknown path unbounded, so a very long unknown path can still fill the cap
  and fall back to the truncation envelope (an older limit, unchanged here).

## Verification

Red first: the unit test failed on the stub with the truncated preview (`originalBytes` 14,648); the server test
`paths_describe_over_the_caller_cap_defers_whole_entries` failed with the `server_handler.rs` wiring removed.
`outbound_caps_lift_grok_fx_acp_preserve_write_receipts_handoffs_and_read_cursors_over_http` pinned the old
truncation envelope for the same batch on Antigravity; it now asserts the 8 KiB cap through the fitted answer
(under 8,192 B, paths deferred, hint naming the cap) and still asserts grok, fx and acpRegistry get the whole
answer under 32 KiB.

- `cargo test -p goat2-host-mcp --lib`: 216 passed. `cargo test -p goat2-host-core --lib prompt_budget`: 3 passed.
- `cargo clippy -p goat2-host-mcp --tests --no-deps -- -D warnings`, `cargo fmt --all --check`,
  `pnpm check:ratchets` (prompt-budget 15,403 / 15,403), `node scripts/check-discipline.ts origin/goat2 HEAD` (0),
  `python3 scripts/v1-lift.py --check`, `python3 scripts/check-layers.py --manifests`: pass.
- NOT RUN: `cargo test -p goat2-host --test mcp_schedule` and `-p goat2-host-core --test remote_mcp_keyed_write`
  (their batched describes use summary detail on default-cap callers, far under 32 KiB, so the fit never applies);
  a live Antigravity session against a running host.
