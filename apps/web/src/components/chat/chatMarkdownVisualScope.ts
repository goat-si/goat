import { createContext } from "react";

// Without a streaming ID, key visual heights by document and pane so
// edits preserve mounted visuals and two panes stay independent.
export const ChatMarkdownVisualScopeContext = createContext<string | undefined>(undefined);
