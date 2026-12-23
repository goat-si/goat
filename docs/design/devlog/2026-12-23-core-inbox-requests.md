# Shared Inbox requests: one list, one request state (Wave A3b)

## Goal

A phone paired with several computers lists every open request once, answers it on the computer that asks, and never
answers another request than the one on screen. iOS, Android and Web take the rules from one place.

This change is the shared half (PR A). The iOS and Android apps adopt it in PR B and are not touched here.

## Baseline & Audit Evidence

Baseline `ca14ee31d9258f6f96d235be2ecc35e719cbda02` (`origin/goat2`, 2026-12-23). Inferred from reading code there:

| Finding | Evidence |
|---|---|
| iOS keeps one map by bare request id. A hub's summary replaces the owner's entry, and the hub's next list removes it | `apps/mobile-ios/Sources/Core/RPC/LiveGoatCoreClientFrames+Ingestion.swift:536` (P1-3) |
| Android rebuilds one map by request id from all lists, so the last list wins | `apps/mobile-android/app/src/main/java/si/goat/mobile/core/rpc/LiveGoatCoreClientFrames.kt:721` (P2-1) |
| A hub names the request of a question, an approval and a decision in `dock`, always shortened. Only a resend is whole. Other kinds have no request id | `crates/goat2-host-ports/src/bot/decisions.rs:252` |
| The hub's item id is one per computer, thread and kind, so it stays the same for the thread's next request | `crates/goat2-host-ports/src/bot/decisions.rs:340` |
| A list item has no field for what a secret request wants. iOS reads `secret.kind` and falls back to a plain value | `crates/goat2-contracts/src/decision.rs` (`DecisionItem`), `apps/mobile-ios/Sources/Features/Inbox/LiveGoatCoreClientInboxFrames.swift` (`parseInboxSecretRequest`) |
| The host takes only accept and cancel for a handoff, and only resend and dropped for a resend | `crates/goat2-host-core/src/core/actor/resolve.rs:184` |
| `LiveInboxThreadRequests.kt` is not on the baseline. It was read at `6b1304d6af` on `pr/android-native-beta26` | git history |

## Decisions

- Each computer's list stays its own. Rows, lookups and answer targets are computed from all lists, so arrival order and
  removals cannot change them.
- The best record of one request is a whole one, then the asking computer's own, then a fixed order by environment id.
- A summary hides beside any item the asking computer itself lists for that thread. If that computer lists nothing for the
  thread, the summary stays, because the hub may know of it first.
- An answer needs the request id from the row, from the thread, or from an item id that belongs to that one request. The item id of
  a summary is not enough.
- One request id found on two computers is refused as ambiguous unless the computer or the thread is given, also when one of them
  is disconnected.
- A listed secret request is read from its thread first, also from the asking computer.
- An approval that names no choices offers the standard ones, session included, as the contract says.
- A closed request stays closed while a late list still shows it. Loading it again is possible.
- Secret values never pass through the shared code. It names the kind of answer only.
- Web takes the matching rule and the owner-only rule (`@goat2/client/inbox-requests`). It now also matches a summary that the
  host cut with "…".
- Web has one host and its own dock, so nothing there can use the joined list, the answer table or the request state. Shipping
  them unused fails `check:ratchets`. Their TypeScript twins live in `packages/goat2-client/src/testing/` and run in the shared
  vectors only. They move out when a TypeScript client takes them.
- "acceptAlways" is not offered for an approval, because the host refuses it (`resolve.rs`, `RequestKind::Approval`) although
  the Codex engine names it for some approvals.
- Review round 1 (independent, read-only, at `92da4f5f16`) returned two P1, three P2 and four P3 findings. An answer that named a
  closed request could go to the thread's next one, and a request could not leave "resolved" while it was still open (a
  handoff that was taken over, a queued answer that was refused later). All nine are fixed, each with a shared vector or a
  test.
- The `cxc` command is not installed on this machine, so the phases ran by hand and this entry is their record.
- Review round 2 (independent, read-only, whole diff at `b864f4b77c`) returned PASS with no P0 or P1. Its two P2 and three P3
  findings were fixed afterwards with vectors or tests. No reviewer has read those last changes, because two rounds are the
  limit.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/core-inbox-dedup-state-machine` | Shared-Core Wave A3b | this entry | code `eededbc001f09fd9d2ec9eb7ea957438a60cdd25` (2026-12-23), then this entry only |

## Verification Proofs

Observed at `eededbc001f0` on `goat2` `3972fc0cb3`, on Linux (2026-12-23):

| Command | Result |
|---|---|
| `cargo fmt --check -p goat2-client-core -p goat2-client-ffi` | exit 0 |
| `cargo clippy -j 1 -p goat2-client-core -p goat2-client-ffi --all-targets -- -D warnings` | exit 0 |
| `cargo test -j 1 -p goat2-client-core -p goat2-client-ffi --no-fail-fast` | exit 0, 1,472 passed, 0 failed, 0 ignored |
| `pnpm --filter @goat2/client test` | exit 0, 3,873 passed |
| `vitest run --project unit --project unit-compiled src/inbox (apps/web)` | exit 0, 70 passed |
| `pnpm check:parity` | exit 0, 0 findings |
| `pnpm -r --workspace-concurrency 1 typecheck` | exit 0 |
| `node scripts/check-discipline.ts origin/goat2 HEAD` | exit 0, 0 findings |
| `python3 scripts/check-layers.py --manifests` | exit 0 |
| `pnpm check:frontend` | exit 0 |
| `native/goat-pen-rs/scripts/generate-bindings.sh` | exit 0, Swift and Kotlin bindings hold the new functions |
| `pnpm check:ratchets` | exit 1, one item: `host-core-src-lines` 88,367 of 88,000 |

- The `check:ratchets` failure comes from the base `3972fc0cb3`. This branch changes no file under `crates/goat2-host-core`, and every
  other ratchet passes.
- Two independent reviews (Opus 5.6, high). Round 1 found two P1, and all its findings were fixed. Round 2 read the whole diff at
  `b864f4b77c` and passed with 0 P0 and 0 P1. Its two P2 and three P3 findings were fixed afterwards, and no reviewer has read
  those last changes.
- `scripts/disk-preflight.sh` reports this machine as not ready, because kache and the OpenSSL headers are missing. These crates
  build without them, and the lane was cleared to build here.
- NOT RUN: iOS and Android builds, a live phone with two computers, Web browser tests, `check:entry-bundle`, and CI.

## Open Gaps

0. The host refuses "acceptAlways" for an approval that names it. Web still offers it there. When the host takes it, the answer
   table here has to offer it again.
1. iOS and Android still use their own rules until PR B.
2. The iOS secret card relied on the listed kind. With this module it has to load the thread first.
3. After an answer goes to the asking computer, a hub's older summary can show for a moment once that computer has nothing else
   listed for the thread. A row that names the answered request reads as resolved. One without a request id does not.
