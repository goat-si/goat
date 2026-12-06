import { createContext } from "react";

// GOAT 2: names the document a ChatMarkdown shows when it has no streamingId (a file preview, a PR description, a
// plan card), so its live-html visuals key their WidgetViewportLru height slot by that document. The name must not
// depend on the text: a file edit keeps its visuals mounted, and the same file open in two panes gets two names.
// ChatMarkdown's visualScopeKey prop sets it for one document; a surface may provide it for the one it shows.
export const ChatMarkdownVisualScopeContext = createContext<string | undefined>(undefined);
