# Pen 2: a dormant node recovers after its relays were retired

## Goal
A Pen 2 node that slept while its mesh moved to other relays (audit AUDIT-SAME-PEN-UNIFIED-UX, P1-7; seen live on a
Mac waking after 89 hours) reaches its mesh again on its own, without anyone running `goat2-pen relay add`.

## Baseline & Audit Evidence
- Baseline `origin/goat2` f98ed2aaa4 (2026-12-08).
- Inferred from reading code at f98ed2aaa4: the daemon dialed members and held uplinks only on `config.json` relays
  (`pen/internal/daemon/push.go` push, `servicedial.go`, `daemon.go` startUplinks); `relays.List` was used only by
  `pen/mobile` (`mobile.go` fallbackRelays, `direct_addrs.go`).
- Inferred: members never tell each other their relays. The relay hints of the `addrs` answer go to paired phones only;
  `admitAddrs` (`pen/internal/daemon/directaddrs.go`) refuses members with 4401. Learning from a member advertisement
  would be a protocol change, so this slice learns from where a member actually answered.

## Decisions
- Recovery runs only with `Options.FallbackRelays` (the CLI passes `relays.List`; `GOAT2_PEN_RELAY_RECOVERY=off` turns
  it off) and only when a configured relay is on that list: nodes on private relays or direct-only dial nothing new.
- Mesh pushes and `service.dial` race the list's other relays as `pathrace.OpenPathsFallback` fallbacks.
- A listed relay where an authenticated member session confirmed is learned (`relays-learned.json`, at most 8, keyed to
  the configured list it was learned under, filtered through the list on every use) and gets an uplink.
- No configured or learned uplink up for 30 s (three ticks, so sleep does not count) opens fallback uplinks on the
  list; they close once a configured or learned uplink is up.
- `config.json` is never written; explicit relay changes (op `relays`, `reconnect`, mesh replacement, offline edits)
  forget learned relays. Status and snapshot `relays` gain an optional `source` (`learned`/`fallback`).

## Verification
- Red first, with only the new option fields and no recovery logic: the five recovery tests failed (no uplink on the other relay,
  push `offline`, no learned relay, no recovery loop).
- `cd pen && go test -count=1 ./...`: exit 0. `go vet ./...`: ok.
- `go test -race -count=1 ./internal/daemon/ ./internal/cli/ ./internal/relays/ ./internal/pathrace/`: ok.
- Recovery tests `-race -count=10`: all passed. `TestServiceDialHangupCancelsTheDial` failed once in a `-race` run
  that overlapped the full suite; it does not set FallbackRelays (its dial path is unchanged), passed `-race -count=20`
  alone and in the later full `-race` package run.
- `node scripts/check-discipline.ts origin/goat2`: 0 findings. `pnpm check:ratchets`: exit 0.
- Independent review (codex gpt-6.1-terra xhigh, round 1): PASS, no P0/P1; P2s fixed (offline edits keep learned
  relays; learning not serialized with relay changes); P2 `relay rm` of a learned relay left as is.
- NOT RUN: a live two-machine relay migration; the Rust host and phones are unchanged (they read `source` as an
  unknown member).
