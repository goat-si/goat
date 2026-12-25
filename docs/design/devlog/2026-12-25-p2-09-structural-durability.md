# P2-09 structural debt, sleeping-chat durability and release guardrails

## Goal

- A chat whose engine session is asleep keeps the commands and skills its last session reported when the host restarts.
- A thread snapshot names the last settled turn.
- The placeholder count drops only where the code or its meaning really changed.
- Desktop deep-link tests follow the OAuth scheme contract the mobile apps ship.
- A native iOS build can be promoted only through a guarded manual workflow.
- At least 15 frozen frontend layer entries are gone.

Class C3. The snapshot field is an additive public contract, so the C4 floor applies to it: an older reader and an older
file are both tested.

## Baseline & Audit Evidence

Baseline `3f1d445150be` (origin/goat2, 2026-12-25). Everything in this section was read from that commit.

| Area | Evidence |
|---|---|
| Placeholders | The detector finds 10 sites; the ceiling is 11. Four checkpoint refusals: `crates/goat2-host-mcp/src/mcp/call_pipeline/authorize.rs:38,64` and `crates/goat2-host-mcp-dispatch/src/core/mcp_ops/thread_actions.rs:108,140`. Two feeds: `crates/goat2-host-ws/src/ws/connection/dispatch.rs:332`, `dispatch_rest.rs:281`. Others: `crates/goat2-host-checkpoint/src/checkpoint/lists.rs:365`, `crates/goat2-host-ports/src/scheduled_tasks/app_events.rs:208`, `crates/goat2-parity/src/mesh30/server.rs:38`, `crates/goat2-host-ws/src/ws/remote_panel/stream/unary.rs:98`. |
| OAuth | `crates/goat2-contracts/src/connector.rs:26` lists 5 mobile schemes. `apps/desktop/src/app/deepLinks.ts:13` lists 4 desktop schemes. The desktop test rejects only the retired `goat` scheme and never names `goat2-native` or `goat2-native-dev`. |
| Sleeping chats | `State.live_catalogs` (`crates/goat2-host-engines/src/providers/mod.rs:390`) is memory only. `provider-catalog-cache.json` keeps models only. The interaction mode is already in the thread log. |
| Snapshot | `Fold.last_run_outcome` has no turn id beside it. `thread_caught_up` carries the fold only for a truncated replay. |
| iOS | No iOS release tag, archive workflow or promotion environment exists. Version and build number live in `apps/mobile-ios/project.yml:25-26`; the bundle id in `Configs/Preview.xcconfig:5`. |
| Layers | 49 entries, 90 import sites. The `components/ui` entries come from `popup/base-ui` (13 sites) and `components/solar`. |

## Decisions

### 1. Placeholders (10 to 1)

The 2026-12-09 audit rejected lowering the count by moving or rewording text. Each site therefore needs its own reason:

| Site | Change | Kind |
|---|---|---|
| Inbox and phones feeds | Both feeds ship. The refusal now says which feed this host does not have, as the memory feed already does. Code stays `not_available`. | Wrong label corrected |
| Mesh-30 fake host | It copied the host sentence that no longer exists. It now says the fake host does not serve the feed. | Follows the host |
| Checkpoint fork and merge-back, 4 sites | The published schemas and guides no longer offer it. One typed refusal, `goat2_host_ports::source_point::selected_run`, says to pass a run or `latest_stable`. The wire variant still decodes, and `unavailable` / `not_available` and `retryable: false` stay. | Dropped from the catalog |
| Polled GitHub trigger | Validation error says polling is unsupported and names the webhook connection. | Reclassified as unsupported, by the brief |
| Diff list fallback | A tool call scope and a scope this build does not know land here. The message says the host does not support the scope. | Wrong label corrected |
| `unary.rs:98` | Kept and counted. It matches the exact sentence older hosts send. | Wire compatibility |

`unshipped.rs` is removed because nothing uses it. The detector in `scripts/lib/ratchet-source.ts` is unchanged.
A real checkpoint fork is out of scope: it needs a decision on which files the fork starts from.

### 2. OAuth schemes

