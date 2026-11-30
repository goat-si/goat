# Part 9 lanes: mobile app

Lanes M-0 and M-A..M-H follow `docs/lanes/PART1.md` and the root `AGENTS.md` (disk, simulator and toolchain rules). The PRD text is `goat-si/goat2-design` `prd-src/part9/` (index, screens, connection, v1-inventory).


## M-0 status

What M-0 lifted (base `goat2` 0698ff6acd8f): `apps/mobile` (2,448 v1 files) and `packages/v1/*` (27 v1 packages, 3,063 files), the v1 catalog pins, overrides and patches that act on the mobile tree, plus the v1 root support files the app's config, Metro license bundling and tests read (`scripts/lib/{brand-assets,node-runtime,public-config,third-party-licenses}.ts`, `third-party-licenses*`, `assets/{dev,nightly,prod}`, `apps/server/src/device/deviceToolVersions.json`, `native/libghostty-vt/` (license and the headers the Android terminal module compiles against), `apps/web/src/i18n/GENERALTRANSLATION-ICU-NOTICES`). Every adapted file is listed in `docs/PROVENANCE.md` "Mobile lift (M-0)"; eight `client-runtime` files follow the PART1 pin exception (v1 `502ef3875c5`).

Versions: Expo stays at v1's **58.0.14**, and every Expo / React Native package in the tree is pinned (pnpm-workspace.yaml overrides) to the version v1's `pnpm-lock.yaml` @916b5ccc resolved; only `@expo/image-utils` and `@expo/require-utils` (two versions in v1 as well) and four shared dev packages (`@types/react` 19.3.3 from the goat2 catalog, `@babel/core`, `jsdom`, `@lezer/common`) differ. The owner's bump to the latest 58.0.x is deferred: every `expo` after 58.0.14 needs `expo-modules-core` > 58.0.22 (58.0.24+ need the 58.1 line), and 58.0.22 carries v1's patch, as do `@expo/metro-config` 58.0.14 and `@expo/fingerprint` 0.21.5. With 58.0.26 the iOS build failed (`ExpoRootViewController` missing); with unpinned transitive packages it failed again (`expo-dev-launcher` 58.0.21, `axisBehavior`). Bumping needs those v1 patches rebased onto newer versions: a separate slice (M-0b) when the owner wants it; Expo also now ships SDK 58.1.

Not applied from v1: the `@cursor/sdk@1.2.0` and `@muse-code/sdk@1.4.6` patches. pnpm applies a patch to every copy of a version, so they would also change goat2's `apps/engine-helper` (the Cursor patch reads `~/.cursor/cli-config.json` for attribution). Lane E decides whether goat2's engine wants them.

Lockfile reach into goat2 packages (checked against `origin/goat2` 858bd039b1 after merging it): no version of any goat2 importer changes. Peer-context entries only: `supports-color` / `terser` / `yaml` on existing entries, `apps/web`'s `@legendapp/list` now names `react-native` (present in the workspace) as a peer and `@vitejs/plugin-react` names `babel-plugin-react-compiler`. `apps/web` unit tests pass on the new lock.

Toolchain: `apps/mobile` and `packages/v1/*` use v1's own tools package-local: TypeScript `@tsc-rs/typescript` 0.8.0, tests `vite-plus` 1.4.0 (`vp test`); shared package test settings in `packages/v1/vite.config.ts` (v1 root `vite.config.ts:233-372`). goat2's root pins are unchanged.

Gates (macbookpro2, 2026-11-30):

