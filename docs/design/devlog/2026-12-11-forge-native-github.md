# Forge-to-Rust Track B Step 2: native GitHub provider (2026-12-11)

Branch `goat2_forge-github-native` from `origin/goat2` @ `e47d2d89f24` (last merged with `origin/goat2` @
`e32e3966b1`, which includes the native GitLab #5161 and Forgejo/Cursor Origin #5164 providers). Class C4: provider protocol, credentials and
a credentialed git child. Default behaviour is unchanged: the forge helper serves GitHub unless
`GOAT2_FORGE_NATIVE` selects `github` or `all`.

## Goal

Serve every GitHub forge RPC the helper's GitHub driver served (`apps/forge-helper/src/drivers/github*.ts` over
`packages/v1/source-control-github`) from native Rust in
`crates/goat2-host-forge/src/forge/native/providers/github/`, with the same upstream requests, the same answers
and the same host-side errors, proved against recordings of the real helper.

## Shape

- `github.rs` registers the backend (`build` returns it); `providers.rs` and `router.rs` are untouched.
- Foundation (lead): `api.rs` (API origins for github.com, `*.ghe.com`, GitHub Enterprise Server
  `/api/v3` + `/api/graphql`; credential pinning; canonical PR URL check), `policy.rs` + `policy_classify.rs`
  (port of v1 `GitHubRequestPolicy`, `GitHubQuota`, `SourceControlRateLimit`: 10% reserve, host and bucket
  pauses with backoff, refusal history, hourly spend), `transport.rs` + `transport_calls.rs` (REST and GraphQL
  over `ForgeHttpClient`, v1 answer classification, fence check before every send, concurrent admission
  `graphql_all` / `admit_together` + `with_ticket`, `interactive`, `log_location`, `storage_get`, call
  receipts), `wire.rs` (the host-side checks `HelperBackend` applies, copied from the private helper modules),
  `backend.rs` (`ScopedForgeBackend` + `NativeForgeBackend`), `identity.rs`, `git_process.rs` (credentialed
  scratch git for the stack cascade), `testkit.rs`.
- Methods: one module per area (`summary`, `core`, `detail`, `activity`, `timeline`, `diff`, `list`,
  `search`, `issues`, `issue_writes`, `review_writes`, `metadata`, `people`, `ci`, `actions`,
  `capabilities`, `status`, `repository`, `viewed`, `quota`, `watch`, `checkout`). `rpc.rs` maps the 47
  helper methods.
- Recorder: `apps/forge-helper/test/github-contract/record.ts` runs the real helper server, registry and GitHub
  driver in-process against scripted GitHub answers (`scenarios/*.ts`) and writes replay fixtures to
  `crates/goat2-host-forge/tests/fixtures/forge-contract/github/`; `--check` re-records and fails on drift.

## Decisions

- Parity source of truth is the recording, not reading the TS: e.g. the helper server turns every
  non-precondition failure of a mutating write into `result_unknown` (host `Transport`), so pinned merge
  refusals and rerun HTTP failures answer `Transport`.
- `ForgeHttpClient`'s `QuotaGuard` is not used: it fails closed on answers without quota headers (GitHub
  Enterprise Server with rate limiting off) and refuses concurrent first requests; the helper did neither. The
  ported v1 policy runs instead. Requests are never retried (`read_retries: 0`), like the helper.
- Requests the helper started together are admitted together and then sent one after another in the recorded
  order, so a rate limit on one never holds its siblings and the strict replay stays deterministic.
- A mutating write cut by the 120 s whole-call deadline answers `Transport`, or `PartialRerunUnknown` with the
  re-runs GitHub already accepted, never `Timeout`.
- No edit outside the provider folder. `pr.check_log` reads GitHub's signed log `Location` through
  `ForgeRequest::manual_redirects` (`native/http.rs`, landed on `goat2` with the other providers; a read gets the
  3xx back with its headers, never followed or cached). This lane first carried an equivalent `redirect_answer`
  opt-in and dropped it when merging `goat2` @ `a7b3653fe4`.
- Deliberate deviations (no new dependency allowed): workflow input parsing is a hand-written fail-closed YAML
  subset plus strict JSON (`ci_yaml.rs`, `ci_json.rs`) instead of the `yaml` package; the description HOLD
  check uses a hand-written GFM prose subset (`capabilities_markdown.rs`) instead of remark. Both refuse where
  unsure; pinned against helper answers in tests. Diff pages keep a 512-byte reserve under the helper's 1 MiB
  frame for the envelope the native path does not have.
- When gh routes HTTP through `http_unix_socket`, the native backend refuses (`Unavailable`) instead of going
  around the socket: `ForgeHttpClient` has no socket transport (reqwest 0.12.28 has one; adding it is a shared
  seam decision).

## Parity coverage

717 helper-recorded fixtures replay against the native backend (every one must match requests, answer and
error). All 47 methods and all 20 `pr.run_action` actions are covered; stack update-branch additionally has a
real-repository cascade test and an on-demand differential against the helper's `cascadeRebaseStack`.

| Area | Methods | Fixtures |
|---|---|---|
| Summary, core, checkout | pr.get, pr.checkout_info | 30 |
| Detail | pr.detail | 19 |
| Activity, timeline, diff | pr.activity, pr.timeline, pr.diff, pr.diff_file_contents | 86 |
| List and search | pr.list, pr.search | 22 |
| Issues | issue.get/comments/search/capabilities/candidates/create/comment/update/state | 73 |
| Review and comment writes | pr.update, pr.comment, pr.update_comment, pr.submit_review, pr.reply_thread, pr.set_thread_resolution, pr.set_reaction, pr.set_file_viewed | 99 |
| Metadata | pr.reviewer_candidates, pr.request_reviewers, pr.label_candidates, pr.set_labels, pr.base_candidates | 50 |
| People | pr.assignee_candidates, pr.set_assignees, pr.milestone_candidates, pr.set_milestone | 36 |
| CI reads | pr.workflow_runs, pr.check_log, pr.deployments | 26 |
| Actions | pr.run_action (20 actions) | 202 |
| Capabilities | pr.capabilities, pr.merge_hold | 36 |
| Misc | forge.providers, repository.parent, pr.viewed_files, quota.spend, pr.watch_fingerprints, pr.routing_identity | 38 |

