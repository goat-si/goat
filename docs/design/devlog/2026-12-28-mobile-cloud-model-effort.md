# Model and effort of a cloud session on the phone

## Goal

A person starts a cloud session from iOS or Android, or hands a session's branch to another agent, and picks the model and the effort of the chosen account. A start never runs on a model
nobody chose.

Work class C3. Branch `feat/mobile-cloud-agents-model-effort-selection`, base `e6ee0462fe0b5d30cb42c20ec727e1a06b6f32e2`. Follows [the web and host change](./2026-12-28-cloud-model-effort.md) (#7634) and
[Cloud-PR-5](./2026-12-24-cloud-pr5-mcp-cli-mobile.md).

## Baseline and audit evidence

Read at the base commit.

- `crates/goat2-client-core/src/domains/cloud_agents/request.rs` built no `spawn`. Neither app could start a cloud session (Cloud-PR-5, decision 12), so there was no page to put the pickers on.
- `project_cloud_preflight_json` was exported and no app called it.
- An owner phone may send every `cloud_agent` request without `machine` (`crates/goat2-host-ws/src/ws/phone_policy.rs`), a `spawn` with `orchestration:operate`.
- The branch of a Grok or Devin session becomes the branch the agent pushed (`crates/goat2-host-cloud/src/drivers/grok/state.rs`, `drivers/devin/state.rs`). Claude and Codex start only from the default branch
  (`default_branch_only` in `drivers/codex/access.rs`), and the host says so when another one is asked for.

## Decisions

1. **One start page for each app, opened in two ways** (agreed with the coordinating thread). *New session* takes a project of the machine or none. *Hand off* on a session's page takes that session's repository and
   branch, which are on the remote already. A phone pushes no local files. A branch that is not on the remote blocks the start and says to push it from the computer.
2. **The rules are in the shared core** (`choice.rs`, `start.rs`). An app hands the core the newest `overview`, the choice as it got it and one change. It gets the accounts, the models of the chosen account, the efforts
   of the chosen model, and what is wrong. Another account drops the model and the effort, and another model drops the effort, as in the window.
3. **A choice that is gone stays in view and is named.** The window falls back to the default and lets the next Send go through. On the phone the person has to choose again first, because the page can show the
   problem where it is fixed. The choice keeps the model's label, so a model that the account lost still has a name.
4. **The accounts are read right before each start.** The request is built from that answer or not at all. When the accounts cannot be read, nothing starts.
5. **The accounts are read again after a repository check**, so models that the provider named while it was asked show on the open page.
   When two reads overlap, the answer that was asked for last stays.
6. **An effort needs a model**, as in the window. Without efforts the row stays in its place, dimmed, and says why (`PHIL-04`).
7. **An unanswered start keeps its request id on the phone**, also while the app is closed, as the window does. The same request asks again with it, and another one needs the person's word, because a start costs money. An
   answer or the person settles it. The phone keeps the id, the outcome and a SHA-256 of the request, never the task.
8. **The core also refuses** a repository nobody checked, one the account does not reach, one that could not be verified until the person agrees, a GOAT secret in the text and a text that is too long.
   A check carries the account, repository and branch it was asked for, and counts for no other start.
9. Machine size, system and spending limit are not on the page. A start leaves them to the provider.
10. `goat2-host-core`, `goat2-mobile-transport`, `goat2-contracts`, the web app and `Cargo.lock` get no line.

## Verification proofs

Measured on the tree of `43e0bab92baf067ca627b7a83475c1d21973a150`. The commit after it changes only this file.

| Check | Result |
|---|---|
| `cargo test --locked -p goat2-client-core -p goat2-client-ffi` | 1713 passed, 0 failed |
| `cargo clippy --locked --all-targets -p goat2-client-core -p goat2-client-ffi -- -D warnings`, `cargo fmt --all -- --check` | passed |
| iOS, six chosen suites on the Simulator, linked with the core of this branch | 55 run, 53 passed, 2 skipped, 0 failed. The two skipped tests only write captures |
| Android, the three cloud agent suites with the core of this branch in the JVM | 42 passed, 0 failed, 0 skipped |
| `node scripts/check-native-mobile-ratchets.ts` | 4 of 4 passed, `android-prod-reflection` 0 |
| `node scripts/check-discipline.ts` from the base, `git diff --check` | 0 findings, clean |

Failing first: seven Android tests of the page rules against a model without them, three shared cases for a check of another account, repository or branch, two for choosing the same account or model again, and on both
apps the late answer about the accounts and the start after a restart of the app.

Captures: Android drawn headless from this tree, Light and Dark, with chosen model and effort, gone model, handoff, no efforts, large text and Korean. iOS has the same set from `880d8c25ae`. The later commit changes no iOS view.

## Code review

Two rounds by an independent read-only reviewer (`gpt-6.1-terra`, xhigh).

1. FAIL, three P1. A check was not bound to its account and place, and a late answer about the accounts could replace a newer one. Both are fixed. The third asked to hide error text from the computer. It stays,
   because the host redacts every driver error (`crates/goat2-host-cloud/src/cloud/dispatch.rs`), the core sends no task with a secret marker, and the window shows the same text to the same person. Round 2 did not raise it again.
2. FAIL, two P1 and one P2. A list of sessions settled an unanswered start, the start was forgotten when the app ended, and on Android a tap on the chosen account or model cleared the choice. All three are fixed.

NOT RUN: a review of the fixes of round 2, because two rounds are the limit. Their proof is the tests above.

## Open gaps

- NOT RUN: iOS captures from the final commit. Drawing in the Simulator of the build machine hangs, so they need another Mac.
- NOT RUN: either app paired with a host, for the same reason on iOS. Android was drawn headless.
- NOT RUN: a start on a real account of any provider, because it costs money.
- The text of a start page is kept only while the app runs.
- The window forgets an unanswered start after 24 hours. A phone keeps it until the person starts another one, which is one more question.
