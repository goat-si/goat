# Codex hook approval on Windows and remote machines, and in the Decision Inbox

- **Date:** 2026-12-16
- **Branch:** `goat2_fix_codex_hooks_win_inbox` (base `b343ff5ebbb`)
- **Class:** C4. It touches a public contract (`ProviderRequestKind`), the hook trust write path and who may approve it.
- **Owner report:** on a Windows machine running GOAT 2 `nightly.20261215.3`, one Codex thread logged 15 notices
  `Codex hook (sessionStart/userPromptSubmit/stop) failed: plugin contents changed; hook approval required` for the
  `codexclaw@codexclaw` plugin. No approval banner appeared, and nothing reached the Decision Inbox.

## Evidence gathered before the plan

1. **Codex 0.178.0 wire shape** (`codex app-server generate-ts`): `HookMetadata`, `HookTrustStatus` and `HookSource` match
   `crates/goat2-engine-codex/src/hooks.rs`. A live `hooks/list` against a scratch `CODEX_HOME` with the real plugin
   shows plugin hook keys are `<plugin>@<marketplace>:<relative path>:<event>:<group>:<handler>` (no home path), and
   `currentHash` is `<declaration hash>/<plugin content hash>`. Changing only `trusted_content_hash` turns that hook
   into `trustStatus: "modified"`; hooks without state are `untrusted`. The only approval failure text in the 0.178
   binary is `plugin contents changed; hook approval required`. Untrusted hooks are skipped silently.
2. **Root cause 1 (Windows and any machine with a broken Codex shim).** `hooks.rs` `run_with_app_server` spawns
   `codex` once with `ChildProcess::spawn`. Sessions, provider probes, workspace probes, sign-in and text generation
   retry the next PATH candidate through `program_fallback::ProgramAttempts` (#6136, written for the Codex 0.178
   npm launcher that dies with a missing optional platform package on several machines). The preference cache that
   #6136 adds is keyed by launch context (args, cwd, environment), so the hooks probe does not inherit the session's
   choice. Threads run, while every `hooks/list` and `config/batchWrite` fails with `Could not initialize Codex
   app-server`, and the banner stays hidden.
3. **Root cause 2 (all platforms, remote threads too).** The composer banner lists hooks once per scope
   (`apps/web/src/codexHooks/store.ts` loads only from `idle`) and nothing re-lists when the thread later reports a
   hook that failed for approval. A plugin that updates while GOAT runs, which is what changed the plugin content
   here, never shows a banner until the window reloads. The host cache (`goat2-host-engines` `CodexHooksState`, 30 s)
   keys only on the host's own generation, so even a forced list can be stale after a trust write made elsewhere.
4. **Root cause 3 (silent failure).** When `codex_hooks list` fails (probe failure, older peer), the banner returns
   `null` because `result` is `null`; no error or retry reaches the person.
5. **Root cause 4 (Windows home).** `resolved_config_home` prefers `HOME` over `USERPROFILE`. Codex on Windows uses the
   profile folder, so a `HOME` set by Git Bash or MSYS (`/c/Users/user`) points GOAT at a folder that does not exist.
   It only affects the probe's launch folder and the generation key, but it is wrong.
6. **Inbox gap.** The Decision Inbox lists host pending requests (`SubscribeInbox`) and cards' `needsYou`. A hook
   approval is neither, so it never appears on any surface except the composer of an open thread.
7. **Remote routing.** A thread-scoped `codex_hooks` frame for a remote thread goes through
   `ws/remote_panel` -> `UiThreadPanel` -> `ws_remote/remote_panel/mod.rs`, which strips `cwd`, forces `threadId` and
   filters display text with `PeerSecretFilter` (`hookId` and `currentHash` intact). Both Windows peers run the same
   nightly, so the `ui_remote_settings.codex_hooks/1` capability is present. Remote threads fail for root causes 1-3,
   not because of routing.
