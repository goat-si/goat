import { createContext, use } from "react";

// Timeline rows don't forward follow-up props, so the enclosing surface supplies a handler
// through context. A visual's own handler takes precedence.
export interface LiveVisualFollowUp {
  readonly prompt: string;
  readonly title?: string | undefined;
}

/** False: it was not sent, and waits in the composer for the person. */
export type LiveVisualFollowUpHandler = (request: LiveVisualFollowUp) => boolean | void;

export const LiveVisualFollowUpContext = createContext<LiveVisualFollowUpHandler | undefined>(undefined);

export function useLiveVisualFollowUp(
  own: LiveVisualFollowUpHandler | undefined,
): LiveVisualFollowUpHandler | undefined {
  const provided = use(LiveVisualFollowUpContext);
  return own ?? provided;
}
