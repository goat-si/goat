# @goat2/client

Platform-neutral GOAT 2 client core of the Web/Desktop UI (`apps/web`); the native apps use
`crates/goat2-client-core`. Its core (`src/`) depends only on `@goat2/contracts-rs`, and its
runtime zone (`runtime/`) also on `@goat2/contracts` (see Zones below): no DOM, Electron, React or React Native. Each
client plugs its own socket into the ports in `src/ports.ts`.

What lives here today (pilot, devlog `docs/design/devlog/2026-12-07-goat2-client-pilot.md`):

- `MachineInterestCoordinator` (`src/machineInterest.ts`): per-machine Pen 2 interest holds folded to one
  `set_machine_interest` / `open_machine` stream per connection.
- `foldMachineInterest` (`src/machineInterest.ts`): the focus > visible > summary level rule the coordinator and the
  phone's socket governor share (devlog `docs/design/devlog/2026-12-09-part3-step1-client-ratchets.md`).
- `isFailedStartHold` (`src/failedStart.ts`): a card whose engine could not start reads as a failed run.

Slice 2 (devlog `docs/design/devlog/2026-12-07-goat2-client-s2.md`):

- Child subagent helpers (`src/childSubagents.ts`): the child wake header, title, status/outcome mapping, provider slug
  rule and delegated-task text, used by the web timeline and the phone's thread projection.
- Queue fold (`src/queueFold.ts`) and id-level queue tracker (`src/queueTracker.ts`): the phone's queue rules, generic
  over its draft and time type. The web's `deriveThread` keeps its own rules for now (they differ; see the devlog).
- Stored JSON over `StoragePort` (`src/storage.ts`): the web outbox persists through it.

Slice 3 (devlog `docs/design/devlog/2026-12-07-goat2-client-s3.md`):

- `utf8ByteLength` (`src/utf8.ts`): UTF-8 length without TextEncoder, with an early stop for frame caps; the phone
  wire, the phone's hot shell store and the web Memory settings use it.
