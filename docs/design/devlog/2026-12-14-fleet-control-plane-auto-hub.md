# Automatic Fleet Hub and Bot Home

## Goal

Use existing Pen links to select the active conversation across rolling upgrades, preserve secondary histories, display the Hub's complete roster and move it safely on Hub changes.

## Baseline and decisions

Observed 2026-12-14 on branch `goat/81051a23`. Clean HEAD matched fetched `origin/goat2` at `b84fd89571f313db934613b5202f4dee31fba213`. Disk preflight and frozen pnpm installation passed.

Reported by the owner through the coordinator — an older local main shadows a live remote main. Inferred from `apps/web/src/host/cardSelectors.ts:84-112,163-195` and `apps/web/src/bot-home/poolMainBot.ts:183-239` at baseline. The existing bounded standby cannot prove complete migration. See the [design and verification matrix](../2026-12-14-fleet-control-plane-auto-hub.md).

The architecture consultation agreed on automatic bootstrap, one serialized initial assignment, retirement before learner activation, complete verified transfer, quorum and lease fencing. Incorporated the owner requirement for recent real chat activity across rolling upgrades, and addressed the reflection's late richer solo, founder availability and owner generation cases.

## Proof and remaining work

NOT RUN: implementation and release checks pending independent design audit.

First independent design audit of blob `eec77227758bd3df4c6c5596e9adb3e59e322363` failed with six P1s. Accepted all six. The amendment specifies a sealed one-operation adoption grant, deduplication import, inbound and outbound Raft checks, roster allowlisting, mapped main lookups and retained phone drafts. It tightens revision CAS and first-contact requirements too.

Observed baseline checks — 16 Web tests passed across BotChatPoolMain, poolMainBot and HubRoleControls. Chromium captured both themes for the disabled role and a local Bot Home fixture. The former rendered duplicate controls with React duplicate-key warnings. The captures establish only the baseline UI. Manifest layers passed for 65 crates.

The second design review closed the six findings and identified a new P1 on election after promotion. Accepted. Checked the pinned OpenRaft 0.10.1 single-entry membership API and specified durable joint acknowledgment before finalization. Added an A/B/C failure and recovery case.

Gate D-1 PASS, 0 P0 / 0 P1 from Codex gpt-6.3-astra high default on design blob `d7fcbe1b9c3ee80e4e74aee8a3a0fc4628bdff06`. The joint membership amendment resolved the remaining issue before any production changes. Baseline `cargo test --locked -p goat2-host-mesh --lib control_plane::tests::config_from_env` ran 2 and passed. The first filter `from_env` matched zero tests and was discarded.

## 2026-12-14 — Owner roster lifecycle

C4, shared worktree based on `024a416c230d0320251cce47311f510c0fee50ac`. Observed in GOAT 1 at `bd37d35b333b06b79ef3de8c69716730300e1510`, `apps/server/src/channels/ChannelBotProfiles.ts:33-43,63-73` preserves pending lifecycle steps and scopes lists by owner. The committed Raft mapping and revision are new.

The client projection in `crates/goat2-host-core/src/bot/commands/roster.rs` requires the installed local owner, matching Home, claim, reservation, format, node and authority. The raw local registry remains available to local management and export. Use `Host::roster_bots`, `roster_main` and `roster_bot` for fleet requests. Lifecycle publication preserves all unrelated entries in the applied map. The local archive receipt ties a removed key to the cluster, exact removal revision and session, including members renamed during an earlier move. A separate local admission ticket spans release of the transfer writer, sealing, the clean-only roster CAS and resealing. Purge requires prior CAS. Actor requests inside the operation share its writer.

Observed before publication on the baseline handler, an isolated Rust test of `list_bots_value` returned two profiles instead of one. The first integrated build stopped at a concurrent unresolved import in `core/commands/artifact_ui.rs`. Running the three focused tests against the pre-edit host-core test-support library confirmed the extra profile, an unauthorized archive and a missed creation revision. Rebuilding the library and rerunning those tests passed. The expanded harness passed five, including an unapplied learner and stale tombstone. The tests use a scratch host and actual automatic control node. A fixture now pins its host identity before binding the control record.

