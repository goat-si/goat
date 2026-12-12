# E2E fix bundle: onboarding, mesh join, Pen CLI/install and download page

## Goal

Seven Devin E2E reports against `goat2` @ `ddd2e4384429` (re-read on `bd5406ab426`, which includes
`a99696f0cce6`):

| Issue | Severity | What a person sees today | Done when |
|---|---|---|---|
| #5550 | P1 | After a six-digit code join, "Start a thread on studio" is missing when the machine's GOAT name differs from its Tailscale name, and targets **another** machine named `studio` when one exists | The action targets the machine the join handshake named (its Pen node id), never a display-name lookalike |
| #5551 | P2 | After an account mesh join is approved, Ready offers only "Start first thread" | Ready offers "Start a thread on <approver>" once the approving machine is online |
| #5540 | P2 | A LAN code-join request is labelled "Source: Tailscale" | The card omits the transport row when the request does not say how it arrived |
| #5537 | P2 | `goat2 connect login` without a URL says "No Pen 2 login service yet" | The error says no sign-in URL is configured and names `--login-url`, `GOAT2_PEN_LOGIN`, `GOAT2_LOGIN_URL` |
| #5553 | P2 | `pen/README.md` tells people to curl an installer URL that returns 404 | The README points at a working install route and states the relay deploy prerequisite |
| #5555 | P2 | First-run OpenCode picker offers `opencode/flint-40b-free`, which fails on first dispatch | The first probe reads a current models.dev inventory |
| #5584 | P2 | The download page silently offers the 20261209.2 APK when GitHub rate-limits it | Page source lives outside this repository: contract written here, patched page handed to the owner for deploy |

Class: **C4** (additive wire field on `FleetMachine`, Pen account-join status, CLI error text).

## Baseline & Audit Evidence

Observed on `bd5406ab426` (reading code, commands below):

- #5550: `code_join_start` returns the Pen node id of the machine joined through
  (`crates/goat2-contracts/src/code_join.rs` `CodeJoinStarted.node_id`). `apps/web/src/onboarding/CodeJoinGate.tsx`
  (`connect`, joined phase) and `apps/web/src/fleet/AddMachineDialog.tsx` (`confirmCodeJoin`, `dispatchTarget`) drop it
  and call `matchUniqueRemoteMachine(..., { name })`. Fleet rows key machines by GOAT device id
  (`crates/goat2-host-mesh/src/pen_links/fleet_rows.rs`: `bindings.device_of(node_id)`), and no fleet row carries the
  Pen node id, so the web has no way to resolve the handshake's id today.
- #5551: `pen/internal/daemon/account_join.go` publishes the final `joined` status without `QueuedBy` /
  `QRApproverNodeID` (both set on `pending_approval`). Even with them, `apps/web/src/auth/CloudAuthGate.tsx`
  passes the approver's **Pen node id** as `nodeId` to `matchUniqueRemoteMachine`, which compares it with **device
  ids** and never falls back to the name: the QR path could not match either.
- #5540: `apps/web/src/onboarding/CodeJoinDock.tsx` hardcodes `source: "tailnet"`; `CodeJoinRequest` carries no source.
- #5537: `crates/goat2-host-cli/src/connect/login.rs` `resolve_login_url` returns the pre-Part-10 text. Pen itself
  defaults to `https://auth.trygoat.ai` (`pen/internal/login/login.go` `DefaultURL`), so the claim is false.
- #5553: `curl -s -o /dev/null -w '%{http_code}'` on the relay: `/install.sh`, `/install.ps1`, `/dl/` = 404,
  `/healthz` = 200 (2026-12-13). `pen/scripts/build.sh` writes the installer into `infra/pen-relay/public`, which is
  not in this repository; serving it is a Worker deploy. The GOAT 2 server installer on `goat-si/goat2-releases`
  answers 200 and supports `--join` with its bundled `goat2-pen`.
- #5555: reproduced with a scratch `HOME`/`XDG_*` and OpenCode 1.19.6: `opencode models opencode` lists
  `opencode/flint-40b-free` (built-in snapshot, no `models.json` yet); `opencode models opencode --refresh` lists
  `opencode/flint-v1.1-free` (about 1 s). OpenCode reads `<XDG cache>/opencode/models.json`, else its snapshot,
  and refreshes in the background after start, so the probe's immediate `GET /provider` sees the snapshot.