The desktop test reads `CONNECTOR_MOBILE_SCHEMES` from the Rust source, as `packages/channels-bridge/src/oauthSchemeParity.test.ts`
does. For every shipped mobile scheme it checks that desktop accepts it only when it is also a desktop scheme, and never
in another channel's app. `goat` stays as a named retired scheme. Production parsing changes only if this test finds a fault.

### 3. Sleeping chats

New module `crates/goat2-host-engines/src/providers/session_catalogs.rs` and file `session-catalog-cache.json` (0600, atomic
replace, 8 MiB read limit, 16 folders per instance).

- Saved per instance and folder: report time, commands, skills, account digest, settings digest. Digests only, no raw
  account or settings values.
- Restored at open into `workspaces`, never into `live_catalogs`. A fresh workspace probe or any live session replaces it, and
  the existing guards against an older process are untouched.
- Dropped when the instance is gone, its settings digest differs, a probe reports another account, a confirmed account signs
  out, the folder is evicted, or the row is invalidated.
- Saved in the background through the existing cache writer lock, coalesced by a dirty flag, from `publish_locked`.
- A missing, oversized, corrupt or other-version file restores nothing.

Negotiated engine capabilities are not saved. They are read only to steer a running turn
(`crates/goat2-host-core/src/core/actor/writes.rs:22`), so a sleeping chat has no reader for them, and the actor that holds
them is outside this lane. Driver capabilities are compiled in and plan mode is probed before the first provider list.

`lastSettledTurnId` (a run id) is added to `Fold` and to `thread_caught_up`. The fold sets it where it sets
`lastRunOutcome`, so a restart settlement sets it too. It is absent when unknown, null is invalid, and an older
`card.json` reads as absent. The TypeScript client keeps it on the thread state. No frame variant is added.

### 4. iOS promotion

`.github/workflows/native-ios-promote.yml` plus `scripts/release/native-ios-promote.ts`. It rebuilds nothing: it assigns an already
uploaded TestFlight build to one beta group.

- Manual only, repository check, `dry_run` true by default, read-only token, pinned actions, Linux runner.
- Dispatched on a `goat2-ios-v<version>-b<build>` tag whose commit is on `goat2` and whose version and build match `project.yml`.
- A real run also needs `vars.GOAT2_IOS_PROMOTE == 'true'` and a `goat2-ios-promote` environment that already has a
  deployment policy. GitHub creates a missing environment without protection, so the first job checks this before the
  second job can name it.
- The script requires exactly one matching app, build and group, a valid unexpired build, and Apple's testing state for the
  group type. It never submits for review. Secrets reach only the last job.

### 5. Frontend layers

- Move `popup/base-ui/` and `popup/popupRoot.ts` to `lib/base-ui/`; they depend only on React and Base UI.
- Move the four solar files to `lib/solar/`; they import only React and each other. `components/solar/` and
  `popup/popupRoot.ts` stay as re-exports, so about 370 importers and the excluded folders are untouched.
- `components/ui/` was the first target. It raised `web-components-dir-files` from 709 to 735 against a ceiling of 709, so both
  folders went to `lib`, the other kit folder. The count is now 708.
- Import the SSH destination type from its own module, and move the draft id and environment mode types to `lib`.
- Run `--prune`. `scripts/ratchets.json` stays as it is.

## Plan Audit

Independent audit by Opus 5.6 at high effort on the plan above: no P0, 5 P1, 9 P2, 4 P3, verdict GO-WITH-FIXES. Where this
table and the decisions above differ, the table wins.