NOT RUN: multi-machine protected replication during a roster change, restart recovery of staged changes, and end-to-end Settings management on a separate origin. These require the integrated coordinator, transfer and client checks.

## Build and verification in progress

Implementation based on design commit `024a416c230d0320251cce47311f510c0fee50ac`.

* RED observed in the Web slice — six failures covering local and third-party collisions, invalidated owner reads, tray links and a stale send before React remount. The controls fixture rendered duplicate Hub sections with colliding React keys. The Mobile pass exposed a missing owner tuple at the channel gateway. The two new status contract tests initially dropped both fields.
* RED observed in the Raft and enrollment slices — fresh startup disabled, incorrect opt-out IO and premature joint finalization. The first combined two-host run timed out waiting for the secondary's owner after receiving membership. A subsequent run found an old physical main still selected at cutover. The automatic journal now archives the older profile, wakes the coordinator on format application and resolves the mapped owner. Selection and archive checks run separately.
* Observed on the working tree — `pnpm -r typecheck`, `pnpm lint:oxlint`, `pnpm check:i18n`, `pnpm check:ratchets` after fixing baseline overages, and `python3 scripts/check-layers.py --manifests` passed. `pnpm --filter @goat/mobile test --maxWorkers=3 src/features/goat-bot/ BotsTabScreen` passed 1,495 in 160 files. 42 focused Web unit tests and six Chromium cases passed. Light and dark fixture captures show the originally disabled panel, the eligible switch, Current Hub and the selected main and member conversations.
* Reported by implementation leaves — `cargo test --locked -p goat2-control --quiet` passed 171 tests, control-plane mesh 28 and host control_plane_raft 5. Peer, remote dispatch and WS router runs passed 64, 45 and 44. The public status contracts and generated bindings passed focused checks. First isolated host-bot archive tests passed 8/8, including long history, claims, queued work and interrupted activation.
* Observed locally — the focused rolling-upgrade host-bot test passed in 38.72 seconds in a direct test build linked to this tree's Cargo dependencies. Two independent on-disk hosts and OpenRaft nodes ran through discovery, enrollment, Pool projection, full replication and an online one-voter change. The test substitutes in-process authenticated delivery. This is separate from proof over Pen.
* NOT RUN: final combined suites and exact-head audits. Local Release simulator tooling is absent. The remote baseline Release attempt was interrupted when a conflicting simulator job appeared. No simulator screenshot yet.

## 2026-12-14 — Owner archive management and concurrent roster edits

Observed at `48bbaa148b3d1435d7febd4cb9d3b44b271cba42` with the new regressions in a direct Rust test build. The host-core harness accepted an archive with another writer admitted and the local Settings snapshot omitted an archive from before Hub initialization. The first `auto_roster` run had 6 passes and 2 failures.

The editor now checks outstanding tickets and acquires exclusive admission before staging. It retains the gate through sealing, roster publication and the final acknowledgment. Transfer admission refuses an unsealable roster revision. The desktop cards feed keeps eligible archived profiles in Settings after removal from the active roster. Remote lists, work events and dispatch retain the active projection. A receiptless upgrade archive requires generation 1, an archived matching local bot thread and an unused logical and physical identity. A stale receipt cannot fall through to that path.

Observed with cached dependencies and direct `rustc --test` builds. The isolated baseline with this slice and the mesh roster helper compiled into the test module passed 10 `auto_roster` tests. The WebSocket build passed 5 cards tests including live archive, reconnect and deletion. The transfer build passed 3 transfer tests and a scratch solo probe using the bot service, a held writer and successful create, archive and restore through revision 4. The transfer probe preceded the final extraction of roster publication into the mesh helper. `pnpm check:ratchets` passed at 91443 / 91495 host-core lines. Scoped `rustfmt --check` and `git diff --check` passed.

NOT RUN: combined Cargo suites with concurrent changes, multi-machine replication failures during publication and a rendered Settings pass. No new Cargo builds were queued.