- `PLAN_MODE_ENABLED` (`src/planMode.ts`): the one Plan mode switch the web and the phone both read.
- Host capability stores (`src/capability.ts`): `createOwnedFlags`, a per-environment value owned by the connection
  that set it (the phone's git pull, git text generation and remote panel flags), and `createClientWatch`, one shared
  upstream watch per client and key (the web's host_status capability hooks).

Slice 4 (devlog `docs/design/devlog/2026-12-08-goat2-client-s4-queue-unify.md`):

- Unified queue (`src/queueFold.ts`, `src/queueTracker.ts`): Web and Mobile share the fold.rs queue semantics.

Slice 5 (devlog `docs/design/devlog/2026-12-08-goat2-client-s5-subagents-outbox.md`):

- Subagent projection (`src/subagents.ts`): child completion wake classification, wake title/source/coalesced
  summary/outcome helpers, status & card-status mapping, seq-guarded child draft fold, card-vs-draft timing
  reconciliation, instance-prefix driver inference, and native subagent precedence/merge helpers.
- Outbox & confirmation (`src/outbox.ts`): platform-neutral send-first `Outbox` over `OutboxStorage`/`StoragePort`,
  `collectAcceptedClientRequestIds`, and the bounded LRU/WeakMap `ThreadConfirmationTracker`.
- Wire & frame utilities (`src/wire.ts`): shared frame narrowing types, wire size limits (`exceedsHostFrameLimit`,
  `exceedsClientFrameLimit`), `HOST_TYPES`, `TERMINAL_INPUT_OVERFLOW`, and `decodePhoneHello`.

Slice 6 (devlog `docs/design/devlog/2026-12-08-r3-client-s6.md`):

- Fleet summary/delta & visibility (`src/fleet.ts`): `FLEET_SUMMARY_FIRST_FRAME_MS`, `fleetMachineOfSummary`,
  `createFleetSummaryState` / `applyFleetSummaryFrame`, `fleetMachineBusy`, `visibleFleetMachines`, and
  `sameFleetMembers`.
- Push/1 & card-sync core (`src/cardSync.ts`): `GOAT2_PUSH_CAPABILITY`, `PHONE_PUSH_COALESCE_MS`,
  `mergeCardCursor`, `applyCardCursorCaughtUp`, `removeRemoteFromCardCursor`, `isStaleCardUpdate`,
  `isEndedCardStatus`, `cardsSettled`, `cardSnoozed`, WeakMap card revisions, `createPersistThrottle`
  (over ambient-free `TimerPort`), and launcher ownership (`makeLauncherOwnerIndex`, `launcherChange`).
- Thread live-stream & log-line sync (`src/threadSync.ts`): `appendStream`, `keepTail`, `isToolOutputKind`,
  `mergeLines`, `newestRunId`, `completedInNewestRun`, `hasCompletedItem`, `reopenedNative`,
  `outputPersisted`, `finishToolOutputMap`, `applyTextAppendUpdate`, and `threadCursorEquals`.

Slice 8 (devlog `docs/design/devlog/2026-12-08-goat2-client-s8-ws-core.md`):

- Retry ladders (`src/backoff.ts`): `backoffCeilingMs` (min(max, base * 2^n)), `fullJitterBackoffMs` and
  `createReconnectBackoff` (policy, jitter, healthy-uptime reset). The web transport reconnects with it (500 ms to 8 s,
  no jitter, reset on open and wake), the phone with Full Jitter 300 ms to 30 s; the web inbox resync, the phone's
  thread subscription resync and its supervisor retry use the same ladder.
- Inbound frames and the phone handshake (`src/handshake.ts`): `parseInboundFrame` (text, size cap, JSON object with a
  type), `acceptPhoneHello` (decode plus protocol version gate) and `createPhoneHandshake` (hello first and once,
  unknown types dropped). The phone wire and `readPhoneHello` use both; the web transport uses the parser.
- Silence deadline (`src/silenceWatchdog.ts`): `createSilenceWatchdog` over `TimerPort`, a coalesced deadline that
  frames only touch. The phone wire's 90 s host silence close and the web transport's wake probe use it.

Part 3 closing gate (devlog `docs/design/devlog/2026-12-10-p3-close-3-web-mobile-parity-gate.md`):

- Live visual fences (`src/liveVisualFence.ts`): `parseLiveVisualFenceMeta`, the one reader of a `live-html` fence's
  info string (wide, compact, quoted or bare title) for the web's ChatMarkdown.
- Core parity scenarios (`@goat2/client/testing/coreParity`, `src/testing/coreParityScenario.ts`): send, stream and
  settle; needs-you open, answer and badge clear; reconnect replay without repeats; artifact capabilities and live
  visual fences. `src/coreParity.test.ts`, `apps/web/src/coreParity.test.ts`
  run them through each surface's own folds in the fast PR gate.

Messages between threads (devlog `docs/design/devlog/2026-12-23-shared-core-cross-thread-titles-ko-address.md`):

- `collectCrossThreadTargets` and `FeedThreadTitleIndex` (`runtime/shared/turnThreadTargets.ts`): the threads a turn
  reached, with titles from the loaded feed.
- `botMentionAliases` (`src/shared/botAddress.ts`): finds a bot by its name with a Korean particle.
- `redactSecretText` (`src/shared/secretText.ts`): takes secrets out of text before it is shortened.

Zones (Part 13 P13-M1/M2, devlog `docs/design/devlog/2026-12-13-p13-m1m2-goat2-client-runtime-zone.md`):

- **Zone A, `src/`** (`@goat2/client` and its explicit `@goat2/client/<subpath>` exports): imports only
  `@goat2/contracts-rs` and its own `src/` files, builds with `lib: ["ESNext"]` and no ambient types, and declares in
  each file the part of a WHATWG global it reads (`declare const URL`, as `src/safeHttpUrl.ts` does). Ratchet
  `goat2-client-impure-imports` = 0.
- **Zone B, `runtime/`** (`@goat2/client/runtime/<path>`, one module per subpath through the `./runtime/*` export, no
  barrel): may also import `effect`, `@goat2/contracts` and `@goat2/client/<subpath>`, never DOM, React, React Native,
  Electron or `@goat2/shared`. It builds with its own `runtime/tsconfig.json` (`lib:
  ["ESNext"]`, `types: []`); `runtime/webGlobals.d.ts` declares the WHATWG globals `@goat2/contracts` reads, with a
  pinned member list. Ratchet `goat2-client-runtime-zone-impure-imports` = 0.
- `packages/client-runtime`, where much of `runtime/` came from, is deleted (devlog
  `docs/design/devlog/2026-12-23-client-runtime-wave-b-delete.md`); ratchet `client-runtime-nonshim-prod-files` = 0 keeps
  it that way. An `@goat2/shared` module that code here needs moves to `src/shared/` or
  `runtime/shared/` (P13-M3, devlog `docs/design/devlog/2026-12-13-p13-m3-goat2-client-wave2.md`).
