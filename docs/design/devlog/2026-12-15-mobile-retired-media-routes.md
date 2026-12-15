# Mobile: retire a signed-out account key's media routes

## Goal

After sign-out, no media request dials with the retired account phone key: its loopback media routes stop, its
streams in flight are cancelled, a registration that was under way is refused, and a machine paired again (or given
back its own key) never reuses an account-key URL. Self-paired playback and every other phone key's routes keep
working. No new network flow, no key material logged.

Lane: goat2_native1215_media from 696514abc4 (goat2_native1215_hints, frozen). Approved scope (parent, 2026-12-15):
media_proxy.go and tests, GoatPen native modules and index.ts, penHttpTunnel.ts, mobileCloudSession.ts, their tests,
this devlog.

## Baseline & Audit Evidence (read at 696514abc4; origin/goat2 1a2c5cf6f5 has no change to these files)

- apps/mobile/modules/goat-pen/go/media_proxy.go: RegisterRoute (:222-273) keeps the *mobile.Identity; a refresh of
  the same node+service+path swaps it (:237-241); routes leave by LRU at 64, UnregisterRoute (unused by JS) or Close.
  serveHTTP (:348-) runs each request under its own reqCtx/cancel and dials with the route's identity copy.
- apps/mobile/src/connection/penHttpTunnel.ts: registeredMediaProxyUrls is keyed nodeId:path (:1316, :1344) and is
  cleared only by resetPenHttpAfterResume (:263-273). loadPenNodeOptions reads the key by target.phoneKeyRef (:464).
- apps/mobile/src/features/cloud/mobileCloudSession.ts signOut: retires the key (identity queue, first step) and prunes
  machines; touches no media state.
- Hint effects of a retired-key media dial on the Go-owned cache (relay win drops raced candidates, reservation
  contention, entries learned under the retired key outliving sign-out) disappear once such dials stop.

## Plan

Selective retirement is safe because every route and every live stream knows its phone identity
(mobile.Identity.NoisePub, a public key) and every request has its own cancel; a phone public key is never reused by
another key.

1. media_proxy.go: a package-level retired-phone set (bounded, 32 public keys, process lifetime) and a registry of
   live proxies. RetireMediaPhone(noisePub) (gomobile: (int, error)) validates the key (32 bytes base64url), adds it
   to the set, then for each live proxy under its mutex removes the routes whose identity has that public key and
   cancels that key's streams in flight; it returns how many routes and streams it stopped. RegisterRoute refuses a
   retired identity (and a refresh to one). serveHTTP registers each stream (public key, cancel) under the proxy
   mutex before it dials and refuses (410) when the key is retired, so a request that looked its route up just before
   the retirement cannot start. Lock order: retire takes the set lock, releases it, then each proxy mutex; a stream
   start takes the proxy mutex then reads the set (no cycle).
2. GoatPen native (Swift, Kotlin): AsyncFunction retireMediaProxyPhone(noisePub) on the io queue/executor calling
   PenbridgeRetireMediaPhone; no proxy instance needed (it may not exist yet). index.ts wrapper returns the count, or
   null on an older native build.
3. penHttpTunnel.ts: the route map is keyed nodeId + phoneKeyRef + path and remembers the phone key ref; a
   per-phoneKeyRef generation is read before a registration and the URL is tracked only if it did not move;
   retirePenMediaRoutesForPhone({phoneKeyRef, noisePub}) raises the generation, drops that ref's URLs and calls the
   native retire. Nothing global: no evictPenTunnelSessions, no other ref's URLs.
4. mobileCloudSession.ts signOut: the queued key-retirement step reads the key, derives its public key through the
   bridge (bounded, 2 s; the delete happens regardless), deletes the key, and resolves to the public key; after a
   successful delete the media routes of that key and ref are retired (injected dependency, default
   retirePenMediaRoutesForPhone), before the machine prune. A failure is reported in the sign-out error; a failed key
   delete retires nothing (the key may be used again).

