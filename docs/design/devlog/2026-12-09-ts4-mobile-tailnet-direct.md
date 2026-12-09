# TS-4: mobile tailnet direct connection (iOS and Android)

Lane: part8 TS-4 (Tailscale and Pen 2 coexistence, stage 4, mobile). Branch `goat/49077818` from `origin/goat2`
`26f5ca3f7b` (#4753, Part 3 complete). Design: [pen-lan-off.md](../pen-lan-off.md) "Tailscale and Pen 2 coexistence";
TS-1 [host modes](./2026-12-09-ts1-pen-tailnet-3mode.md), TS-2 [web UX](./2026-12-09-ts2-web-tailnet-3mode.md), TS-3
[Windows serve](./2026-12-09-ts3-win-tailscale-serve-relay-join.md), TS-5 [MagicDNS pinned dial](./2026-12-09-ts5-magicdns-pinned-dial.md);
earlier mobile work in [goat2_mobile_direct_tailscale](../../lanes/goat2_mobile_direct_tailscale.md) (QR v2, relay-less pairing).
Class C3 with C4 parts (Pen phone dialing and native bridge): plan audit and C-gate review by codex gpt-6.1-terra xhigh.

## Plan (P)

### What exists at the base (not rebuilt)

- QR v2 encode and decode with 0-2 relays and up to 4 direct `ip:port` addresses in RFC 1918, 100.64.0.0/10 or
  fc00::/7 (`packages/v1/pen-protocol/src/client/pairing.ts` `decodePairQr`); the machine record keeps them
  (`apps/mobile/src/connection/penMachines.ts` `direct`) and every dial passes them (`penSocket.ts`, Go
  `NodeWithDirectHints`).
- Go `pen/mobile` races direct candidates first, relays 100 ms later, remembers relay wins per node
  (`pen/internal/pathrace`), and accepts only private or overlay IP literals (`pen/mobile/mobile.go` `isDialableDirectIP`).
- Network change: expo-network type changes reset backoff, retire tunnels and send the `network-changed` wakeup
  (`apps/mobile/src/connection/platform.ts` `networkPathChanges`), which starts the Pen resume race
  (`packages/v1/client-runtime/src/connection/connectedLease.ts` `resumeRace`). The race replaces the socket only when the
  old one is silent, so a phone connected over a relay stays on it after Tailscale comes up.
- Phones cannot write host settings: `update_settings` is local UI only (`crates/goat2-host-ws/src/ws/phone.rs` policy).
  host_status reaches the phone with `lanConnections` (`crates/goat2-host-ws/src/ws/feeds_status.rs`) but nothing reads it.

### Gaps and units

1. **Candidate classes and MagicDNS names (core + Go, C4).**
   - `packages/goat2-client/src/directRoutes.ts` (pure, new): `classifyDirectCandidate(text)` gives `tailnet`
     (100.64.0.0/10, fd7a:115c:a1e0::/48), `magicdns` (a `*.ts.net` name) or `lan` (RFC 1918, other fc00::/7), else null;
     `parseManualDirectRoute(input, defaultPort)` takes an IPv4, a bare or bracketed IPv6, with or without a port, or a
     MagicDNS name (TS-5 `ValidName` rules) and returns the canonical candidate or a refusal reason (public, loopback,
     link-local, multicast, unspecified, zone, port, name, format). Shared vectors with the Go parser.
   - `pen/mobile`: a direct hint may be `<name>.<tailnet>.ts.net:<port>` (at most 2 per node; the form refuses a third).
     Names never reach pathrace or the system resolver, and there is never a second race: a name cache
     (`pen/mobile/magicnames.go`) resolves names through `pen/internal/magicdns` (Tailscale's 100.100.100.100 only, every
     answer a tailnet address, 2 s per lookup) and keeps the checked literals for 5 minutes. A dial adds the cached
     literals of its node's names to its ordinary direct candidates (one race, one winner: the existing arbitration and
     phone-slot behaviour) and starts a background refresh for a missing or stale entry; it waits for the lookup only
     when the node has nothing else to dial (names only). The cache is cleared on a re-race run. Tests: a slow resolver
     does not delay a dial that has other paths; a name-only node dials the pinned literal; a non-tailnet answer caches
     nothing; expiry and clear.
   - The QR format is unchanged (binary IP literals only); names come from manual routes.
