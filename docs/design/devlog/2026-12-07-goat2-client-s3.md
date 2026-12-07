# goat2-client slice 3: UTF-8 length, Plan mode switch, host capability stores

## Goal

Third `@goat2/client` slice after the pilot (#4274) and slice 2 (#4282). Move duplicated pure GOAT 2 client logic that
Web (`apps/web/src/`) and Mobile (`packages/v1/client-runtime/src/goat2/`, `apps/mobile/src/`) each carry into
`packages/goat2-client` (depends only on `@goat2/contracts-rs`), delete the copies, and keep behaviour unchanged.

## Baseline & audit evidence

Baseline `origin/goat2` at `cb48c6861d5` (2026-12-07), read in this worktree.

Candidates from the brief, and what the code there shows:

| Candidate | Web | Mobile | Decision |
|---|---|---|---|
| `utf8.ts` | `settings/memory/memoryViewModel.ts` `utf8ByteLength` (TextEncoder) | `client-runtime goat2/utf8.ts` (loop, `stopAbove`), `apps/mobile persistence/hot-shell-store.ts` (TextEncoder) | **Move** (3 copies, same result: TextEncoder writes a lone surrogate as U+FFFD, 3 bytes, as the loop counts it) |
| `planModeSwitch.ts` | `threads/planMode.ts` `PLAN_MODE_ENABLED = false` | `goat2/planModeSwitch.ts` `GOAT2_PLAN_MODE_ENABLED = false` | **Move** to one switch (both comments call it "the same switch") |
| `remotePanelCapability.ts`, `gitPullCapability.ts` (+ `gitTextGeneration.ts`) | none of this shape | 3 owner-scoped per-environment flag stores, hand copies | **Move** the store as `createOwnedFlags`; the three files keep their exported names as thin wrappers |
| host capability watch | `host/botToolsCapability.ts`, `botModelPolicyCapability.ts`, `remoteThreadContextCapability.ts`, `hostCapabilityHook.ts`: 4 copies of one refcounted per-client watch | none | **Move** the store as `createClientWatch`; web keeps `useSyncExternalStore` hooks |
| `remoteThreadIdentity.ts` | `host/threadIdentity.ts` `threadKey`: `:remote:` + JSON pair | `goat2-remote:` + URI-encoded node id | **Keep local**: different id formats (persisted/used as route and store keys) |
| `launcherOwner.ts` | `resolveLauncherOwnerKey`: unknown launcher env -> this host | unknown env: the one remote machine holding the thread id, `undefined` when two hold it | **Keep local**: real semantic divergence |
| `browserOwners.ts` | `v1/seam/goat2/browser/personHold.ts` (person holds, typing, explicit takeovers, per-thread ready) | owner + cursor fold per subscription, Effect Stream | **Keep local**: different state machines |
| `threadConfirmation.ts` | `host/uncertainWrites.ts` (retry key per body) | accepted `clientRequestId` per projection/thread | **Keep local**: not the same job |
| `folderPlacement.ts` | rules already in `@goat2/contracts-rs` | only `standInRepositoryIdentity` left, typed on v1 `@goat/contracts` | **Keep local** (would pull v1 contracts in) |
| `machineIdentity.ts` | n/a | Effect `Context.Service` | **Keep local** (Effect) |

## Plan (P)

1. `src/utf8.ts`: `utf8ByteLength(text, stopAbove = Infinity)`, moved unchanged from the phone. Delete
   `client-runtime goat2/utf8.ts` (`wire.ts`, `hermes.test.ts` import the package). Web `memoryViewModel.ts` and
   mobile `hot-shell-store.ts` re-export it under the same name (their tests and `connection/runtime.ts` import it
   there); `apps/mobile` gains a direct `@goat2/client` dependency.
2. `src/planMode.ts`: `PLAN_MODE_ENABLED: boolean = false`. Web `planMode.ts` imports and re-exports it (keeps
   `interactionModeAvailable`); phone `planModeSwitch.ts` becomes one re-export as `GOAT2_PLAN_MODE_ENABLED` (the
   `@goat/client-runtime/goat2/plan-mode-switch` mock seam in mobile tests stays).
3. `src/capability.ts`:
   - `createOwnedFlags<V>({ notifyClaim: "always" | "changed" })`: `read(env)`, `claim(env, owner, value)`
     (unconditional), `update(env, owner, value)` (only the current owner), `release(env, owner, tombstone?)`
     (only the current owner; deletes, or leaves `tombstone` under a fresh owner no connection holds),
     `subscribe(listener)`. Notification counts match each old store exactly (gitPull test pins 5).
   - `createClientWatch<K, V>()`: per client object and key, one upstream watch while any listener is subscribed;
     `subscribe(client, key, start, onChange)`, `read(client, key)`; same-value emissions are dropped, the last
     unsubscribe stops the watch and forgets the value (reads null). Each web hook file keeps its own instance, as each
     had its own WeakMap.
4. Tests in `@goat2/client` for both stores and a seeded differential for `utf8ByteLength` vs `TextEncoder`
   (including lone surrogates, `stopAbove`). Existing web/phone tests stay unchanged and must pass.
5. Checks: package tests/typecheck, affected web tests, client-runtime tests, mobile unit + typecheck, iOS Metro export,
   `pnpm check:ratchets`, `scripts/check-layers.py`, `scripts/check-discipline.ts`.


## Audit (A)

Terra (gpt-6.1-terra xhigh) P/A round 1 at `cb48c6861d5`: CHANGES, no P0/P1. Dispositions (all accepted):

1. P2 UTF-8 differential: with `stopAbove` the loop returns the length of the first complete code-point prefix that
   passes the cap, not the whole length. The differential compares uncapped results to `TextEncoder`, and capped
   results to the byte length of that exact prefix and to the `> cap` predicate, over surrogate pairs, lone surrogates
   and the 8 MiB wire limit. `hermes.test.ts` changes its import (named here). Web `memoryViewModel.ts` and mobile
   `hot-shell-store.ts` import the function and export it again (they call it locally).
2. P2 lifecycle semantics, pinned per old store and kept by per-file instances:
   - `gitPull`: `claim` (register, value false) notifies always; `update` and `release` (delete) notify whenever the
     owner matches, even when the value is unchanged.
   - `gitTextGeneration`: same, `release` leaves `false` under a fresh owner no connection holds (later `update`
     from the old owner is ignored); `read` is `null` for an unknown environment.
   - `remotePanel`: `claim` (any owner, unconditional) notifies only when the value differs from the previous one
     (absent counts as different); `release` notifies whenever the owner matches.
   - Listeners: a `Set` (one function subscribed twice is called once), called synchronously in insertion order.
   - `createClientWatch`: per (client, key), `start` runs on the first listener and may emit synchronously; same
     value emissions are dropped; on the last unsubscribe `stop` runs first, then the value resets to null; a
     resubscribe starts a new watch. Null client or missing watch method stays in the web hook (returns a no-op, reads
     null). Reentrant synchronous start keeps the old behaviour (no new guarantee claimed).
   Package tests cover each of these; a seeded differential replays random operation traces through the old stores
   (copied from base into scratch) and the new wrappers: values, notification counts after every step.
3. P2 packaging: `apps/mobile/package.json` gets `"@goat2/client": "workspace:*"` and the lockfile importer, then
   `pnpm install --frozen-lockfile` must pass; iOS and Android `expo export`. `scripts/check-layers.py` checks Rust only;
   the TS boundary is shown by the package's `package.json` (contracts-rs only) and `rg` for react/effect/react-native/DOM
   imports in `packages/goat2-client/src`.
4. P3 shared Plan switch: both are `false` today; after this slice one flip turns Plan on for web and phone together,
   with the host option. Recorded in the module comment. Mock seams kept: web `./planMode.ts`, phone
   `./planModeSwitch.ts` (shellProjection/threadProjection tests) and `@goat/client-runtime/goat2/plan-mode-switch`.

Named tests to run besides the full suites: client-runtime `hermes`, `wire`, `gitPullCapability`,
`gitTextGeneration`, `planMode`, `shellProjection`, `threadProjection`; web `planMode`, `planMode.component`,
`memoryViewModel`; mobile `hot-shell-store`, `legacy-plan-mode`, `threadOutboxDelivery.permissions`,
`use-thread-composer-state.creation`, `SettingsThreadsRouteScreen.planMode`, `ThreadSettingsTraits.plan`,
`use-composer-command-menu`, `thread-settings-sheet-state`, `resume-thread`.

Terra P/A round 2 (`continueFrom` the same reviewer): APPROVE, no remaining findings.

## Decisions

- Remote thread ids, launcher owner, browser owners, thread confirmation, folder placement and machine identity stay
  per client (table above); Terra confirmed each divergence in P/A round 1.
- One Plan mode constant for web and phone: both were `false`; flipping it now turns Plan on for both clients together
  (with the host option). The phone keeps the `GOAT2_PLAN_MODE_ENABLED` name and module as its mock seam.
- The phone's hot shell store now counts UTF-8 bytes with the shared loop instead of `TextEncoder` (same result, proven
  below); the loop is what the phone wire already used on Hermes.
