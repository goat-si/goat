# @goat2/client

Platform-neutral GOAT 2 client core shared by the Web/Desktop UI (`apps/web`) and the phone
(`packages/v1/client-runtime`, used by `apps/mobile`). It depends only on `@goat2/contracts-rs`: no DOM,
Electron, React or React Native. Each client plugs its own socket into the ports in `src/ports.ts`.

What lives here today (pilot, devlog `docs/design/devlog/2026-12-07-goat2-client-pilot.md`):

- `MachineInterestCoordinator` (`src/machineInterest.ts`): per-machine Pen 2 interest holds folded to one
  `set_machine_interest` / `open_machine` stream per connection.
- `isFailedStartHold` (`src/failedStart.ts`): a card whose engine could not start reads as a failed run.

Slice 2 (devlog `docs/design/devlog/2026-12-07-goat2-client-s2.md`):

- Child subagent helpers (`src/childSubagents.ts`): the child wake header, title, status/outcome mapping, provider slug
  rule and delegated-task text, used by the web timeline and the phone's thread projection.
- Queue fold (`src/queueFold.ts`) and id-level queue tracker (`src/queueTracker.ts`): the phone's queue rules, generic
  over its draft and time type. The web's `deriveThread` keeps its own rules for now (they differ; see the devlog).
- Stored JSON over `StoragePort` (`src/storage.ts`): the web outbox persists through it.