8. **Blocking side effect.** `on_hook_completed` treats any failed `userPromptSubmit` hook as blocking. An approval
   failure means Codex skipped the hook, so recording it as a block can mark an otherwise normal turn failed when it
   has no answer.

## Plan

### Engine (`crates/goat2-engine-codex`), no `goat2-host-core` lines

- E1 `hooks.rs`: start the probe through `ProgramAttempts` (retry spawn failure and a transport closed before the
  `initialize` answer, the same boundary as `probe_workspace`), and report the tried-candidates suffix.
- E2 `hooks.rs`: `resolved_config_home` reads `USERPROFILE` before `HOME` on Windows (pure helper taking the
  platform, so it is tested on macOS).
- E3 `engine/actor_notifications.rs`: a hook failure whose text says `hook approval required` is not blocking and is
  noted once per session and pending set (the 15 repeated notices become one), and it triggers E4.
- E4 Session-scoped request `codex-hooks`: the actor lists hooks on its own app-server connection
  (`hooks/list {threadId}`, falling back to the session `cwd`), keeps the enabled, unmanaged, untrusted or modified
  hooks, and opens `EngineEvent::SessionRequestOpened { kind: Approval }` with an `approval_request` item whose
  `request_kind` is the new `codex-hooks` and whose prompt names the plugin or source, the events and the count. The
  key is stable per pending set. Answers: `accept` writes one atomic `hooks.state` upsert pinned to the reviewed
  `(hookId, currentHash)` pairs through `update_hooks_on_conn` (same TOCTOU, managed and key checks), then closes; a
  conflict closes and reopens with the fresh set; `decline` closes and suppresses that set for the session; any other
  write failure leaves a warning notice. The RPC never runs on the actor loop.
- E5 `HooksGenerations` gains a change signal per config home. A session with an open `codex-hooks` request re-lists
  when the generation moves (banner, Settings, another thread or machine-local Inbox approval) and closes the request
  once nothing is pending.
- E6 `EngineFactory::codex_hooks_generation(target)` (`goat2-engine-api`, default `None`); `goat2-host-engines`
  `CacheKey` includes it so a write made by any session clears the host cache at once.

### Contract (`crates/goat2-contracts`)

- `ProviderRequestKind::CodexHooks => "codex-hooks"` in the open enum. Older readers keep it as `Unknown`; older web
  and mobile clients fall back to the generic permission card. Regenerate `packages/contracts-rs`.

### Web (`apps/web`, `packages/goat2-client`); `apps/mobile` unchanged

- W1 `approvalRequestKind` knows `codex-hooks`.
- W2 Inbox: the approval card and detail for `codex-hooks` read "Codex hooks need approval", show the machine and
  the engine's summary, and offer Approve (resolve `accept`), Not now (resolve `decline`), Review hooks (opens the
  existing review modal for that thread and machine) and Open thread. The host removes the item when the request
  closes.
- W3 Banner: re-list with `forceRefresh` when the thread's approval notices or open requests change, and show a
  load failure with Retry instead of nothing.
- W4 Composer dock label for the `codex-hooks` approval card.

### Trust boundary change (disclosed)

`human_required(Approval)` keeps agents and parent threads from answering, as before. A paired phone with
`orchestration:operate` can now approve hook trust through the generic approval card, the same way it approves a
command. The `codex_hooks update` frame itself stays local-UI-only for phones.

## Verification floor

Red-first: Windows home helper; hooks probe through a broken PATH shim; engine transcript for approval failure ->
request -> accept write -> close, decline, external generation change; approval failure does not fail a turn;
host cache follows the engine generation; web banner refresh for a remote thread and error state; Inbox
`codex-hooks` item renders and clears. Regression: Windows-style plugin fixture discovery and atomic approval;
remote thread-panel routing. Gates: touched crate tests, `cargo fmt --all --check`, clippy on touched crates,
`pnpm -r typecheck`, web unit tests, `pnpm check:i18n`, `pnpm check:ratchets`, `pnpm lint:oxlint`,
`node scripts/check-discipline.ts`, Light and Dark screenshots.