2. **The path in use (Go bridge + native + JS).** The bridge keeps each socket's winning path (`direct` or the relay URL)
   and exposes `SocketPath(socketId)`; Swift and Kotlin expose `socketPath`; `PenSocket` reads it after open and records
   it in a per-node registry (`apps/mobile/src/connection/penPaths.ts`: path, opened at, last failure kind). It is read by
   the UI and by unit 6; the connection runtime is not changed.
3. **Manual direct routes (mobile).** `PenMachine.manualDirect` (up to 4, separate from the QR's `direct`); the
   target's `direct` is `mergeDirectRoutes(manual, qr)` (manual first, no repeats, at most 8). Go caps all candidates of a
   dial at 16 (`maxDirectCandidates`), cached learned addresses included, so 8 leaves room for those. Add and remove go
   through `penMachines` (serialized write) and re-register the target. Settings › machine › "Direct connection": routes
   with class (Tailnet / MagicDNS / LAN; "from pairing" or "added here"), Add route (field + refusal message), Remove for
   added routes.
4. **Host direct mode on the phone (read-only, TS-2 parity).** `readHostStatusFlags` gains `lanConnections` (additive;
   the web keeps its own watcher). Session method `goat2.lanConnections`. The TS-2 note model (relay only on Windows,
   relayless reason, lease, failed listener with Pen's error, listening address) moves to
   `packages/goat2-client/src/directMode.ts`; the web `DirectModeRow` calls it with unchanged output (its tests stay as
   they are). Mobile shows the three modes, the host's checked and the others disabled, the notes, and "Change this on
   <machine>: Settings › Machines › Direct connections". No `mode`: the on/off reading; no `lanConnections`: "This
   computer does not report it". The phone router keeps refusing `update_settings` (a phone choosing Off could cut its
   own only path).
5. **5-class diagnosis (core + mobile).** `packages/goat2-client/src/directDiagnosis.ts` (pure) maps what the phone
   observes to `direct`, `relay-only`, `tailnet-unreachable`, `auth-mismatch`, `offline`, or null when it cannot tell.
   Failure kinds come from the bridge's own sentinels: `not-listed` (ErrNotListed) and a plain `not-admitted` (old node:
   could also be GOAT not registered) are auth-mismatch, the second with "or GOAT is not running there";
   `unregistered` (ErrNotRegistered) is offline "GOAT is not running"; `node-offline` (4404); `unreachable` (nothing
   answered); `busy`/`over-cap` and anything else give null (the existing notices cover them). `phoneTailnet` (bridge
   `LocalTailnet()`: a local interface holds a Tailscale address) is true, false or null; false only ever words a hint
   ("this phone shows no Tailscale address"), never a certainty.
6. **Network change re-race.** Native path events: iOS `NWPathMonitor` and Android `registerNetworkCallback` (VPN
   networks included) send `onNetworkPathChanged`; the JS signature is expo-network's type + reachability, the native
   path summary (status, interface types, a VPN/other interface) and `LocalTailnet()`. It is recomputed on every native
   event, on every expo-network event and when the app comes to the foreground (a VPN toggled while suspended may send no
   event). One scheduler per app (`createDirectReRace`, unit-tested: seed, 1.5 s debounce also for changes during a run,
   single flight, one queued follow-up, 3 runs per 60 s, offline holds, dispose aborts the run through its signal) lives
   in the Wakeups layer and is disposed with it. A run, after checking its signal: forgets the relay winners and the name
   cache (bridge `ForgetRelayWinners()`), so every dial from then on gives direct candidates their head start, then does
   what a type change does today (backoff reset, tunnel retire, `network-changed` wakeup). That wakeup's existing resume
   race replaces a silent socket (now dialing direct first) and retries machines not connected. A live relay session that
   still answers is never closed automatically (plan audit r2 P1: a TCP answer is no proof the direct path
   authenticates, and a forced close is an outage). The machine's Direct connection section offers "Try direct
   connection" while it is on a relay with direct candidates: the person's tap forgets that node's relay win and
   reconnects it, and the redial still races the relays, so it lands on whichever path authenticates.

### Out of scope

