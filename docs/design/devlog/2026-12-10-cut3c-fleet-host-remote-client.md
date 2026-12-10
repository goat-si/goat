# Cut 3C: pure fleet, host and remote helpers moved from packages/v1/client-runtime into @goat2/client (2026-12-10)

Lane V1 Cut 3C, base `origin/goat2` `97315b2ae3`. Precedent: Cut 2A
([2026-12-10-overnight-cut2a-v1-seam-reduction.md](./2026-12-10-overnight-cut2a-v1-seam-reduction.md)).

## Goal and limits

Move the pure (no Effect, no Node, no `@goat/contracts` runtime values) fleet, host, hub and remote helpers of
`packages/v1/client-runtime/src` into `packages/goat2-client/src/shared/`, each behind its own subpath export, and
leave a thin re-export in the v1 file so `apps/web` and the lifted files keep their imports. Repoint the phone's
(`apps/mobile/src`) direct imports; `apps/desktop/src` imports none of these modules.

Out of bounds (other lanes): `work-log/`, `zip/`, `filePreview`, `imageAttachmentSize`, `markdownImages`,
`delayedStatus`, `textPaste`, `clock`, `queuedRunEdit`, `apps/web/src/v1/seam/**`, `packages/v1/shared`,
`packages/v1/contracts`, `packages/v1/provider-*`, `packages/v1/source-control-*`, `scripts/ratchets.json`, Rust.

## Audit (base)

`@goat2/client` may import only `@goat2/contracts-rs` and its own files (`goat2-client-impure-imports`, type-only
imports included), and `@goat2/contracts-rs` has none of the fleet or hub types, so a moved module describes the
contract shapes it reads with local structural types (the `@goat/contracts` types must stay assignable to them, so
v1 callers keep compiling and a contract change shows up as a type error in the v1 adapter).

