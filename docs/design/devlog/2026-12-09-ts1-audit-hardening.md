# TS-1 audit and hardening: settled advertisement, storm guard, fail-closed Tailscale ranges

Lane: part8 TS-1 audit. Branch `goat2_part8_ts1_audit` from `origin/goat2` `ad347e3bba`. Follows
[2026-12-09-ts1-pen-tailnet-3mode.md](2026-12-09-ts1-pen-tailnet-3mode.md) (#4702) and W4-6a (#4830).

## Audit: what had landed

- Three modes `off` / `tailnet` / `lan` on `direct.set` (contract v1.16), one listener per Tailscale address in tailnet
  mode, the wildcard listener with mDNS in lan mode, Windows relay only for lan and tailnet behind `tailscale serve`
  (#4716).
- Separate `backendListeners` and `advertisedEndpoints`; an address is advertised only when a listener serves it.
- LAN candidates (W4-6a): private IPv4 on Wi-Fi and Ethernet only, virtual, VPN, WSL and Hyper-V adapters skipped, a
  self-probe before an address is handed out.
- Tailnet mode delayed its *listeners* by 15 s after an interface change.

## Gaps confirmed (red first)

1. The signed `addrs` record read the Tailscale addresses from the interfaces at the moment of each check. The 15 s
   settle covered the listeners only, so a check during a flap (the wake-from-sleep kick in `wake.go`, the hourly
   pass) signed a withdrawal. The listeners never changed, so nothing re-signed the record until the next hourly
   pass. Lan mode had no settle at all.
2. Nothing limited repeated re-signs. `addrs` records use the signer's lineage places (ADR-0026 shares), so a
   flapping interface could push the node's name and host-key records out.
3. `fd7a:115c:a1e0::/48` counted as Tailscale on any interface except bridges (`wg0`, ZeroTier, `eth1`), while IPv4
   needed a Tailscale interface and the LAN filter already treats those interfaces as tunnels.

Each failed on unmodified code in `pen/internal/daemon/direct_advert_test.go` (a withdrawal signed mid-flap, a
lan-mode flap signed twice, no backoff, three foreign fd7a addresses bound).

## Fix

- `directState.tailnet` holds the settled Tailscale set. It is set when a mode takes effect, by tailnet and serve
  reconciles and when the watcher applies a settled change. `closeDirectLocked` clears it, and `advertisedEndpoints`
  reads it (still filtered by what a listener serves).
- The tailnet watcher also runs in lan mode and compares against the settled set there.
- Advertisement budget (`advertBudget`, kept on the daemon so mode switches and watcher restarts do not refill it):
  each change the tailnet watcher applies spends one of 4 tokens, and one comes back every 2 hours. The share keeps
  records by hash, not by age, and nothing prunes a superseded `addrs` record, so the guard must bound the *rate* for
  every flap period: at most 4 + 12 changes a day. A lasting change waits at most 2 hours. Withdrawing every
  address when Tailscale disappears is free, so dead addresses are not left advertised.
- The watcher hands the set that settled to the reconcile (`reconcileTailnetLocked(ctx, want)`, also on the Windows
  serve path), so a second interface read taken at apply time is never applied unsettled.
- `tailscaleAddr` requires a Tailscale interface for IPv6 too.
- Contract "Modes (v1.16)" and [pen-lan-off.md](../pen-lan-off.md) describe the settled set and the guard (no wire
  change).
- Older tests that changed interfaces only to change the list now apply the settled set first (`settledNow`), and
  bare-daemon fixtures set it as a lan open does.

## Review

- Round 1 (codex `gpt-6.1-terra` xhigh): REQUEST_CHANGES. P1: the 5-minute cap still let a sustained flap pass the 144
  places of a lineage share in about 12 hours. P2: the watcher settled one interface read and applied another. Both
  fixed red first (`TestTailnetSustainedFlapSignsABoundedNumberOfRecords`, `TestTailnetStepAppliesTheSettledSnapshot`).
- Round 2 (same reviewer, continued): REQUEST_CHANGES. P1: the calm-spell reset still let an 11-minute flap apply about
  130 changes a day. P1: a 24 h hold could keep a lasting change and a Tailscale shutdown from applying for a day. P2:
  the Windows serve recheck read the interfaces live. Fixed with the budget above (red first: 130 changes a day for
  11-minute flaps and a held withdrawal on the round-1 code, at most 16 now with an immediate withdrawal) and by
  reconciling the settled set on a serve recheck. There was no third round (AGENTS.md allows at most two).
- Residual, owner decision needed: the budget bounds the rate, not the lifetime total. A lineage's 144 ordinary
  places are spent for good, so only mesh-level compaction (keep the newest `addrs` record per signer, as shares
  already do for `owner`) would bound it. That is an ADR-0026 consensus change outside this lane.

## Verification (fresh, Linux)

- `go test ./...` in `pen/`: exit 0. `go test -race -count=3 ./internal/daemon -run 'Tailnet|LAN|DirectMode|DirectSet|Addrs|Serve|Candidates'`: ok.
- `gofmt -l pen/`: only `pen/internal/daemon/account.go`, which is unformatted on `origin/goat2` too and belongs to another lane.
- `cargo fmt --all --check`, `pnpm check:ratchets`, `python3 scripts/v1-lift.py --check`, `node scripts/check-discipline.ts origin/goat2 HEAD`: pass.
- No Rust change. `cargo test --locked -p goat2-host-mesh`: 203 passed, 0 failed. `cargo clippy --locked -p goat2-host-mesh --tests -- -D warnings`: ok.

NOT RUN: a live check on a machine running Tailscale (flap, sleep and wake), macOS and Windows runs of the Go tests,
full `cargo test --workspace`.

