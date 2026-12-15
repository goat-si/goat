# Public Docs Lineage Cleanup (`goat2`)

## Goal

Update public documentation on `goat2` so Ping / T3 Code and per-module provenance are credited accurately and prominently with accurate successor and derived-module wording, while preserving all legal notices, licenses, credits, historical logs, unrelated feature references/tests, and provenance records.

## Baseline & Audit Evidence

- **Baseline:** `origin/goat2` at `2364be2f63c` (2026-12-15).
- **Observed now:**
  - Repo-wide tracked text scan across `README.md`, public docs, packaging/manifest metadata, SVGs, and `apps/web` / `apps/mobile` i18n catalogs found `README.md:224` as the sole public-doc lineage entry requiring rewrite; no localized `README.<lang>.md` files exist on `goat2`.
  - Legal notices (`NOTICE`, `LICENSE`, `LICENSES/`), `CREDITS.md`, `docs/PROVENANCE.md`, historical logs, unrelated repository/thread features and tests, and `apps/mobile/` were left untouched.

## Decisions

1. Rewrite [`README.md:224`](../../../README.md#L224) under `## Lineage & License` using plain sentences (no semicolon) to describe GOAT 2 as the Rust-hosted successor to GOAT 1, credit MIT-licensed code derived from [T3 Code](https://github.com/pingdotgg/t3code) by Ping and GOAT 1, and point to `docs/PROVENANCE.md` in alignment with `NOTICE:7-12`.
2. Keep the change strictly docs-only (`README.md` and this devlog).

## Active Branches/SHAs

| Branch | Scope | Baseline / Commits |
|---|---|---|
| `goat2_identity1215` | `README.md` lineage wording + devlog | Base `origin/goat2` `2364be2f63c`; commit 1 `6d89065295a` (2026-12-15) |

## Verification Proofs

- Observed now on committed `HEAD`:
  - Repo-wide tracked text scan confirming zero legacy tagline or legacy positioning matches across all tracked text files: PASS.
  - README relative link, anchor, and lineage check (88 relative paths, 3 anchors, `broken=0`): PASS.
  - `git diff --check origin/goat2..HEAD`: PASS.
  - `python3 scripts/check-layers.py --manifests`: PASS.
  - `node --test scripts/check-discipline.test.ts`: PASS.
  - `node scripts/check-discipline.ts origin/goat2 HEAD`: PASS.
  - `node scripts/check-surface-parity.ts --base origin/goat2 --head HEAD`: PASS.
- `NOT RUN:` Rust workspace tests (`cargo test`), TypeScript typecheck/unit suites (`pnpm typecheck`, `pnpm --filter @goat2/web test`), mobile simulator/emulator runs, and Pen Go tests — docs-only PR matching `docs_only_re` in `.github/workflows/ci.yml`.
