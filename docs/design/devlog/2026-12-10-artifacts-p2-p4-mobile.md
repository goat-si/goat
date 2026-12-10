# Artifacts P2-P4 cores and mobile Artifacts

## Goal
Lane Artifacts-P2-4 (Part 7): P2 `PublishedSnapshot` redaction review and fail-closed revocation, P3
`IsolatedTextCompletion`, P4 owner-device E2EE offline snapshots, and the mobile Artifacts experience (list, viewer,
versions, pins, offline badges). Design and scope: [artifacts-p2-p4.md](../artifacts-p2-p4.md).

## Baseline and audit
Baseline `origin/goat2` `ae4ef4568cd` (2026-12-10). Already landed: the store (pins, 25-pin cap, holds, quota, KV
floor; #4947, #5016), the render route and storage bridge, the web Artifacts page and the phone read policy
(`artifact_list`, `artifact_get`, `artifact_read_text`, `artifact_render_open`). Missing: any mobile artifacts UI,
any pin command on the wire, and all P2-P4 code (only the publishing design in `artifacts-publish.md`). The lane brief's
`part7/artifacts.md` is not in the repository; the brief itself was the spec.

## Decisions
- P2-P4 are pure cores in `goat2-host-assets` (`artifact_snapshot/`, `artifact_ai.rs`) with records in
  `goat2-contracts`; no product path calls them yet (design doc section 6). No network client exists for publishing;
  `GOAT2_ARTIFACTS_PUBLISH_ENDPOINT` is off by default.
- P3 needs proof from the driver: `EngineFactory::text_completion_isolation` (admission) and
  `generate_text_isolated` (the launch re-checks itself), both default-refusing. Only Claude implements them.
- Revocation lists: created only with a new store (published) or by an explicit `create_offline(dir, key_epoch)`
  (offline); OS file locks around every read and write; a missing list fails closed.
- Mobile: pins go through a new `artifact_set_pinned` command, which needs `orchestration:operate` on a phone and is
  desktop-only for another machine. Phones render artifact text in the existing Visualize web view instead of the
  host render URL, because the Pen media proxy (`apps/mobile/modules/goat-pen/go/media_proxy.go`) does not forward the
  frame CSP. So phones get no `window.goat.storage`.
- The mobile list reads every page at the host's 100-per-page cap (the first draft asked for 200, which the host
  refuses; the mocked tests had hidden it).
- A subagent (Codex `gpt-6.1-terra` xhigh) built the wire command, phone policy and client-runtime methods
  (`5d40c2b88de`..`f6cfc7e0313`); the lead built the rest and moved the pin's phone scope from read to operate.

## Review
Codex `gpt-6.1-terra` xhigh, read-only, two rounds.
- r1 (BLOCK): P1 a public `init()` could recreate a lost revocation list; P1 revocation updates raced across handles;
  P1 Claude's proof was taken apart from the launch. P2: stale detail and pin answers on mobile, no paging, a stale
  Pinned group, multi-line secrets underreported. All fixed in `14cdb845a3`.
- r2 (BLOCK): P1 losing the whole offline folder recreated an empty list. P2: malformed list pages read as empty, and
  pin answers were applied after a reopen. All fixed in `97502a9119`. No third round (the owner's rule is at most two).

## Verification proofs
RED first (each guard removed or made fail-open, its test fails, restored, all pass):
- P2/P4 cores: list fail-open, skipped owner review, skipped isolation, header outside the AEAD, recreated list, no
  file lock, no launch-time check: each fails its own test. The old multi-line rule could not be shown red: the shared
  ruleset already reports a PEM block line by line, so that change is defensive.
- Mobile: pin cap off by one, cached shown as live, cache key without content hash, offline list not from cache, no
  open guard, pin not updating groups, pin answer after reopen, malformed page accepted: each fails its own test.
- Subagent: the new fixture made `cargo test -p goat2-contracts --test roundtrip` fail on the baseline (43 passed,
  2 failed) before the frame existed; `session.test.ts` failed before the methods were registered.

Final runs on the head that adds this devlog (Rust unchanged since `97502a9119`), macOS (mac-studio):
- `cargo fmt --all -- --check` and `cargo clippy --workspace --all-targets --locked -- -D warnings`: exit 0.
- `cargo test -p goat2-host-assets -p goat2-contracts -p goat2-engine-api`: exit 0 (host-assets 204 passed, 1 ignored).
- `cargo test -p goat2-engine-claude --lib`: 106 passed. `cargo test -p goat2-host-ws --lib phone`: 36 passed.
- `cargo test -p goat2-host-core --lib artifact`: 14 passed. `cargo test -p goat2-host --test artifacts_ws --test
  artifacts_mcp`: 11 + 6 passed.
- `pnpm -r typecheck`, `pnpm check:ratchets`, `pnpm check:i18n` (0 problems), `python3 scripts/v1-lift.py --check`
  (0 problems), `node scripts/check-discipline.ts origin/goat2 HEAD` (0 findings): pass.
- Mobile `vp test run` of `src/features/artifacts`, `catalogs`, `reactCompilerCoverage`, `dependency-graph`,
  `hermesRuntimeSafety`, `LibraryTabScreen`: 1800 passed. Client-runtime `session.test.ts`: 26 passed.

NOT RUN: Linux and Windows runs of the new Rust tests (post-merge on the other OS); the full mobile and web suites
beyond the files listed; any load proof (no new fake-child deadline test; the concurrent revocation test uses threads
and file locks).

## Active branches/SHAs
| Branch | Owner | Scope | Tip (date) |
|---|---|---|---|
| `goat2_artifacts-p2-p4-mobile-ux` | Lane Artifacts-P2-4 | P2-P4 cores, pin command, mobile Artifacts | see the PR (2026-12-10) |

## Open gaps
- No product path calls P2, P3 or P4 yet; the root keys have no home in the host secret store; mobile caches
  plaintext copies, not P4 envelopes (design doc section 6).
- Phones get no `window.goat.storage` until the Pen proxy carries the render CSP.
- The worktree's `target/` is 17 GB, over the 15 GB lane budget (kache trims it; nothing was deleted by hand).
