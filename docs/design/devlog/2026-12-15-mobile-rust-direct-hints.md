# Mobile Rust transport: keep authenticated direct and relay hints

## Goal

Before the mobile Pen transport default flips from Go to Rust, the direct candidates and relay hints a paired node told
the phone over an authenticated session survive every transport change: the Go-to-Rust upgrade, an app restart on Rust,
a Rust-to-Go rollback, Go HTTP dials while Rust holds the sockets, "Try direct connection", unpair (forget) and
sign-out/reset (clear). No new protocol, no new on-disk format, no secrets in JS, no extra discovery, nothing on the UI
thread.

Lane: goat2_native1215_hints (Plan/Audit by this thread; Build after the parent's grant). Base: goat2 at b64506f7a3.

## Baseline & Audit Evidence

All of the following are inferred from reading the code at b64506f7a3 unless marked otherwise.

- Go owns the only persistent hint store. The bridge keeps one process cache
  (apps/mobile/modules/goat-pen/go/direct.go:12-15) that the native module points at a no-backup file on creation
  (direct.go:26-33; iOS apps/mobile/modules/goat-pen/ios/GoatPenModule.swift:205-208, Android
  apps/mobile/modules/goat-pen/android/src/main/java/expo/modules/goatpen/GoatPenModule.kt:219-221). The cache
  (pen/mobile/direct_addrs.go) binds entries to the node's Noise key, expires them after 7 days with a separate 7-day
  clock for relays (:24, :227 validEntry), caps 32 nodes, fences late answers with an epoch raised by Forget/Clear, and
  forgets a node on its 4401 except "unregistered" (:477 ObserveDialResult).
- The Rust transport's cache is memory only and is created empty with every manager
  (crates/goat2-client-ffi/src/pen_transport_ffi.rs:461-462 and :547-548; pathrace.rs:240-420). Nothing reads the Go
  file and nothing writes Rust's answers anywhere durable.
- Consequences when the user's preference is "rust": (1) after the Go-to-Rust upgrade, the first Rust launch races
  only the relays the pairing QR saved, the compiled relays and live LAN discovery
  (apps/mobile/src/connection/penSocket.ts:556-563); every address and relay the node told the phone in the Go era
  is ignored; (2) each Rust launch learns again from scratch, because what Rust learns (client.rs:791-835
  refresh_direct_addrs) dies with the process; (3) a rollback to Go, and Go's HTTP tunnel dials during a Rust launch,
  never see what Rust learned.
- Format mismatch (the first interop trap). Go stores canonical candidates as ws://ip:port
  (pen/mobile/mobile.go:256), and Rust accepts only a bare ip:port: validate_direct_socket_addr parses a SocketAddr
  (crates/goat2-mobile-transport/src/pen/pathrace.rs:52) and decode_address_answer keeps the node's bare form
  (client.rs:860). If Go strings were passed straight into Rust, Rust would silently drop every candidate.
  Relay spellings already agree (both return the compiled list's spelling: pen/internal/relays/relays.go:36,
  crates/goat2-mobile-transport/src/pen/wire.rs:686). Key encoding: Go compares ident.B64 (RawURLEncoding) strings,
  so Rust must pass the key re-encoded from its 32 bytes and never echo the caller's string.
- Try direct on Rust: penDirectNative.forgetMachineRelayWinner clears only Go's relay winner
  (apps/mobile/src/connection/penDirectNative.ts:26-32). tryDirectNow then closes the live sockets, and the supervisor
  redials as a plain dial; only an upgrade dial (preferDirect) clears the Rust winner (penSocket.ts:549-551). Since
  Rust's RelayWinnerCache still says that the relay won last time, the redial gets no direct head start.
- Forget and clear already reach both stores (apps/mobile/src/connection/penDirectAddrs.ts:35-36, :46-47). Rust also
  forgets on a non-"unregistered" 4401 (pen_transport_ffi.rs:1195-1201), but Go does not hear about it.

## Decisions (proposed; waiting for the parent's grant)

1. **The Go cache stays the single durable owner.** Rust keeps its in-memory cache for race semantics (head start,
   drop_raced, refresh gap) and mirrors durable changes into Go through a native-only callback. Rust never writes a
   file, the file format (v1) and its location are unchanged, and nothing needs migrating. This rules out a second Rust file
   (two writers, migration, divergent TTLs) and a JS relay (hints would cross JS and JS could forge "authenticated"
   entries).
2. **Native seam, no JS.** A UniFFI foreign trait PenDirectHintStore (load / store / drop_raced / forget) is set on the
   manager when the Rust bridge creates it (GoatPenTransportBridge ensureManager; lazy, so a default Go launch runs no
   Rust and no startup code changes). The Swift/Kotlin implementation lives in goat-pen-rs and calls a small
   GoatPenDirectHints wrapper in goat-pen, which already is a dependency of goat-pen-rs on both platforms
   (GoatPenRs.podspec dependency GoatPenNative; build.gradle project(':goat-mobile-pen-native')), so goat-pen-rs never
   links the Go aar itself.
3. **Authenticated identity at both ends.** Go accepts a store only for a valid node id, a key that decodes to 32 bytes,
   canonicalised candidates (parseDirectCandidate, same IP policy, cap maxDirectCandidates) and relays.Allowed; anything
   else is dropped. Rust imports only candidates that validate_direct_socket_addr accepts with loopback off and only
   when the key matches. The Go bridge translates ws://ip:port to the bare form Rust expects and leaves out wss://
   candidates, which Rust cannot dial directly.
4. **TTL is carried, not reset.** load returns ageMs and relaysAgeMs; Rust sets at = now - age and rejects an age of 7
   days or more, so an imported entry expires when Go's would. Go clamps future timestamps exactly as validEntry does.
5. **Two epochs fence every write.** load also returns Go's epoch; Rust passes it back with store/drop_raced and Go
   refuses a stale one (a Forget/Clear in between). Rust's own (global, node) epoch, captured in open_socket, fences the
   import. A load that timed out yields no Go epoch, and that dial then mirrors nothing.
6. **Never block a dial or the UI.** Every callback runs on the Tokio blocking pool under catch_unwind; load is bounded
   at 300 ms (Go's own directLoadWait) and a late answer is discarded; store/drop/forget are fire-and-forget.
   open_socket (on the Expo module queue) never calls the store. When the store is set and the open has no relays, no
   direct candidates and no Rust cache entry, the "no route" verdict moves from the synchronous check into the task
   (which closes with the same reason), so a cache-only machine still dials after a restart.
7. **4401 parity.** Rust's existing non-"unregistered" 4401 forget is mirrored to Go's Forget.
8. **Try direct parity.** forgetMachineRelayWinner also clears the active Rust adapter's winner (bounded, and quiet on
   an older native build), in penDirectNative.ts only.

### Lifecycle matrix (what the change guarantees)

| Event | Go cache (file) | Rust cache (memory) |
|---|---|---|
| Go-to-Rust upgrade, first Rust dial | read through load | imported with its age, raced at once |
| Restart on Rust | holds what Rust stored (write-through) | imported on the first dial per node |
| Rust learns (relay win then addrs ask, or a direct win older than 24 h) | store(epoch) | store_if_current, as today |
| Relay won against cached candidates | drop_raced(epoch, the raced candidates) | drop_raced, as today |
| Rust-to-Go rollback / Go HTTP dial during a Rust launch | already has Rust's answers | n/a |
| Try direct | ForgetNodeRelayWinner | forgetNodeRelayWinner (new call) |
| Unpair (forget) | Forget, epoch++ (JS, as today) | forget_node, epoch++ (JS, as today) |
| Sign-out / reset (clear) | Clear, file removed (JS) | clear_all (JS) |
| Node 4401 (not "unregistered") | Forget (mirrored, new) | forget_node, as today |
| Node re-paired with a new key | key mismatch: nothing returned | key mismatch: nothing imported |

### Files (Build scope, all dedicated or already in this lane's scope)

- pen/mobile/direct_addrs_share.go (new): DirectAddrCache.Snapshot / StoreAuthenticatedAnswer / DropRacedFor with
  gomobile-safe signatures (pen/mobile is bound too: build-pen-mobile.sh:20,:39); storeAnswer takes a node id instead
  of a *Node (internal refactor, no behaviour change). pen/ is Desk A territory: flagged for the parent.
- apps/mobile/modules/goat-pen/go/direct_share.go (new): DirectHintsForRust (JSON: epoch, direct, relays, ageMs,
  relaysAgeMs), StoreDirectAnswerFromRust, DropRacedDirectAddrsFromRust.
- goat-pen native: ios/GoatPenDirectHints.swift, android/.../GoatPenDirectHints.kt (new; cache file path + Penbridge
  calls). Moving the path out of GoatPenModule OnCreate is a one-line edit in startup code, to coordinate with
  Astra; without it, the wrapper repeats the same path and a test pins the two equal.
- goat-pen-rs native: ios/GoatPenDirectHintStore.swift, android/.../GoatPenDirectHintStore.kt (new);
  GoatPenTransportBridge.{swift,kt} ensureManager sets the store (one line each).
- crates/goat2-client-ffi/src/pen_direct_hints_ffi.rs (new): the trait, record and mirroring helpers;
  pen_transport_ffi.rs gains set_direct_hint_store and the import/mirror calls in run_socket_lifecycle.
- crates/goat2-mobile-transport/src/pen/pathrace.rs: DirectAddrCache::import; client.rs: refresh_direct_addrs returns
  what it stored.
- apps/mobile/src/connection/penDirectNative.ts plus a new penDirectNative.test.ts.
- Bindings regenerated by the existing scripts (generate-bindings.sh); untouched: penSocket.ts, platform.ts,
  penTransportSwitch.ts.

### Verification plan (red first)

- Interop fixture shared by both suites: pen/conformance-vectors/06-direct-hint-handoff.json (Go cache entries, the
  exact JSON DirectHintsForRust emits, and the bare/IPv6/ULA/CGNAT/wss/public/loopback cases with the expected
  verdict on each side). Go: conformance_test.go plus a penbridge test; Rust: a goat2-mobile-transport test reading
  the same file. Red: Rust importing Go's raw ws:// strings yields zero candidates.
- Rust (goat2-client-ffi tests/pen_transport_ffi.rs, fake store): restart seeds the first dial (red: no store API);
  an entry 7 days old is not imported; the key mismatch is ignored; Rust's forget between load and import discards it;
  a store with Go's stale epoch is refused by Go; the load timing out does not delay the race beyond 300 ms; a
  panicking store is caught; a non-"unregistered" 4401 mirrors forget and "unregistered" does not.
- Go (penbridge): StoreDirectAnswerFromRust round-trips through the file and survives SetDirectAddrCacheFile on a fresh
  cache (restart); a stale epoch, a bad key, a public address and a non-allowlisted relay are refused; Forget and Clear
  fence it; HTTP dial reads the Rust-stored candidates via NodeWithDirectHints.
- TS: penDirectNative.test.ts: tryDirectNow clears both winners (red today).
- Gates: cargo test -p goat2-mobile-transport -p goat2-client-ffi, go test (pen/mobile, goat-pen/go; -p 4 -parallel 4),
  pnpm --filter @goat/mobile test for the touched files and typecheck, generate-bindings.sh --check.
- Independent lifecycle review (Astra or Neon) before the parent's PR; native device evidence stays with the parent.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_native1215_hints | this lane | design (this entry); build after the grant | base b64506f7a3 (2026-12-15) |

## Verification Proofs

None yet; this entry is the Plan/Audit output.

NOT RUN: every check in the verification plan above (Build has not started).

## Open Gaps

1. Grant from the parent for Build, including the pen/mobile file (Desk A) and the one-line GoatPenModule path move
   (coordinate with Astra), or the duplicated-path fallback.
2. Relay winners stay process-lifetime in both transports (parity with Go; not persisted by design).

## Build grant and trait spec (P amendment, 2026-12-15)

Parent grant (reported by the parent thread, 2026-12-15): Build after an independent Astra design check on the new
native trait; include pen/mobile and the conformance fixture; one shared cache-path helper used by OnCreate and the
wrapper (no repeated literal); no unconditional 300 ms wait when authenticated candidates are already available; guard
a late forget after re-pair as well as writes; callback order and epoch; no runtime started for an unused backend; no
disk on the UI thread; verify the Swift/Kotlin/Go binding shapes or ask for an integration check; push only this branch
after red/green, an independent Check review and area tests.

### Native trait (crates/goat2-client-ffi/src/pen_direct_hints_ffi.rs)

Strings cross the boundary as Go already speaks them (newline-separated lists, one JSON answer), so the Swift and
Kotlin adapters only forward and Rust parses strictly.

    #[uniffi::export(with_foreign)]
    pub trait PenDirectHintStore: Send + Sync {
        // {"epoch":i64,"direct":[bare ip:port],"relays":[...],"ageMs":u64,"relaysAgeMs":u64}; empty lists when the
        // node has no entry for this key. May wait for Go's file read (bounded by Go at 300 ms).
        fn load(&self, node_id: String, noise_pub_b64: String) -> Result<String, PenHintStoreError>;
        // Go's cache generation; never waits for the file.
        fn epoch(&self) -> Result<i64, PenHintStoreError>;
        fn store(&self, epoch: i64, node_id: String, noise_pub_b64: String, direct: String, relays: String)
            -> Result<bool, PenHintStoreError>;
        fn drop_raced(&self, epoch: i64, node_id: String, noise_pub_b64: String, raced: String)
            -> Result<bool, PenHintStoreError>;
        // The node refused this phone (4401, not "unregistered"): forget only when epoch is current and the entry
        // (if any) is for this key, so a refusal from before an unpair + re-pair cannot wipe the new pairing's hints.
        fn forget_refused(&self, epoch: i64, node_id: String, noise_pub_b64: String) -> Result<bool, PenHintStoreError>;
        fn forget(&self, node_id: String) -> Result<(), PenHintStoreError>;
        fn clear(&self) -> Result<(), PenHintStoreError>;
    }
    PenTransportManager::set_direct_hint_store(store: Option<Arc<dyn PenDirectHintStore>>)

Rules:

- **Set lazily.** GoatPenTransportBridge.ensureManager (Swift/Kotlin) sets the store right after it creates the manager.
  A Go launch never creates the manager, so it never starts a Rust runtime and never reads the Go cache file.
- **Ordered writes.** store, drop_raced, forget_refused, forget and clear go through one bounded FIFO per manager. A
  single Tokio task drains it and runs each call on the blocking pool under catch_unwind, so the calls reach Go in the
  order Rust decided them. The FIFO holds 64 operations; when it is full the operation is dropped (hints only; every
  candidate still needs the Noise handshake). The queue is created on the first operation, inside the runtime that the
  first open started.
- **Reads off the dial's critical path when possible.** load and epoch run directly on the blocking pool, outside the
  FIFO. When Rust already holds an entry for (node, key), the dial does not wait: it fetches Go's epoch in the
  background. Only when Rust holds nothing does the dial await load, at most 300 ms. A late or failed answer is ignored,
  and that dial then mirrors nothing (it has no Go epoch).
- **Fences.** Rust's (global, node) epoch, captured in open_socket, fences the import, Rust's own writes and Rust's own
  refused-forget (which moves from an unconditional forget_node to forget_if_current with the dial's key). Go refuses
  a write or refused-forget whose epoch is stale. Rust's forget_direct_addrs and clear_direct_addrs enqueue Go
  forget/clear behind any write already queued, so the end state after an unpair is empty even if JS's direct Go
  forget raced ahead of a queued write.
- **Go side (pen/mobile/direct_addrs_share.go).** SharedHints, StoreShared, DropRacedShared and ForgetRefused
  canonicalize the key (ident.DecodeKey and then ident.B64) and the candidates (parseDirectCandidate, same IP policy,
  maxDirectCandidates), filter relays through relays.Allowed and translate ws://ip:port to the bare form. wss://
  candidates are left out. Go's own ObserveDial 4401 path uses the same ForgetRefused fence (late forget after re-pair).
- **No disk on the UI thread.** Swift/Kotlin adapters are called only from Rust's blocking pool; the shared path helper
  (GoatPenDirectHints) is called there and from GoatPen's OnCreate (Kotlin: lifecycle executor, as today).

## Design v2 after the Astra design check (2026-12-15)

Astra (codex gpt-6.3-astra, xhigh, read-only, task thr_7d271b3d3cfbcd0dd025d7b61c8d8adc) answered REJECT for the
trait spec above at 1033f489d0. It kept Go as the single owner and found P1s: sign-out never forgets the removed
machines' hints; queued unconditional deletes can erase a re-paired machine's new hints; a Rust process that already
held an entry misses Go HTTP's changes and can sample a post-refusal epoch; a global epoch loses unrelated refusals;
Go and Rust could both ask a node; the raced URL shape (ws://.../v1/client/<id>) is not what Go compares; relay-only
hints are dropped by Rust (client.rs:738-746 prepends cached relays only when saved relays exist). Verified here:
mobileCloudSession.ts signOut -> removeAccountApprovedMachines (penMachines.ts removeByPhoneKeyRef) forgets no hints;
Go's fallbackFor (mobile.go:459) keys on saved relays only while DialRelays (direct_addrs.go) races cached relays
first even with no saved ones. v2 replaces the mirror design above: **Go owns all hint state and every decision; Rust
holds none and reports each dial.**

### Go (pen/mobile)

- Per-node generations for the shared path: clearGen (raised by Clear) and nodeGen[node] (raised by every forget of
  that node, including a refusal). The map is bounded at 128 nodes; past that, clearGen is raised and the map reset.
  The legacy global epoch stays as it is for Go's own asks.
- One refresh owner: inflight becomes a hold with a time and a sequence number. Go's askLater and Rust's reservation
  share it, and a hold older than 15 s (the 10 s ask bound plus slack) is free again, so a vanished owner cannot block
  the node. storeAnswer releases only its own hold.
- DialToken(node) string: "v1.<clearGen>.<nodeGen>.<issuedMs>"; never waits for the file.
- SharedHints(token, node, key) string: JSON {"direct":[bare ip:port],"relays":[...]}, never null arrays. It waits for
  the file only while the file is still being read (Go's existing 300 ms bound), so once the file is loaded the call
  answers from memory. A stale or malformed token, or a different key, returns empty lists; wss:// candidates are left
  out.
- ObserveShared(token, node, key, winner, raced, refused) string (reservation or ""): a stale token changes nothing.
  refused (4401 other than "unregistered", decided by Rust from the authenticated refusal reason) forgets the node
  when its entry is for this key or absent. winner "relay" drops the entry's addresses only when the entry has this
  key, was stored no later than the token was issued, and one of its addresses was raced (canonicalized from bare); it
  then reserves an ask under the shared gap and hold. winner "direct" reserves only when the entry is missing, for
  another key, or older than 24 h.
- CompleteShared(reservation, token, node, key, answered, direct, relays): releases its own hold; when answered and the
  token is still current, applies the answer with storeAnswer's rules (canonical candidates, cap, relays.Allowed,
  relay age kept when the answer has none, an empty answer deletes the entry). The file write runs in the background.
- Go's own transport gets the same refusal fence: penbridge observedDial takes a DialToken before the dial and calls a
  new ObserveDialResultFenced, so a 4401 from before an unpair + re-pair no longer forgets the new pairing's hints.
  ObserveDialResult stays for API compatibility.

### Rust

- #[uniffi::export(foreign)] trait PenDirectHintStore { dial_token, hints, observe, complete }, each returning
  Result<_, PenHintStoreError> (uniffi::Error with a sanitized From<UnexpectedUniFFICallbackError>), and a second
  constructor PenTransportManager::new_with_direct_hint_store(config, store). The store is installed once, before the
  manager is published; there is no setter.
- With a store, Rust's own DirectAddrCache is neither read nor written. Per dial, inside the socket task and never in
  open_socket, each call runs on the blocking pool under catch_unwind with no manager lock held:
  1. dial_token, bounded at 250 ms.
  2. hints(token), bounded at 400 ms; only Go's wait while its file loads.
  3. The race with those hints.
  4. observe(token, winner, raced bare endpoints, refused).
  5. If a reservation came back, the existing authenticated addrs ask (10 s bound), then complete.

  Without a token the dial uses no cached hints and reports nothing, so it never deletes unfenced. A hints timeout
  still reports with the token, so refusal handling survives it.
- client.rs: dial_session_inner takes the cached hints and returns the raced bare endpoints. Relays follow Go: the
  cached relays go first even with no saved relays, and fallback relays are added only when a saved relay is on the
  allowlist (fallbackFor). Both modes get this.
- The synchronous no-route check is skipped in store mode; the task closes with the same reason if Go has nothing.

### TS and native

- Sign-out: the pruneAccountMachines step forgets the hints of the machines it removed (new
  forgetPenDirectAddrsForNodes in penDirectAddrs.ts); restored self-paired machines keep theirs.
- Try direct: forgetMachineRelayWinner also clears activeRustPenAdapter()'s winner.
- Forget and clear stay as they are (JS calls Go directly; Rust store mode holds nothing to clear).
- GoatPenDirectHints.{swift,kt} in goat-pen own the one cache-path helper (used by GoatPen's OnCreate, Kotlin's
  per-dial use and the store) and forward to Penbridge; GoatPenDirectHintStore.{swift,kt} in goat-pen-rs implement the
  trait. GoatPenTransportBridge.ensureManager constructs the manager with the store.
- Correction to the earlier claim: Go's OnCreate starts reading the cache file in both modes (existing behaviour). A Go
  launch still starts no Rust runtime and makes no store call.

## Design v3: Astra round 2 fixes (2026-12-15)

Astra round 2 (same task, final round) answered REJECT for v2 at cf233e5ad3. It confirmed that v2 resolves the
round-1 mechanisms (FIFO deletes, warm divergence, unrelated refusals, shared throttling, raced shape, relay-only) and
left three P1s, each with a concrete fix that v3 adopts as written. The review rules allow at most two rounds, so the
independent Check review verifies these in code.

1. **Admission generation.** Rust keeps its existing per-node (global, node) epoch from DirectAddrCache as an
   admission generation only (no hints). open_socket captures it synchronously, as today, and forget_direct_addrs and
   clear_direct_addrs raise it. The task checks it after dial_token and hints, before observe and before complete
   (complete then reports answered=false so the hold is released). penDirectAddrs.ts runs Rust's forget/clear
   *before* Go's, so a token taken after Go's forget always belongs to a dial whose Rust generation already moved.
2. **Sign-out.** The account machines' hints are forgotten *before* the prune, for every machine stored with the
   account's phone key, removed and restored alike: the restored self-paired machine relearns on its next dial. Its
   generation is raised, so a late 4401 from an account-key dial is refused. The account key is already wiped at that
   point, so no account-key dial can learn again in between (forgetPenDirectAddrsForPhoneKey in penDirectAddrs.ts,
   called from mobileCloudSession's prune step). Residual: a re-pair of the same node inside sign-out's own few
   milliseconds between the record read and the forget; closing it needs the forget inside penMachines' write queue
   (outside this lane's files).
3. **Reservation ownership.** Go applies an answer, for its own asks and Rust's, only when the node's active hold still
   has the answer's sequence number (and the token is current); otherwise the answer is dropped and only its own hold
   is released.

P2 (fallback parity): Go computes fallbackFor from the merged relay list (DialRelays output), and so does Rust from
its effective list; v3 changes only the merge: cached relays are raced even when no relays were saved.


## Build (2026-12-15, branch goat2_native1215_hints)

Commits on top of b64506f7a3 (Build, in order): 28e25b619d pen/mobile shared cache API; 2195244387 goat-pen Go
bridge; d9b12b4e43 mobile-transport hints and relay merge; 00ef1e0737 client-ffi trait and store mode; fd1ab101fd
native path helper and stores; ae308cb410 TS sign-out, forget order, Try direct; 799dd5396d and 8ad48d2961 test
hygiene; 0de7902ce9 conformance vectors and the relay trailing-slash parity fix.

What changed, by layer:

- pen/mobile/direct_addrs_share.go (new) and direct_addrs.go: per-node dial tokens (clearGen + nodeGen, bounded at
  128 nodes), one refresh reservation with a sequence number and a 15 s hold shared by Go's own asks and Rust's,
  answers applied only by the active reservation (Go's storeAnswer too), SharedHints / ObserveShared /
  CompleteShared, ObserveDialResultFenced for Go's own late 4401.
- apps/mobile/modules/goat-pen/go: observedDial takes a token and uses the fenced refusal; direct_share.go exposes
  RustDirectDialToken / RustDirectHints / RustObserveDirectDial / RustCompleteDirectAsk.
- crates/goat2-mobile-transport: dial_pen_session_with_hints (caller-given cached hints, returns the raced bare
  endpoints), fetch_direct_answer, node-told relays raced even with no saved relays (fallback from the merged list,
  as Go), shared_direct_candidate, allowed_relays trims at most one trailing slash (Go parity).
- crates/goat2-client-ffi: #[uniffi::export(foreign)] PenDirectHintStore {dial_token, hints, observe, complete},
  PenHintStoreError (foreign text not carried), PenTransportManager::new_with_direct_hint_store. In store mode the
  manager holds no hints; per dial: token (250 ms bound), hints (400 ms bound, Go waits only while its file loads),
  race, observe, ask under the reservation, complete; Rust's admission generation captured in open_socket is
  rechecked after every store call; all calls on the blocking pool under catch_unwind, never with a manager lock.
- Native: GoatPenDirectHints.{swift,kt} (goat-pen) is the one cache-path helper, used by GoatPen OnCreate /
  useDirectAddrCacheFile and by the store; GoatPenDirectHintStore.{swift,kt} (goat-pen-rs) forward to it;
  GoatPenTransportBridge.ensureManager builds the manager with the store (lazy: a Go launch never creates it).
- TS: penDirectAddrs runs Rust's forget/clear before Go's and adds forgetPenDirectAddrsForNodes; penMachines
  removeByPhoneKeyRef forgets the account machines' hints (removed and restored) inside its write step, bounded at
  FORGET_DIRECT_ADDRS_WAIT_MS (2 s), reporting hintsForgotten; penPairing passes it through; mobileCloudSession's
  prune (pruneAccountPenMachines) hands the forget in and reports a forget that did not finish; penDirectNative
  clears both transports' relay winners.

## Verification Proofs (Build, lidge, 2026-12-15)

Red first (each run against the base implementation with the new tests in place):

- go test ./mobile/ -run 'Shared|ActiveRefresh|LateRefusal' with direct_addrs_share.go removed: build failure
  (undefined SharedHints, DialToken, ObserveShared). Go bridge test: undefined RustDirectHints / RustDirectDialToken.
- cargo test -p goat2-client-ffi --test pen_transport_ffi with the FFI source stashed: E0432 unresolved
  PenDirectHintStore / PenHintStoreError.
- conformance_direct_hint_handoff before the wire.rs fix: offered "https://goat2-pen-relay.pos090001.workers.dev//"
  left ["https://goat2-pen-relay.pos090001.workers.dev"] right [] (Rust kept a spelling Go refuses).
- vp test (penMachines, penDirectAddrs, penDirectNative, mobileCloudSession) with the TS implementation stashed: 9
  failed, including forget never called inside removeByPhoneKeyRef, the Rust relay winner never cleared, Go's
  forget not waiting for Rust's.

Green on 0de7902ce9:

- go test -p 4 -parallel 4 ./mobile/ ./conformance-vectors/ ./internal/relays/ ./internal/pathrace/ (pen): ok.
- go test -p 4 -parallel 4 . (apps/mobile/modules/goat-pen/go): ok.
- cargo test -p goat2-mobile-transport -p goat2-client-ffi: all suites ok (pen_transport_ffi 12 passed, including the
  4 new store-mode tests against the Go harness; interop 7 passed including relay-only).
- cargo clippy -p goat2-mobile-transport -p goat2-client-ffi --all-targets: no findings; cargo fmt --check: ok.
- 50 runs of the 4 new FFI tests with RUST_TEST_THREADS=4 and 4 busy loops on the 16-core lane machine: pass=50 fail=0.
- pnpm run typecheck (apps/mobile): exit 0. Targeted vp test files: 63 passed. Full mobile suite once (vp test run
  --project unit --project react --maxWorkers=6): 1135 files, 10825 passed, 2 skipped (existing skips).
- node scripts/check-discipline.ts b64506f7a3 HEAD: findings fixed with stated reasons.
- Binding shapes: generate-bindings.sh (UniFFI, Linux host library) gives Swift `public protocol PenDirectHintStore:
  AnyObject, Sendable` with throwing methods and `PenTransportManager.newWithDirectHintStore(config:store:)`, Kotlin
  `interface PenDirectHintStore` and companion `newWithDirectHintStore(config, store)`; gobind gives ObjC
  `PenbridgeRustDirectDialToken(NSString*)`, `PenbridgeRustObserveDirectDial(..., BOOL refused)`,
  `PenbridgeRustCompleteDirectAsk(..., BOOL answered, ...)` and Java `Penbridge.rustDirectDialToken(String)` etc.;
  the native files were written against those signatures.

NOT RUN: Swift compile of GoatPenDirectHints.swift / GoatPenDirectHintStore.swift (no Xcode on this Linux host);
Kotlin compile of GoatPenDirectHints.kt / GoatPenDirectHintStore.kt (no Gradle app build here); device or simulator
runs; the full pen ./... Go suite (only the touched packages ran). Integration check requested from the parent.


## Check review round 1 and fixes (2026-12-15)

Independent Check review (codex gpt-6.3-astra xhigh, fresh task thr_223772656c1287251a1a3d5ff242181c, GOAT
thread) answered REJECT at 144e9d6088, the head pushed for preliminary integration. Its reproduced P1s and the fixes:

1. **A sign-out forget that completes after the 2 s bound, or after a sibling rejected, could erase a new pairing's
   hints; a Rust failure skipped Go.** Fix (3d120e274e): penMachines passes the time its queued step began
   (storedBeforeMs); the native forgetDirectAddrsStoredBefore (Go ForgetStoredBefore) drops only entries stored up
   to it and raises the node's generation, so a late completion leaves what a new pairing learned since; Go's
   forget and clear run even when Rust's fail, every node settles before a failure is reported.
2. **Android could hand Rust a token from the bridge's memory-only cache, which the file-backed cache then
   replaces; both instances numbered reservations from 1.** Fix: tokens and reservations carry the cache instance
   (inc), and RustDirectDialToken answers only from the file-backed cache ("" before: the dial uses and reports
   nothing).
3. **A retired account key's late 4401 could forget hints a restored pairing learned (same node key).** Fix: an
   entry records the phone key it was learned through (Phone, optional in the v1 file); a refusal forgets only
   what that phone key learned (or an entry that does not say). The phone key travels through the Rust trait
   (observe and complete gained phone_pub_b64, b9ced635b8).
4. **(Pre-existing) an old session's delayed identity write could replace or delete a newer session's key.** Fix:
   identity read-or-create and sign-out's key delete run in one queue (withIdentityLock); the rollback delete is
   gone because sign-out's delete is ordered after any write under way.

P2s: Rust now refuses IPv6 zones (scope id) like Go (vector added, red first: Go drops "[fd00::1%3]:9", which
Rust would hand it). Not changed: the relay-only interop test runs with the allowlist off, because the local
harness relay is not on the compiled list; the allowlist path is covered by the conformance vectors.

Red first for the fixes: Go new tests failed to build on the previous API; 6 TS tests failed against the previous
implementation (identity race, Rust-failure, sibling settle, ordering, queued forget); the zone vector failed as
above. Green: go pen/mobile + conformance-vectors + Go bridge, cargo test both crates (FFI 12), clippy, fmt,
mobile typecheck, 102 targeted TS tests.


## Check review round 2 and fixes; Android integration (2026-12-15)

Round 2 (final, same reviewer) answered REJECT at 25f0378c1c: cache-instance and settled cleanup confirmed; three P1s
reproduced. Fixes in b605145eca:

1. The sign-out cutoff was taken before the record scan, and an account-era ask landing during the scan survived;
   older natives fell back to an unconditional forget. Now the cutoff is taken right before the forget call, Go's
   ForgetStoredBefore also drops an answer whose dial began by the cutoff (entry.dialAt: the dial token's issue
   time for shared and fenced Go dials, otherwise the reservation time), and a native build without the fenced
   forget rejects (nothing forgotten, reported) instead of deleting unconditionally.
2. A retired key's refusal with no entry fenced another key's refresh: a refusal with no entry now changes nothing.
3. Overlapping sign-outs with a late room stop could delete a newer key: signOut queues the identity-key delete
   before its first await.

Not changed (flagged to the parent, owner of media routes): a retired account-key media route that wins over a relay
drops cached direct candidates that lost that race (Go dropRaced, keyed to addresses, existing behaviour).

Red first: Go TestForgetStoredBeforeAlsoDropsALateAnswerToAnEarlierDial and TestARefusalWithNoEntryLeavesAnotherKeysRefresh
failed on the previous code; 4 TS tests failed on the previous implementation (late room stop, cutoff after scan,
no unfenced fallback x2). Green: go pen/mobile + conformance-vectors + Go bridge; 105 targeted TS tests; typecheck;
discipline 0 findings.

Android integration on lidge (b605145eca code, 2026-12-15): PEN_CHANNEL=dev build-pen-mobile.sh android (aar has
penbridge rustDirectDialToken / rustDirectHints / rustObserveDirectDial / rustCompleteDirectAsk /
forgetDirectAddrsStoredBefore), build-goat-pen-rs.sh android with GOAT_PEN_RS_ANDROID_ABIS=arm64-v8a (libgoat2_client_ffi.so
ALIGNED, p_align 0x4000) and its bindings, expo prebuild --clean android (APP_VARIANT=development, goat-pen-rs
required), then ./gradlew --no-daemon --max-workers=2 -PreactNativeArchitectures=arm64-v8a
:goat-mobile-pen-native:compileDebugKotlin :goat-pen-rs:compileDebugKotlin :app:compileDebugKotlin: BUILD SUCCESSFUL
in 45s, no errors (one warning at GoatPenModule.kt:1085, an unchanged line). No daemon was stopped and no shared
Gradle cache or daemon folder was touched; the run removed its own outputs (android/, jniLibs, bindings, aar).

Load proof on b605145eca: 50 runs of the 4 FFI store-mode tests plus the relay-only interop test with
RUST_TEST_THREADS=4 and 4 busy loops: pass=50 fail=0.

NOT RUN: iOS compile (parent owns), simulator/device, the other three Android ABIs, full pen ./... Go suite.


## Check confirmation and push (2026-12-15)

Independent confirmation (codex gpt-6.3-astra xhigh, fresh task thr_eb8c9cc2edbc29c4211436a024b9e527): CONFIRMED on
25f0378c1c..b605145eca, no new P0/P1; reproduced the old failures in memory (Go overlays, Node) and saw them pass at
head, overlapping sign-outs included. P2 follow-up for the media-route owner: a retired account-key media route
(media_proxy.go) can still dial, and its relay win drops raced direct candidates (dropRaced, unchanged from
b64506f7a3); retire the old route at sign-out. P3 stale comments fixed in the next commit.

Full mobile suite on the round-2 code (vp test run --project unit --project react --maxWorkers=4): 10833 passed,
2 skipped (existing skips).

## Android first Rust dial before Go startup (2026-12-15)

Base `077925676c059542c3c82a8d1620208d850e9172`, branch `goat2_native1215_hints_android_validation`.
In `apps/mobile/modules/goat-pen-rs/android/src/main/java/expo/modules/goatpenrs/GoatPenDirectHintStore.kt:13`
the callback had no context. In `apps/mobile/modules/goat-pen/android/src/main/java/expo/modules/goatpen/GoatPenDirectHints.kt:25-33`
it could only reuse a path supplied by Go startup. When Rust won that race, the memory-only cache correctly
refused to issue a token (`apps/mobile/modules/goat-pen/go/direct_share.go:7-18`).

The fix passes only the application context into the transport. The first caller of the shared Android
helper resolves the existing no-backup filename under a monitor. It marks initialization complete after
the Go setter returns, so a racing dial cannot use the old cache and a failed initialization can retry.
Later calls still ask Go for a new generation on every dial. No address, key, token or reservation is
cached by the adapter. No executor or startup task was added. The Rust callback still runs under the
existing blocking-pool timeout and admission checks in `crates/goat2-client-ffi/src/pen_direct_hints_ffi.rs:101-114,173-190`.

At `7ac4abc4a463572f156cfd36bc83e1d3d659e715`, an isolated Robolectric API 35 probe on Linux
exercised the Android application context, Kotlin bridge, generated UniFFI bindings and Rust manager
with empty routes and ephemeral identities. A temporary JNA adapter called the real Go cache functions
against a scratch directory in place of device JNI. On the base, the first callback got no token and
never queried hints. With the change the first dial set the file, obtained a token and queried hints.
The second dial obtained a token and queried hints without another setter call. Directory lookup and
the first setter ran on the same Rust callback thread, off the caller. No network route was supplied.

The checked-in `GoatPenDirectHintStoreTest` records calls at the gomobile boundary. Kotlin 2.2.10
and JUnitCore with Robolectric API 35 reproduced the missing setter on the base (only a token
request) and passed with the new constructor. The test passes an Activity and observes directory
access through the application only. It also checks that Go startup and a second dial reuse the
same path. Both test dependencies are test-only and use versions already in the mobile tree.

Safety review of `077925676c..7ac4abc4a4` found no new background work or changes to the identity,
allowlist, forget, reservation or revocation paths. The only process-wide state added is the
initialization flag, guarded by the same monitor on every access. The Go setter is the only
production writer of the cache path. The caller receives Go's current token, including an empty
result when Go declines. The adapter neither synthesizes tokens nor logs them.

- In `apps/mobile/modules/goat-pen/go`, `go test -count=1 -run '^(TestRustDials|TestSetDirectAddrCacheFile|TestNodeWithDirectHints)' -v .` passed 5 tests.
- In `pen`, `go test -count=1 -run '^(TestSharedDialTokens|TestOnlyTheActiveRefresh|TestSharedHints|TestGosOwnLate|TestTokensAndReservations|TestARefusal|TestForgetStoredBefore)' -v ./mobile` passed 9 tests.
- The development Go AAR and `GOAT_PEN_RS_ANDROID_ABIS=arm64-v8a` Rust build produced the
  gomobile methods, aligned library (minimum alignment 0x4000) and matching UniFFI bindings.
  Frozen pnpm install and development Android prebuild with `GOAT_MOBILE_REQUIRE_PEN_RS=1` passed.
- From `apps/mobile/android`, `./gradlew --no-daemon --max-workers=2 --console=plain -Pkotlin.compiler.execution.strategy=in-process -PreactNativeArchitectures=arm64-v8a --no-build-cache :goat-mobile-pen-native:clean :goat-pen-rs:clean :goat-mobile-pen-native:testDebugUnitTest :goat-pen-rs:testDebugUnitTest`
  rebuilt both production and test Kotlin targets and succeeded in 34 seconds. The seven XML
  reports showed 35 passed, zero skipped, zero failures and zero errors. `javap -p -c` confirmed
  that the store constructor retains only the result of `Context.getApplicationContext()`.
- `git diff --check` and `node scripts/check-discipline.ts 077925676c 7ac4abc4a4` passed.

NOT RUN: device or emulator, other ABIs, full app assembly, iOS, CI or independent pre-merge review.