## Independent reviews and repairs

Pushed candidate `48bbaa148b3d1435d7febd4cb9d3b44b271cba42` matched the remote. Both independent reviews failed with zero P0s. The Astra reviewer found eight P1s and the Grok reviewer found four. The corrections below are in verification. No approvals carry forward to a different SHA.

* A fresh desktop retries initial bot creation after an election only when the record still has a single founding voter and the profile store is intact. The late upgrade can reacquire a sealing lease while its local writers remain frozen. Both regressions failed on missing authority or profile and passed after the change.
* A lost replica changes the required receiver set by committing a new dirty revision. The two-machine owner can mark a revision unprotected without allowing takeover. A storage check reproduced extra permanent archives for ordinary updates. Verification now uses the bounded spool and a disposable fold, retaining a second archive only for an actual installation.
* Restored histories retain stop holds, queue revision, the session clear boundary and a scoped channel parent. Publication can recover an interrupted link only when the inode and generated temporary name match. The channel regression observed a missing parent before the change and passed across two moves afterward.
* The active roster and Settings archive projections are distinct. An exclusive writer serializes the roster edit through both seals and the commit. A receiving peer checks the sender's lease without gaining a grant. An immediate actor permit retains the admitted write across the mailbox gap.
* Rank counts actual human inputs and session results and takes a second sample under the writer barrier. Fixed, fallback, receipt and watchdog lines are excluded. A quiet Web card receives the new authority after an identity-matched roster read. Mobile can use its existing authorized secondary socket. Web tests reported 360 passes, Mobile 1,473, client-runtime 698 and channel contracts 17 after the changes.
* `cargo test --locked -p goat2-host --test fleet_auto_hub` passed with the production peer router, delivery identity and daemon response fixtures. It covered the older founder, newer chat and member, real Raft admission, list and switch, wrong key, revoked peer, wrong role, stale watch and stale generation. This did not run the external Go daemon.
* The base advanced to `32cec457f673e4979bbc1871c3198297ca1f6c5f`. The lane integrated it in `43349f1e39`, retaining the deferred tab selection and the scoped main reference. No merge to the integration branch or CI labels.

### Integrated correction checks

* A new post-move input reproduced an unknown outcome while a scheduler permit was already admitted. The actor now retains the write ticket until the run settles. Observed the rebuilt two-host `auto_hub_rolling` test pass in 56.52 seconds, including the new addressed turn, both main histories, the active member and the reversed voter set. A first attempt to check readiness at ten seconds was shorter than the previous lease's required monotonic wait. The check now waits for the actual lease and ready owner within a bound based on that lease and keeper cadence.
* The founder profile retry and missing sealing lease failed as expected before the fixes and passed in the combined build. The original fixed-notification ranking and lost-clear-marker regressions failed on the earlier host-bot binary and passed after filtering and preserving the marker. A committed learner previously received unauthorized on a read-only fence check of the owner. The fixed control test confirms both a live token and rejection of a stale one without granting ownership.
* Observed `cargo fmt --all -- --check`, `cargo clippy --locked --all-targets -- -D warnings`, layer manifests, workspace TypeScript and six Chromium cases pass during integration. After integrating the new base the 160-file mobile selection passed 1,500 tests and 57 Web files passed 373 tests. Host, control and contract library suites passed 110, 141 and 168 tests respectively during the ongoing wider run.
* Validation uses a fake engine and disposable Pen daemon responses. No personal account, production data, channel credentials or live conversation was used. File transfer currently bounds a manifest to 128 MiB and an individual blob to 32 MiB. Unsettled approvals and nonportable webhook or shell-gated tasks can prevent a verified transfer. Phone draft retention covers route changes and unmounts within the same process.

## Recovery, startup and readiness

At pushed `7607fa022809dc77250334cc8217d2baf4b99206` Grok reported zero P0 and P1 findings. Astra reported three P1s. All three were reproduced before repair. The actor's immediate permit refusal retained a ticket and receipt, an interrupted restore activated local state before the roster commit, and an original archive disappeared after the Hub returned.