The QR format (a name in the QR is a contract change), host writes from the phone, Hosted Web over ts.net, Android
(Android: no SDK on this Mac; the Kotlin is compiled on a mesh machine with the SDK, or reported NOT RUN).

### Verification plan

Red-first: unit tests for each new pure module, the name cache and socket path in Go,
`penMachines` manual routes, the wire's `lanConnections`, Go tests for names in `parseDirectCandidate` and pinned
resolution with a fake resolver, and socket path in the bridge. Gates: `pnpm --filter @goat2/mobile typecheck`,
`@goat/client-runtime` and `@goat2/client` typecheck and tests, web `src/settings/machines` tests, `go test` in `pen/`
(mobile, magicdns) and the bridge module, `pnpm check:ratchets`, `pnpm check:i18n`, `python3 scripts/v1-lift.py --check`,
`node scripts/check-discipline.ts origin/goat2 HEAD`; Hermes Release simulator build (`node scripts/mobile-testflight.ts
--simulator`) booted on `GOAT Dev iPhone` with before/after screenshots of the machine's Direct connection section.

## Audit (A)

r1 (codex gpt-6.1-terra xhigh): FAIL, resolved in this plan. P1 a second upgrade socket conflicts with the governor's
one racer and concurrent leases: replaced by a probe and one controlled redial per machine, sequential and cooled down
(unit 6). P1 resolving names before the race could stall relays: names now race beside the literal and relay race
(unit 1). P2 4401 kinds and Tailscale absence: unit 5. P2 scheduler lifecycle and VPN transitions: unit 6. P2 Android:
compile on a machine with the SDK. P3 Go cap is 16: unit 3. Read-only host mode confirmed.

r2 (same reviewer): FAIL, resolved. P1 two races confirm two sessions and can evict a live phone slot: names are now
resolved out of band into a cache and dialed as ordinary candidates of the one race (unit 1). P1 closing a live relay
socket on a TCP probe: removed. The automatic re-race covers silent sockets, unconnected machines and later dials;
upgrading a healthy relay session is the person's "Try direct connection" (unit 6). P2 diagnosis: 4404 is offline, a
relay that won is "the relay answered first" (direct may still have been pending), unknowns stay null. P2 scheduler:
debounce during a run and an abort signal. P2 Android: compiled on a mesh machine with the SDK as a gate, or NOT RUN
with the reason. P3 at most 2 names, enforced in the form.

## Build (B)

Commits on `goat/49077818` from `26f5ca3f7b`, each unit red first unless noted:

