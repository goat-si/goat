import type { EnvironmentId } from "@goat2/contracts";
import { Atom } from "effect/reactivity";

import {
  threadBotChat,
  expectedPoolOwner,
  loadedMobileGoatBotSelection,
  pickMobileGoatBotHomeEnvironment,
  poolOwnerSnapshot,
  poolProfiles,
  resolveMobileGoatBotPoolRoute,
  routeStillLive,
  subscribePoolOwners,
  type MobilePoolRoute,
} from "../features/goat-bot/goatBotHomeMode";
import { mobileGoatBotEnvironmentInput } from "../features/goat-bot/mobileGoatBotEnvironments";
import { mobilePreferencesAtom } from "./preferences";
import { environmentPresentations } from "./presentation";

export {
  threadBotChat,
  expectedPoolOwner,
  loadedMobileGoatBotSelection,
  mobilePreferencesAtom,
  pickMobileGoatBotHomeEnvironment,
  poolOwnerSnapshot,
  poolProfiles,
  resolveMobileGoatBotPoolRoute,
  routeStillLive,
  type MobilePoolRoute,
};

export function toMobileGoatBotEnvironmentInputs(
  presentations: ReadonlyMap<
    EnvironmentId,
    {
      readonly entry: { readonly target: { readonly label: string } };
      readonly connection: Parameters<typeof mobileGoatBotEnvironmentInput>[0]["connection"];
      readonly serverConfig: Parameters<typeof mobileGoatBotEnvironmentInput>[0]["serverConfig"];
    }
  >,
) {
  return [...presentations].map(([environmentId, presentation]) =>
    mobileGoatBotEnvironmentInput({
      environmentId,
      label: presentation.entry.target.label,
      connection: presentation.connection,
      serverConfig: presentation.serverConfig,
    }),
  );
}

/** Reactive mirror of the Pool owner snapshot so home/pool atoms update when host_status arrives. */
export const poolOwnerSnapshotAtom = Atom.make((get) => {
  const stop = subscribePoolOwners(() => get.setSelf(poolOwnerSnapshot()));
  get.addFinalizer(stop);
  return poolOwnerSnapshot();
}).pipe(Atom.withLabel("mobile-pool-owner-snapshot"));

/** The saved GOAT Bot selection once preferences have loaded; undefined until then. */
export const mobileGoatBotSelectionAtom = Atom.make((get) =>
  loadedMobileGoatBotSelection(get(mobilePreferencesAtom)),
).pipe(Atom.withLabel("mobile-goat-bot-selection"));

function readBotEnvironmentInputs(get: Atom.AtomContext) {
  return [...get(environmentPresentations.presentationsAtom)].map(
    ([environmentId, presentation]) =>
      mobileGoatBotEnvironmentInput({
        environmentId,
        label: presentation.entry.target.label,
        connection: presentation.connection,
        serverConfig: presentation.serverConfig,
      }),
  );
}

/**
 * The active Pool route for GOAT Bot: `undefined` for a standalone computer, `null` when pooled
 * but waiting/refused/unagreed (never fall back to legacy refs), or a live `MobilePoolRoute`.
 */
export const mobileGoatBotPoolRouteAtom = Atom.make((get): MobilePoolRoute | null | undefined => {
  const selection = get(mobileGoatBotSelectionAtom);
  if (selection === undefined) return undefined;
  const snapshot = get(poolOwnerSnapshotAtom);
  const environments = readBotEnvironmentInputs(get);
  return resolveMobileGoatBotPoolRoute(
    environments,
    selection.botRef,
    selection.pickedEnvironmentId,
    snapshot,
  );
}).pipe(Atom.withLabel("mobile-goat-bot-pool-route"));

/**
 * The computer whose bot Home this device opens, picked as the roster and Home pick it. Threads
 * follows Home only there; every other computer keeps the listed-work rule.
 */
export const mobileGoatBotHomeEnvironmentIdAtom = Atom.make((get) => {
  const selection = get(mobileGoatBotSelectionAtom);
  // Until preferences load the Bots switch cannot open Home, so Home governs no computer.
  if (selection === undefined) return null;
  const snapshot = get(poolOwnerSnapshotAtom);
  const environments = readBotEnvironmentInputs(get);
  return (
    pickMobileGoatBotHomeEnvironment(
      environments,
      selection.botRef,
      selection.pickedEnvironmentId,
      snapshot,
    )?.environmentId ?? null
  );
}).pipe(Atom.withLabel("mobile-goat-bot-home-environment"));
