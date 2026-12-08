# Blank command-action paths made thread items undecodable

Base: `origin/goat2` @ `e4045062b2`. Class C2 (engine producer plus web projection, no contract change).

## Problem

A live Codex thread running `rg -n 'mark_unverified\(' -r '' ../` showed "N items in this thread could not be
shown." Codex sent `commandActions` such as `{"type":"search","query":"mark_unverified\\(","path":""}`. The Codex
engine (`crates/goat2-engine-codex/src/items.rs` `command_actions`) kept `path: ""` and `query: ""` for
`listFiles` and `search`, while v1's contract (`OrchestrationV2CommandAction`) wants non-blank strings. The web
projection passed the stored actions through as is, so the whole item failed to decode.

## Fix

- Engine: a blank path or query is omitted (`None`). Lengths were already bounded at 200 characters by
  `summary_line`; a read without a path still makes the whole list empty (v1 behavior).
- Web (`apps/web/src/v1/seam/goat2/timeline/projectThread.ts` `commandActionsForV1`): stored actions are trimmed,
  blank fields omitted, a read without a path dropped, lengths cut to 4096 (path) / 1024 (query) and the list to 16, so
  existing logs and older peers decode.
- Mobile and the shared client runtime were already safe: `packages/v1/client-runtime/src/goat2/threadProjectionItems.ts`
  `sanitizeCmdActions` applies the same rules; the web normalizer mirrors it.
- Only the Codex engine builds command actions; the Claude and ACP engines send none.

## Verification

- Red first: `cargo test -p goat2-engine-codex --test items command_actions` failed (`"path": ""` kept) before the
  engine fix; `projectThread.commandActions.test.ts` failed with `Expected a non-blank string at
  ["item"]["commandActions"][0]["path"]` before the web fix. Both pass after.
- `cargo test -p goat2-engine-codex --lib` (77 passed), `--test items` (29 passed), clippy `-D warnings`,
  `cargo fmt --all --check`, `pnpm --filter @goat2/web typecheck`, web timeline vitest (52 files, 356 tests),
  `pnpm check:ratchets`, `node scripts/check-discipline.ts`, `python3 scripts/check-layers.py --manifests`: all pass.