- Each web hook file and each phone flag file keeps its own store instance, as each had its own module state.
- Web capability hooks resubscribe on every render (inline `subscribe` closure, unchanged from base); they read the
  current value because `HostClient` replays it synchronously when a watch starts. The new web test's fake client does
  the same.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_r3_l3_goat2_client_s3` | R3-L3 | this slice | base `cb48c6861d5` (2026-12-07); tip recorded in the PR |

## Verification Proofs

Observed on this branch over base `cb48c6861d5` (2026-12-07).

- Size: production source (no tests, lockfile, docs) +228 / -275; the web and phone copies alone +91 / -290.
  With the new tests and this devlog the change adds lines overall.
- `pnpm --filter @goat2/client test`: 7 files, 43 tests passed (new `utf8.test.ts`: 4,000 seeded strings with pairs
  and lone surrogates, over 30,000 capped checks against the TextEncoder prefix rule, the 8 MiB frame limit at the exact
  byte; new `capability.test.ts`: the three owned-flag lifecycles with notification counts, listener order and
  duplicates, watch start/dedupe/stop-then-forget/restart, client and key isolation); `tsc -p tsconfig.json` clean.
- Scratch differential (not committed; base files from `cb48c6861d5` in the lane scratch folder): 200 seeded traces of
  300 random claim/update/release calls over 3 environments and 4 owners through the base and new git pull, remote
  panel and git text generation stores: 1,140,000 value checks, 0 mismatches; notification counts equal
  (10,547 / 5,964 / 10,558).
- New `apps/web/src/host/hostCapabilityHooks.test.tsx` (the four hooks rendered against a fake client): passes on the
  new hook files and, swapped in temporarily, on the base hook files.
- `pnpm -r --workspace-concurrency 4 typecheck`: exit 0.
- `apps/web` `vitest run --project unit`: 775 files, 5,284 passed, 1 skipped (incl. `planMode`,
  `planMode.component`, `memoryViewModel`).
- `packages/v1/client-runtime` `pnpm test`: 449 files, 5,080 passed (incl. `hermes`, `wire`, `gitPullCapability`,
  `gitTextGeneration`, `planMode`, `shellProjection`, `threadProjection`).
- `pnpm --filter @goat/mobile test --maxWorkers=6`: 801 files, 7,796 passed, 1 skipped (incl. the mobile tests named in A).
- `CI=true pnpm install --frozen-lockfile` with the new `apps/mobile` importer: exit 0.
- `expo export --platform ios`: 6,143 modules; `--platform android`: 6,249 modules (scratch output).
- `packages/goat2-client`: dependencies `@goat2/contracts-rs` only; no react, react-native, effect or DOM use in `src`.
- `pnpm check:ratchets`: 19 pass, 1 fail: `rust-file-lines-over-1000` 251 / 250, no Rust file changed here (red on
  the base).

NOT RUN: real phone or simulator session; live host / Dev app; Playwright and browser suites; Rust suites (no Rust
changed); load or flake runs (no timing-dependent test added).

## Code review (C)

Terra C round 1 at `05368f2b1e`: CHANGES, one P3, fixed:

1. P3 export form: the phone flag files had become `const` aliases (`setGitPullCapability.name` read `update`, not
   constructible) and the web and phone `utf8ByteLength` re-exports took a second argument that now caps the count
   (`('abc', 0)` was 3, became 1). Fixed: the phone files declare the same named functions (and the same `const`
   arrows where base had them) forwarding to the store; web `memoryViewModel.ts` and mobile `hot-shell-store.ts` keep
   a one-argument `utf8ByteLength`. The scratch differential now also compares export names and function kinds
   (equal) and still gives 1,140,000 checks, 0 mismatches, equal notification counts.
   Rerun after the fix: client-runtime (`vp test run`) `gitPullCapability`, `gitTextGeneration`, `hermes`, `wire`;
   web `memoryViewModel`, `hostCapabilityHooks`; mobile `hot-shell-store`, `features/threads/git`,
   `ThreadRouteScreen.resolved-creation`: all pass; typecheck of web, mobile, client-runtime and the package: exit 0.
   The full suites, Metro exports and workspace typecheck above ran on `05368f2b1e`.

## Open Gaps

1. The divergent modules above stay per client; unifying any of them changes what one client does and needs an owner
   decision first.
2. Base ratchet `rust-file-lines-over-1000` is red (251 / 250) independent of this slice.
