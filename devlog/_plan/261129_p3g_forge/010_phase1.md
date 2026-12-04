# 010 — WP1 connects the Rust lease/cache to a supervised fake helper

**Before:** the candidate has independent Node/Rust tests but no Rust→Node call. **After:** a lazy
host-owned process executes protocol v1 `pr.get` through the real stdio entry and returns a
validated, identity-matching summary through a lease. Production Inner.forge remains unavailable;
fake controls live only in test fixtures. No credentials or real providers are enabled.

Architect proposal WP1-T1..T5 is accepted. It uses a forge-local process owner instead of importing
the SDK's raw-stderr/inherited-environment child wrapper or copying its private JSONL module.
Same-architect reflection is ALIGNED after adding exact Rust u32 bounds and max/max+1 tests. The
following independent A audit is the remaining gate before production edits.

Independent A1 returned FAIL; all five findings were accepted and folded into this document. The
same architect then reported ALIGNED on bounded admission/late state, raw-wire validation,
deterministic lifecycle fixtures, production fake refusal and the 1 MiB/WP1 versus 64 MiB/WP4 split.

A2 added different-key concurrent startup, a deterministic completed-flight/two-waiter invalidation
race and min(host+10,19) priority coverage. All three were accepted/recorded; architect is ALIGNED.

**WP1 independent A3: PASS.** No new findings or blocking issues. B implements the plan in disjoint
Node (`apps/forge-helper/**`) and Rust (`crates/goat2-host/src/forge/**` plus its integration
test) packets; the main lane runs their combined vertical checks and owns provenance/review.

**WP1 C receipt:** `test-receipt.json` in this session's external evidence directory records fresh
Node 25/25, forge library 24/24, stdio integration 10/10, host clippy/fmt and all-workspace TS
typecheck success at committed head ad489d99. The tree is clean and no .dSYM exists. Full host also
ran: 526 passed/2 failed/4 ignored; both failures reproduce on unmodified base and lane E owns their
fix-forward. This distinction is carried into delivery; it is not a waiver.

**Review repair 1:** the exact-head reviewer returned GO-WITH-FIXES with four accepted P2s.
`server.ts` now needs an operation-settlement drain separate from response flush, still bounded by
shutdown's deadline; `helper.rs` must pass the original absolute deadline through startup and write
dispatch, and retain late-request kind so invalid/failed cancel acknowledgments retire the generation.
Spawned Node tests use `fileURLToPath`, including Windows/escaped paths. Each has a regression test
before the final fresh review.

## T1 — Lazy process owner and generations

- **NEW** `crates/goat2-host/src/forge/helper.rs`: one shared supervisor per HelperBackend with
  Stopped/Starting/Ready(generation)/Stopping. Concurrent first reads join one spawn + one
  version-matched initialize; only success publishes Ready. Construction/opening perform no I/O.
- The owner holds child/process group, bounded writer queue, one stdout reader and generation. Unix
  uses its own group + nice 10. Shutdown closes transferred stdin, drains within a deadline, then
  terminates/reaps the group. Document/test direct-child-only Windows behavior. Restart is lazy on
  the next admitted read after full retirement; failed requests are never replayed.
- Use an explicit **allowlisted child environment**, no forge/host token inheritance and dropped
  untrusted stderr. Detect child exit even if a descendant holds stdout open. A writer/reader/protocol
  failure marks its generation down, answers each pending call once with a fixed error and retires
  the process. Generation tags prevent an old reader answering replacement calls.
- **NEW** `crates/goat2-host/tests/forge_helper.rs`: launch the actual Node fixture entry. Prove
  lazy startup, one initialization, successful read, crash retirement and next-read restart. No
  production command/UI parameter can select fake or seed records.
  The startup race uses **different PR keys**, holds the fixture during initialize, and asserts one
  child pid and one initialize before releasing both responses; equal-key service coalescing cannot
  make this test pass by itself.

## T2/T3 — Requests, cancellation and safe fixed errors