- #5584: the served `/goat2-download/` HTML (SHA-256 `0b11c17a...`) is deployed by a separate Cloudflare Worker
  (`goat2-site`) from files outside any repository; `load()` falls back to a hardcoded `ANDROID_FALLBACK`.

## Plan

1. **Contract** `crates/goat2-contracts/src/machine/fleet.rs`: `FleetMachine.pen_node_id: Option<String>`
   (`penNodeId?`, omitted when absent, validated as a Pen node id on read). Regenerate `packages/contracts-rs`.
   Host `fleet_rows.rs` sets it from the member it binds; `goat2-fleet` (this device) and test builders set `None`.
2. **Web** new `apps/web/src/fleet/joinedMachine.ts`: `onlineFleetMachineForPenNode(feed, penNodeId)`, the only
   matcher: a Pen node id decides, a display name never does (A-Gate round 1). CodeJoinGate and AddMachineDialog keep
   `started.value.nodeId` (`AddMachineFleetMember.penNodeId` for the prop fallback); CloudAuthGate passes the
   approval's `qrApproverNodeId` and shows the generic action when it names none. `matchUniqueRemoteMachine`
   (name matching, no other consumer) is deleted.
3. **Pen** `account_join.go`: the `joined` status keeps `QueuedBy` and `QRApproverNodeID` of the pending
   request it completes (same join generation).
4. **Web** `HomeAdmissionCard` `source` optional; no Source row without one; `CodeJoinDock` passes none.
5. **CLI** `login.rs` message; same code `login_service_unavailable` (scripts read it). Pen `NoServiceYet` text.
6. **OpenCode** `crates/goat2-engine-opencode/src/v1/models_cache.rs`: before the local probe starts its server, run
   `opencode models --refresh` (launch env and args, 5 s bound, output drained) when `<XDG cache>/opencode/models.json`
   is missing or older than 24 h; skipped when `OPENCODE_MODELS_PATH`, `OPENCODE_MODELS_URL` or
   `OPENCODE_DISABLE_MODELS_FETCH` is set, and for external servers. A refresh that leaves no catalog (models.dev
   unreachable) is skipped for 10 minutes; the home folder follows Bun's `os.homedir()` (`USERPROFILE` on Windows).
7. **Docs** `pen/README.md` install/join/login sections; `docs/RELEASE.md` download contract gets the Android rule
   (no frozen APK fallback; link to the releases list when metadata cannot be read).

## Verification plan (RED on the base, GREEN on the branch)

- `pnpm --filter @goat2/web exec vitest run src/onboarding/codeJoin.test.tsx src/fleet/AddMachineDialog.test.tsx src/auth/AccountMeshJoinPanel.test.tsx`
- `cargo test -p goat2-host-cli connect::tests`, `cargo test -p goat2-engine-opencode models_cache`,
  `cargo test -p goat2-host-mesh fleet`, `cargo test -p goat2-contracts`
- `(cd pen && go test ./internal/daemon -run 'TestAccountJoin')`
- Gates: `cargo fmt --check`, clippy on touched crates, `pnpm -r typecheck`, `pnpm check:ratchets`,
  `pnpm check:frontend --changed origin/goat2`, `scripts/check-discipline.ts`, `scripts/check-surface-parity.ts`.

## Decisions

- Pen node id on the fleet row (additive, optional) rather than a new lookup command: every surface that already
  reads the fleet feed can resolve a handshake id without another round trip.
- #5537 keeps the refusal and its code (the issue allows it; `connect/tests.rs` and `cli/tests.rs` pin the code).
- #5553 and #5584 need deploys outside this repository; this change documents them and does not deploy.
- A-Gate (codex gpt-6.1-terra xhigh): round 1 REVISE with one P1 (a unique online name could stand in for an offline
  approver), folded by dropping every name fallback; round 2 PASS.
- C-Gate round 1 (codex `xai/grok-4.7` xhigh, codex `anthropic/claude-opus-5-5` xhigh): both REVISE with the same P1,
  a hang test that armed its 1 s bound before the fake child proved it started (AGENTS.md fake-child rule). Removed:
  reaping on timeout is `ChildProcess::shutdown`'s job; the remaining tests never depend on the bound. Folded P2s: 5 s
  bound and a 10-minute skip after a failed refresh; `USERPROFILE` first on Windows; Add a machine reads its fleet prop
  only when it has no live fleet feed (a row the live feed hides is no target; new test, RED without the guard);
  `docs/RELEASE.md` says the live page still has the fixed fallback.

## Active Branches/SHAs

