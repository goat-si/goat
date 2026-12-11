// Seam for v1 apps/web/src/state/presentation.ts (goat 916b5ccc1b2): single-environment presentation map
// for lifted UsageLimits / UsageLimitsSection over GOAT 2's live provider list.
import type { EnvironmentId, ServerProvider, UsageLimitSourceSnapshots } from "@goat2/contracts";
import { Atom } from "effect/reactivity";

import { GOAT2_ENVIRONMENT_ID, GOAT2_ENVIRONMENT_LABEL } from "../goat2/environment";
import { goat2ProvidersAtom } from "../goat2/providerPort";

export interface Goat2EnvironmentPresentation {
  readonly entry: { readonly target: { readonly label: string } };
  readonly serverConfig: {
    readonly providers: readonly ServerProvider[];
    readonly usageLimitSources?: UsageLimitSourceSnapshots | undefined;
  } | null;
}

const presentationsWithProvidersAtom: Atom.Atom<
  ReadonlyMap<EnvironmentId, Goat2EnvironmentPresentation>
> = Atom.make((get) => {
  const providers = get(goat2ProvidersAtom);
  return new Map<EnvironmentId, Goat2EnvironmentPresentation>([
    [
      GOAT2_ENVIRONMENT_ID,
      {
        entry: { target: { label: GOAT2_ENVIRONMENT_LABEL } },
        serverConfig: providers ? { providers } : null,
      },
    ],
  ]);
}).pipe(Atom.withLabel("goat2:presentations-with-providers"));

export const environmentPresentations = {
  presentationsWithProvidersAtom,
};