- Numeric safe-integer IDs are unique among outstanding calls and never reused within a generation.
  Register a pending one-shot before writer enqueue. A bounded writer queue owns complete encoded
  frames so cancellation cannot leave a partial JSON write. One deadline covers startup, queue wait,
  write and response.
- Every pending call has a drop guard. Before dispatch, last-waiter drop removes/skips the queued
  request. After dispatch, drop/timeout of its last waiter sends a separately identified
  `cancel {targetId}`; the helper aborts where supported and the original request answers once.
  If the bounded cancellation queue cannot accept, retire the generation instead of claiming cancel.
  One remaining shared waiter keeps the read alive. Known late replies are ignored once; malformed
  replies or unknown unsent ids fail the generation without echoing payloads.
- Bound every queue and retained record: at most 64 service flights, 64 waiters per flight, 64 helper
  pending calls, 64 writer frames/64 MiB queued bytes and 64 retained canceled/late IDs per generation.
  A new flight/waiter/helper call over its limit returns fixed `Busy` before provider dispatch;
  per-flight waiter overflow does not create another helper call. A required cancel that cannot enter
  the bounded queue retires the generation. Late-ID overflow also retires it. Expiry/settlement removes
  retained state, and saturation tests prove no pending-map growth or cache insertion.
- `ForgeError` gains fixed SurfaceClosed/Invalidated/Unavailable/NotFound/Cancelled/Timeout/
  Transport/BackendFailed/Busy reasons as applicable. No arbitrary provider/stdout/stderr text escapes.
- **MODIFY** `apps/forge-helper/src/server.ts`: replace the pending Set with an ID-addressable map;
  reject duplicate outstanding ids without killing the original; implement cancellation, bounded
  response writes and exactly-once late completion. Shutdown's deadline covers a blocked flush too.
- **MODIFY** `apps/forge-helper/src/fake.ts`: support controllable abortable delayed reads and
  call/cancel counters. Expose those counters and crash controls only through
  `apps/forge-helper/test/fixtures/`, never production main or public UI/MCP.
- **MODIFY** `apps/forge-helper/src/{server,main}.ts`: createServer requires the caller to inject
  its driver factory. Production main has no fake factory and returns unavailable for fake even when
  fake seed fields are supplied. Only test fixtures import/inject FakeForgeDriver. Add a spawned
  production-entry negative test; direct protocol input cannot select or seed fake there.

## T4 — UTF-8 byte framing and contract validation

- **MODIFY** `apps/forge-helper/src/{framer,main,protocol,server,validation}.ts`: cap each frame
  at **1,048,576 UTF-8 bytes excluding LF** for WP1, on input and output. Read stdin as bytes, reject
  malformed UTF-8 (including split sequences), split only LF, accept CRLF/final unterminated input,
  and discard oversized input through LF. An oversized response becomes a safely framed fixed error.
  Rust enforces the same cap with bounded accumulation.
- Closed request/response envelopes reject unknown fields, non-finite/duplicate/unsafe ids and
  malformed summaries. `validation.ts` requires nonnegative safe integers for all u32 fields and
  validates optional/nullable fields exactly. Counts are integers in 0..=4_294_967_295 and PR numbers
  in 1..=4_294_967_295; JavaScript-safe values above u32::MAX are still invalid. Rust serde decodes
  PullRequestSummary and then requires
  returned host/repository/number to match the request before caching. Forward-compatible open enums
  retain their contract behavior.
- **NEW** Rust raw-wire validation in `forge/helper.rs` before serde/cache: whitelist every summary/
  actor field; require host/repository/number/url/state/title/headBranch/baseBranch/isDraft/syncedAt
  and nullable updatedAt. Optional author/count/review/check/merge/rebase fields must be absent or a
  valid value, never null. Author login is required; name/avatarUrl are required nullable strings;
  isBot is absent or boolean. Reject unknown fields, missing required fields, wrong nullability,
  fractional/out-of-range counts and wrong identity with fixed Transport and no cache insertion.
