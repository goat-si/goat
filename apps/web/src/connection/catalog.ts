import type { EnvironmentId } from "@goat2/contracts";
import { Atom, AsyncResult } from "effect/reactivity";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { timelineHostAtom } from "../timeline/hostItems";

export const environmentCatalog = {
  stateAtom: Atom.family((environmentId: EnvironmentId) => Atom.make((get) => {
    const client = get(timelineHostAtom);
    const readPhase = () =>
      environmentId === GOAT2_ENVIRONMENT_ID && client?.getSnapshot().connection === "open"
        ? "connected" as const
        : "offline" as const;
    let phase = readPhase();
    if (client) {
      const sub = client.subscribeConnection ?? client.subscribe;
      const unsubscribe = sub(() => {
        const nextPhase = readPhase();
        if (nextPhase === phase) return;
        phase = nextPhase;
        get.setSelf(AsyncResult.success({ phase }));
      });
      get.addFinalizer(unsubscribe);
    }
    return AsyncResult.success({ phase });
  })),
};
