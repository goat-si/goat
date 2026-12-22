# Wave 22-R: turn control, delivery, contracts, images and steer order in the shared Rust client

## Goal

The native iOS and Android apps can take turn control, uncertain delivery, work item images, per-machine cache clearing and
steer order from the shared Rust client. A host restart no longer looks like a revoked phone to that client, and a steer no
longer splits a streaming ACP reply in the middle of a word. Five lane branches land on `goat2` as one squash. Calling the
new exports from the app screens is later work.

## Baseline & Audit Evidence

Baseline `84ee147b17` (`goat2`, 2026-12-22). Reported by the lanes: each branch passed its own review.

| Lane | Tip | Carries |
|---|---|---|
| R1 | `0d4490c120` | stop, steer, follow-up, compaction, provider wait, tool call visibility |
| R2 | `040024f9d7` | uncertain sends, queued bot messages, attempts cut off by a steer, child wakes |
| R3 | `ed6ca7119c` | revocation only on `unlisted`, inbox approval options, HTTPS Pen ports, macOS `check-host` |
| R4 | `d14302718a` | work item image list, cache sizes and clearing per machine |
| R5 | `975379cbf9` | ACP steer boundary, shared steer order |

- Observed: all five merges were free of conflicts, and no file is changed by more than one lane.
- Observed: `packages/contracts-rs/schema/HostFrame.schema.json` also changed on `goat2` after R3 branched. Git merged it, and
  the contracts drift test confirms that it matches the Rust types.

## Decisions

1. **Merge commits on the branch, one squash on `goat2`** (owner). The lane history stays readable in the pull request.
2. **No integration fixes** (integrator). Every gate passed on the plain merge, so the branch adds only this entry.
3. **Simulator capture instead of a waiver** (integrator). `ConversationCacheSmoke.swift` and `build-goat-pen-rs.sh` count as
   mobile production files in `.github/scripts/pr-evidence.cjs`, so the final head needs an iOS Simulator capture.

## Verification Proofs

Observed on the merge tip `3c3db6bd3b`, Linux, with `umask 022`, unless a line says otherwise.

- `cargo test` for `goat2-contracts`, `goat2-client-core`, `goat2-client-ffi`, `goat2-client-cache` and `goat2-engine-acp`:
  3541 passed, 0 failed, 1 ignored. This includes the contracts drift test.
- `cargo test -p goat2-host-core`: 689 passed, 0 failed, 1 ignored.
- `cargo test -p goat2-host` for `inbox_approval_options`, `inbox_feed`, `inbox_frames`, `agent_grants`, `bot_runtime`,
  `bot_provider_fixes` and `board_bot_collab`: 159 passed, 0 failed, 1 ignored.
- `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo fmt --all -- --check` and `pnpm -r typecheck`: clean.
- `generate-bindings.sh --check`: passed. `test-kotlin-ffi.sh --fetch-kotlinc`: 647 checks, 0 failures.
- `check-discipline.ts`: 0 findings. `check-ratchets.ts`, `check-layers.py` and `check-frontend-layers.py`: passed.
- `smokeSources.test.ts`: 2 passed.
- Reported by a macOS task on the same commit: `build-goat-pen-rs.sh check-host`, `check-macos` and
  `generate-bindings.sh --check` passed, the Swift smoke test included.
- Independent review of `3c3db6bd3b`: PASS, no P0 or P1.
- The three flaky tests named in the lane reports did not fail in these runs.
- CI run links are in the pull request, because a link added here would change the commit that the run covers.

NOT RUN: the full CI suite (`lane=full`), an Android app build, and builds of the native iOS app.

## Open Gaps

- **P2, needed before users see the R3 fix.** Both native apps still treat a plain 4401 as a revocation, so a phone can stop
  reconnecting after a host restart. Observed at `3c3db6bd3b`:
  `apps/mobile-ios/Sources/Core/Transport/LiveGoatCoreClient+Transport.swift:380`,
  `apps/mobile-ios/Sources/Core/Transport/LiveHostRpcSessionCoordinator.swift:302`,
  `apps/mobile-android/app/src/main/java/si/goat/mobile/core/rpc/LiveHostRpcSessionCoordinator.kt:123` and
  `apps/mobile-android/app/src/main/java/si/goat/mobile/core/rpc/LiveGoatCoreClientRuntimeSocketLifecycle.kt:285`.
  Next step: revoke only when the refusal reason is `unlisted`.
- P3 from the review, for the app lanes:
  - An uncertain message is still resent automatically until an app calls `set_hold_uncertain_outbox_messages(true)`.
  - `clear_all_caches` leaves the favicon cache and the Pen direct addresses to the app.
  - The Android usage mapper drops the new image fields `source`, `state` and `viewedImagePath`.
  - After the last retry, an uncertain send reports the reconnect as its error and no longer says that the retries ran out.