Tests (red first): Go media_proxy_test (retire removes only that key's routes and cancels only its stream; a
registration after retire and a refresh to a retired identity are refused; another key's route plays on; a request
that looked up before the retire cannot start); penHttpTunnel unit (map keyed by phone ref; retire drops only that
ref and calls native; a registration finishing after retire is not tracked); mobileCloudSession (sign-out retires the
account key's public key and ref after the delete and before the prune; delete failure retires nothing).
Gates: go test (goat-pen go), vp test for the touched files and the full mobile suite once, typecheck, discipline;
Android Kotlin compile on lidge as before; iOS compile by the parent.


## Plan review: REJECT; stopped (2026-12-15)

Independent plan review (codex gpt-6.3-astra xhigh, read-only, task thr_a22f7504edf516f7de5c2d08610eb030) answered
REJECT with P1s and no P0. The parent's brief said to stop and report the risks when the fix is not safe within the
approved files; several P1s need files outside that scope, so nothing was built. Verified here (read-only):

- media_proxy.go:233-245 dedups on node+service+path only, so two phone identities share one URL and a refresh
  rewrites its owner (media_proxy_test.go:465-485 asserts that). Retiring by owner either breaks a self-paired
  route or leaves an account-era URL working under the self key. Needs a dedup that includes both public keys.
- state/assets.ts:277-300 (atom family keyed by nodeId + relativeUrl) and lib/environmentMediaUri.ts:112-138 (state
  keyed by sourceUrl + nodeId) hand back an already resolved URL before peekPenMediaStreamUrl is consulted:
  outside the approved files.
- The tunnel fallback GET (penHttpTunnel.ts:577-592 -> http_tunnel.go:219-225 -> session_pool.go:328-354) can queue
  and retry a dial with a key loaded before the retirement: outside the approved files (session_pool.go,
  http_tunnel.go).
- Sign-out ordering also needs penMachines.ts (prune before repopulation), outside the approved files.

Reviewer's preferred direction for an expanded scope: a native process-wide account generation captured before the
key read, tagged on routes, streams, registrations and pooled/fallback dials, rotated on a successful key delete,
with the self-paired key separate; dedup by phone and node public keys; JS URL caches keyed by phone ref and
generation (assets.ts, environmentMediaUri.ts); account media disabled on native builds without the retire call.


## Revised plan (option A approved by the parent, 2026-12-15)

Approved files only: apps/mobile/modules/goat-pen/go/media_proxy.go (+test), session_pool.go, http_tunnel.go (+tests),
GoatPenModule.swift and .kt, apps/mobile/modules/goat-pen/index.ts, apps/mobile/src/connection/penHttpTunnel.ts,
apps/mobile/src/state/assets.ts, apps/mobile/src/lib/environmentMediaUri.ts, apps/mobile/src/features/cloud/
mobileCloudSession.ts, apps/mobile/src/connection/penMachines.ts, their tests, this devlog. No protocol change, no new
dial: retirement only removes, refuses and cancels.

**Owner generations (Go, session_pool.go).** A process-wide map owner -> generation, where owner is the phone key
reference the request was made with (an opaque label such as the account's secure-store key name; never key
material). PenOwnerGeneration(owner) int64 reads it (no I/O). RetirePenOwner(owner) int raises it and stops that
owner's older work: request ops registered with it (Op.stop: closes the session in use, wakes its pool wait), pooled
node pools whose dial was started for it (cancels the dial attempt, closes their idle sessions), and its media routes
and streams (below). SetOpOwner(op, owner, gen) error tags a request op before its call and fails when gen is not
current; exchange refuses a stale owner before each acquire and before a retry, and drops the tag when it ends; the
tag table is bounded and pruned of finished or stopped ops. Other owners (self-paired keys) are never touched.

**Media proxy (media_proxy.go).** RegisterOwnedRoute(id, node, service, path, owner, gen): refused unless gen is
current; the dedup key adds the phone and node public keys, so two identities never share a URL (the existing
same-URL-across-identities test becomes an independent-URLs test) and a refresh is only for the same identity.
Routes keep owner and gen. serveHTTP enrolls the request (owner, gen, cancel) under the proxy mutex before waiting on
the stream semaphore, refuses a stale owner (410) there and again after acquiring it; RetirePenOwner removes that
owner's routes and cancels its enrolled requests in every live proxy (proxies register at creation, before
publication, and leave after Close). Lock order: owner map (released) -> proxy mutex; never the reverse. defaultProxyDial
rechecks the request context after closeIdleForNode and before attempt.Dial and closes the attempt synchronously on
cancel. RegisterRoute (unowned) keeps its behaviour for callers without an owner.

