# GitHub pull request assignees

## Goal
Show and edit assignees in the pull request Summary through the pinned GitHub credential.

## Baseline & Audit Evidence
Observed: based on `origin/goat2` at `735bd9ef7a50c75b92224d0a968b5ee4078f91ea` on 2026-12-07. The existing reviewer and label operations provide the admission and UI patterns.
Observed: a search of `origin/dev` GitHub source-control implementation and pull-request components found no assignee or milestone implementation; the existing v1 reviewer and label picker paths are the closest patterns.

## Decisions
Candidate reads are separate from writes. Writes require explicit assignee capability and viewer triage permission, and carry the existing unknown-outcome behavior.

## Active Branches/SHAs
| Branch | Scope | Tip |
|---|---|---|
| `goat2_forge_gh12_assignees` | Assignees | In progress |

## Verification Proofs
Observed: `CARGO_BUILD_JOBS=6 cargo test -p goat2-host-forge assignee_operations_require_bounded_inputs_and_triage` failed before implementation because `pr.assignee_candidates` was unknown (1 failed).
Reported by the contract implementation agent: `cargo test -p goat2-contracts --test pr_write_frames` failed before implementation because the RPC and response were missing; after implementation the generated, frame and forge PR contract tests passed (17 tests).
Observed before the compatibility adjustment: `CARGO_BUILD_JOBS=6 cargo test -p goat2-host-forge` passed 322 tests; `CARGO_BUILD_JOBS=6 cargo clippy -p goat2-host-forge --all-targets -- -D warnings` passed. `pnpm -r typecheck`, `pnpm check:ratchets`, `cargo fmt --check`, and `pnpm exec vitest run --project browser src/v1/seam/goat2/forge/PrPeople.browser.test.tsx` passed; the browser suite ran 16 tests. The demo Playwright screenshot spec passed once.
Observed: in `apps/forge-helper`, `node --import ./test/support/v1Hooks.ts --test test/v1/github.test.ts test/v1/github-assignees.test.ts` passed 43 tests and `node --test test/pr-writes.test.ts test/provider-writes.test.ts` passed 16 tests. These cover the pinned transport, bounded search, permission denial, revalidation, and non-replayed mutations.
Observed: the initial full `cargo test -p goat2-contracts` run failed its round-trip inventory because the new contract roots and frame fixtures were missing; these are being added. A review found that optional assignee queries could prevent unrelated PR reads and writes, and the helper is being corrected to keep those failures scoped.
Observed: after the compatibility adjustment, `CARGO_BUILD_JOBS=6 cargo test -p goat2-host-forge` passed 324 tests; `CARGO_BUILD_JOBS=6 cargo test -p goat2-contracts` passed. Clippy passed with `--all-targets -- -D warnings` for `goat2-host-forge`, `goat2-contracts`, `goat2-host-ports`, `goat2-host-core`, `goat2-host-peer`, `goat2-host-ws`, and `goat2-host`.
Observed: after the compatibility adjustment, `CARGO_BUILD_JOBS=6 cargo test -p goat2-host --test forge_wiring` passed 63 tests. After the review fixes, the two GitHub helper test files passed 50 tests, including a stalled optional-query regression and stable-ID revalidation. `pnpm -r typecheck` and `cargo fmt --check` passed.

NOT RUN: A host-level timeout integration test for the optional GitHub query; the helper transport test proves the bounded child request and cancellation behavior.

## Open Gaps
The REST mutation accepts logins, so a narrow rename/reassignment race remains after stable-ID validation and before GitHub applies the write. GitHub App credentials with unknown viewer permission fail closed. Follow-on milestone work remains.

## 2026-12-07 upstream merge

Merge `origin/goat2` at `999b1986ac63c8ab3b6ae7eeade42b67607bc2db` into the assignees branch. Preserve the domain-split locale catalogs and append the assignee frame variants after existing variants. Checks are pending on the resolved merge.

The post-merge checks are recorded below.

The subsequent upstream merges incorporated `af85078bac697abe63b49bce58d3f7294c58cf86` (viewed files) and `1fcdc7f21af816d14bbcbc893db5d81afaa5133f` (origin attachments). The assignee frames remain the final two `ClientFrame` variants.