| Module | Imports | Decision |
|---|---|---|
| `remoteReports.ts` | already a re-export of `@goat2/client/remote-reports` (Cut 2A) | repoint the phone only |
| `state/fleetText.ts`, `state/fleetLayout.ts` | none | move |
| `state/host-metrics.ts` | contract type | move, structural metrics type |
| `state/hubLinkTraffic.ts` | contract types | move, structural types |
| `state/fleetConnection.ts` | types from `cloudMachines` and `connection/presentation` | move, structural input |
| `state/fleetCloudAgents.ts`, `state/remoteLaunches.ts` | contract types, `scopeThreadRef` | move, generic over ids (`@goat2/client/scoped-refs`) |
| `cloudMachines.ts` | `hasCloudMachineAliasPrefix` (contract value) | move; the reserved `boat-` prefix is restated with a v1 parity test |
| `state/fleetMachineDescription.ts` | `cloudMachines`, `fleetText`, `FleetMachine` type, contract unions | move, structural machine input |
| `state/fleetHostHealth.ts` | three contract budget constants | move; constants restated with a v1 parity test |
| `hubNodes.ts` | `sessionGrantsScope`, `AuthHubProxyScope` (contract values) | partial: everything but `hubDeviceAccess` moves |
| `hubDevices.ts` | contract child-ready functions, `hubFleet` types | partial: the leaf label and save-error helpers move |
| `state/fleetHeat.ts` | `@goat/shared/quotaVerdict` values | stays (`packages/v1/shared` is another lane's) |
| `state/hubFleet.ts` | `@goat/shared/opencodexCompat` values | stays (same reason) |
| `state/fleet.ts`, `fleetPage.ts`, `hubMachines.ts`, `hubDeviceCommands.ts`, `hubProxySnapshot.ts`, `remoteLauncherFamilies.ts` | Effect atoms, runtime, registry | stay (Effect stores) |

Ratchet room at the base: `ts-orphan-exports-and-stubs` 298 / 300, so an export that only v1 tests call stays in its
v1 file next to the re-export (Cut 2A rule); `goat2-client-impure-imports` 0 / 0; `file-lines-over-1000` 0 / 0.

## Plan

1. `git mv` each moved module (and its test when the test needs no `@goat/contracts` values) to
   `packages/goat2-client/src/shared/`, swap contract imports for local structural types, add subpath exports.
2. Leave each v1 file as `export * from "@goat2/client/<subpath>"` plus what must stay (contract-bound functions,
   v1-test-only exports, branded wrappers where a generic return would lose a brand v1 callers need); record each in
   `scripts/v1-lift.d/cut3c_client.txt` as an `adapted:` line and regenerate `docs/v1-lift-inventory.md` if it changes.
3. Repoint `apps/mobile/src` imports of moved names to `@goat2/client/<subpath>`.
4. Verify (commands below) and run a Terra review until no P0/P1.

## Change

- Moved to `packages/goat2-client/src/shared/` behind their own subpaths: `fleetText` (`/fleet-text`), `fleetLayout`
  (`/fleet-layout`), `host-metrics` (`/host-metrics`, file `hostMetrics.ts`), `cloudMachines` (`/cloud-machines`),
  `fleetConnection` (`/fleet-connection`), `fleetMachineDescription` (`/fleet-machine-description`), `fleetHostHealth`
  (`/fleet-host-health`), `hubLinkTraffic` (`/hub-link-traffic`), `fleetCloudAgents` (`/fleet-cloud-agents`),
  `remoteLaunches` (`/remote-launches`), most of `hubNodes` (`/hub-nodes`) and the leaf helpers of `hubDevices`
  (`/hub-devices`: `CHILD_STEP_OUTCOME_LABEL`, the two setup notes, `missingCliLabel` and the three save-error
  sentences). Function bodies are unchanged; the one code edit is `launchedHere[0]!` to `launchedHere[0] ?? null`
  (`non-null-assertions` covers `packages/goat2-client`).
- Contract types became local structural types that the `@goat/contracts` types satisfy. `fleetCloudAgents`,
  `remoteLaunches` and `hubNodeRemovalInput` are generic over the id types (and the launch record), so branded ids
  pass through; the v1 files of the first two pin them to `EnvironmentId`, `ThreadId` and `RemoteLaunch`.
- Restated contract values: the `boat-` alias prefix (`hasCloudMachineAliasPrefix`) and the three storage budgets
  (`MEMORY_STORE_BUDGET_BYTES`, `MEMORY_STORE_TARGET_BYTES`, `HOST_HISTORY_BUDGET_BYTES`).
  `packages/v1/client-runtime/src/clientContractParity.test.ts` keeps each equal to its contract.
- Stayed in `packages/v1` next to the re-export: `hubDeviceAccess` (needs `sessionGrantsScope`), `hubDeviceList`,
  `presentChildSetup`, `disposableConsentEnded` (contract values and `hubFleet` devices), and the two v1-test-only
  exports `disposableRouteRefusal` and `hubLinkOfMachine` (`ts-orphan-exports-and-stubs` rule from Cut 2A).
  `fleetHeat`, `hubFleet`, `fleet`, `fleetPage`, `hubMachines`, `hubDeviceCommands`, `hubProxySnapshot` and
  `remoteLauncherFamilies` are unchanged (reasons in the audit table).
- Removed two exports nothing called, not even a test: `diskPercent` and `fleetIdleBillingLabel` (the phone words its
  own billing label since 2026-12-08, the seam dropped `diskPercent` in lift wave 7).
- Tests moved with their modules (fleet layout, cloud machines, machine description, host health, cloud agents,
  remote launches); fixtures use plain string ids, and fields the code never reads (`instanceId`, `registered`, the
  launcher's `kind`/`threadId`/labels) were dropped from them. `hubNodes`, `hubDevices` and `hubFleet` tests stay in v1
  and test through the re-exports.
- `apps/mobile/src`: 16 files (12 production, 4 tests) repointed to `@goat2/client` (remote-reports, fleet-layout, fleet-connection,
  fleet-machine-description, cloud-machines, hub-nodes, hub-devices, hub-link-traffic). Names that stayed in v1 keep
  their v1 import, and so do the branded `FleetCloudRun`, `FleetMachine` and `FleetThread` types. `apps/desktop/src` imports
  none of these modules.
- `scripts/v1-lift.d/cut3c_client.txt` records 10 `adapted:` v1 files; `docs/v1-lift-inventory.md` regenerated.

## Verification

On the branch head (see the report for its SHA):

- `pnpm --filter @goat2/client test`: 127 files, 1,268 tests passed; `tsc -p tsconfig.json` exit 0.
- `packages/v1/client-runtime`: `tsc --noEmit` exit 0; `vp test run` over `clientContractParity`, `hubNodes`, `hubDevices`,
  `state/hubFleet`, `state/fleetHeat`, `state/fleet`, `state/fleetMachineIdentity`, `state/fleetPage`: 8 files, 141 tests passed.
- `apps/mobile`: `vitest run` over `i18n/catalogs`, `UsageFleetSection`, `fleetGraphText`, `RemoteReportCard`: 4 files, 17 passed.
- `apps/mobile`: `CI=1 npx expo export --platform ios` into a scratch folder built the Hermes bundle (6,256 modules,
  36 MB `.hbc`), so Metro resolves every new `@goat2/client` subpath the phone imports.
- `NODE_OPTIONS=--max-old-space-size=6144 pnpm -r --workspace-concurrency=1 typecheck`: exit 0.
- `node scripts/check-ratchets.ts`: exit 0; `ts-orphan-exports-and-stubs` 298 / 300, `goat2-client-impure-imports` 0 / 0,
  `non-null-assertions` 0 / 0, `file-lines-over-1000` 0 / 0.
- `pnpm check:parity`: 0 findings. `pnpm check:i18n`: 0 problems. `python3 scripts/v1-lift.py --check`: 0 problems.
  `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.
- Review: Codex `gpt-6.1-terra` (high), one round, no P0/P1. The lead compared every moved body with its base version
  (`git show origin/goat2:<path>` against the new file): only type headers and the one `!` rewrite differ.

NOT RUN: GOAT Dev iPhone simulator boot and screenshot (this Linux build machine has no simulator; the PR Evidence
check needs one from a Mac for the `apps/mobile` import changes); Playwright e2e; cross-platform full CI.