**Native (GoatPenModule.swift/.kt, index.ts).** Function penOwnerGeneration(owner) (sync, Go map read) and
AsyncFunction retirePenOwner(owner) on the io queue/executor; registerMediaProxyRoute uses RegisterOwnedRoute and
fetchToSink/upload call SetOpOwner when the options carry owner and ownerGen. index.ts: penOwnerGeneration(owner):
number | null and retirePenOwner(owner): Promise<number | null> (null: older native).

**JS (penHttpTunnel.ts).** Every request reads the JS owner epoch (per phone key ref, survives
resetPenHttpAfterResume) before its first await and the native generation before it reads the key; both travel with
the request (owner, ownerGen). After any await, a moved epoch rejects the request (no result returned, cached, tracked
or fallen back to). The media URL map is keyed node + phone ref + path and remembers its epoch; peek ignores entries
of an older epoch. In-flight fetches and registered URLs are tracked per ref (not dropped on resume) so that
retirePenMediaOwner(ref) can, on any native: raise the JS epoch, drop that ref's URLs, cancel that ref's in-flight
requests (cancelOpen) and unregister its proxy URLs; then on a native with RetirePenOwner it also retires the native
generation (bounded wait). Older native: the JS part only, reported as such (limit: a stream already being served
and a dial already queued for it can finish).

**URL caches (assets.ts, environmentMediaUri.ts).** PenAssetFileKey's Equal/Hash and the environmentMediaUri state
include the phone key ref and the JS owner epoch, so a restored or re-paired machine and a new account under the same
ref never reuse a retired URL.

**Sign-out (mobileCloudSession.ts, penMachines.ts).** The cutoff is taken synchronously when signOut starts. The
identity-queue step deletes the key and, only if that succeeded, awaits retirePenMediaOwner(account ref) (bounded
2 s) inside the queue, so a new session's key write and its requests start after the retirement; a failure or
timeout is reported in the sign-out error. The prune passes the cutoff to penMachines (fencePhoneKeyRef), whose
removeByPhoneKeyRef then removes only records stored by that cutoff, so a new account session's records under the
same ref survive a slow prune.

**Tests (red first, bounded, no real sign-out, account, secret or device).** Go: owner generation and retire; a stale
SetOpOwner/RegisterOwnedRoute refused; retire cancels only that owner's queued pool waiter, running exchange, pooled
dial and media stream while another owner's stream plays on; independent URLs per identity; lookup/registration/sem
races. TS: epoch captured before awaits rejects stale success and failure; map keyed by ref; retire touches only its
ref; older-native path; assets and environmentMediaUri keys; sign-out retires after the delete inside the queue,
before a newer session's key write, not on a delete failure; prune fence. Gates: go test (goat-pen go), vp tests and
the full mobile suite once, typecheck, discipline, Android Kotlin compile on lidge; iOS compile by the parent.

Known limits to document: Go machine sockets (penSocket, outside scope) are not retired here; an answer already
received by a dial that finished before the retirement may still start Go's background hint ask (direct.go,
outside scope; the hints branch fences what it stores).