- **NEW** `apps/forge-helper/test/fixtures/raw-main.ts` deliberately writes malformed raw response
  frames directly to Rust, bypassing Node validation. Rust tests cover wrong identity, missing/null
  fields, unknown fields, invalid author/u32 and a later valid response. The invalid result is never
  cached.
- Tests cover split valid/malformed UTF-8, exact/over byte caps, output overflow, duplicate ids,
  unknown fields, negative/fractional/u32::MAX+1 values and exact-u32::MAX acceptance, wrong returned
  identity, canaries in errors/stderr and crash/timeout/late response/blocked writer/shutdown.

## T5 — Explicit cache invalidation

- **MODIFY** `crates/goat2-host/src/forge/mod.rs` and `forge/tests.rs`: retain 60 s detail,
  10 min merged and per-key coalescing. Add `invalidate(ref)` under the state lock: remove cache,
  advance key generation, detach/cancel its flight and prevent old completion inserting/removing a
  newer flight. Old waiters receive Invalidated/Cancelled, never an old value as a fresh result.
  Each read captures its key generation at admission and checks it again after every shared future
  resumes, **even if another waiter already removed the flight and inserted the cache**. Invalidation
  between two waiter completions makes the later waiter Invalidated and removes the just-written
  cache; a newer generation's flight/cache is never removed by either old waiter.
- Keep surface close and waiter-drop accounting independent. One closed surface does not cancel
  another surface's shared read. WP1 keys remain fake-only; WP2 must add account/generation identity
  before real credentials.
- Record SDK process/JSONL behavior adaptation and v1 TTL/flight sources in `docs/PROVENANCE.md`.
  `crates/goat2-host/src/lib.rs` already exposes forge; no structure edit.

## Activation matrix

1. Construct/open: zero spawn/calls. First read: one child/init and the seeded summary. Equal
   concurrent reads: one helper get. Close before poll, last-waiter drop and invalidation each trigger
   their defined cancellation and prevent cache insertion; one remaining waiter keeps the call alive.
2. At 59/60 and merged 599/600 s select cached/refetched results. Failures are never cached. An
   invalidated blocked read cannot populate or remove a newer flight.
   A deterministic two-waiter test releases their shared result, lets one resume/cache, invalidates
   before the second resumes, then starts and completes a newer read. The second old waiter gets
   Invalidated and only the new generation is cached.
3. Crash/stdout EOF/child exit/writer failure/protocol violation answer pending once, reap and lazily
   restart only on a new read. Timeout/cancel late reply produces no second response or auto-retry.
4. Wrong identity/malformed summary/unknown fields/oversized frames are fixed failures with no
   credential or arbitrary diagnostic in public errors/log/thread output.
5. Deterministic fixtures additionally activate: direct child exit while a descendant holds stdout
  open (pending calls settle, group retires, next read restarts); a full cancellation queue (retire,
  never claim canceled); cancellation racing writer dispatch (pre-dispatch skips with zero fake
  calls, post-dispatch aborts once); and direct Unix observation of allowlisted environment, child
  pgid==pid and nice **min(host+10,19)**, including an already-niced parent. Windows documents/tests its direct-child limitation without claiming
   group termination.

## Verification (C)

After preflight, with fresh cxc receipts:

- `node --test test/*.test.ts` and `tsc -p tsconfig.json` from apps/forge-helper.
- These include `PROTOCOL.md`'s revised byte framing/cancel contract and the production fake refusal.
- `cargo test -p goat2-host --lib forge::tests`.
- `cargo test -p goat2-host --test forge_helper`.
- `cargo clippy -p goat2-host --all-targets -- -D warnings`.
- `cargo fmt --check`, `git diff --check`, no .dSYM.
- Independent Terra review on the exact head, then commit/push through the relay. Cross-platform
  process behavior remains a required later gate; no live provider claim is made.
