import type { EnvironmentId } from "@goat2/contracts";
import * as Effect from "effect/Effect";
import * as ConnectionStorage from "../../connection/storage";
import { publishStoredHubId, storedHubIdAtom } from "../../state/storedHubId";
import type { ConnectHubIntent } from "./connectHubIntent";

export { publishStoredHubId, storedHubIdAtom };
export { selectHubEnvironmentId } from "./connectHubIntent";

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