## Plan review round 2: REJECT; plan v3 (2026-12-15)

Round 2 (same reviewer) answered REJECT for 41c711bb60, no P0. It confirmed the owner generations, distinct keys,
pre-semaphore enrollment, JS epochs, cache identity and retirement ordering, and left five P1s. v3 answers each inside
the approved files:

1. **Commit retirement synchronously, sweep later.** A 2 s bound on an async retire could release the identity queue
   before the native generation moved. v3: on a successful key delete, still inside the identity queue, JS raises its
   epoch and calls a synchronous native Function commitPenOwnerRetirement(ref) (Go: one atomic increment, no I/O,
   returns the new generation) before the queue is released. Only then does it start, without awaiting, the async
   sweep sweepPenOwner(ref, belowGen), which cancels and removes only work of generations below the committed one
   (ops, pool dials and sessions, routes, streams), plus the JS cancelOpen and unregister of that ref's tracked
   requests and URLs. A new key's requests capture the committed generation, so a late sweep cannot touch them.
2. **Older natives.** Their proxy dedups across keys, so unregistering an account URL could kill a self-paired
   route. v3: without the owner APIs, a retirable ref (the account ref, registered by mobileCloudSession) never
   uses the loopback proxy; its videos take the download path, which JS cancels per ref. Self-paired refs keep the
   proxy unchanged.
3. **Atomic generations under the data locks.** Each owner has a stable *atomic generation (taken from the owner map
   once, never nested). Route insert/refresh and stream enrollment read it under the proxy mutex; pool waiter enqueue,
   dial start, dial completion and hand-over read it under the pool mutex. The pool key gains owner and generation
   (unowned callers use ""), so sessions of different owners or generations never mix; a stale waiter is failed,
   a late dial success for a stale generation is closed, and nothing global is evicted. DialAttempt.Close only cancels
   setup, so a stale completed session is closed explicitly.
4. **Op tag lifecycle.** Native tags the op immediately before it calls the Go method; FetchToSink, FetchToSinkResume,
   UploadFile and UploadBytes defer the untag at entry (covering early validation and stat failures). The tag table
   is bounded, refuses a new tag when full (the request fails closed) and never evicts a live tag.
5. **Prune order without penPairing.ts.** v3 drops the cutoff fence: the prune runs inside the identity queue right
   after the delete and the commit, independent of the room stop, so a new session's key write, and with it any
   repopulation under the same ref, starts only after the prune finished. Its own forget is already bounded
   (FORGET_DIRECT_ADDRS_WAIT_MS).

P2s folded in: resume invalidation (resetPenHttpAfterResume) and retirement tracking use separate structures;
in-flight and staging state is partitioned by ref and epoch (penHttpTunnel.ts:271, :1052-1092). Swift/Kotlin reject
a partial owner pair and propagate Go errors. Documented exclusions accepted by the reviewer: Go machine sockets, and
a background hint ask from a dial that completed before the retirement.


## Implementation (v3, test-first; parent chose option b, 2026-12-15)

Commits on goat2_native1215_media: 6e80d7b586 (Go), 29561d3c1c (native, JS). Each round-2 P1 and its regression:

1. **Commit before the queue releases; late sweeps stay scoped.** mobileCloudSession.ts signOut runs delete key ->
   retirePenOwnerMedia -> prune as one withIdentityLock step, joined before any await and independent of the room
   stop. retirePenOwnerMedia (penHttpTunnel.ts) raises the JS epoch synchronously, cancels the reference's in-flight
   requests, awaits the native commit (CommitPenOwnerRetirement: one atomic increment, no timeout) and starts
   SweepPenOwner(ref, newGen) unawaited. SweepPenOwner stops only generations below the one it is given. A failed delete
   retires nothing. Tests: mobileCloudSession.test.ts "deletes the key, retires its media and prunes its machines
   before a newer session writes a key" (red: delete, write key-2, prune), "overlapping sign-outs", "retires nothing
   when the key could not be deleted", "reports a retirement that native did not commit"; owner_retire_test.go
   TestLateSweepLeavesTheNewGenerationsWork; penHttpTunnel.test.ts "commits the retirement and sweeps without waiting".
