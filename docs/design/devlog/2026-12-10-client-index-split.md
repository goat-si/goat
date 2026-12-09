# @goat2/client index split

## Goal
`packages/goat2-client/src/index.ts` sat at 999 of the 1000-line file budget, so no further domain could move into `@goat2/client` without breaking `file-lines-over-1000`. Done means the index is short, each domain lists its exports in its own file, and the package's public export surface is unchanged.

## Baseline & Audit Evidence
- Baseline `origin/goat2` d38dcb97ab (2026-12-10): `index.ts` 999 lines, 85 export statements (79 named `export {...} from`, 6 `export *`).
- Observed: no script or package parses `index.ts` directly; `scripts/lib/ratchet-client-core.ts` walks every tracked file under the package, so new files are covered.
- Observed: top-level statements of non-test modules in `packages/goat2-client/src` are declarations only (no registrations or other side effects), so the changed module load order has no runtime effect.

## Decisions
- The 79 named statements move verbatim into nine sub-barrels under `packages/goat2-client/src/exports/` (cards, commands, computerUse, connection, fleet, memory, settings, subagents, threads), with only the relative path rewritten. `index.ts` keeps the six existing `export *` lines and star-exports the sub-barrels (20 lines).
- No permanent snapshot test of the 1064 names: it would change with every new export. Two `export *` sources binding one name to different declarations already fail `tsc` with TS2308, so a collision cannot silently drop a name; the one-off before/after comparison below is the evidence.
- A-Gate and C-Gate: codex gpt-6.1-terra at xhigh.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_client-index-split | Part 3 client core hygiene | index split | see PR (2026-12-10) |

## Verification Proofs
- TypeScript checker `getExportsOfModule(index.ts)` rows (name, value or type, resolved declaration file and name): 1064 rows, identical before and after, 0 diagnostics.
- Runtime `Object.keys(await import("./src/index.ts"))`: 601 keys, equal to the value rows.
- `pnpm --filter @goat2/client test`: 85 files, 705 tests passed.
- `pnpm -r typecheck`: exit 0. `pnpm check:ratchets`: pass, `goat2-client-impure-imports` 0/0, no change to `scripts/ratchets.json`.
- `python3 scripts/v1-lift.py --check`: 0 problems. `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.
- NOT RUN: full CI suite (manual batch only), web/desktop/mobile runtime (no consumer code changed).

## Open Gaps
None for this slice. The `settings` sub-barrel also holds the pull-request, usage and remote-feed modules; split it further if it nears 300 lines.