* The refusal now drops the retained turn when there are no pending starts and resolves the waiting receipts. Restore records the exact session, timestamp, generation and revision and publishes the mapping before activating a local profile. Discovery and the first coordinator pass remember eligible original archives even if Settings is never opened. The rebuilt combined run passed 14 roster and two actor cases. The roster tests simulate refusal, cancellation and the returning generation.
* The integrated automatic Hub selection, transfer, journal and archive selection passed 26 cases including a real two-node Raft move and a new addressed turn. The library run at the preceding candidate passed contracts 168, control 141, host 110, bot 258, channels 263, core 605, peer 64, ports 321, scheduler 58, Slack 40 and WS 483. A mesh socket test waited for FIN before draining a maximum frame. Reading concurrently retained the frame assertions and the rerun passed 308 tests with one ignored.
* An isolated paired Release run reproduced a live-lease refusal on the first model update. A new scratch solo test failed with the same refusal. The coordinator now asks the normal keeper on first reconciliation. A never-leased solo can also ask it inside write admission. All writes still require the quorum fence. The new test and the two-host rolling upgrade with handover passed together. The phone seeder also omitted the required ownership tuple. It now waits for a ready local main and its answering lease before applying the model and sending the fenced seed. All 27 harness tests passed.
* The phone WS reviewer exercised a temporary two-host router probe with a phone connected only to the secondary. It read the Hub main and member profiles, subscribed and paged through the remote history, rejected a stale send, persisted the current send on the owner and denied a subsequent read after downgrade. This used simulated Pen daemon responses. The committed Web fixture covers the third peer, retained quiet card, missing member, parked draft and both destinations after a return.
* A null control record in the new disabled Settings fixture crashed both Chromium themes. The client now treats it as absent. A separate run caught a fixture update before the demo host mounted. Waiting for the app controls before applying the snapshot fixed that race. All six Chromium cases passed with disabled, eligible and current Settings states and main and member screenshots. The latest scoped Web rerun passed 351 cases and the shared policy/status rerun passed 16. Workspace typecheck, oxlint, i18n, formatting and the 65-crate layer check passed.

NOT RUN: a real account upgrade, a ten-machine physical fleet, loss of a voter during an external provider effect, and live credential migration. Credentials stay on the original machine. These fixtures use isolated hosts and synthetic conversations. Exact publication SHA, subsequent review verdicts and simulator evidence belong with the PR.

## Protecting a former owner and recovering roster operations

At `30847a9017069d3159be50434a1f9034f7edfd73` the branch matched the remote. The stock isolated `scripts/mobile-paired-e2e.ts --platform none` passed with the built host, CLI, bridge and Dev Pen. Replay seeded five threads and a GOAT Bot conversation, then the host stopped and its run directory was removed. The rebuilt suites passed 259 bot and 610 core tests with one core ignore. All 55 targeted host integration tests passed and the two-desktop test passed again for the check receipt. All 22 changed contract tests passed. Mobile passed 1,500 cases, client runtime 698 and channel contracts 17. A disposable Rust harness exercised the production rank comparator and linked control state for fleet sizes two through ten, rotating the newest member and reserving the same candidate ID twice for each peer. This covers ordering and reservation collisions at those sizes. The end-to-end transport fixture used two desktops.

Both independent reviewers reproduced the lifecycle gap on this revision. An interrupted restore followed by an unrelated creation hid a mapped member. Astra also identified the stale member write path on restart. In the new regressions an unaddressed member write succeeded, both cancelled lifecycle cases listed two profiles against three roster entries, and an archived but mapped member could be staged for installation.

* The durable assignment, written before admission, now requires a working automatic record for bot reads, edits, scheduled effects and turn admission after restart. This also covers the interval before the handle is installed. Ordinary personal threads and a fresh, unassigned opt-out keep their existing behavior.
* The installed owner uses the same lifecycle writer to recover an exact interrupted archive or restore before an unrelated edit can advance the revision. A stale or ambiguous receipt blocks changes. A dirty revision can finish replication before recovery. Intermediate snapshots may carry an archived member for that purpose. Election sampling, online migration, adoption, offline candidate validation and installation must reject an incomplete roster.
* The first restart check passed with control disabled and with a failed handle. The devlog records the successive candidate checks. Only reviews on the final published SHA count for publication.