2. **Older natives.** index.ts penOwnerApisAvailable needs all three owner calls; a tag on a build without them is
   refused. On such a build a retirable reference (prefix goat.mobile.cloud.) never registers a loopback route (its
   videos download) and only its in-flight requests are cancelled; self-paired keys keep the proxy. Tests:
   penHttpTunnel.test.ts "on an older native build never proxies account video but still proxies self-paired video",
   index.test.ts "tags a request with a whole owner only on a native build with all three owner calls".
3. **Generations under the data locks.** session_pool.go: per owner a stable *penOwner with an atomic generation
   (sync.Map, never nested in another lock). Pool keys add owner and generation; acquire, maybeDialLocked, dial
   completion, release, putIdle and idle reuse check it under the pool mutex; a stale waiter fails with
   errOwnerRetired, a late successful dial is closed, sweepOwner cancels setup and drops only that owner's older pools.
   media_proxy.go: the dedup key holds owner, generation, phone and node public keys (each identity has its own URL);
   registration checks the generation under the proxy mutex; lookupAndEnroll enrolls the request before it waits for
   a stream slot and answers 410 for a retired route; the generation is checked again after the slot; proxies register
   in mediaProxies before they are returned; defaultProxyDial rechecks the context after closeIdleForNode. Tests:
   TestMediaProxyGivesEachPhoneIdentityItsOwnURL, TestMediaProxyPlaybackDuringReRegisterUsesConsistentRoute (red: "two
   phone identities share one media URL"), TestRetireStopsOnlyTheAccountOwnersMediaStreams,
   TestRetireRefusesRequestsThatHaveNotDialed, TestRetireFailsTheOwnersPoolWaitersAndClosesTheLateDial,
   TestCommitAloneFencesTheTunnelPool.
4. **Op tag lifecycle.** Op.SetOwner (the native module calls it right before the Go method) is refused for a stale
   generation, an unknown owner, a second tag and a full table (256 per owner, never evicting). FetchToSink,
   FetchToSinkResume, UploadFile and UploadBytes defer the untag at entry. Tests: TestOwnerTagIsReleasedOnEveryExit,
   TestOwnerTagTableRefusesWhenFull, TestOwnerGenerationCommitRefusesStaleTags.
5. **Prune order.** The prune runs inside the same identity step after the delete and the retirement (penMachines.ts
   unchanged), so a newer session's key write and the machines it stores come after it (test in item 1).

P2s: resume eviction (inFlightPenHttpFetches, resetPenHttpAfterResume) stays separate from retirement tracking
(ownerRequests). In-flight downloads are keyed by reference and epoch, and a retirable reference's staging file
carries its epoch. JS URL caches: registeredMediaProxyUrls, PenAssetFileKey (assets.ts) and penMediaStateKey
(environmentMediaUri.ts) include the reference and its epoch. Stale successes and failures are refused before return,
cache, tracking or fallback (penHttpTunnel.test.ts "rejects a stale success before it is cached and a stale failure
before it falls back", "starts a new download for the new epoch"; assets.test.ts, environmentMediaUri.test.ts).

Deviation from v3: the owner calls are AsyncFunctions on the module I/O queue (iOS ioQueue, Android
offModuleQueue), not sync Functions. On Android the first Penbridge call can wait for Go class initialisation, which
runs on the lifecycle executor, so a sync Function on the JS thread could block. The JS epoch is still raised
synchronously, and sign-out awaits the native commit before its identity step ends. native-queue.test.ts is
unchanged and passes. No freeze-guard exception was needed.

Bindings (gobind on both packages, as build-pen-mobile.sh binds them): ObjC "- (BOOL)setOwner:gen:error:",
"- (NSString*)registerOwnedRoute:node:service:reqPath:owner:gen:error:", "int64_t PenbridgePenOwnerGeneration",
"int64_t PenbridgeCommitPenOwnerRetirement", "long PenbridgeSweepPenOwner(NSString*, int64_t)"; Java Op.setOwner(String,
long), MediaProxy.registerOwnedRoute(..., String, long), Penbridge.penOwnerGeneration/commitPenOwnerRetirement/
sweepPenOwner returning long. The dev-channel AAR (PEN_CHANNEL=dev build-pen-mobile.sh android) has the same shapes
(javap).

Verification at 29561d3c1c (lidge): go test -race -count=1 (goat-pen go) ok; the new and changed Go tests -race
-count=3 all pass; vp test: penHttpTunnel 36/36, mobileCloudSession 22/22, index + native-queue 43/43, assets +
environmentMediaUri 18/18; full apps/mobile suite: 1135 files, 10849 passed, 2 skipped, exit 0; tsc --noEmit exit 0;
scripts/check-discipline.ts 696514abc4: 0 findings.

Known limits: Go machine sockets (penSocket) are not retired here; a dial that completed before the retirement may
still have started its background hint ask (direct.go); on an older native build an account download that is already
dialing may finish (its result is refused in JS); files already in the media disk cache are content, not dial
capabilities, and stay. The commit is awaited without a timeout: a native queue that never answers would hold the
identity step (and so the next sign-in) until restart.

Android on lidge (29561d3c1c): PEN_CHANNEL=dev build-pen-mobile.sh android, expo prebuild --clean android
(APP_VARIANT=development, GOAT_MOBILE_LINK_PEN_RS=0: this change does not touch goat-pen-rs), then ./gradlew --no-daemon
--max-workers=2 -PreactNativeArchitectures=arm64-v8a :goat-mobile-pen-native:compileDebugKotlin: BUILD SUCCESSFUL in
29s, no errors (one warning at GoatPenModule.kt:1116, a line from an earlier commit). No daemon was stopped and no
shared Gradle cache was touched; the run removed its own outputs (android/, the aar and sources jar, the module's
build/).

Load proof (lidge, 16 cores): the two pool tests now hold the account dial on a gate the test opens after the commit
(no sleep decides the order); go test -race binary, -test.count=50 -test.cpu=4 for the ten owner/proxy tests with 4
busy loops: 50/50 PASS each, loops reaped.

NOT RUN: iOS compile (parent owns), simulator/device, :app compile with goat-pen-rs linked, Release Hermes simulator
proof (parent owns the PR evidence).

## Code review round 1: REJECT; fixes (2026-12-15)

Independent review (codex gpt-6.3-astra xhigh, read-only, thread thr_04e15df73ec4ef4ed540ee34b807c389) at 29561d3c1c:
no P0; P1 #1, #4, #5 CLOSED; #2 and #3 OPEN; two new P1s. Fixed in b75a23c624, red first:

- #2 (JS, older native): a request whose key read finished just before the retirement was submitted after the epoch
  rose with no cancel. runOwnedPenRequest now checks the epoch in the same synchronous step that tracks and submits
  the request; resolvePenMediaStreamUrl checks right before the registration. Test: penHttpTunnel.test.ts "cancels or
  refuses a request whose key read finished just before the retirement on an older native build" (red: expected 1 to
  be 0).
- #3 (Go, dials and first write): the pool and proxy dials carry their owner generation (ownerDialFence). It is checked
  right before attempt.Dial (inside observedDial, after it took the direct-address cache) and is the DialAttempt's
  DialCancellation, so pathrace refuses to confirm a retired key's session. The exchange rechecks after acquiring a
  session (GOAT 1 916b5ccc1b2 packages/pen-protocol/src/client/penFetch.ts:277-282,306-310), and startRequest refuses
  the first byte for a retired pool. Tests: TestARetiredDialNeverReachesTheNetwork (no connection reaches a loopback
  relay after the commit, on both paths), TestRetireAfterAcquireRefusesTheWrite (red: the request ran after the
  commit).
- New P1, slots held by players that stopped reading: a cancelled media request now sets a write deadline (a
  response controller, AfterFunc on its context, stopped before a normal finish), so a write blocked on the local
  player ends and frees the stream slot. Test: TestRetireFreesTheSlotsOfPlayersThatStopReading (red: self-paired GET
  timed out behind two retired players).
- New P1, a retired download deleting a self-paired file: a retirable key's media cache key (file, staging file and
  cache entry) holds its reference and epoch (assetCacheKey), so a failing retired download deletes only its own
  files. Self-paired keys keep the old keys. Test: penHttpTunnel.test.ts "never deletes a self-paired file when a
  retired download of the same path fails" (red: hung to the 60 s test timeout).

