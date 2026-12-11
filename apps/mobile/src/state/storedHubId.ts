import type { EnvironmentId } from "@goat2/contracts";
import { Atom } from "effect/reactivity";

import { readStoredHubEnvironmentIdSync } from "../persistence/hot-shell-store";
import { appAtomRegistry } from "./atom-registry";

/**
 * Reactive stored Hub environment id shared across Mobile screens and `shell.ts`'s
 * `hotShellPersistenceTriggerAtom`. Lives in a leaf module (avoiding `connection/storage.ts` and
 * `expo-secure-store`) so Node/Vitest startup paths stay free of native Expo imports.
 * Always updated ONLY AFTER `HubEnvironmentStore.setHub` has persisted to
 * `goat.catalog.metadata.v2` so `syncHomeEnvironment` reads the new hub.
 */
export const storedHubIdAtom = Atom.make<EnvironmentId | null>(readStoredHubEnvironmentIdSync()).pipe(
  Atom.withLabel("mobile-stored-hub-id"),
);

export function publishStoredHubId(environmentId: EnvironmentId | null): void {
  appAtomRegistry.set(storedHubIdAtom, environmentId);
}