NOT RUN: Release Hermes iOS Simulator on `30847a90` in this lane. Final simulator verification is assigned to the coordinator. No CI labels, merge or screenshot waiver.

The rebuilt restart test passed with explicit unaddressed send, archive and output checks, preservation of the original conversation and a successful unrelated personal thread. The intermediate archive test passed both verification modes and rejected staging. The roster lane reported 18 passing regression tests, including reopen and unrelated creation. The production source ratchet measured 91,475 of 91,495 core lines. Clippy flagged an oversized closure error in edit admission. The guard now uses direct conditional admission.

## PR #6039 merge and Mobile compiler follow-up

Merged `origin/goat2` at `75f3f8969170b0f2a1146a5bcfb49e70e0c85e9e` into the existing branch in `4d370795fa273b5a28720cb5e7eea7e3ae1bf694`. The only conflict was two independent additions to `packages/goat2-client/src/hostClient/core.test.ts`. Kept both the pooled outbox and terminal subscription tests. All 35 cases in that file passed.

At `066655277086ef373e196570d6585f2f3424af26`, `pnpm --filter @goat/mobile test src/reactCompilerCoverage.test.ts` failed on three files. Metro reported a state mutation and three manual memoization errors. Correcting the callback dependencies exposed another compiler limitation in the conditional inside the ensure request's try block. The promise now routes rejections to the same failure handler. The destination guard remains live at send and answer time. Pool routes use a consistent external-store snapshot. The draft editor owns mutable picker state and exposes cached render views.

The merged tree passed all 2,031 compiler cases with no bailout exceptions, 26 draft and outbox tests, and Mobile typecheck after the frozen install refreshed the local native package. The merged FFI, Mobile transport, host ports and terminal suites passed 564 tests with two optional external terminal tests ignored. No simulator run in this follow-up. The coordinator owns Release Hermes verification on the pushed revision.

## PR #6039 bundle follow-up

Reproduced both failures on `02b6f3d67667b5e4f4d00b3f1ea1db9e245598d5`. The first frame for threads with a terminal drawer measured 2,960,337 B gzip and the Media Studio facade measured 18,542 B. The build report put the split picker in the initial graph and the mask painter directly in the Studio feature. Both static-import regressions failed before deferral.

The first split passed on that base. Integrating the new Terminals workspace at `bb53137d1d4b8b31dd6ceab9fc1e5653aebb3677` raised the drawer case to 2,961,438 B. An experiment changing the Machines path import was insufficient and was reverted. The full-screen visual overlay was another static import even though the inline viewer only mounts the dialog on demand. Its new isolation assertion also failed before the fix. The three overlays now use the existing deferred surface and load-failure toast. Retry reloads the chunk and dismissing a failed load closes its owner.

Observed `pnpm --filter @goat2/web build` and `node apps/web/scripts/check-entry-bundle.mjs` pass at 2,958,898 B and 16,963 B gzip, respectively for the terminal-drawer first frame and Media Studio. No budget, manifest or isolation exceptions changed. The entry isolation and catalog tests passed 10 cases, and 424 affected Web tests passed. The Studio test enters the painter from a gallery edit and checks Escape and focus return.

Six Chromium checks passed for full-screen visuals, split search, shortcuts, desktop and narrow split views. Earlier runs revealed that tests excluded a text × and accidentally clicked the SVG close button. They now select a thread row. The Inbox assertion uses its accessible landmark. Vite logged ResizeObserver notifications during the full-screen test. The frame became visible, closed and left the inline visual available.

### Combined build with Bot Connectors

