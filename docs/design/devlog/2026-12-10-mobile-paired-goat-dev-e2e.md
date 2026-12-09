# Paired mobile E2E against an isolated GOAT Dev host

## Goal
Every iOS Simulator and Android emulator E2E pairs the shared device to its own scratch GOAT Dev host with seeded,
realistic data and opens the screen under test, so mobile PR screenshots show the changed UI instead of an empty
first screen. No run touches a live data home.

## Baseline & Audit Evidence
Baseline `origin/goat2` e02c13d8e7 (2026-12-10).

- Inferred from code: GOAT 2 phones pair only through a Pen link (`crates/goat2-host-ws/src/phone_pairing.rs`,
  `apps/mobile/src/connection/penPairing.ts`). The v1 `pairingUrl` bearer path in
  `apps/mobile/src/features/connection/ConnectionsNewRouteScreen.tsx` needs `/api/auth/session`, which goat2-host does
  not serve.
- Inferred: the Pen channel comes from the data folder name; only `.goat2-dev` is Dev
  (`crates/goat2-host-peer/src/pen.rs`), and the node lives at `<dataDir>/pen`, so a scratch `.goat2-dev` keeps the
  node inside scratch and matches the Dev app's `goat2-dev` scheme.
- Observed: a fresh host stores "connections on this network" off; the phone invite then fails until
  `settings set lanConnections true`, and `create_phone_invite` answers `not_available` for the first seconds while
  the Pen service registers.
- Observed: `GOAT2_ENGINE=fake` leaves out the ACP registry (`crates/goat2-host/src/server.rs`), and ACP agents fail to
  start without `goat2-acp-mcp-bridge` beside the host executable.
- Observed: the host rereads `PATH` from the login shell, so the Dev Pen binary is found beside the host executable,
  not through `PATH`.

## Decisions
- Scratch run at `~/.cache/goat2/scratch/mobile-paired-e2e/<run>/.goat2-dev`; the guard refuses live homes
  (`~/.goat2`, `~/.goat2-dev`, `~/.goat2-release`, `~/.goat`, `~/.t3`), the CLIsu volume, symlinks into them,
  paths outside the scratch root and socket paths macOS cannot bind.
- Host started under an allowlist environment (no parent `GOAT2_*`/`GOAT_*`, tokens or Electron mode), cloned with
  its `goat2` and `goat2-acp-mcp-bridge` siblings into scratch `bin/` beside a `goat2-dev-pen` built once by
  `pen/scripts/devbuild.sh`.
- Seed through the host's own commands, answered by Replay (dev): a scripted ACP agent registered as a local
  `acpRegistry` instance. Every other provider is disabled on the scratch host; the GOAT bot is switched to Replay.
- The harness accepts the pairing on the host (`answer_phone_pairing`) and prints the code for the phone side.
- Thread deep links use `<dataDir>/environment-id` (the id `phone_machine` gives the phone), never the Pen node id
  (review round 1, P1).
- Built-in providers are saved off in `provider-instances.json` before the host starts, so none is probed; the host
  still restores the login shell `PATH` and real `HOME`, so only the data dir is scratch.
- Owner update (2026-12-10): rich seed on by default, `--live-turn` (Replay or `--live-model codex:gpt-6-luna`),
  `--open-thread` / `--open-bot` / `--open-settings` / `--route`, and the skill states that an empty first screen
  is not evidence.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_mobile-paired-goat-dev-e2e | mobile paired E2E lane | harness, Replay (dev), skill | see PR |

## Verification Proofs
- `node --test scripts/mobile-paired-e2e.test.ts`: 24 pass, 0 fail (red first: the suite failed to load before the
  harness existed).
- `node scripts/mobile-paired-e2e.ts --platform none` on the installed Nightly host: seeded 4 threads and a GOAT Bot
  conversation on Replay (dev), minted a version 2 pair link with LAN and Tailscale direct addresses, stopped the
  host with SIGTERM; 0 `goat2-dev-pen` processes before and after, run folder removed.
- Same run with SIGTERM sent mid-seed: exit 143, host stopped, 0 host, Pen node or Replay agent processes left.
- Strict `tsc --noEmit` over the harness, tests and `scripts/lib/mobile-e2e/*`: no errors.
- Review round 1 (codex xai/grok-4.7 xhigh): one P1 (thread links used the Pen node id) and six P2s (pairing answer
  retry, `failed` seed status, pair links in error text, per-port adb cleanup, built-in provider probes, group
  SIGTERM), all fixed; smoke rerun green with links on the environment id.
- `pnpm -r typecheck`, `pnpm check:ratchets`, `python3 scripts/v1-lift.py --check`,
  `node scripts/check-discipline.ts origin/goat2 HEAD`: all exit 0.

NOT RUN: an iOS Simulator or Android emulator pass (this machine has no `simctl` and no Android SDK); whether the
mobile thread view renders the Replay screenshot image block.

## Open Gaps
1. Run `--platform ios` on a Mac with Xcode and `GOAT Dev iPhone`, and `--platform android` with `goat-dev`;
   confirm pairing, the deep links and the populated screens, and record the result here.
2. Seeded PR watch updates and remote reports are thread text. Host-native PR watch cards need a forge fixture.

