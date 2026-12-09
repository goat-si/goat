import type { EnvironmentId } from "@goat/contracts";
import * as Effect from "effect/Effect";
import { Atom } from "effect/reactivity";
import * as ConnectionStorage from "../../connection/storage";
import { readStoredHubEnvironmentIdSync } from "../../connection/catalog-store";
import { appAtomRegistry } from "../../state/atom-registry";
import type { ConnectHubIntent } from "./connectHubIntent";

export { selectHubEnvironmentId } from "./connectHubIntent";

/**
 * Reactive stored Hub environment id shared across Mobile screens and `shell.ts`'s
 * `hotShellPersistenceTriggerAtom`. Always updated ONLY AFTER `HubEnvironmentStore.setHub`
 * has persisted to `goat.catalog.metadata.v2` so `syncHomeEnvironment` reads the new hub.
 */
export const storedHubIdAtom = Atom.make<EnvironmentId | null>(readStoredHubEnvironmentIdSync()).pipe(
  Atom.withLabel("mobile-stored-hub-id"),
);

export function publishStoredHubId(environmentId: EnvironmentId | null): void {
  appAtomRegistry.set(storedHubIdAtom, environmentId);
}

export const loadHubEnvironmentId = Effect.fn("mobile.hub.load")(function* () {
  const value = yield* (yield* ConnectionStorage.HubEnvironmentStore).readHub;
  publishStoredHubId(value);
  return value;
});

/**
 * Sets this phone's Hub to an already-paired environment WITHOUT removing any other machines.
 * Awaits durable catalog persistence first, then publishes `storedHubIdAtom` so `shell.ts`
 * runs `syncHomeEnvironment` once `catalog.isReady` is true (preserving P1-10 hydration safety).
 */
export const setHubEnvironment = Effect.fn("mobile.hub.set")(function* (
  environmentId: EnvironmentId,
) {
  yield* (yield* ConnectionStorage.HubEnvironmentStore).setHub(environmentId);
  publishStoredHubId(environmentId);
});

export const rememberHubEnvironment = Effect.fn("mobile.hub.remember")(function* (input: {
  readonly intent: ConnectHubIntent;
  readonly pairedEnvironmentId: EnvironmentId;
}) {
  if (input.intent === "hub" || input.intent === "change-hub") {
    yield* (yield* ConnectionStorage.HubEnvironmentStore).setHub(input.pairedEnvironmentId);
    publishStoredHubId(input.pairedEnvironmentId);
  }
});