Windows that remain (no protocol or pen/mobile change in scope; the round-2 review rated them P2): a handshake already
past the check before attempt.Dial may send its first message until the sweep cancels the attempt; pathrace checks the
fence before and after Confirm (pen/internal/pathrace/pathrace.go:483-501), so a confirmation already in progress when
the commit lands can reach the wire, and the session is then closed before it is used; a request already past
startRequest may write until the sweep stops its op and closes the session.

Verification at b75a23c624 (lidge): go test -race -count=1 (goat-pen go) ok; 13 owner/proxy tests -race
-test.count=50 -test.cpu=4 with 4 busy loops: 50/50 each; 6 mobile test files 121/121; tsc exit 0; discipline 0
findings; full apps/mobile suite 10851 passed, 2 skipped, exit 0. Native Swift/Kotlin and exported Go APIs are unchanged since 29561d3c1c (its Android compile and bindings
check stand).


## Code review round 2: REJECT; fixes and narrow confirmation (2026-12-15)

Round 2 (same reviewer) at b75a23c624: #2, stalled players and file deletion CLOSED; two P1s. Fixed red first:

- #3, proxy first write: media_proxy.go serveHTTP now checks the route's generation after a successful dial and right
  before upReq.Write, and a dial that failed because its owner was retired answers 410 (it answered an empty 200).
  Test TestARetiredProxyDialNeverWritesItsRequest (red: "the player got 200, want 410").