| Gate | Result |
|---|---|
| `pnpm install --frozen-lockfile` | pass |
| `pnpm -r --no-bail typecheck` (whole workspace) | pass |
| `pnpm --filter @goat/mobile test` | 608 files, 6,263 tests pass |
| `pnpm test` in each of 24 `packages/v1/*` with a test script | 1,173 files, 13,300 tests pass, 2 left out by name (below) |
| `expo prebuild --clean` ios / android (development) | pass |
| iOS: `pod install` + `xcodebuild` Debug, iphonesimulator, shared "GOAT Dev iPhone" (iOS 26.0) | BUILD SUCCEEDED; installs and launches into the dev client launcher |
| `expo export --platform ios` (Metro, Hermes) | 5,876 modules, 31 MB bytecode |
| Android: `./gradlew assembleDebug` (JDK 17) | BUILD SUCCESSFUL, debug APK 437 MB (M-0 ran it once on macbookpro2, before the lidge rule below; the owner then removed that Mac's Android SDK, `~/.gradle` and build dirs) |
| `expo install --check` | fails by design: it wants Expo 58.1 / newer patches; see Versions |

Tests not run, by name:

- `packages/v1/provider-opencode/src/server/driver.memory.test.ts` and `mcpRouting.test.ts`: import v1 `apps/server` (not lifted); excluded in that package's `tsconfig.json` and in `packages/v1/vite.config.ts`.
- `provider-cursor` "honors the user's Cursor CLI attribution preferences" and `provider-muse` "observes native host exit while the SDK still waits for a detached stdout holder": they check behavior only v1's SDK patches add (not applied, above); left out by `testNamePattern` in `packages/v1/vite.config.ts`.
- v1's own conditional skips stay as v1 wrote them: `provider-acp-registry` 2 and `provider-pi` 1 (live tests that need the agent binary), `shared` 8 (platform conditions).
- `provider-testing`, `source-control-definitions`, `source-control-testing` have no test script in v1.
- `provider-cursor` passes but logs "fatal unhandled rejection" lines (`AbortError: onStall was aborted`, `WritableIterable is closed`, `spawn /bin/zsh ENOENT`, socket hang up); not compared with v1 (no v1 `node_modules` on this Mac).
- EAS / TestFlight builds: not part of M-0 (no EAS project or credentials in goat2 yet).

Merge gate: `scripts/lane-merge.sh` `mobile_gate` runs `pnpm --filter @goat/mobile test` when a squash touches `apps/mobile/`, `packages/v1/`, `patches/`, the pnpm manifests, `scripts/lib/`, root `package.json`, the tsconfig bases, the license inputs or `assets/{dev,nightly,prod}/`; `pnpm -r typecheck` already covers both trees. The merge machine needs Node 26.12.1 (root `engines`), which v1's test setup enforces.

Where mobile builds run (owner rule 2026-11-30): **Android builds run on lidge only**, through `scripts/android-build.sh [gradle task, default assembleDebug]` from a goat2 worktree there (via `goat_task_create` with target host lidge, or `ssh lidge`). It copies the APK/AAB to `~/.cache/goat2/android-out/<sha>/` (last 5 kept) and always removes the Android build leftovers (`android/build`, `app/build`, `.gradle`, `.cxx`, also inside `node_modules` native modules; one build writes ~36 GB there), Gradle daemons and old build caches. Never build Android on macbookpro2 or any other Mac. iOS builds stay on macbookpro2 (`xcodebuild -derivedDataPath ~/.cache/goat2/derived/<lane>`, shared "GOAT Dev iPhone", delete the derived data at the end). Tests on macbookpro2 are capped (owner 2026-11-30: it is the fleet's macOS post-merge machine and reached load 30 on 15 cores from uncapped mobile runs): vitest / vite-plus with `--maxWorkers=6`, Go with `-p 4 -parallel 4`; while iterating only the changed package's tests, the full mobile suite once before merge; one heavy job at a time; a Mac check waits while its 1-minute load is above its core count; generated and native build output is cleaned afterwards.

To check on the script's first real run (not yet run): it calls `expo prebuild` without `APP_VARIANT`, and `apps/mobile/app.config.ts:123` turns an unset variant into `production`, so `assembleDebug` builds the production app id rather than the development dev client M-0 tested (M-0 used `APP_VARIANT=development`); it reuses an existing `android/` folder instead of `prebuild --clean` (a stale project after a dependency change); and M-0 also set `CI=1 EXPO_NO_GIT_STATUS=1` so prebuild never prompts. The lane that runs it first fixes what it finds in that slice.

## M-A and M-B: what to replace first

The lifted app talks to a host through two narrow layers, and everything above them (atoms, hooks, screens) only sees their results. M-A replaces the first layer (how a socket to a machine is found and opened) and M-B the second (what is said on it). Both swap the layer under the existing atoms and leave the screens alone; screen changes wait for the Paper mobile boards (M-C). Paths are in this repository (`packages/v1/client-runtime/src` written `runtime/`); lines are current `goat2`.

**M-A connection.** Part 4 R-A's phone client landed on goat2 `915c106877f`: Go package `pen/mobile`, bound with gomobile (owner decision 2026-11-30, PRD part9/stack §5; `pen/README.md` "Phone client"). API: `NewIdentity()` / `IdentityFromSecret(secret 64 bytes)` → `Identity` (`Secret()` goes to the keychain, `NoisePub()`); `NewNode(nodeID, noisePub, relays)`; `Pair(identity, node, service, inviteSecret 32 bytes, timeoutMs)` → `Stream` with `Code()` (six digits the person compares with the desktop) and `SAS()`; `Dial(identity, node, service, timeoutMs)` → `Stream` as a listed client; `Stream.Send` / `Recv` (`"EOF"` at a clean end) / `CloseWrite` / `Close`. Not in it yet: the account room's presence read (waits on R-B). Binding: `gomobile bind -target=ios,android ./mobile` from `pen/` has not run anywhere yet; the iOS half needs Xcode (macbookpro2, where gomobile is not installed: owner-only toolchain), the Android half the NDK (lidge, where Android builds run). In order:

1. **A GOAT 2 connection target.** `runtime/connection/model.ts:15-62` is the union every route goes through (`Primary`, `Bearer`, `Relay`, `Ssh`, `HubProxy` targets); `runtime/connection/driver.ts:148,345` opens a target and special-cases `HubProxyConnectionTarget`. Add one target whose socket is a `pen/mobile` `Dial` stream to a paired machine's `goat2` service, exposed to TypeScript through an Expo native module over the gomobile xcframework / aar (same pattern as the ten modules in `apps/mobile/modules`). Everything above the driver keeps working on a socket.
2. **Remove the hub proxy route.** `runtime/connection/hubProxySocket.ts:17,48` and `hubProxyHttp.ts:36,71` (transport, ticket and DPoP), `hubProxyAuthSource.ts:42,84` (hub owner's credential), `hubProxyDiscovery.ts:49,127,249` (routes learned from the hub), `catalog.ts:51,133` (hub proxy profile), `establishmentGate.ts:105`. The Pen account room lists the machines instead, and each one is dialed directly (Part 9 connection page: the phone is a `goat2` service client, not a mesh member; no hub, one line only to a machine the person opens, direct or relayed).
3. **Pairing.** `apps/mobile/src/features/connection/pairing.ts:38,55,83` (pairing URL and QR parsing), `ConnectionsNewRouteScreen.tsx:244,264` (scan then connect), `connectHubIntent.ts:4,37` (hub / add-server / add-route intents and the preferred hub), `apps/mobile/src/connection/storage.ts:32,61` (stored hub id): become `pen/mobile` `Pair` (show `Code()` for the person to compare) and a stored list of paired machines. Two v1 rules R-A asked for are already lifted and tested in `packages/v1/pen-protocol` (469 tests pass), though v1's mobile app did not call them: validate the scanned QR before `Pair` with `decodePairQr` (`src/client/pairing.ts:145`: length, version, zero server key, one or two relays from the compiled allowlist, expiry), and persist a pending pairing before the handshake so an uncertain outcome (app killed after `Pair`, before the program confirmed) is reconciled (`src/client/pairingFlow.ts:280` saves the pending key in one serialized step; `:403` probes it every 30 s for 10 minutes). Reuse them rather than re-writing the rules.
4. **Phone identity and platform.** `apps/mobile/src/connection/platform.ts:160-170` gives the runtime `PrimaryEnvironmentAuth` and `RelayDeviceIdentity`; these become the phone's Pen identity. `platform.ts:39,114,152,213` (network wakeups, connection source) stay. `apps/mobile/src/connection/runtime.ts:23-40` composes the layers and is where the new target's layer is added.

Not M-A: Clerk and GOAT Connect cloud sessions (`cloud-session.ts`, `features/cloud/*`; Part 10 account, M-H), device and preview hub access (`runtime/state/deviceHubAccess.ts:23`; M-G), push registration (`remoteRegistration.ts`; M-D). v1's own `runtime/connection/penDiscovery.ts` and `penMembership.ts` are desktop routes to Pen members (input `PenMembersInput` from desktop capabilities); `apps/mobile` does not import them, so they are a reference, not a starting point.

**M-A S1 (in progress):** `apps/mobile/modules/goat-pen` contains the Go Pen/WebSocket and pairing HTTP bridge, Expo platform modules, and a typed wrapper. The 64-byte identity boundary will be switched to the 32-byte Noise key after R-A lands. The app transport integration is S2. NOT RUN: Android build (lidge only); end-to-end pairing and phone-router interoperability.

**M-B data: after M-A has a socket.** It can start earlier against the generated wire types in `packages/contracts-rs` and a local test transport, since none of this needs Pen. In order:

1. **One wire codec under the RPC client.** `runtime/rpc/client.ts` is where every call leaves: `requestInSession` :292, `runStreamInSession` :467, `subscribeDynamic` :743, `subscribeThreadItems` :756, `subscribe` :796. Map commands to `structure/30_wire.md` commands (each with `reqId` + `clientRequestId`, one `command_result`) and subscriptions to `subscribe_cards` / `subscribe_thread`. v1 calls that have no frame yet (preview tabs, device state, server config, thread search, single turn item) fail plainly with a "not on GOAT 2 yet" error rather than a stub; list them for lane C.
2. **Thread list.** `runtime/state/shell.ts:173` (`makeEnvironmentShellState`, snapshot via `ShellSnapshotLoader`) and `:635` (`subscribeShell`): becomes `subscribe_cards {after: CardCursor}` with `cards_reset` / `card_changed` / `card_removed` / `cards_caught_up`. Set `includeRemote` only once the client applies a machine-scoped `cards_reset` to that machine alone (30_wire "Remote cards"). `shell.ts` is one of the PART1 pin-exception files (v1 `502ef3875c5`).
3. **One thread.** `runtime/state/threads.ts:889` (`subscribeThreadItems`) with `BoundedThreadSnapshotLoader` and `ThreadHistoryController` (:1066-1067): becomes `subscribe_thread {after: ThreadCursor}`, `thread_event`, `text_append` + `resync_item`, `read_page` for scrolling up.
4. **Cache.** `apps/mobile/src/persistence/mobile-database.ts` and `apps/mobile/src/connection/shell-cache-decoding.ts`: store cards and the two cursors so a cold start draws from cache in under a second (Part 9 done criterion 2).
5. **Outbox.** `apps/mobile/src/state/threadOutboxDelivery.ts` (`createThreadOutboxDelivery` :101): `send_input` with a stable `clientRequestId` per message; an unknown result is resent only on the person's choice (`resolve_request` kind `resend`).

The inventory below lists every seam with its owning lane; these two lists are the order to take them in.

## M-0 inventory

M-0 lifts GOAT 1 `apps/mobile` and the v1 workspace packages it imports into goat2 (`apps/mobile`, `packages/v1/*`, provenance in `docs/PROVENANCE.md`) and changes no behavior. This section lists every point where the lifted app still depends on the GOAT 1 hub proxy, GOAT 1 orchestration events/RPC, Clerk or GOAT Connect, and maps each to its GOAT 2 replacement and owning lane. It is the input for lanes M-A..M-H.

Paths are v1 paths at `goat-si/goat@916b5ccc1b2`; after the lift the same files sit at the same path under goat2 `apps/mobile/` and `packages/v1/<package>/` (byte-identical unless `docs/PROVENANCE.md` says adapted), so the line numbers hold until a lane edits them. Lanes: M-A connection, M-B data, M-C frame/tabs, M-D inbox and push, M-E bots, M-F panes, M-G screen, M-H finish.

Source pin: `goat-si/goat` `916b5ccc1b2b6d4ecd991ab1573172bab8fb1cc4`; every v1 `path:line` below is at that commit, read from Git objects. `apps/mobile/` is abbreviated `mobile/`, `packages/client-runtime/` as `runtime/`, and `packages/shared/` as `shared/`. The replacements and owner assignments are design mappings, not claims that the GOAT 2 functionality is implemented. Frame names are those in `structure/30_wire.md`; “no frame yet” means that document specifies no corresponding UI frame, not that no other protocol exists. `M-A` connection, `M-B` data, `M-C` frame/tabs, `M-D` inbox/push, `M-E` bots, `M-F` panes, `M-G` screen, `M-H` finish. Part 4's Pen service-pair / account-room / phone cap and Part 10 account are separate from the UI frames. The mobile connection PRD is labelled proposal.

### (a) Hub, hub proxy, relay and device-hub access

| GOAT 1 seam @ 916b5ccc | Function | GOAT 2 mapping / lane |
|---|---|---|
| `mobile/src/connection/background-activity.ts:44` | Observes RPC subscriptions and reports background activity/leases for environments. | Per-device Pen service client; no frame yet for activity leases. M-A/M-B. |
| `mobile/src/connection/catalog.ts:1`; `mobile/src/connection/storage.ts:32,61` | Catalog atoms and persisted selected hub ID. | Account room roster and per-device selection; no frame yet for account-room roster. M-A/M-B. |
| `mobile/src/connection/platform.ts:39,114,152,213` | Network state/wakeups, platform capabilities and connection source. | Pen path lifecycle and direct/relay selection; no frame yet. M-A. |
| `mobile/src/connection/runtime.ts:23,38,68,72` | Composes platform, shared connection, snapshot loaders and activity reporter into mobile runtime. | Pen client plus GOAT 2 wire adapter; M-A/M-B. |
| `mobile/src/features/connection/ConnectionsNewRouteScreen.tsx:75,244,264,308` | Scans and connects pairing URL, remembers selected hub and finishes replacement. | Pen `service-pair` QR; phone connection cap managed in Pen, no UI frame yet. M-A. |
| `mobile/src/features/connection/connectHubIntent.ts:4,18,37,49`; `hubEnvironment.ts:8,12`; `useStoredHubEnvironment.ts:20` | Hub/add-server/add-route intents, current-hub selection, old-hub removal and persistence. | Pair each `goat2` service; room and direct paths, not hub ownership; no frame yet. M-A. |
| `mobile/src/features/goat-bot/keptSummaryPersistence.ts:106,146` | Special-cases proxied profile and uses hub owner's credential to retain bot summary. | Bot/card state through selected machine/room; `subscribe_cards`, `card_changed`; M-E/M-B. |
| `mobile/src/features/settings/HubAccessNotice.tsx:28`; `SettingsHubNodesRouteScreen.tsx:348`; `SettingsEnvironmentsRouteScreen.tsx:58` | Capability notice, hub proxy enablement and selected hub settings. | Machines/connection settings backed by Pen; no frame yet for proxy toggle. M-A/M-H. |
| `mobile/src/features/settings/VoiceEnvironmentSettings.tsx:98,155,210`; `mobile/src/features/voice-input/VoiceInputProvider.tsx:175,338` | Disables specific voice paths for hub-proxied targets. | Per-machine service path; no voice frame yet. M-A/M-H. |
| `mobile/src/features/threads/useForkThread.ts:54`; `environmentHues.ts:28` | Fork behavior and visual machine grouping depend on hub proxy/hub identity. | Machine-scoped cards via `subscribe_cards`/`card_changed`; no fork frame yet. M-B/M-C. |
| `mobile/src/state/device.ts:36,51`; `preview.ts:187,208` | Obtains hub access for device and browser/screen preview streams. | Pen service stream and screen channel; `agent_cursor`, `HostFrame::ScreenState`; no frame yet for v1 ticket/preview access. M-G/M-A. |
| `mobile/src/state/session.ts:19,23,98`; `use-remote-environment-registry.ts:35,41,57` | Exposes session scopes, proxy target and saved/connected environment projections. | Pen identity/access + machine state; `subscribe_cards` (including remote cards); no equivalent scope or roster frame yet. M-A/M-B. |
| `runtime/src/connection/catalog.ts:51,133`; `catalogHost.ts:47` | Defines hub-proxy profile/registration and exposes its route kind. | Direct Pen `goat2` service routes; no frame yet. M-A. |
| `runtime/src/connection/driver.ts:148,345`; `establishmentGate.ts:105` | Establishes proxy targets and gates large bursts of proxy setup. | Pen per-machine dial/phone cap and interest policies; no frame yet. M-A. |
| `runtime/src/connection/hubProxyAuthSource.ts:42,84`; `hubProxyDiscovery.ts:49,127,249` | Resolves hub-owner auth; discovers and reconciles authorized device routes. | Pen service-pair, account-room roster and per-device authorization; no frame yet. M-A. |
| `runtime/src/connection/hubProxyHttp.ts:36,71`; `hubProxySocket.ts:17,48` | Hub-proxy HTTP and WebSocket transport, ticket/DPoP handling and refusals. | Pen `goat2` service stream; UI frame transport as in `30_wire.md`; M-A/M-B. |
| `runtime/src/state/deviceHubAccess.ts:23` | Resolves device-view access/ticket for mobile device and preview consumers. | Screen stream over authenticated screen channel; `agent_cursor` / `HostFrame::ScreenState`; no ticket frame yet. M-G. |

### (b) GOAT 1 orchestration and server RPC/state

GOAT 1 repository/architecture version is v1, but its pinned contracts are explicitly named **OrchestrationV2**; do not confuse this with GOAT 2 wire. The mobile connection/rpc/state import search (`git grep -l` excluding `*.test.*`) yields **384 mobile files**, counting importers of utilities/types as well as real network users; it is not a count of RPC callers. Examples: `mobile/src/state/threads.ts:40`, `mobile/src/features/decisions/useDecisionInbox.ts:10`, `mobile/src/features/goat-bot/useMobileTaskScreen.ts:4`. Actual seams below avoid attributing a network call to every utility import.

| GOAT 1 seam @ 916b5ccc | Function | GOAT 2 mapping / lane |
|---|---|---|
| `mobile/src/connection/runtime.ts:23`; `shell-cache-decoding.ts:1,8` | Composes shell/thread snapshot loaders and decodes cached orchestration shell. | New cache with `subscribe_cards`, `cards_reset`, `card_changed`, `cards_caught_up`; `subscribe_thread`, `thread_reset`, `thread_event`, `thread_caught_up`. M-B. |
| `mobile/src/features/decisions/useDecisionInbox.ts:10,160,224`; `mobile/src/state/threads.ts:110,125` | Builds inbox/child approvals and gates operations by orchestration scope. | Cards/request events and `resolve_request`, `command_result`; M-D/M-B. |
| `mobile/src/features/goat-bot/useMobileGoatBotSession.ts:30`; `useMobileTaskScreen.ts:4,27`; `goatBotWorkRevision.ts:1,9` | Bot session ingest, task change stream, projected turn items. | `subscribe_thread`, `thread_event`, `text_append`; `bot_changed`/`bot_removed`; no frame yet for every bot task operation. M-E/M-B. |
| `mobile/src/features/home/useThreadListActions.ts:129`; `mobile/src/features/threads/ChildThreadApprovals.tsx:20` | Gate thread list actions and child approvals on per-environment scope. | `archive_thread`, `resolve_request`, `command_result`; M-C/M-D. |
| `mobile/src/state/preview.ts:68,75,98`; `device.ts:14` | Preview list/events and device state live atoms. | `HostFrame::ScreenState`, `agent_cursor`; no frame yet for preview tab list/device-state RPCs. M-G. |
| `mobile/src/state/queries.ts:82,227,426,484,497` | Search, filesystem path and turn/detail/diff queries. | `read_page`, `page`, `workspace_list_entries`, `vcs_diff`, `vcs_patch` where applicable; no frame yet for thread search/turn-item detail. M-B/M-H. |
| `mobile/src/state/server.ts:15,17,33`; `session.ts:19,23` | Server configuration, SSH and session/scope state atoms. | `subscribe_settings`/`update_settings` only for documented settings; no server-config, SSH or scope frame yet. M-A/M-H. |
| `mobile/src/state/threadOutboxDelivery.ts:215,940`; `thread-outbox-model.ts:1` | Local draft/outbox delivery, retry and reconciliation. | Persisted send-first outbox, `send_input`, `command_result`, `clientRequestId`; unknown result requires explicit resend. M-B. |
| `mobile/src/state/threads.ts:40,48,53,86,125,139` | Thread family/environment/shell projections, inbox and opened-thread lifetime. | `subscribe_cards`, `subscribe_thread`, `thread_event`, `read_page`, `page`; M-B/M-C/M-D. |
| `runtime/src/rpc/client.ts:77,85,97,188,236,292,505,760` | Guarded RPC requests and dynamic subscriptions for shell, thread, terminal, preview and device. | Commands + `command_result`, `subscribe_cards`, `subscribe_thread`; terminal `terminal_open`, `terminal_list`, `terminal_close`, `terminal_input`, `terminal_resize`; preview/device no frame yet. M-B/M-F/M-G. |
| `runtime/src/state/shell.ts:169,209,319,630` | Shell snapshots, persistence, incremental updates and subscribeShell. | Card stream and cursor/reset (`subscribe_cards`, `cards_reset`, `card_changed`, `card_removed`, `cards_caught_up`). M-B. |
| `runtime/src/state/threads.ts:177,388,473,787` | Thread snapshot persistence, event projection and turn-item retrieval. | `subscribe_thread`, `thread_event`, `thread_reset`, `thread_caught_up`, `text_append`, `resync_item`, `read_page`; no frame yet for individual getTurnItem. M-B. |

Other callers are concentrated in threads, composer, projects, terminal, browser, settings and bots; a literal `orchestration.` search returns zero mobile files because these calls largely go through typed constants and shared atom families. Scope checks and UI features cannot be counted by that literal alone. This is a seam inventory, not an assertion that the 384 importer files were individually classified.

### (c) Clerk and account/token use

| GOAT 1 seam @ 916b5ccc | Function | GOAT 2 mapping / lane |
|---|---|---|
| `mobile/package.json:55` | Declares `@clerk/expo`. | Part 10 account/anonymous; no account UI frame yet. M-H. |
| `mobile/src/connection/cloud-session.ts:8,13,27` | Builds the mobile cloud session and reads the Clerk token from it (the Connect flag itself is `shared/src/goatConnect.ts:6`). | Part 10 login/anonymous + Pen account service; no frame yet. M-A/M-H. |
| `mobile/src/features/cloud/AccountDeletionSection.tsx:1`; `CloudAuthProvider.tsx:1,15,29,35` | Clerk user/session/deletion/reverification and provider/token cache. | Part 10 account lifecycle; no frame yet. M-H. |
| `mobile/src/features/cloud/ConnectOnboardingRouteScreen.tsx:7`; `cloudAccountService.ts:57,68,104,137` | Sign-in onboarding, attach native Clerk session, issue relay token, restore key access. | Part 10 account and Pen service identity; no frame yet. M-H/M-A. |
| `mobile/src/features/cloud/publicConfig.ts:60,84,89` | Reads public config and relay Clerk token options. | Part 10 account configuration/credentials; no frame yet. M-H/M-A. |
| `mobile/src/features/connection/CloudEnvironmentRows.tsx:8`; `ConnectionsNewRouteScreen.tsx:4` | Consumes Clerk auth while presenting cloud environments and pairing flow. | Part 10 account + Pen pairing/room; no frame yet. M-A/M-H. |

### (d) GOAT Connect, pairing, DPoP and relay auth

| GOAT 1 seam @ 916b5ccc | Function | GOAT 2 mapping / lane |
|---|---|---|
| `mobile/src/connection/cloud-session.ts:4,8`; `shared/src/goatConnect.ts:6,9,32` | Master GOAT Connect flag is false; session and push availability are gated. | Part 10 account; Pen account room/push relay; no account frame yet. M-A/M-D/M-H. |
| `mobile/src/features/agent-awareness/capabilities.ts:1`; `remoteRegistration.ts:170,325,677,818,922,977` | Checks Connect push capability; tracks connections, registers device and Live Activity tokens with managed relay. | Account-room push registration once, APNs/FCM and tap navigation; `subscribe_cards`, `resolve_request` for fetched request; push transport has no frame yet. M-D. |
| `mobile/src/features/cloud/cloud-drafts.ts:1`; `linkEnvironment.ts:1,157,254` | Manages cloud connection drafts and links an environment using shared Connect proof. | Service-pair and room membership; no frame yet. M-A. |
| `mobile/src/features/cloud/dpop.ts:76,146,172,217`; `managedRelayLayer.ts:14,43,72` | Generates/stores DPoP proof key and signs relay requests. | Pen identity/service-pair cryptography + account service auth; no frame yet. M-A/M-H. This is a replacement responsibility, not a claim Pen uses DPoP. |
| `mobile/src/features/cloud/publicConfig.ts:3,89`; `shared/src/relayAuth.ts:1` | Derives Clerk relay token options using shared relay auth. | Part 10 service authentication; no frame yet. M-A/M-H. |
| `mobile/src/features/connection/CloudEnvironmentRows.tsx:4`; `ConnectionEnvironmentRow.tsx:1`; `PullRequestRoutingSettings.tsx:1`; `environmentSections.ts:2` | Feature-flagged Connect environment, status, grouping and routing UI. | Account-room machines and settings; no frame yet for roster/routing. M-A/M-H. |
| `mobile/src/features/connection/pairing.ts:2,38,55,83`; `ConnectionsNewRouteScreen.tsx:244,264` | Builds/parses hosted pairing URLs and unwraps app-link QR, then connects. | Pen `service-pair` QR, secure phone keys, cap; no frame yet. M-A. |
| `mobile/src/lib/appLinking.ts:54,91`; `shared/src/mobilePairingLink.ts:1` | Navigation/deep-link pairing route handling and shared pairing URL parameter. | New service-pair app link/QR; no frame yet. M-A/M-C. |
| `runtime/src/connection/hubProxySocket.ts:17,48`; `hubProxyAuthSource.ts:42` | Hub proxy reuses auth and supports DPoP/ticket socket establishment. | Pen service transport; no frame yet. M-A. |

### (e) Tab wiring: to change in M-C

Owner decision (Jun 2026-11-30): mobile tabs are **Bots · Threads · Inbox · Library**. GOAT 1's Pulls and Usage tabs move into the top-left account button menu at the same level as Settings, as pushed screens with Back. M-0 changes no UI; every row below is **to change in M-C**.

| GOAT 1 seam @ 916b5ccc | What it does today | M-C change |
|---|---|---|
| `mobile/src/features/workspace/navigation-tab-order.ts:1-2` | `NAVIGATION_TAB_ORDER = ["threads", "pullRequests", "usage"]` and the `NavigationTab` type every tab surface uses. | Becomes bots, threads, inbox, library; `pullRequests` and `usage` leave the tab type. |
| `navigation-tab-order.ts:4-8` | `navigationCustomizationAvailable` turns on tab reordering past 4 sections. | Decide with the Paper board whether 4 fixed tabs keep reordering/hiding at all. |
| `navigation-tab-order.ts:10-14` | Labels Threads / Pulls / Usage. | New labels; Pulls/Usage become account-menu items. |
| `navigation-tab-order.ts:21-80` | Resolve/move/hide/visible/overflow/selected helpers over saved prefs (`navigation-tab-order.test.ts` covers them). | Keep or drop with the reorder decision; saved prefs with old ids must resolve to the new set. |
| `mobile/src/features/workspace/navigation-tabs.ts:17-20` | `WORKSPACE_TAB_LABELS`: on iOS threads shows "Chats", pullRequests "PRs". | Replace with the four tab labels. |
| `navigation-tabs.ts:22-26` | `NAVIGATION_TAB_ICONS` (text.bubble, PR glyph, chart.bar.xaxis). | Icons for Bots/Threads/Inbox/Library per Paper. |
| `navigation-tabs.ts:28-47`; `mobile/src/persistence/mobile-preferences.ts:129` | `useNavigationTabOrder` / `useHiddenNavigationTabs` / `useEnabledNavigationTabs` read `navigationTabOrder` / `hiddenNavigationTabs` prefs. | Migrate or drop the prefs (old values contain `pullRequests`/`usage`). |
| `mobile/src/features/workspace/WorkspaceRootScreen.tsx:29,51,58,87,162` | Imports `PullRequestsScreen`; titles from `WORKSPACE_TAB_LABELS`; enabled tabs from prefs. | Render the four tab panes; no PR import at the root. |
| `WorkspaceRootScreen.tsx:187,213-221,231` | Picks the pane: Settings, `PullRequestsScreen` for pullRequests, `WorkspaceExtraTab` (Usage) otherwise; threads and pullRequests get columns. | Bots/Threads/Inbox/Library panes; Pulls and Usage pushed from the account menu. |
| `mobile/src/features/workspace/WorkspaceRootScreen.android.tsx:15-17,26,65-77` | Android root: same three tabs, PR toolbar and PR empty state. Back from a non-Threads tab returns to Threads (`:47-54`, test `WorkspaceRootScreen.android.test.tsx:96-110`). | Same change on Android; keep the Back rule for the new tabs. |
| `mobile/src/features/workspace/WorkspaceExtraTab.tsx:1-6` | Hosts `UsageRouteScreen` as a tab. | Usage becomes a pushed screen (`Stack.tsx:131-132` already registers `UsageRouteScreen`, linking `settings/usage` at `:482`). |
| `mobile/src/features/workspace/workspace-tabs-state.ts:2-14,21,43` | Tab state/reducer; `pullRequests` uses columns; route `PullRequest` maps to the pullRequests tab. | New tab set; a pushed PR route no longer selects a tab. |
| `mobile/src/features/workspace/WorkspaceNativeTabs.ios.tsx:3-4,133,153-158,222-250` | iOS native tab bar from enabled tabs plus a Settings slot; PR glyph; Usage not prewarmed. | Four tabs; Settings slot moves into the account menu. |
| `mobile/src/features/workspace/WorkspaceSidebarTabs.ios.tsx:30-41`; `AndroidWorkspaceNavigation.android.tsx:68-100` | iPad sidebar and Android bar/rail list visible tabs + "settings". | Four tabs; account button carries Settings, Pulls, Usage. |
| `mobile/src/features/workspace/WorkspaceSectionToolbar.tsx:46-50` | Settings button selects the "settings" destination. | Becomes the top-left account button menu (Settings · Pulls · Usage). |
| `mobile/src/features/settings/SettingsNavigationRouteScreen.tsx:7-123` | Settings page to reorder/hide tabs. | Remove or reduce per the reorder decision. |


### Dropped or deferred features: removal boundaries

- **Notes:** `mobile/src/Stack.tsx:1-5` imports four screens and the notes outbox worker; `Stack.tsx:656,661` also registers deep links. These are explicit integration edges. Remove or redirect those routes and worker before removing the screen feature; replace with Library Memory viewer (M-H). This does not establish that all note-related shared runtime code is unused elsewhere.
- **Pull requests:** owner 2026-11-30: Pulls stays, as a pushed screen from the account menu (see (e)), so the PR screens move rather than go. The mobile PRD `v1-inventory.md` describes full PR UI as **later**, not an unconditional permanent deletion. This directory is **not leaf-removable as a whole**: besides `Stack.tsx:8-10,35-41,55`, `state/pull-requests.ts:19`, `features/workspace/WorkspaceRootScreen.tsx:29` and Android counterpart `:15-17`, non-PR screens import helpers: `features/goat-bot/goatBotChangeRequestText.ts:11`, `features/review/useReviewDiffData.ts:30-31`, `features/threads/LinkedPullRequestList.tsx:20,22,27,32`, `thread-list-v2-items.tsx:99-100`. Separate presentation utilities or migrate consumers before dropping screens. M-C/M-B/M-H.
- **iMessage:** no production `imessage` text match was found under `apps/mobile` at this pin. Shared bot presentation does contain iMessage: `runtime/src/goatBot/botNotes.ts:11,148` and `runtime/src/goatBot/readers.ts:61`. These are shared copy/source-label branches, not a proved mobile iMessage integration module; do not delete the shared modules wholesale. Search also finds `shared/src/channelEvidence.ts:94` comment. M-E.

### PRD v1 statements checked / corrections

1. `prd/v1-inventory.md:60` says phone attaches to one hub; `prd/connection.md:7,14-15` similarly imply all access depends on a single hub. This overstates the source: `connectHubIntent.ts:4,27-33` explicitly supports add-server and add-route, and `selectHubEnvironmentId` at `:37-45` chooses a preferred hub from multiple local environments. The statement that *nothing* is visible when a hub goes away is not established for separately paired servers or cached state.
2. `prd/v1-inventory.md:63` and `prd/connection.md:52` describe one device registration per connection. `remoteRegistration.ts:818` tracks a saved connection, while actual `registerDeviceWithRelay` at `:325` deduplicates registration for the account at `:371-388`; `:677-741` constructs a device registration. Correct wording: connections contribute to registration state, but the relay registration is account/device aggregate, not proof of a distinct device registration per connection. Also Connect master flag is false at `shared/src/goatConnect.ts:6`, so do not claim this relay push path is active unconditionally.
3. `prd/connection.md:16` says “Clerk login” without the flag caveat applying to the provider; `CloudAuthProvider.tsx:11-13,29-35` makes provider configuration conditional and `cloud-session.ts:8-19` blocks the disabled Connect path. This documents implemented integration, not proof of a working mandatory login at this pin.
4. Verified: `connectHubIntent.ts:18-19` contains the quoted QR instructions; `pairing.ts:38,55,83` handles pairing URL and QR extraction; Pen caps really are 8 per relay, 12 per node, 4 per key (`apps/pen/internal/daemon/phoneslots.go:3-9`). The caps are simultaneous held slots, not a total enrolled-phone limit.

Limits: static reading of the v1 sources at 916b5ccc; nothing here was run. The orchestration table lists seams, not all 384 mobile files that import `@goat/client-runtime` connection/rpc/state modules; M-B does a symbol-level pass before replacing them.

