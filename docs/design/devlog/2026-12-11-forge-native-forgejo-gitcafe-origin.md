# Forge-to-Rust Track B Step 5: native Forgejo/Gitea, GitCafe and Cursor Origin (2026-12-11)

Branch `goat/c9928cac` from `origin/goat2` @ `b38b62cf7e`. Class C3 (new native backends behind the
`GOAT2_FORGE_NATIVE` seam of #5131; default behavior unchanged, helper stays the default).

## Goal

Answer every helper RPC the Forgejo/Gitea, GitCafe and Cursor Origin drivers serve from Rust when
`GOAT2_FORGE_NATIVE` names `forgejo`, `gitcafe`, `cursor-origin` (the seam's slug) or `all`.

## Research

- Helper drivers: `apps/forge-helper/src/drivers/{forgejo,gitcafe,cursor-origin,gitea-branch}.ts` wrap
  the pinned v1 providers (`packages/v1/source-control-{forgejo,gitcafe,cursor-origin}/src/server/`)
  plus shared glue (`drivers/pr-reads.ts`, `drivers/provider-writes.ts`, `drivers/mapping.ts`,
  `list-cursor.ts`, `diff-frame.ts`, `checkout-info.ts`, `pr-writes.ts`, `server.ts`).
- In the admitted path all three are plain HTTP: Forgejo `{origin}/api/v1` with `Authorization: token`
  (`ForgejoCli.ts` `api`/`requestFj`), GitCafe `https://{git.cafe|staging.git.cafe}/api`
  (`GitCafeApi.ts`), Cursor Origin `https://api.cursor.com/v1/origin` with a bearer token
  (`OriginCli.ts` `api`). The only process is Origin's `origin --version` status probe.
- Methods the helper serves for these kinds (`registry.ts`, `server.ts`): `pr.get`, `pr.detail`,
  `forge.providers` (and the Forgejo token account check built on it), `pr.checkout_info`,
  `pr.timeline`, `pr.diff`, `pr.diff_file_contents`, `pr.list` (Forgejo only, with the
  `head:<branch>` discovery) and the provider-independent writes of `runProviderWrite`. Everything
  else (`pr.activity`, `pr.search`, `repository.parent`, `issue.*`, check logs, workflow runs,
  deployments, viewed files, `quota.spend`, assignees, milestones, base candidates, watch
  fingerprints, file viewed) is `unavailable` for these kinds in the helper and stays so.

## Plan

- `native/providers/v1_bridge.rs` (+ `v1_bridge/`): the `V1Provider` trait (Rust form of the v1
  `PullRequestProviderApi` members used here, answering the same JSON), `Call` (fence checked before
  every upstream request, credential-scoped), `ClientPool`, and the helper glue ported once:
  mapping, list cursor, reads, writes, diff framing, answer validation.
- `native/providers/{forgejo,gitcafe,cursor_origin}/`: one port per v1 provider.
- Parity: a TS recorder runs the real helper drivers against canned upstream answers (stubbed
  `fetch`) and writes contract fixtures (`tests/fixtures/forge-contract/<provider>/`); Rust replay
  tests run the native backends on the same exchanges and require the same answer.

## Known divergences forced by the shared seam (documented, not hidden)

- `ForgeHttpClient` never follows redirects (#5131 rule 1). The helper re-sent Forgejo API requests
  across same-origin renamed-repository redirects; natively such a request fails as `transport`.
- A credential-scoped `forge.providers` read is routed by the credential's provider, so the native
  backend answers its own provider's status only; the helper listed every kind.


## Built

- `native/providers/v1_bridge.rs` + `v1_bridge/`: the `V1Provider` trait and `V1Backend`, the helper's
  dispatch for these kinds: admission (`helper/scoped.rs`, `helper_pr_reads.rs`), reads and their frame
  bounds (`pr-reads.ts`, `diff-frame.ts`, `review-hunks.ts`, `server.ts`), list page checks and trim,
  writes (`provider-writes.ts` `runProviderWrite`, `pr-writes.ts` `parseWriteRequest` / `isWriteResult`),
  the merge hold (`markdown-text-lines.ts`, a hand-written GFM subset: no Markdown crate in the workspace),
  the Forgejo token account check (`helper/backend.rs` `forgejo_token_account`) and the 30 s call deadline.
- `native/providers/{forgejo,gitcafe,cursor_origin}/`: ports of the v1 providers and their admitted HTTP
  paths; `build()` in each provider file wires the backend with the v1 body limit (Forgejo 8 MiB,
  Cursor Origin 8,000,000 bytes, GitCafe 32 MiB where v1 had none).
- Registration: one line (`mod v1_bridge;`) in `native/providers.rs`.
- Fixtures: `apps/forge-helper/test/native-contract.test.ts` drives the production helper with a stubbed
  `fetch` and frozen clock and records 114 fixtures in `tests/fixtures/forge-contract/{forgejo,gitcafe,cursor-origin}/`
  (`GOAT2_RECORD_FORGE_FIXTURES=1` rewrites them; otherwise the suite checks they still match the helper).
  `v1_bridge/contract.rs` replays every one against the native backends.

## Parity coverage (helper RPC -> native, recorded fixtures replayed)

| Helper RPC | Forgejo | GitCafe | Cursor Origin | Fixtures (F/G/C) |
|---|---|---|---|---|
| `pr.get` (incl. 401/404/429/5xx/malformed) | native | native | native | 7/7/7 |
| `pr.detail` | native | native | native | 1/1/1 |
| `forge.providers` | own entry | own entry | own entry (`origin --version` probe) | 1/1/1 |
| Forgejo token account (`GiteaAccountReader`) | native | n/a | n/a | unit test |
| `pr.checkout_info` | native (`refs/pull/N/head`) | `checkout_unsupported` as helper | `checkout_unsupported` as helper | 1/1/1 |
| `pr.timeline` | native | native | native | 1/1/2 |
| `pr.diff` (incl. commit-scoped, frame resume) | native | native | native | 2/2/2 |
| `pr.diff_file_contents` | native | native | native | 1/1/1 |
| `pr.list` (all, authored, cursor, `head:` discovery + fallback) | native | unavailable as helper | unavailable as helper | 5/-/- |
| `pr.capabilities`, `pr.routing_identity`, `pr.merge_hold` | native | native | native | 1+1+1 each |
| `pr.run_action` (merge, close, reopen, ready, draft, update-branch, restack where v1 has them) | native | native | native | 4/6/5 |
| `pr.update`, `pr.comment`, `pr.update_comment` (incl. out-of-PR id -> `write_precondition`) | native | native | native | 5/4/5 |
| `pr.submit_review`, `pr.reply_thread`, `pr.set_thread_resolution`, `pr.set_reaction` | native | native | native | 4/5/4 |
| `pr.reviewer_candidates`, `pr.request_reviewers`, `pr.label_candidates`, `pr.set_labels` | native | native | native | 4/4/4 |
| `pr.set_file_viewed`, `pr.base_candidates`, assignees, milestones, `pr.watch_fingerprints`, `issue.*` | unavailable as helper | same | same | 1/1/1 |
| `pr.activity`, `pr.search`, `repository.parent`, check logs, workflow runs, deployments, viewed files, `quota.spend` | unavailable as helper | same | same | - |

## Known divergences (documented, tested)

- Redirects: `ForgeHttpClient` never follows them (#5131 rule 1); the helper re-sent same-origin API
  redirects (renamed repositories). Each provider has a `redirect-*` fixture where native fails `transport`.
- `forge.providers` scoped to one of these credentials answers that provider's status only; the helper
  listed every registry kind. Replay compares the provider's own entry.
- Reads are not retried: client pools run with `read_retries = 0` so the dispatch fence is checked
  before every request sent (the helper never retried reads either).
- Native diff resume cursors are digested over serde's sorted JSON keys; they are produced and read by the
  same backend in one host process, never across helper and native.
- The merge-hold scan is a CommonMark/GFM subset; 41 recorded `markdownTextLines` cases match, gaps are
  listed in `v1_bridge/hold.rs`.

## Verification (head before PR)

- `cargo fmt --all --check`: exit 0.
- `cargo clippy -p goat2-host-forge --all-targets -- -D warnings`: exit 0.
- `cargo test -p goat2-host-forge`: 741 passed, 0 failed, 1 ignored (the existing restat bench). The three
  `*_answers_every_recorded_helper_rpc_alike` tests replay Forgejo 40, GitCafe 37, Cursor Origin 37 fixtures.
- Red check: removing `read_retries: 0` makes `every_request_passes_the_fence_and_reads_are_not_retried` fail.
- `node --test test/native-contract.test.ts` (forge-helper): 115 passed, 0 failed.
- `pnpm --filter @goat2/forge-helper typecheck`, `pnpm check:ratchets`, `pnpm check:parity`: exit 0;
  `scripts/check-discipline.ts <merge-base>`: 0 findings.
- `cargo check -p goat2-host -p goat2-host-core --all-targets`: exit 0 at `febff367fb` (base `b38b62cf7e`).
  NOT RUN green on the merged head: `origin/goat2` @ `8571a6b620` (#5143) does not compile
  `goat2-engine-sdk` (`muse/probe.rs` struct literals); this branch has no diff in that crate.

## Review (Codex gpt-6.1-terra, high)

Round 1: FAIL. P1 fence skipped by client read retries: fixed (`read_retries = 0`, red-checked test).
P1 write deadline answers `Timeout`: kept, it is what `HelperBackend::dispatch_pr_write` answers at its
deadline (`helper/scoped.rs`). P1 Forgejo merge fallback (failed merge + PR now merged = success when branch
deletion is on): kept, it is the pinned v1 behavior (`ForgejoPullRequestProvider.ts:557-566`).
P2 scoped `forge.providers` lists one kind: documented above, fix forward at the router.

