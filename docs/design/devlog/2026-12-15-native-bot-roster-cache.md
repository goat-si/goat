# A sealed Bot roster for returning mobile users

The selected computer can show verified Bot names and avatar references before its open asks or live
roster arrive. The linked app stores the projection once, sealed in the existing Rust conversation
cache. The old SQL key holds a small receipt. Losing either half yields a miss. A cached row supplies
no chat destination, membership, grant or send authority.

## P · Follow-up to #6074

The C4 plan on `goat2_native1215_cache` used `b64506f7a36dc3e5165dfe8b71dc933d422a1bf6` as its base.
`git rev-parse HEAD origin/goat2` matched at planning time. The scoped plan is recorded at
`147a2b16c3`. The coordinator granted implementation after the roadmap audit and owns the simulator,
PR and merge. No startup, transport, roster UI or chat changes.

GOAT 1 at `916b5ccc1b2`, checked from Git objects, already filters hidden and deleted rows, validates
pairing and expires at seven days in `apps/mobile/src/features/goat-bot/keptSummaryStore.ts:14-24,89-99,142-170,198`.
In that folder `keptSummaryPersistence.ts:32-73,130-155,219-229` covers independent invalidation and
bearer, relay and hub credentials. `useOfflineBotSummary.ts:84-100` reconciles different credentials.
These lifted behaviors stay in place. Pen, safe custom avatar paths and native storage are GOAT 2
additions. No further v1 source lift.

Part 12 sources were the [cache](2026-12-12-p12-10-client-cache-wal-suspension.md),
[lifecycle](2026-12-12-p12-15-conversation-cache-lifecycle.md) and
[linking](2026-12-13-p12-link-goat-pen-rs.md) records. There is no `docs/lanes/PART12.md` at the base.
The base's `apps/mobile/src/connection/runtime.ts:672-702` already selects the optional native module.

## A · One content owner and two independent invalidation paths

The architect accepted R01–R05 with the SQL receipt replacing the proposed duplicate content.
Revision 2 captured the lease before asynchronous pairing proof and retired prior content on failed
receipt publication. The coordinator required sealing before the native boundary. The independent
revision 3 review found three P1s. Revision 4 included seal and digest rejection in retirement,
protected scoped SQL purge markers from LRU eviction, and tracked same-key Pen re-pairing through
`pairedAt`. The architect confirmed alignment and the independent re-audit returned PASS.

## B · Implementation at 54534213b84ef9d5896a659ed079e76cef8a6746

Mobile paths below start at `apps/mobile/src/`. Bot files are in `features/goat-bot/`.

- **R01.** Reuse `crates/goat2-client-cache/src/store.rs:9-26,61-74,139-185` and
  `crates/goat2-client-ffi/src/cache.rs:802-851`. Both Expo hosts already support exact reads,
  replacement, enumeration and bounded removal, with suspension handled by their existing queues.
  No ABI, schema, binding, dependency or additional database. The real Rust lifecycle test is
  `crates/goat2-client-ffi/tests/conversation_cache.rs:412`.
- **R02.** `connection/conversation-cache.ts:51-76` separates the versioned roster tuple
  `["bot-roster",1,id,scope]` from two-string thread keys. Both environment clear paths recognize
  it. The scope is an existing credential digest or a Pen route and proof digest pair.
  `persistence/pairedDisplayCache.ts:133-154` seals the environment, owner digest, durable fence,
  original timestamp and projection with the installed display key. The owner digest binds the
  observed account, environment and exact validated pairing. The display generation and resume
  epoch also fence pending operations in memory.
- **R03.** `keptSummaryStore.ts:17-29,98-112` retains only visible bot ID, role, name, avatar,
  optional color and canonical host-managed photo path with associated crop. No image bytes,
  thread IDs, instructions or asks go into the roster. The existing media resolver still needs
  an available image. Pool owners and waiting pool routes stay live-only. The hook subscribes
  to the selected display and pool state in `useOfflineBotSummary.ts:144-191,264-323`.
  `useMobileBotRoster.ts:238-242,295-320` continues to use full answers for membership and chat.
- **R04.** `keptSummaryPersistence.ts:108-169` writes a compact `{nativeRoster:1,readAt,digest}`
  at the existing SQL key before saving the ciphertext with sequence equal to readAt. The digest
  covers the sealed bytes. A mismatched sequence, digest, owner, fence, future timestamp or age
  of seven days or more cannot publish. Valid v2 answers remain readable until a live replacement.
  An absent or partial bridge retains v2 writes. An older app may discard an unfamiliar receipt
  and start cold. Its later v2 replacement takes precedence. SQL loss cannot revive a native orphan.