- `@goat2/client`: `directRoutes.ts` (candidate classes, manual route parsing, merge; 5 tests), `directReRace.ts` (debounce,
  single flight, budget, offline hold, abort on dispose; 6 tests), `directDiagnosis.ts` (five classes; 11 tests),
  `directMode.ts` (TS-2's mode and notes, `readLanConnections`; 6 tests). Each test file failed on the missing module
  first; the r2 audit's diagnosis and scheduler changes failed 4 tests before the fix. The web `DirectModeRow` now takes
  its notes from `directModeNotes`; its tests are unchanged and pass.
- `pen/mobile/magicnames.go`: MagicDNS hints kept as names (at most 2 per node), resolved through
  `pen/internal/magicdns` into a 5-minute cache of checked tailnet literals that join the one race; a name-only node waits
  for its lookup, others never do; `ForgetRelayWinners` also clears the cache; `LocalTailnet`. 9 tests, failing first on
  the missing code. The race run (`-count=3`) found a real bug: a lookup still running from before a clear stood in for
  new ones and filled nothing; `TestClearStartsANewLookupBesideOneFromBefore` fails without the fix (checked by swapping
  the fix out) and passes 10 runs under `-race` with it.
- Bridge (`apps/mobile/modules/goat-pen/go`): `Socket.Path()` (`direct`/`relay`, never the relay URL),
  `LocalTailnet`, `ForgetRelayWinners`, `ForgetNodeRelayWinner`; `go mod tidy` for `golang.org/x/net` (gomobile's
  bind runs `go list -m all`, which refused the untidy file).
- Native: iOS `PenNetworkPath.swift` (NWPathMonitor; status, interface types and names, never addresses) and Android
  `PenNetworkPath.kt` (`registerNetworkCallback` without NOT_VPN, so Tailscale's VPN network is reported); both send
  `onNetworkPathChanged` and answer `networkPathSummary`, `localTailnet`, `socketPath`, `forgetRelayWinners`,
  `forgetNodeRelayWinner`. The JS wrappers answer unknown on an older native build.
- Mobile: `penPaths.ts` (each machine's live path and last failure, fed by `PenSocket`; pairing sockets left out; reading
  the path can never touch the socket), `PenMachine.manualDirect` with `setManualDirect` (validated, at most 4 and 2
  names, re-registers the target), `directReRace.ts` wired into the Wakeups layer beside the existing type-change wakeup
  (one shared lazy load of the native module), `hostLanConnections.ts`, and the Direct connection section on the
  machine's settings screen (`DirectConnectionSection.tsx` / `DirectConnectionView.tsx`), copy in all nine locales.
  The view test was written after the view (rendering only, not red first).
- Client runtime: the phone wire keeps `host_status.lanConnections` beside its flags (not in `HostStatusFlags`, so the
  web's flag comparisons are untouched); session method `goat2.lanConnections`.

## Check (C)

On `4b66dcdf05` (the mobile suite rerun on `a6b433e43c`):

- `pnpm --filter @goat2/client typecheck` and `test`: exit 0. `packages/v1/client-runtime`: `pnpm typecheck` exit 0,
  `vp test run src/goat2 src/connection` exit 0.
- `apps/mobile` (`@goat/mobile`): `pnpm typecheck` exit 0. `pnpm test`: 842 files, 8072 passed, 1 skipped after moving
  the native calls out of the component (the first run failed only `reactCompilerCoverage` on `import()` in the
  component; that test passes now).
- `apps/web`: `vitest run --project unit src/settings/machines src/settings/MachinesSettingsPage.test.tsx`: 38 passed.
- `go test ./mobile ./internal/magicdns ./internal/pathrace` in `pen/` and `go test .` in the bridge module: ok.
- `pnpm check:ratchets` exit 0; `pnpm check:i18n` 0 problems; `python3 scripts/v1-lift.py --check` 0 problems;
  `node scripts/check-discipline.ts origin/goat2 HEAD` 0 findings (one fixed-sleep finding in a Go test was replaced by a
  wait on the lookup's own done channel).
- Hermes Release simulator build: `apps/mobile/modules/goat-pen/scripts/build-pen-mobile.sh ios` (this branch Go code), then
  `node scripts/mobile-testflight.ts --simulator --build-number 990409`: BUILD SUCCEEDED; `main.jsbundle` is "Hermes
  JavaScript bytecode, version 99".

## C-gate review

- r1 (codex gpt-6.1-terra xhigh, on `a6b433e43c`): FAIL. P1: "Try direct connection" called the environment retry, which
  only probes a healthy Pen lease, so a responsive relay session never redialed. Fixed in `c5014d3089`: the tap forgets
  the node's relay win, resets its backoff (the same governor choice as the machine sockets) and ends that machine's live
  machine sockets with close 4000, which the session maps to a transient error, so the supervisor redials with the
  direct head start and the relays still in the race; pairing sockets and other machines are untouched; with no live
  socket it falls back to the retry (`redialPenMachine` test, red on the missing function). P2s fixed: `ERR_PEN_OPEN`
  counts as unreachable only for network failures (the native modules wrap every other failure the same way; red
  first); the section reads host_status again every 5 s while shown; Android keeps Android's validated flag as a
  boolean (`contains("validated")` also matched "unvalidated").
- r2 (same reviewer, on `c5014d3089`): PASS, no P0/P1. It traced the 4000 close through the Go socket, the native
  close event, `wire.ts` and `session.ts` to the supervisor's retry (backoff may still apply, so the redial is prompt but
  not instant). Its P2 (a late host-status read could overwrite a newer one or the cleared state) is fixed forward with a
  read generation; no test for the reordering (the container needs the app runtime).

NOT RUN: Android compile and an Android device (no Android SDK on this Mac; the Kotlin was reviewed by reading in both
C-gate rounds); a live relay-to-direct upgrade on a device; the simulator screenshots on this Mac (agent device access
is off for this thread here; the coordinator captures them on a machine where it is on).