Not helper RPCs and unchanged: PR create, repo create, `gh auth status` and PR templates already run in the
Rust host (`host/gh_cli.rs`, git template reads).

## Verification (head `53bea40547`, after the round 3 fix)

- `cargo fmt --check -p goat2-host-forge`: pass.
- `cargo clippy -p goat2-host-forge --all-targets -- -D warnings`: pass.
- `cargo test -p goat2-host-forge --lib -- --skip cursor_origin`: 785 passed, 0 failed, 2 ignored (one is the
  helper cascade differential, run separately with `-- --ignored`: pass). The skipped Cursor Origin tests (#5164)
  fail nondeterministically on plain `origin/goat2` @ `e32e3966b1` too (1 to 4 of
  `cursor_origin::activity`, `cursor_origin::detail` and `v1_bridge::contract` per run: strict replay order
  against a `try_join!` of four requests); this lane does not touch them.
- `pnpm check:ratchets`: pass. `scripts/check-discipline.ts`: 0 findings.
- On `66f04a14d9` (the round 3 fix touches only `git_process.rs` and its tests): `cargo check -p goat2-host
  -p goat2-host-core --all-targets`: pass; `pnpm check:parity`: 0 findings; `pnpm --filter
  @goat2/forge-helper typecheck`: pass.
- On `575b77fad0` (no fixture change since): recorder `--check` on every scenario file: no drift.
- Regressions shown red before their fix: rerun-all after a definite refusal, the whole-call deadline on a write,
  workflow YAML flow collections, pr.detail concurrent admission (`detail/assignees-rate.json`), and the three
  round 2 and one round 3 regressions below.
- The process tests (`git_process::tests`, the mid-cascade rotation) passed 50 of 50 runs with
  `RUST_TEST_THREADS=4` and three busy loops on a 15-core lane Mac.

## Review (Codex gpt-6.1-terra, high)

Round 1 @ `bb84cf44ee`: FAIL, one P1 (whole-call deadline dropping a write's unknown outcome and accepted
re-runs) and two P2s (YAML flow collections outside `on`; rerun-all stopping at the first definite refusal). All
three fixed with regression tests.

Round 2 @ `575b77fad0`: FAIL, round 1 fixes confirmed, two new P1s in the stack cascade's credentialed git:

1. Only the branch-access GraphQL read was fenced; later `git fetch` and force-with-lease pushes still started
   under a rotated or invalidated credential. Fix (`github/git_process.rs`): `CredentialedGit` carries the
   call's `DispatchFence` and spawns every child inside `DispatchFence::run`; the cascade answers the fence's
   error (`Invalidated`) instead of `transport`. Red first: `every_git_child_is_fenced_and_an_invalidated_credential_starts_none`
   (the refused step still ran) and `an_invalidated_credential_stops_the_cascade_after_the_push_in_flight` (a
   blocking post-receive hook rotates the credential after layer one's push; before the fix the cascade answered
   `Ok` and pushed layer two).
2. A timeout or dropped RPC killed only the git parent; remote helpers holding the authorization could outlive
   the call. Fix: each child leads its own process group (Windows: `ProcessTree` job), and a timeout, read
   failure or drop kills the whole tree, signalling only while `waitid(WNOWAIT)` shows the unreaped leader still
   pins the group ID. Red first: `dropping_a_running_step_ends_git_and_every_descendant` (a git alias's
   `sleep` descendant survived the cancelled step).

Round 3 @ `66f04a14d9` (final review): FAIL, round 2 fence fix confirmed, one P1: a git that exited on its own
was reaped before its group was ended, so a background descendant that closed stdout (a hook, an alias with
`&`) kept the authorization alive past the step. Fix: after stdout closes, `Running::finish` waits for the
leader's exit without reaping it (`waitid(WNOWAIT)`), kills the group while the exited leader pins the ID, then
reaps it (Windows closes the job). Red first: `a_step_that_exits_on_its_own_ends_its_background_descendants`.
Fix check @ `53bea40547` (same reviewer): PASS, no P0/P1; the Windows job path was reviewed statically only.

## Open

- Shared seam questions for the coordinator: gh `http_unix_socket` support in `ForgeHttpClient`; same-origin
  redirects (the helper followed up to five on GET, e.g. GitHub's 301 for a renamed repository; native REST reads
  of a renamed repository fail, GraphQL is unaffected).
- Fixture weight: `diff/truncated-pinned.json` (8.4 MB) and two 1.6 MB diff frame fixtures record the helper's
  real capped answers.
- Thin fixture coverage: `revert` (1) and `delete-branch` (2).
- The forge-helper v1 test suite cannot resolve `@goat2/client` on `goat2` since #5086; the recorder carries its
  own resolve hook (`client-hook.ts`).
- NOT RUN: real GitHub or GitHub Enterprise Server traffic; Windows and Linux runs of the credentialed git
  cascade (a Windows cross clippy from macOS stops in `libsqlite3-sys`'s C build before this crate); full CI
  (`scripts/ci-full.sh`), which the coordinator dispatches per batch.