- **R05.** `keptSummaryStore.ts:133-146,223-265,290-346` revokes synchronously and drains work
  before completing a purge. Errors keep the marker pending. The SQL sweep and secure-store
  invalidation protect relaunch. Deferred pruning removes native orphans after SQL expiry or
  downgrade. Hard wipe means logical removal and durable denial. No claim of physical WAL erasure.
  The selected read overlaps SQL and exact native reads with both marker probes and waits for
  permission before opening. One scope permits early display. Multiple scopes still reconcile
  the newest matching pair. No second keychain proof or thread fetch is needed.

## C · Review and verification

The five baseline files passed 105 tests. With the regression cases in `1debdfde26` the unchanged
implementation failed five and passed 105. The failures covered missing native content, both scoped
clears, marker eviction and same-key re-pairing. The initial fix in `a115705309` passed 121 focused tests.

Independent Astra review blocked that head. All three P1 findings and the ordering P2 were reproduced
at `718a8236a3` with four failures and 46 passes in `keptSummaryPersistence.test.tsx`.

1. An invalidation read could fail before replacement cleanup. The failure handler now includes
   marker reads and retires the previous publication on failure.
2. Failed SQL fallback deletion could skip native retirement. Both operations now settle independently.
3. A delayed v2 insert could outlive Settings clear. Both storage paths now register admitted
   writes with resume retirement. Both check persisted timestamp ordering before replacing a roster.

Astra round 2 returned PASS on `54534213b8` with no remaining or introduced P0/P1. The four cases
are in `keptSummaryPersistence.test.tsx:1626-1711`. The focused five files then passed 125 tests.
The main lane ran the checks. Reviews were static.

## D · Evidence and limits

Commands below exited 0 unless marked otherwise. The final implementation is `54534213b8`.
The closing commit updates this note only.

| Check | Observed result |
| --- | --- |
| `pnpm --filter @goat/mobile test --maxWorkers=6` | 1,134 files, 10,836 passed, 0 failed, 1 skipped. The opt-in Fleet measurement at `connection/fleet-perf.test.tsx:438` was off. |
| `pnpm --filter @goat/mobile test --maxWorkers=2` with the five files below | 125 passed, 0 failed or skipped |
| `pnpm --filter @goat/mobile typecheck`, `pnpm check:ratchets` | Both passed after the review fixes. Ratchets scanned 11,985 files. |
| `pnpm -r --workspace-concurrency=3 typecheck`, `pnpm check:i18n` | 21 package checks and 9 locales passed on `a115705309`. Only mobile code and this log changed afterward. |
| `cargo test --locked -j 4 -p goat2-client-cache -p goat2-client-ffi` | 91 passed, 0 failed or ignored on `a115705309`, including suspension, reopen and targeted retirement. No subsequent Rust change. |
| `cargo clippy --locked -j 4 -p goat2-client-cache -p goat2-client-ffi --all-targets -- -D warnings` | Passed on the same Rust sources. Zero dSYM bundles. |
| `cargo fmt --all --check`, `pnpm lint:oxlint` on changed mobile files, `pnpm check:frontend --changed b64506f7a3`, `python3 scripts/check-layers.py --manifests` | Passed |
| `node scripts/check-surface-parity.ts`, `node scripts/check-discipline.ts b64506f7a3 HEAD` | Zero findings |

The focused run included `keptSummaryPersistence.test.tsx`, `useMobileBotRoster.hydration.test.tsx`,
`useMobileBotRoster.perf.test.tsx`, `connection/conversation-cache.test.ts` and
`persistence/pairedDisplayCache.test.ts`. The first three live under `features/goat-bot/`.

The installed-adapter fixture in `keptSummaryPersistence.test.tsx:1589-1624` uses real SQLite,
Node AES-GCM and a synthetic bridge. For 32 profiles the v2 SQL payload was 2,342 bytes and the
receipt was 117 bytes. This measures the legacy SQL row only. The ciphertext is stored separately
in Rust. The test observed one native load per restore. Three runs, each with three warm-ups and
20 measured deliveries, gave median times of 0.126, 0.176 and 0.177 ms for v2 and 0.128, 0.175
and 0.172 ms for sealed storage. The timings show no consistent speedup. The scheduling test at
line 1501 proves the native read overlaps both invalidation probes without decrypting before permission.

NOT RUN: Device latency, paired Release Hermes simulator proof, Android device tests and hosted CI.
The coordinator owns app evidence and landing. No native binding generation was required.