Observed on the resolved integration tree: `CARGO_BUILD_JOBS=4 cargo test -p goat2-contracts` passed, including 43 round-trip tests; `CARGO_BUILD_JOBS=4 cargo clippy -p goat2-host-forge -p goat2-contracts --all-targets -- -D warnings` passed after correcting an upstream closing-issues test's envelope access. The focused closing-issues host test passed. `pnpm -r typecheck`, `pnpm check:ratchets`, `cargo fmt --check`, `python3 scripts/v1-lift.py --check`, 58 focused GitHub helper tests, 17 helper write tests, and 16 people browser tests passed. A demo screenshot was captured as `gh12-assignees.png`; Vite logged dependency prebundle and ResizeObserver warnings.

Further upstream integration included `5dc973fa37b5d9824d8f3218f6080455317a73f1` and `619cc976fd73f9d8a2751a81421e89ab5c8e0e60`. The added merge-state test reads through the detail envelope; six host public-conversion tests passed before the final upstream merge. Final combined checks follow.

Observed on the integration tree based on `619cc976fd73f9d8a2751a81421e89ab5c8e0e60`: the full contracts suite passed, including 43 round-trip tests; two-crate Clippy with warnings denied, workspace typecheck, 60 GitHub helper tests, 17 write-protocol tests, 16 browser tests and `python3 scripts/v1-lift.py --check` passed. The screenshot was refreshed after the merge-state integration. Upstream had raised its production Rust file count to 251 against a 250 ceiling; the existing checkout branch-name normalization was moved unchanged into `pr_checkout_branch_name.rs`, bringing `pnpm check:ratchets` to 250/250. The extraction lane reported 34 checkout tests passing.

The final merge-state assertion was formatted and rechecked: `cargo fmt --check` and two-crate Clippy with warnings denied both passed.

## Subsequent forge integration

Merged `origin/goat2` at `b27d10f4190f65cd68942966a691aba0928bd820`, retaining workflow-run and viewed-file support alongside assignees. The assignee frames remain at the end of the client enum. The fetched upstream had no `deleteComment` helper operation to preserve. Post-merge verification is in progress.

The `b27d10f4190f65cd68942966a691aba0928bd820` merge retained workflow runs and viewed-file behavior alongside assignees. Its helper had no `deleteComment` operation. To keep the existing TypeScript file-size ratchet after integration, the assignee integration tests and shared harness were split from `github.test.ts` without removing test cases.

## Rebase for PR

Integrated `origin/goat2` at `69b758f1c23f52710b575054d3fd01e4dbb3bbd5`, preserving Actions-run cancellation and existing forge operations. The owner requested a clean branch based directly on that commit.

## Open PR integration

Merged `origin/goat2` at `9dcf43445848201ef7d66aaeab68b451f123865a` into the open assignee PR branch, retaining upstream delete-comment and maintainer-edit support along with assignee behavior. Post-merge verification is in progress.

Observed after merging `9dcf43445848201ef7d66aaeab68b451f123865a`: `cargo check -p goat2-host --tests`, two-crate Clippy with warnings denied, contracts round-trip (43 tests), `cargo fmt --check`, `pnpm -r typecheck`, `pnpm check:ratchets`, 65 focused GitHub helper tests, 19 write tests and 16 browser tests passed. The upstream merge preserved `deleteComment`, `maintainerCanModify` and assignees together.

## Dismiss-review integration

Merged upstream `80fddd10c978145a4c195483fa505d32c2a922fd` into the open PR branch, retaining assignees alongside review dismissal. Verification follows the subsequent upstream integration.

Merged the subsequent summary-label tip `10ac3e1364c8f23533e8456080c2f8681c98bd1a`. Corrected the combined mesh capability array count and exposed the shared test fixture used by the incoming label test. Observed: focused helper tests (66 and 21), browser tests (16), `pnpm -r --workspace-concurrency=1 typecheck`, `pnpm check:ratchets`, `cargo fmt --check`, `python3 scripts/v1-lift.py --check`, `cargo check -p goat2-host --tests`, two-crate Clippy with warnings denied, and contract PR/round-trip tests (9 and 43) passed on the resolved tree.

Observed on staged tree `61cbdb403d9012f2b6e21b778307ea069586fdf0`: 66 focused GitHub helper tests, 21 write/review tests, 16 browser tests, `pnpm -r --workspace-concurrency=1 typecheck`, ratchets, formatting, v1-lift, `cargo check -p goat2-host --tests`, two-crate Clippy with warnings denied, and contract PR/generated/round-trip tests (9/6/43) passed. The only subsequent tree change was this verification note.
