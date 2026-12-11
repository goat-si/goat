// True inside GOAT 2's V1CommandPalette mount so environments/projects seams expose peer machine labels
// for remote threads without leaking remote machines into settings or new-thread project pickers.
import { createContext } from "react";

export const InCommandPalette = createContext(false);
