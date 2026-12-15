# Public Docs Identity & Lineage Cleanup (`goat2`)

## Goal

Remove `"GOAT: one control surface for Claude Code, Codex, Cursor and more, across your machines. Fork of T3 Code."` and equivalent fork positionings from `goat-si/goat` (`goat2` branch) public documentation and product descriptions while retaining prominent, accurate attribution to Ping / T3 Code and `docs/PROVENANCE.md`, and preserving all legal notices, credits, licenses, historical logs, unrelated fork feature references/tests, and provenance records.

## Baseline & Audit Evidence

- **Baseline:** `origin/goat2` at `2364be2f63c` (2026-12-15).
- **Reported:** GitHub repository About description was updated externally prior to this lane; this lane owns tracked public docs and product descriptions on `goat2` (no other repositories, historical branches, or `apps/mobile/` changes).
- **Observed now — repo-wide tracked file scan on `2364be2f63c`:**
  - Exact tagline (`GOAT: one control surface for Claude Code, Codex, Cursor and more, across your machines. Fork of T3 Code.` / `one control surface` / `Claude Code, Codex, Cursor`): **0 matches** across all tracked text files (single-line and multi-line regex scans).
  - Localized READMEs & i18n product descriptions: `README.md` is the only repository-root README (no `README.<lang>.md` files tracked on `goat2`). All `apps/web/src/i18n/translations/*` and `apps/mobile/src/i18n/translations/*` catalogs returned **0 matches** for fork positioning or T3/Ping tagline copy.
  - Packaging / app metadata (`package.json`, `Cargo.toml`, `apps/desktop/package.json`, `apps/web/index.html`, `apps/chrome-extension/manifest.json`, `scripts/release/package-platform-release.ts`, `assets/readme/*.svg`, `docs/user-guides/*.md`, `CONTRIBUTING.md`, `MAINTAINERS.md`, `DESIGN.md`, `docs/RELEASE.md`): **0 matches** framing GOAT or GOAT 1 as a fork of T3 Code.
  - **Public doc match requiring rewrite:**
    - [`README.md:224`](../../../README.md#L224) framed GOAT 1 as `"which began as a fork of [T3 Code](https://github.com/pingdotgg/t3code) by Ping."`.
  - **Preserved untouched (per policy):**
    - Legal notices, credits, and licenses: `NOTICE` (lines 7–12 accurately cite MIT-licensed code derived from T3 Code without fork positioning; line 52 cites `goat-cu` / Cua), `LICENSE`, `LICENSES/T3-Code-MIT.txt`, `CREDITS.md`, `third-party-licenses.config.json`, package `LICENSE` files, and per-file `Copyright (c) 2026 T3 Tools Inc.` headers.
    - Provenance and historical/internal engineering logs: `docs/PROVENANCE.md`, `docs/design/devlog/*` (prior entries), `docs/lanes/*`, `docs/prd/*`, `docs/backlog/*`, `docs/design/forge-*.md`.
    - Unrelated fork features & tests: thread/response fork UX and RPCs (`thread.fork`, `"Fork from this response"`), Git repository fork PR handling (`forge.forkParent`, `git_actions.rs`), and test fixtures (`packages/client-runtime/src/state/projectGrouping.test.ts`).
    - Mobile docs/code (explicitly out of scope): `apps/mobile/deps/README.md`, `apps/mobile/modules/goat-source-text/UPSTREAM.md`, `apps/mobile/modules/goat-terminal/*`.
  - **Non-doc matches audited (not fork positioning; left untouched in this docs-only PR):**
    - Runtime compatibility, protocol originators, and env/scheme scrubbers (`T3CODE_*` env scrubbing and legacy fallback, `t3code://` URL scheme compatibility, `CODEX_CLIENT_NAME = "T3 Code"` in `crates/goat2-engine-codex/src/protocol/client.rs:57`, `CLAUDE_CODE_ENTRYPOINT = "t3-code"` in `crates/goat2-engine-claude/src/launch/build.rs:294`, `fatalStartupDialog.ts` brand scrubber, `crates/goat2-parity/scenarios/*/transcripts/codex.ndjson`).
    - Legacy non-doc T3 identifiers/text noted for future non-doc review if desired (none are fork positionings): `packages/shared/src/usageLimits.ts:48-49` (`CHATGPT_WORKSPACE_ADMIN_REQUEST`, OpenAI partner wording), `packages/contracts/src/relay.ts:1057` (`OpenApi.Title, "T3 Code Relay API"`), `crates/goat2-host-forge/src/forge/pr_checkout.rs:583` (`t3code/pr-{number}/{suffix}` branch prefix).

## Decisions

1. **Rewrite `README.md:224` in place under `## Lineage & License`:** Remove the `"which began as a fork of ..."` clause while prominently retaining `[T3 Code](https://github.com/pingdotgg/t3code) by Ping`, GOAT 1 (`dev` branch), and `[docs/PROVENANCE.md](./docs/PROVENANCE.md)`, aligned with `NOTICE:7-12`.
2. **Keep PR strictly docs-only:** Only `README.md` and this devlog are changed, matching `.github/workflows/ci.yml` `docs_only_re` with no code or mobile impact and no opt-in CI labels required.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_identity1215` | identity cleanup lane | `README.md` lineage wording + devlog | Base `2364be2f63c` (2026-12-15) |

## Verification Proofs

- Observed now on working tree (and re-run on committed `HEAD` before push):
  - README link, anchor, and lineage check (88 relative paths, 3 anchors, `fork` absent in `README.md`, `T3 Code`, `Ping`, `docs/PROVENANCE.md`, `NOTICE` present): PASS (`broken=0`).
  - `git diff --check`: PASS (0 whitespace/conflict issues).
  - `python3 scripts/check-layers.py --manifests`: PASS.
  - `node scripts/check-discipline.ts origin/goat2 HEAD`: PASS.
- `NOT RUN:` Rust workspace builds/tests (`cargo test`), TypeScript typecheck/unit suites (`pnpm typecheck`, `pnpm --filter @goat2/web test`), mobile simulator/emulator runs, and Pen Go tests — docs-only change touching only `README.md` and this devlog (`docs_only_re` in `.github/workflows/ci.yml`).

## Open Gaps

- None for `goat-si/goat` `goat2` public docs. Non-doc legacy T3 strings listed in Baseline & Audit Evidence above are intentionally out of scope for this docs-only cleanup.