| Finding | Amendment |
|---|---|
| P1 Declaring solar as kit loosens the layer config, which CI refuses | The four solar files move into the kit (`lib/solar/`, see decision 5). The old path re-exports them for its importers. |
| P1 Checkpoint refusals were only reworded | The checkpoint option leaves the published schemas and guides of `thread.fork` and `thread.merge_back`. It stays decodable, so an older caller gets the typed refusal and not a decode error. |
| P1 A catalog could be saved or shown under another account | The account digest is taken when a session reports. Nothing is saved while the account is unknown. A changed account drops the live, restored and saved lists and refuses later reports from older sessions. Restored lists stay hidden until a probe reports the same account. |
| P1 A second restart lost restored lists, and host skills were missing | The saved list is the single source of the file and keeps unconfirmed and restored entries. Host skills are filled in when a list is confirmed. |
| P1 The iOS environment check did not prove protection | It requires exactly one tag policy for `goat2-ios-v*` and a required reviewer. Secrets belong to the environment only. |
| P2 `popupRoot.ts` is imported by an excluded file | The old path keeps a re-export. |
| P2 A probe that reports no list keeps the old one with a new time | Kept as it is: `checkedAt` is the time of the check for every row today. The saved entry keeps the time of the session report. |
| P2 A save could be lost at shutdown | Shutdown flushes. The dirty flag clears before the snapshot and is set again when a write fails. |
| P2 `lastSettledTurnId` must match the replay cursor and stay current in the client | The host reads it from the fold that gives the native agents. The client updates it on finished runs, checkpoints and catch-up, and never falls back to an older checkpoint. |
| P2 A tool call scope also reaches the diff fallback | The reason is corrected and both cases are tested. |
| P2 iOS token, group and source limits | The first job has `actions: read`. A group with access to all builds counts as promoted. Unapproved builds are refused. The plan prints whether testers are notified and says that a tag does not prove which commit was archived. |
| P3 Reclassifications, settings digest, catalog digest | Feeds and polling are recorded as reclassified. The settings digest holds names and plain settings, no secret values. Restored lists count in `catalogDigest`. |

## Code Review

Independent review by Opus 5.6 at high effort on `9873e5a28713`: no P0, 1 P1, 7 P2, 5 P3, verdict FAIL. The fixes follow.
Where this table and the decisions above differ, this table wins.

| Finding | Fix |
|---|---|
| P1 A switch through an account without an email was missed, so one account's lists could be saved for another | Email, profile and workspace are compared one by one. A check that names nobody hides the lists, stops saving and keeps the last known account, so the next name is compared with that one. |
| P2 A first check without the email deleted the saved lists | They stay in the file, hidden, until a check names the account. |
| P2 A field gained or lost counted as another account | Same comparison: only two different values of one field prove another account. |
| P2 A report before the first check was never saved | It is saved when that check names the account. |
| P2 ACP Registry and fx chats never persist | Kept, see Open Gaps. |
| P2 The file could outgrow its own read limit | The oldest lists are left out before writing. |
| P2 A branched replay could name an older turn | When the replay leaves lines out, the value and the native agents come from the store's log at the cursor. |
| P2 An edited workflow under a release tag needed only the approval | A real run also requires an active tag ruleset for `goat2-ios-v*` and a reviewer other than whoever started it. The guide says what remains. |
| P3 A check run can be posted by any workflow | The first job looks for a dispatched run of `native-ios.yml` with a passed full job on the commit. |
| P3 Compact window in the settings digest, missing replay and queue fold tests, stale texts, parity record | Fixed. |

Round 2 on `c6bc94b1d00f` found one P1, a regression of the first fix, and two P2. The other round 1 findings are resolved.

| Finding | Fix |
|---|---|
| P1 An equal profile proved the same account, but Grok puts the name of a sign-in slot there. An API key could then see and add to the lists of a login | Only an equal email proves the same person. Without an email on both sides, a named account is never matched. |
| P2 An unnamed account that got a name kept its sessions' reports | It counts as another account. |
| P2 Sessions started while the account was unclear counted for the next one | The reporting period ends when an account becomes unclear and again when it is clear. |
| P3 A report from before a sign-in outside GOAT was saved for the new account | Same rule: nobody signed in counts as unclear. |
| P3 Reports from an unclear first check are not saved later | Kept. The older saved list shows again after a restart. |
| P3 The branched replay test did not prove the run's end was left out | It does now. |

Two rounds are the limit of `AGENTS.md`. The fixes for round 2 have their own tests and no third review.

## Test order

1. Rust, failing first: snapshot field, restart restore, account and settings mismatch, corrupt file, refusal texts.
2. TypeScript, failing first: client state, scheme parity, promotion script (refusals included), workflow guards.
3. Layer checker after the moves; it must report no violation and no stale entry.

