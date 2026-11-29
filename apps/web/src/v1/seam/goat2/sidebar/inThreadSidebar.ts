// Lane F (gap G6): set by the thread sidebar's list. Its rows already are live GOAT 2 shells (a card streams as a whole), so
// a row reads no separate live shell there (seam state/entities.ts useThreadShell answers null, as it did before G6);
// v1's rowThreadWithLaunch would otherwise mark a running row as launching.
import { createContext } from "react";

export const InThreadSidebar = createContext(false);