- New P1, the cancellation callback outlived the handler: its write deadline could hit the next response on a
  kept-alive connection. endWriteCancel stops the callback or, when it already started, waits for it and clears the
  deadline; it runs before the handler writes its own answer and before it returns. Test
  TestACancelledRequestsWriteDeadlineNeverHitsTheNextResponse holds the callback (proxyWriteCancelHook, tests only)
  until the self-paired request on the same connection is being served (red 5/5: "unexpected EOF").
- P2s: the devlog's limit wording above; the test nopConn now ends its read on Close (no leaked goroutine).

Verification: go test -race -count=1 (goat-pen go) ok; 15 owner/proxy tests -race -test.count=50 -test.cpu=4 with 4 busy
loops: 50/50 each. Only media_proxy.go and tests changed since b75a23c624 (no exported API, native or JS change).

Narrow confirmation (same reviewer) at e1116b19da: CONFIRM. Both round-2 P1s CLOSED (media_proxy.go:569-575,596-617
generation check after the dial and before the first write: a gated established pipe saw zero upstream bytes and 410;
media_proxy.go:534-552 join and clear: a real HTTP/1.1 loopback reuse repro, -race -cpu=1,4, gave 50/50 account 410s and
50/50 self-paired GETs on the same sockets with no lost reply). No new P0/P1, deadlock or race report; the hook is set
only in tests; P2s CLOSED. Pushed goat2_native1215_media for the parent's integration (no PR).

NOT RUN: iOS compile, simulator/device, Release Hermes simulator proof, CI (parent owns these and the PR).
