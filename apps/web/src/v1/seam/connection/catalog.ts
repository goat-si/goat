import type { EnvironmentId } from "@goat/contracts";
import { Atom, AsyncResult } from "effect/reactivity";
import { GOAT2_ENVIRONMENT_ID } from "../goat2/environment";
import { timelineHostAtom } from "../goat2/timeline/hostItems";

export const environmentCatalog = {
  stateAtom: Atom.family((environmentId: EnvironmentId) => Atom.make((get) => {
    const client = get(timelineHostAtom);
    const connected = environmentId === GOAT2_ENVIRONMENT_ID && client?.getSnapshot().connection === "open";
    if (client) {
      const unsubscribe = client.subscribe(() => get.setSelf(AsyncResult.success({ phase: client.getSnapshot().connection === "open" ? "connected" : "offline" })));
      get.addFinalizer(unsubscribe);
    }
    return AsyncResult.success({ phase: connected ? "connected" : "offline" });
  })),
};
