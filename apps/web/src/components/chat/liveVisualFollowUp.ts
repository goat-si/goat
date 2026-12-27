import { createContext, use } from "react";

// GOAT 2: a live-html visual's follow-up button (goat-viz `followUp(prompt)`) asks the surface showing it to send
// that prompt as the person's next message. v1's ChatMarkdown takes it as a prop that no GOAT 2 caller can reach
// through the lifted timeline rows, so a surface provides it here (V1ThreadTimeline's onVisualFollowUp, used by the
// bot chat as the mobile bot chat does: GoatBotScreen.tsx onVisualFollowUp). A visual's own onFollowUp prop wins.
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