Merged `344f96a0a0f350b6954dc5b09d8d3600bc4ba80a` (#6032) before publication. The Web layer check caught an upward import from the first loader helper and the Workspace file had grown past 1,000 lines. The split picker now loads through the workspace registry. It and the full-screen viewer share the shell's deferred dialog failure handling. Media Studio owns the painter import, reports a failed load by toast and only renders it against the requested source. Keeping the import outside render also resolved the compiler bailout.

The combined branch exceeded the count of Rust files over 1,000 lines. Moved the 82-line Pool join loop and 218 lines of Raft caller verification and stream handling into sibling modules. A source comparison confirmed both blocks verbatim. The instruction-only UpdateBot patch now passes `connectors: None`, leaving connector policy unchanged. No cap or allowlist changes.

The final combined build measured 2,958,569 B gzip for the terminal drawer and 17,034 B for Media Studio. The 14 bundle-checker cases, 10 isolation and catalog cases, 429 Web cases and six Chromium cases passed. The Mobile catalog check passed all 10 cases and Web i18n reported 11,282 keys and zero problems. Ratchets passed at 91,473 of 91,495 host-core lines, 134 of 134 large Rust files, zero Web compiler bailouts and zero new frontend layer violations. The generated contract drift test passed without regenerating files.

## PR #6039 paired Mobile route crash

The Release Hermes simulator worker reported a maximum update depth error on opening Bot Home after pairing to `e1aef718e342ceb1f01446755df26291c9a6748a`. The new `apps/mobile/src/features/goat-bot/GoatBotRouteScreen.pool.test.tsx` runs in the Mobile release compiler project. It mounts the real route, Home selection, member lookup, preview, visit, query and kept-answer hooks with an isolated Effect registry, simulated host responses and a child chat renderer that only displays the selected thread.

* Before the fix both main and member routes threw the reported React error. The test supplied a stable atom per serialized host request. The per-computer bot cache received 55 alternating owner-scoped and ordinary results in each case. Both readers observed the same cache and wrote their own result back on each change. The existing owner snapshot already retained identity on duplicate frames, and the source selection returns an existing environment.
* Making the scoped roster live-only stopped the loop in isolation. One unwanted ordinary preview write remained. Pooled previews now rely on their roster even on a direct Hub connection. The route reads one active conversation. Query inputs and chat references stay memoized, and a logical member selection survives physical ID changes.
* The compiled test exercised direct, secondary-only and returning Hub status, repeated status, visit writes, disconnect and standalone access. Both pooled paths produced zero shared roster writes. The ordinary standalone route retained its answer once. All 155 focused tests passed across 11 files.
* NOT RUN: Release Hermes simulator in this lane. The coordinator owns the paired rerun. The rendered regression uses the Metro iOS compiler settings and a DOM renderer.

## PR #6039 network handover integration

Integrated #6049 at `aecfc19d87b435f6ec663a52eb2b554a22b74cb7` with `c68373c69e6a5791ca1e469c64548c75e5214516`. The five conflicts covered the composer, chat screen, roster, session and outbox tests. The live Hub roster keeps live-only retention. Sending and answering require both the current connection's handler and the current Fleet owner. The last confirmed history can remain visible during revalidation of that destination. It cannot authorize a send or supply a local fallback for a missing Hub.

Extended the incoming tests to exercise pooled drafts too. The initial integration retained an obsolete upload after refusal, let a different displayed history unlock a reconnecting editor, and lost refusal information while the Pool route was unavailable. The merged behavior binds draft recovery to the generation and logical owner, closes the old picker on refusal, and restores only local attachment leases after the pairing check. Normal Hub changes still require deliberate draft transfer. The new cases and both parents' draft, session and route cases passed together in a focused 82-test run. The coordinator owns simulator verification.

The focused review of `fc526a35397dc3f0f350dc2ab4981f56d67307d2` found one P1 and one P2. Reproduced both before editing. Logout or pairing retirement could leave an unresolved mounted draft available after the shelf sweep, including when an earlier owner was recorded. A refused pooled member could stay on Loading. The mounted editor now registers its own unconfirmed retirement guard. The roster keeps the refusal label without resolving a destination. The four failing cases passed in a rerun of all 61 tests across the three affected files.
