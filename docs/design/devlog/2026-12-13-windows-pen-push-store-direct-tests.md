# Windows Pen: push store journal and direct-network tests

## Goal

Two Windows defects filed by the Devin Windows E2E audit, fixed and proved on native Windows:

- #5557: a Windows relay with `PEN_PUSH_STORE_PATH` cannot start its push store; `NewPushService` fails with
  `truncate <store>.journal: Access is denied.`
- #5579: the Pen daemon test package is not Windows-portable; one status test expects a non-Windows feature list and
  the direct-candidate test panics the whole test binary.

Done means: the push store starts, appends, rolls back, compacts and replays after a restart on Windows as it does on
Linux and macOS (functional parity; power-loss durability of the snapshot rename is not claimed, see Decisions); the
daemon's direct-network tests follow the Windows relay-only rule instead of failing or panicking; `go test ./...` in
`pen/` on Windows fails no test that passed before, and Linux CI (`PR Pen (Go)`) stays green.

Class C4 (persisted push-store state on disk; durability ordering must not change).

## Baseline & Audit Evidence

Baseline `origin/goat2` 4433615fea (includes a99696f0cc, sharded opt-in CI). Native Windows 11 Pro x64 (10.0.26200),
Go 1.26.0 windows/amd64 (the version `pen/go.mod` pins and CI installs).

Observed now (RED, baseline tree):

- `go test ./internal/relayserver -run TestPush -count=1`: 8 failures, all `relayserver: push store ...push.json:
  truncate ...push.json.journal: Access is denied.` (TestPushSeenReopenFailureRecoversLazily,
  TestPushStoreCompactionDoesNotBlockNotifyOrStats, TestPushStorePersistsOwnershipAndReplayState,
  TestPushNotifyReplayAfterRestartRefused, TestPushStoreDurableBeforeAck, TestPushCompactionKeepsTriggeringChange,
  TestPushFutureDatedNotifyReplayAfterRestart, TestPushJournalInteriorCorruptionRefused).
- `go test ./internal/cli`: TestPushFromEnv fails with the same truncate error (`relaypush_test.go:84`), the
  production path that builds the push service from `PEN_PUSH_STORE_PATH`.
- `go test ./internal/daemon -run '^(TestStatusNamesTheBoundInviteFeatures|TestTheInviteAnswerCarriesTheNodesDirectCandidates)$'`:
  the first fails on the trailing `"direct.serve/1"`; the second logs `direct: not listening on [::]:0: connections on
  this network are off on Windows` and panics `not an ip:port` at `pen/internal/daemon/clientops_test.go:330`,
  ending the package binary.

Root causes (inferred from code, confirmed by a scratch probe on the same machine):

- Go 1.26 `syscall.Open` on Windows: with `O_APPEND` and without `O_TRUNC` it drops `GENERIC_WRITE` and grants
  `FILE_APPEND_DATA` only, so `SetEndOfFile` (`File.Truncate`) on that handle is denied. `push.go` opens the journal
  and the dedupe (`.seen`) file that way (`openJournalIOLocked`, `openSeenIOLocked`) and truncates the same handles in
  `compactStoreIOLocked` (truncate to 0, run at every start), `rollbackJournalIOLocked` and `rollbackSeenIOLocked`.
  Probe: append handle `Truncate(0)` -> `Access is denied.`; an `O_WRONLY|O_CREATE` handle -> `WriteAt`, `Truncate`,
  `Sync` all succeed.
- Second Windows defect in the same store, found while reading it: `compactSeenIOLocked` writes the new dedupe file
  with `writeFileAtomic` (temp file + `os.Rename`) while `seenFile` still holds the target open. Go's Windows
  `os.Rename` is `MoveFileEx(MOVEFILE_REPLACE_EXISTING)` and Go opens files without `FILE_SHARE_DELETE`, so the
  replace is refused while the handle is open. Probe: rename over the open file -> `Access is denied.`; after
  `Close` -> succeeds. At startup `seenFile` is still nil, so this only bites the runtime compaction `notify` triggers
  (`push.go:909-914`): on Windows the `.seen` file would never compact and every attempt counts a save failure.
- #5579 is test-only. Windows is relay only by design (`docs/design/pen-lan-off.md` rule 3; `relayOnly` in
  `pen/internal/daemon/direct.go`), and `statusFeatures` lists `direct.serve/1` on Windows (`boundinvite.go:23`,
  contract "Direct listener" v1.17). The tests assume a non-Windows host; `netip.MustParseAddrPort(DirectAddr())`
  panics when no listener exists. Two other daemon tests parse `DirectAddr()` the same way
  (`directaddrs_test.go:59`, `mdns_test.go:119`; both listen on loopback, which Windows allows).