## Phase log

- P (2026-12-16): evidence and plan above.


## Plan revision after audit round 1 (Terra, FAIL, 5 P1)

The audit is accepted. Changes to the plan:

- **P1-1 trust boundary.** The engine never writes hook trust. The `codex-hooks` request is a person-only notice
  (kind `Approval`, so agents and parent threads cannot answer it). Its `approval_request` item carries exactly one
  option, `decline` labelled "Not now". `answer` with `decline` or `cancel` closes it and suppresses that pending set
  for the session; any accept-family outcome is refused with `EngineError::NotAllowed` ("Approve Codex hooks from GOAT
  on a computer: open the thread or the Inbox"), so an older client or a phone that shows a generic Approve button
  cannot grant trust. Approval in the Web Inbox, the banner and Settings goes through the existing `codex_hooks update`
  gate (local UI, or `ControlThreads` peers for remote threads; phones stay `LocalUiOnly`).
- **P1-2 remote Inbox.** No host-core projection change. The Web Inbox already watches waiting threads, so the remote
  thread's open request item (with `request_kind`) reaches the client through the thread feed; the Web detail reads
  hook data from the codexHooks store for `{threadId, machine}` (thread-panel routing). When neither is loaded the
  item keeps the existing "Open thread" fallback. Tests cover a remote card.
- **P1-3 lifecycle.** A separate synthetic map (`hook_requests`) in the actor, keys
  `codex:<process_generation>:hooks:<seq>`, a new key for every opening, never reused. No background write exists in
  the engine anymore, so there is no write failure to recover.
- **P1-4 blocking.** Dropped. `on_hook_completed` blocking and notice behaviour stay as they are; the approval text
  is only a trigger to list hooks.
- **P1-5 concurrent writes.** Resolved by P1-1: every write still goes through `goat2-host-engines` with its
  per-home lock and cache invalidation. E6 (engine generation in the host cache key) is dropped as unneeded.
- **P2.** E5 uses `tokio::sync::watch` per config home (latest value, no missed signal); the actor re-lists when it
  moves while a hook request is open and closes the request when nothing is pending. Edits made outside GOAT are seen
  at the next hook failure. A session end withdraws the request; the next failure in a new session opens a new one.
  Each affected thread opens its own request; one approval clears all of them on that machine (disclosed).


## Plan revision after audit round 2 (Terra, FAIL, 1 P1 + 2 P2), folded

- **P1 remote identification.** With `SubscribeInbox` loaded no thread is watched, and remote items are truncated
  (`pending: None`, no options; `crates/goat2-host-ws/src/ws/feeds_inbox.rs:217-330`). The engine's request summary
  starts with the fixed prefix `Codex hooks need approval`, which becomes `needs_you.summary` and the remote item
  title. The Web identifies a hook item by `requestKind === "codex-hooks"` (local, with the item) or by that prefix
  on an approval item of a Codex-driver card (remote, truncated). For an identified item the detail loads hooks
  from the codexHooks store for `{threadId, machine}` (thread-panel routing, no watch needed) and shows Approve all
  (pinned `codex_hooks update`), Review hooks and Open thread; Not now appears only when a request ID is known.
  An unidentified truncated item keeps the existing behaviour. Rendered tests cover the loaded-Inbox remote path
  and the local path.
- **P2 refusal text.** The host replaces engine errors with a generic message, so the instruction lives in the
  request summary and the item prompt ("Approve them in GOAT on a computer").
- **P2 options.** Rendered tests cover the decline-only option set on the local Inbox card and the dock.


## Build (B)

The two delegated Terra build tasks each stopped after one small step (E2 and W1, then the banner signal and one red
test). The lead finished the rest in this worktree and kept the children's partial work after review.

- Engine: `crates/goat2-engine-codex/src/hooks.rs` (E1 ProgramAttempts startup fallback, E2 `config_home_from_env`,
  E5 `HooksGenerations::subscribe`, `list_thread_hooks_on_conn`), `src/engine/hook_trust.rs` (E4 notice; wiring in
  `engine.rs`, `actor_loop.rs`, `actor_control.rs`, `actor_internal.rs`, `actor_notifications.rs`, `start.rs`).
- Contract: `ProviderRequestKind::CodexHooks` (`crates/goat2-contracts/src/turn_item/types.rs`), regenerated
  `packages/contracts-rs` (schemas and `ProviderRequestKind.ts`).
- Web: banner re-list and Retry (`apps/web/src/codexHooks/{store.ts,useCodexHooksBanner.tsx,codexHooksBannerItem.tsx}`),
  Inbox panel (`apps/web/src/codexHooks/CodexHooksInboxPanel.tsx`, `apps/web/src/inbox/{InboxDecisionDetail.tsx,inboxModel.ts,inbox.css}`),
  dock title (`apps/web/src/components/chat/ComposerPendingApprovalPanel.tsx`), 9-locale strings, demo scene
  (`apps/web/src/host/{demoWorld.ts,demoHost.ts}`), e2e (`apps/web/e2e/codex-hooks.spec.ts`).
- `@goat2/client`: `CODEX_HOOKS_REQUEST_SUMMARY_PREFIX`, `isCodexHooksApproval`. The shared `approvalRequestKind`
  keeps `codex-hooks` a plain permission: the phone's typed title map would otherwise get an unknown key. Mobile is
  unchanged and shows the notice as a permission card whose only option is "Not now".
- Not done: a "Review hooks" action inside the composer dock card (W4). The dock shows the notice with its title and
  "Not now"; the hook banner in the same composer offers Trust all and Review.

## Code review round 1 (Terra, FAIL, 2 P1 + 1 P2), fixed

- P1: a trust write during an in-flight list was dropped (`spawn_hook_listing` returned while listing). Fixed with a
  `relist` flag that lists once more after the answer. Test `a_trust_write_during_an_in_flight_list_still_closes_the_notice`
  holds the session's list answer back while `codex_hooks update` lands; red with the flag disabled.
- P1: the summary prefix alone could put the hook panel in place of another approval. The real request kind now
  decides whenever it is known; a shortened remote item needs the thread's live requests to show an open
  `codex-hooks` notice, whose real request id "Not now" then answers. Test
  `keeps the plain approval card for a look-alike title` is red on the previous logic.
- P2: the 500 ms quiet window was replaced by an ordering proof: after Not now, the next notice must be the changed
  set of the third turn.

## Verification (C)

Red-first evidence (each run on the code before its fix):

| Test | Red output |
|---|---|
| `tests/hooks_probe.rs` broken shim | `Unavailable("Could not initialize Codex app-server.")` |
| `hooks_tests.rs` Windows profile home | `/c/Users/user/.codex` instead of `C:\Users\user\.codex` |
| `tests/hook_trust_notice.rs` (trigger unhooked) | both notice tests time out waiting for the notice |
| `tests/hook_trust_notice.rs` in-flight write (relist off) | notice never closes |
| `codexHooks.test.tsx` remote re-list, load failure Retry | waiting for `[data-codex-hooks-banner-trust-all]` / `-retry` |
| `codexHooksInbox.test.tsx` local and remote panel | `expected null not to be null` |
| `codexHooksInbox.test.tsx` look-alike title | panel rendered where the plain card belongs |

Regression (green before and after): Windows-style plugin key, `C:\Users` source path and declaration/content hash
discovery with one atomic `hooks.state` upsert keyed by the raw backslash key.

Gates on the branch head: `cargo fmt --all --check`; `cargo clippy --locked -p goat2-contracts -p goat2-engine-codex
--all-targets -- -D warnings`; `cargo test --locked -p goat2-engine-codex --no-fail-fast` (34 test binaries, 0
failures); `cargo test --locked -p goat2-contracts --test generated --test roundtrip`; `pnpm -r typecheck`;
`pnpm --filter @goat2/web exec vitest run src/codexHooks src/inbox src/composer/ThreadComposerBannerStack.test.tsx`;
`pnpm --filter @goat2/client exec vitest run src/approvalKind.test.ts src/codexHooks.test.ts`; `pnpm check:i18n`
(0 missing, 0 hard-coded); `pnpm check:ratchets` (0 violations; host-core 91,492 / 91,495, all from the merged
`origin/goat2`, this branch adds 0 lines to `crates/goat2-host-core` and `crates/goat2-host`); `pnpm lint:oxlint`;
`node scripts/check-discipline.ts origin/goat2 HEAD` (0 findings); Playwright `e2e/codex-hooks.spec.ts` with Light
and Dark captures of the banner, review modal, Settings and the Inbox detail.

- NOT RUN: native Windows execution (the fallback and Windows path tests run on macOS with platform-independent
  helpers).
- NOT RUN: live two-machine Pen 2 run of the remote Inbox path (covered by the Web tests with a remote card and the
  existing thread-panel routing).
- NOT RUN: `apps/mobile` build or simulator (no mobile file changed).
- NOT RUN: live Codex 0.178 turn producing the refusal (the wire text is from the 0.178 binary and the fake session
  mirrors it).


## Code review round 2 (Terra, FAIL, 1 P1), fixed without a third round

Round 1's in-flight write and ordered decline fixes were confirmed. Open P1: for a shortened remote item the panel
took any open `codex-hooks` notice of the thread, so a look-alike approval open next to a real notice could show the
hook panel and "Not now" could answer the notice. Fixed with the reviewer's rule: the shortened item is the hook
notice only when the thread's live requests hold exactly one open approval and it is that notice; otherwise the plain
approval card and Open thread stay. Test `keeps the plain approval card when a hook notice and another approval are
both open (ambiguous)` is red on the round-1 logic. The repository allows at most two review rounds, so this fix was
not re-reviewed.


## CI on the PR (first head `3876ace511`) and fixes

- `Fast TypeScript checks` -> `check-entry-bundle`: first-frame JS (threads with a terminal drawer) 2,960,342 B gzip,
  342 B over 2,960,000. The Inbox panel was already off the first frame; the cost sat in the entry's English catalog
  and the banner code in `surfaces`. Fixed without touching the budget: five new keys were replaced by existing strings
  (Retry -> "Reload", load-failure title -> "Could not load Codex hooks.", Approve all -> "Trust all (N)", the panel
  warning -> "Hooks run outside of the sandbox and may be unsafe.", the all-approved line -> "Trusted"), the dock
  shows the notice under its existing "App permission approval" label (its prompt names the hooks), and the banner
  signal/Retry code was compacted. Local measurement after merging `origin/goat2`: 2,959,971 B (the CI build matched
  the local figure exactly before). Lazy-loading the panel was tried and measured worse (+410 B, an extra shared chunk).
- `PR Rust tests (opt-in) (engines)`: `goal_resume_starts_a_configured_turn_before_activation` exited with the fake's
  status 3 at `tests/engine.rs:251`. The test sends no hook frames and the new select branch is idle without an open
  notice. It passed 10 times alone and in 4 full runs of the 170-test binary on the merged head; treated as a timing
  flake for the owner's batch run.
- `PR Web & Desktop (opt-in) (unit-3-of-3)`: base race in `remoteCheckpointControls.test.tsx`, fixed on `goat2` by
  #6146; resolved by merging `origin/goat2`.
- Owner directive: Fast CI only on this PR; the opt-in labels were removed by the coordinator.