## Active Branches/SHAs

| Branch | Owner | Scope | Tip |
|---|---|---|---|
| `goat/5450d743` | P2-09 lane | Everything above | see the pull request |

## Verification Proofs

Run on Linux x86-64 on the branch merged with `goat2` at `2729d0ea3c`, with `umask 022`.

| Check | Result |
|---|---|
| Failing first | Snapshot field, sleeping chats, typed refusal, client state, account switch, early report and branched replay tests all failed on the code before their fix. |
| `cargo fmt --check`, `cargo clippy --workspace --all-targets --locked -D warnings` | Pass |
| `cargo test` on 14 changed crates | Pass, except the failures listed below |
| `goat2-host --test checkpoints_e2e`, all of `goat2-parity` with a built host | Pass |
| Generated contracts, wire budget | Pass. One wire ceiling is raised, see below. |
| `pnpm check:ratchets`, `check:parity`, `check:i18n`, `check:regex-linear`, `check:entry-bundle`, layer checker with `--changed`, `check-web-flat` | Pass. Placeholders 1 (was 10), allowlist 29 entries and 57 sites (were 49 and 90), component files 708 (was 709), device and frame parity 0, host core 87,270 lines, unwraps 1,610 of 1,610. |
| Typecheck of web, desktop, client and contracts | Pass |
| Client and desktop test suites | Pass (desktop 2,521 tests) |
| Web test suite | 12,113 pass. The 11 failures, all in `AccountMeshJoinPanel.recovery.test.tsx`, came under load; that file passes alone. |
| Promotion script tests, `actionlint` 1.7.11 with ShellCheck 0.11.0 | Pass |
| GitHub calls of the promotion script | Read-only against the live repository: ruleset and workflow run answers have the expected shape. |

Failures that are not from this branch:

- `goat2-client-core` (2 tests): `delete_finished_threads` from #7312 has no client entry.
- `goat2-host-mcp-dispatch` (2 tests in `headless_browser_host_tests.rs`): they start the Chrome installed on this machine,
  which refused the tab each time. This branch does not touch that code. Not compared with a plain `goat2` checkout.
- `goat2-host-mcp-dispatch` `a_refusal_after_a_lost_answer_never_gives_the_source_back` failed once under load and passed five
  of five runs alone.

The wire ceiling of `long-thread-500turns-open` goes from 2,320 to 2,384 B (measured 2,324) because every `thread_caught_up` now names the last settled turn.

A desktop test deleted files outside its scratch folder. `PasskeyBridgeServer.test.ts` put its socket in the folder
`XDG_RUNTIME_DIR` names and then removed that folder. It now keeps to folders it made; a run against a throwaway folder
shows the old test deleting it and the new one not.

NOT RUN: a real or dry promotion (no tag, environment or key exists).
NOT RUN: Swift tests, including the icon parity test whose file paths changed (no macOS here).
NOT RUN: macOS and Windows builds, browser and Playwright suites, `cargo test --workspace`.
NOT RUN: a third review of the round 2 fixes.

## Open Gaps

- ACP Registry agents and fx report nothing that tells one account from another, so their chats still lose their lists on a
  restart. Saving them needs an account key from those drivers.
- Two accounts that both give no email and sign in the same way look the same. If the person switches between
  them outside GOAT, the lists of the first are shown for the second. A switch made in GOAT always drops them.
- While a check names nobody, a named account's lists stay hidden and new ones are not saved. Sessions open across such a
  check, or across a sign-in outside GOAT, no longer update their folder's list until they start again.
- No client screen reads `lastSettledTurnId` yet. It is in the snapshot, the TypeScript thread state and the schemas.
- The iOS environment, its reviewer, its secrets, the tag ruleset and `GOAT2_IOS_PROMOTE` do not exist. The current tag
  ruleset covers only `goat2-v*` and `goat2-dryrun-v*`. An owner sets them up with `docs/operations/native-ios-promotion.md`.
- `scripts/ratchets.json` is unchanged on purpose. Its ceilings for placeholders, allowlist sites and component files can be
  lowered later.