| Branch | Owner | Scope | Tip |
|---|---|---|---|
| `goat/867f869f` | this lane | all seven issues | PR head on base `3ebef2bcaa6` |

## Verification Proofs

Observed on the branch at `97266568070` / `09536940ac5` (base `e4d2a513d27`), RED runs on that base before each fix;
then rebased onto `3ebef2bcaa6` (no overlap but `docs/PROVENANCE.md`), where the web suites (`unit` over
`src/onboarding src/fleet src/auth src/palette`: 419 passed; `unit-compiled`: 462 passed) and the web typecheck ran again.

| Issue | Test | RED (before fix) | GREEN |
|---|---|---|---|
| #5550 | `apps/web/src/onboarding/codeJoin.test.tsx` (2 cases), `apps/web/src/fleet/AddMachineDialog.test.tsx` | button missing; lookalike `studio` targeted (`data-code-join-dispatch="test-other-peer"`) | pass, plain and React-Compiler projects |
| #5551 | `apps/web/src/auth/CloudAuthGate.readyDispatch.test.tsx` (3 cases); Go `TestDaemonAccountLoginLockedMeshQueuesWatchesApprovesAndJoins`, `TestJoinedStatusKeepsOnlyTheApproverOfThePendingRequestItCompletes` | Ready showed "Start first thread"; joined status had empty `QueuedBy`/`QRApproverNodeID` | pass |
| #5540 | `codeJoin.test.tsx` dock case | card text contained "SourceTailscale" | pass |
| #5537 | `crates/goat2-host-cli/src/connect/tests.rs` `login_without_url_fails...` | message "No Pen 2 login service yet (Part 10)..." | pass |
| #5555 | `crates/goat2-engine-opencode/src/v1/probe_tests.rs` `first_run_models` + `models_cache_tests.rs` (5) | calls were `--version`, `serve` (no refresh) | pass |
| contract | `crates/goat2-contracts/tests/rc1_machine.rs` `status_wire_shape_and_validation`, `goat2-host-mesh` `unlinked_fleet_machines_state_reflects_pen_online_flag` | field absent (compile error) | pass |

- React Compiler: a Chromium screenshot run first showed no first-thread button although the fleet row matched: the
  compiled components kept a value computed from a module-level store read. The helper now takes the feed from
  `useOptionalFleetFeed()`; the three web test files joined `COMPILED_UNIT_TESTS` and failed compiled before that change.
- #5584 (page outside this repo): a jsdom harness over the served page with GitHub answering 403 picked
  `goat2-android-beta-20261209.2.apk` (FAIL); the patched page links the Android releases and names no APK (PASS), and
  with the current release listed it offers that APK and checksum (PASS). Handed to the owner for deploy.
- Gates: `cargo fmt --all --check`; targeted `cargo test` (contracts, engine-opencode, host-cli, host-mesh, fleet);
  `GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated` then unblessed;
  `go test ./internal/daemon -run Account`, `./internal/login/...`, `./internal/cli/...`, `gofmt`, `go vet`;
  `pnpm -r typecheck`, `pnpm lint:oxlint`, `pnpm check:ratchets`, `pnpm check:frontend --changed origin/goat2`,
  `node scripts/check-discipline.ts`, `pnpm check:parity`, `pnpm check:i18n` (9 locales, 0 problems); vitest
  `src/onboarding src/fleet src/auth src/palette` (unit) and the three files in `unit-compiled`.
- Light and dark Chromium screenshots of the three changed surfaces are in the PR description.
- NOT RUN: workspace-wide `cargo test` / clippy (CI `ci:rust-full`, `ci:rust-test`); a live OpenCode 1.19.6 first-run
  probe through the GOAT host (the CLI reproduction above shows the snapshot vs refreshed catalog); a real two-machine
  code join and account approval (component and Pen daemon tests cover the handoff); Windows run of the refresh.

## Open Gaps

1. #5553: the relay Worker still answers 404 for `/install.sh`, `/install.ps1`, `/dl/`, so `goat2-pen invite` and the
   dashboard still print a relay install command that fails. Owner: deploy `pen/scripts/build.sh` output to the Worker.
2. #5584: the download page lives outside this repository (Worker `goat2-site`); the patched page and its harness were
   handed to the owner for deploy. The page also takes only the first `.apk` of a release (arm64) while it promises
   three ABIs.
3. #5551: `qrApproverNodeId` names the member that queued the request, which is the member that admits it (`goat2-pen
   approve` and the QR approval both run there). A Pen that queues without QR support names no node id; Ready then
   shows the generic action.
