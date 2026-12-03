import { createContext } from "react";

/** True under a WorkspaceTabHeader drawn above the list, so the list skips the transparent native header's clearance. */
export const WorkspaceTabHeaderAboveContext = createContext(false);