Other Windows failures in the same baseline, out of scope (POSIX modes, symlink privilege, OpenSSH, macOS plist
paths; the class #2191 tracks), recorded so the after-run can show nothing new fails:
`internal/cli` TestMeterStateIsKeptAcrossRestartsAndABadFileStopsTheRelay, TestServeSavesTheMeterLastAndReportsAFailedFinalSave,
TestAFailedMeterSaveIsRetried, TestServeReportsBothAServeFailureAndAFailedFinalSave,
TestSSHConfigWritesAnExactNodeIDBlockPerMemberWithoutConnectionReuse,
TestSSHConfigKeepsEveryNameBlockAsItWasEvenANameThatEqualsANodeID, TestThePlistKeepsAnExecutablePathWithMarkupCharactersExact,
TestSSHConfigInstallKeepsASymlinkedConfigAndUninstallKeepsKnownHosts; `internal/daemon`
TestAccountRoomKeyPerPeerFreshnessAndDurableState, TestAccountRoomKeyTwoDesktopReplicationAndMeshWidePhoneRevocation;
`mobile` TestTheCacheIsBoundedExpiresAndIsClearedOnUnpair.

## Plan

Fix 1, #5557, `pen/internal/relayserver/push.go`:

1. `openJournalIOLocked` and `openSeenIOLocked` open with `os.O_WRONLY|os.O_CREATE` (no `O_APPEND`), mode 0600 and
   `Chmod(0o600)` unchanged. A comment says why: a Windows append handle cannot be truncated.
2. `appendJournalIOLocked` writes with `p.journal.WriteAt(b, p.journalSize)`; `appendSeenIOLocked` with
   `p.seenFile.WriteAt(b, p.seenSize)`. The size counters already are the last known-good length and every write,
   truncate and compaction of a file runs under its mutex (`journalMu`, `seenIOMu`), so the explicit offset replaces
   the implicit end-of-file position; the OS file pointer is no longer used. Rollback and compaction keep their
   order: write, sync, then advance the counter; snapshot before truncating the journal.
3. `compactSeenIOLocked` closes `seenFile` before `writeAtomic(seenPath)`, then reopens. A failed write leaves
   `seenFile` nil, the existing transient path: the next `appendSeenIOLocked` reopens lazily, and the old file is
   intact on disk until the rename replaces it.
4. The test hook in `push_internal_test.go` that reopens the seen file drops `O_APPEND` (Go's `WriteAt` refuses
   append handles on every OS).
5. (A-gate r1 P1) `compactStoreIOLocked` sets `journalSize = 0` as soon as `Truncate(0)` succeeds, and a `Sync`
   failure after that truncate marks the journal broken (`journalBroken`, the policy `rollbackJournalIOLocked`
   already applies to a failed rollback): the store answers `errPushStore` (503) to every later change until a
   restart, so no append can land at a stale offset (a zero-filled hole that the next start refuses as interior
   corruption) or on top of an uncertain on-disk length. On disk the journal is then either empty or holds only
   entries the durable snapshot already contains, the state a crash between the snapshot rename and the truncate
   leaves today, so the restart replays cleanly. A `Truncate(0)` that fails leaves the length unchanged; compaction is
   retried at the next entry as today.
6. One more optional test hook beside `writeAtomicHook` and `openSeenHook`: `syncHook func(*os.File) error`, used by a
   `syncIOLocked` helper at every journal and dedupe-file `Sync` (append, rollback, compaction), nil in production. It
   lets the tests inject real `fsync` failures.

Regression tests (internal, `pen/internal/relayserver`), each RED on Windows before the fix:

- Journal append whose `Sync` fails: the change is refused, the file is cut back to exactly the last good length, the
  store is not broken, the next change lands at that offset, and a restart has the good changes and not the refused
  one.
- Journal append whose `Sync` and rollback `Sync` both fail: the store refuses later changes until a restart; the
  restart replays every acknowledged change.
- Compaction whose post-truncate `Sync` fails (r1 P1): the triggering change stays applied, later changes are
  refused, the restart starts (no "journal is corrupt") with every acknowledged change. RED with `WriteAt` alone.
- Dedupe append whose `Sync` fails: the notify is refused, the file is cut back to the last good record, the next
  notify is accepted, and after a restart only acknowledged events are duplicates.
- Seen compaction with the dedupe file open succeeds, counters match the rewritten file and the next notify appends
  at the right offset; a compaction whose atomic write fails before the rename leaves the old file intact, the next
  notify reopens lazily, and a restart remembers every acknowledged event. The seen-rename RED is shown on Windows
  with the truncate fix applied and the close-before-rename change held back, so it is not masked by the startup
  failure.
- The 8 existing `TestPush*` and `internal/cli` TestPushFromEnv turn GREEN.

Fix 2, #5579, `pen/internal/daemon` tests only:

1. TestStatusNamesTheBoundInviteFeatures keeps its exact-list comparison and appends `"direct.serve/1"` to the
   expected list when `runtime.GOOS == "windows"` (the product rule, checked against the real platform).
2. TestTheInviteAnswerCarriesTheNodesDirectCandidates on Windows asserts the relay-only result for the same
   `[::]:0` configuration: no listener and an invite answer with `"direct": []`. Elsewhere it keeps its candidate
   assertions. It never binds a non-loopback address on Windows, so no firewall prompt.
3. A `directPort(t, n)` test helper parses `DirectAddr()` with `netip.ParseAddrPort` and fails the test with the
   address on error; it replaces the three `MustParseAddrPort(…DirectAddr())` calls so a missing listener is an
   ordinary failure, never a package panic.

Verification (native Windows, Go 1.26.0, scratch caches, host variables scrubbed):

- RED on 4433615fea (above), GREEN on the branch: `go test ./internal/relayserver -run 'TestPush' -count=1 -v`,
  `go test ./internal/cli -run '^TestPushFromEnv$' -count=1 -v`, the daemon selectors above plus the two other
  `directPort` callers, and the new tests.
- Repeat: `go test ./internal/relayserver -run 'TestPush' -count=20`.
- `go test ./... -count=1` in `pen/`: the failing set is a subset of the baseline set (the out-of-scope list above).
- `gofmt -l`, `go vet ./...`; `GOOS=linux` and `GOOS=darwin` `go vet` of the touched packages.
- Linux: `PR Pen (Go)` (`ci:pen`: gofmt, vet, `go test ./...`) green on the exact PR head. No Rust changes, so no
  `ci:rust-test`.

## Decisions

- Explicit offsets (`WriteAt`) over a Windows-only branch or a second truncate-by-path handle: one code path on every
  OS, no reopen-by-path race, bytes on disk unchanged (no migration). A-gate r1 found no lock gap: every write,
  truncate and counter update of a file runs under its mutex, and startup loads before the service is published.
- A-gate r1 P1 (stale `journalSize` after a post-truncate `Sync` failure) resolved by plan item 5: fail closed
  (broken until restart) instead of continuing on an uncertain length.
- A-gate r1 P2 (`writeFileAtomic` ignores a failed directory open/sync, `push.go:1372-1374`; on Windows a directory
  handle's flush is unverified and its error is ignored): out of scope, fix forward if needed. This change claims
  Windows functional parity (start, compact, roll back, replay after a restart), not identical power-loss durability.
- A-gate r2 (same reviewer, continued): NEAR-PASS, no P0/P1. Its P2s are folded into the tests: restarts read a copy
  of the files as they are on disk (`restartFromDisk`; `Close` would compact first), raw file lengths are asserted,
  and a record refused after a failed rollback flush is not assumed absent. Partial-write injection (a short
  `WriteAt`) is not covered: a real short write cannot be produced without wrapping `*os.File`.
- Three existing crash tests (`TestPushStoreDurableBeforeAck`, `TestPushCompactionKeepsTriggeringChange`,
  `TestPushFutureDatedNotifyReplayAfterRestart`) "crash" by leaving the first service open. A dead process has its
  handles closed by the OS; on Windows the live handle blocks the second service's replace of `.seen`. They now call
  `relayserver.CrashPushService` (`export_test.go`, test-only: `closeFiles()`, no flush, compaction or save), which
  changes nothing on disk on any OS.
- Scope amendment after A-gate r2 (test-only): the daemon package run on the baseline with only the panicking test
  skipped (`-skip '^TestTheInviteAnswerCarriesTheNodesDirectCandidates$'`) showed 24 failures, 20 of them the same
  #5579 cause (tests of the macOS/Linux direct-network rules run under Windows rules: tailnet binds loopback behind
  `tailscale serve`, LAN is refused, mDNS is off). #5579's title and impact ("the panic ... can hide subsequent
  results") cover them, so they are fixed in the same change: `asNonWindows(t)` (`serve_test.go`) runs those tests
  under non-Windows rules when their listeners are faked or on loopback and mDNS runs on `mdns.MemoryBus`
  (`tailnetFounderFn`, `lanNode`, and eight tests that build their own node); the three tests that bind a real
  `[::]:0` listener skip on Windows (`skipWildcardListenOnWindows`, `direct_test.go`); `directPort(t, n)` replaces
  every `MustParseAddrPort(DirectAddr())`. `startMDNSNode` stays as it is because the Windows-rule tests use it.
  The other four daemon failures are not direct-network and stay open (Open Gaps).
- Fix the `.seen` rename in the same change: same store, same platform rule, and #5557's expected behavior is that
  the store "initializes and compacts" on Windows.
- #5579 branches on Windows semantics where Windows has a behavior to assert; only the three tests that need a real
  wildcard listener skip on Windows (scope amendment below).

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/b5b8a500` | Windows Go Pen E2E fix lane | #5557, #5579 | base 4433615fea; f747d66fb1 tests + seam, 3eccecabcf store fix, 9a54d25701 daemon tests (2026-12-13) |

## Verification Proofs

All on native Windows 11 Pro x64, Go 1.26.0, `pen/`, host variables scrubbed, scratch Go caches.

- RED, 4433615fea: the runs in Baseline above. Full `go test ./... -count=1`: 4 failing packages (`internal/cli` 9,
  `internal/daemon` 4 with the last one panicking, `internal/relayserver` 8, `mobile` 1). Daemon with the panicking
  test skipped: 24 failures.
- Step 1, f747d66fb1 (sync seam + 6 fault-injection tests, store unchanged):
  `go test ./internal/relayserver -run TestPush -count=1` -> the 6 new tests and the 8 #5557 tests fail with
  `truncate ...push.json.journal: Access is denied.`
- Step 2 (uncommitted intermediate: `O_WRONLY|O_CREATE` + `WriteAt` only) -> 6 failures, each for its own cause:
  `TestPushCompactionFlushFailureRefusesChangesUntilRestart` (`journalSize 239 broken false file 0`, the A-gate P1),
  `TestPushSeenCompactionReplacesTheOpenDedupeFile` and `TestPushSeenReopenFailureRecoversLazily`
  (`rename ...push.json.seen.tmp-... push.json.seen: Access is denied.`), and the three crash tests (same rename
  error from the second service).
- Step 3, 3eccecabcf: `go test ./internal/relayserver -run TestPush -count=1 -v` -> 34 PASS;
  `-count=20` -> `ok` (40.6 s); `go test ./internal/cli -run '^TestPushFromEnv$' -count=1 -v` -> PASS.
- Step 4, 9a54d25701: `go test ./internal/daemon -count=1 -v -run` the 2 #5579 tests, the 20 hidden direct-network
  failures, the other `directPort` caller and the `TestWindows*` rule tests as controls -> 25 PASS, 3 SKIP (the real
  wildcard binds), `ok`.
- `gofmt -l` clean and `go vet` clean for `internal/relayserver` and `internal/daemon`.
- Full `go test ./... -count=1` on 9a54d25701 -> 17 packages `ok` (16 on the baseline); failing: `internal/cli` 8
  (the baseline 9 minus TestPushFromEnv), `internal/daemon` 3 (both account-room-key tests and
  TestServiceDialEndsWhenTheDaemonStopsUnderBackpressure, all failing on the baseline too), `mobile` 1 (same test as
  the baseline). No test fails that passed before. The daemon package now takes 151 s instead of 437 s.
- `GOOS=linux` and `GOOS=darwin` `go vet ./internal/relayserver ./internal/daemon ./internal/cli` -> exit 0.
- Linux: `GOOS=linux CGO_ENABLED=0 go test -c` for `internal/relayserver`, `internal/daemon` and `internal/cli` on
  9a54d25701, each binary run from its package folder under WSL2 (Linux 6.6, x86_64) with `-test.count=1` -> `PASS`
  for all three.

NOT RUN: macOS test runs (vet only); `PR Pen (Go)` CI (pending, PR not open yet).

C-gate (2026-12-13, on 3ded3a2b83): xai/grok-4.7 xhigh PASS and anthropic/claude-opus-5-5 xhigh PASS, no P0/P1.
Grok ran `go test ./internal/relayserver -run TestPush` and the focused daemon set; Opus ran the same plus a
mutation check with `go test -overlay` (reverting the compaction-flush fix fails
TestPushCompactionFlushFailureRefusesChangesUntilRestart; reverting close-before-replace fails
TestPushSeenCompactionReplacesTheOpenDedupeFile). Fixed forward: the `maybeCompactStoreIOLocked` comment (no retry
after a post-truncate flush failure), the crash-test comment, this entry. Not taken: clearing `journalBroken` after a
later good compaction (nothing compacts while the journal refuses changes, until `Close`); running the three
wildcard tests on Windows with a faked listener (they cover LAN advertisement Windows never runs; #5579 allows the
skip). Accepted: a dedupe compaction whose write fails now reopens the file lazily, so a second failure in a row
answers that notify 503 where the old handle would have appended.

## Open Gaps

- The out-of-scope Windows test failures listed above remain (#2191 class; the second account-room-key test fails at
  `account_room_key_test.go:342`, "partitioned A did not fail closed"), plus one the panic hid:
  TestServiceDialEndsWhenTheDaemonStopsUnderBackpressure (`servicedial_test.go:393`, "the writer never got going":
  the test expects more than 4 MiB of loopback buffering). Next step: Windows issues for these, separate from
  #5557/#5579.
- Power-loss durability of `writeFileAtomic` on Windows (directory flush) is unverified.
