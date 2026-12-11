import { createRemoteLauncherFamilies } from "@goat2/client-runtime/state/remote-launcher-families";
import { Atom } from "effect/reactivity";
import { useEffect } from "react";

import { environmentCatalog } from "../../connection/catalog";
import { appAtomRegistry } from "../../state/atom-registry";
import { environmentThreadShells, threadFamilies } from "../../state/threads";

const readyGenerationAtom = Atom.family((id: Parameters<typeof threadFamilies.generationAtom>[0]) =>
  Atom.make((get) =>
    get(threadFamilies.readinessAtom(id)) === null ? 0 : get(threadFamilies.generationAtom(id)),
  ),
);
const remoteFamilies = createRemoteLauncherFamilies({
  threadsAtom: environmentThreadShells.quietThreadShellsAtom,
  catalogAtom: environmentCatalog.catalogValueAtom,
  readyGenerationAtom,
  familyAtom: threadFamilies.familyAtom,
  mount: threadFamilies.mount,
});

/** Loads launchers on other machines that the shell left out, so their launched threads fold. */
export function useRemoteLauncherReads() {
  // oxlint-disable-next-line goat/react-effect-budget -- Retain remote launcher reads while a thread list owns the external registry.
  useEffect(() => remoteFamilies.retain(appAtomRegistry), []);
}
