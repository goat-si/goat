# @goat2/client

Platform-neutral GOAT 2 client core shared by the Web/Desktop UI (`apps/web`) and the phone
(`packages/v1/client-runtime`, used by `apps/mobile`). It depends only on `@goat2/contracts-rs`: no DOM,
Electron, React or React Native. Each client plugs its own socket into the ports in `src/ports.ts`.

What lives here today (pilot, devlog `docs/design/devlog/2026-12-07-goat2-client-pilot.md`):

- `MachineInterestCoordinator` (`src/machineInterest.ts`): per-machine Pen 2 interest holds folded to one
  `set_machine_interest` / `open_machine` stream per connection.
- `isFailedStartHold` (`src/failedStart.ts`): a card whose engine could not start reads as a failed run.
