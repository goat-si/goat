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

## Verification

Pending.
