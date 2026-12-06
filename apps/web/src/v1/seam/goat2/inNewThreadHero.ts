import { createContext } from "react";

/** Marks the lifted DraftHeroHeadline rendered for GOAT 2's new-thread draft so seam state hooks
 * (useProjects, useEnvironments) expose the active machine's projects instead of only local projects. */
export const InNewThreadHero = createContext(false);
