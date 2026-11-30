// GOAT 2's find adapter supplies v1 MessagesTimeline's find context.
import { createContext } from "react";
import type { ThreadFindMatch } from "../../../components/chat/threadFind.ts";
export const ThreadFindTimelineContext = createContext<{
  readonly findOpen?: boolean;
  readonly findExpanded?: boolean;
  readonly findQuery?: string;
  readonly activeFindMatch?: ThreadFindMatch | null;
  readonly findNavigationId?: number;
} | null>(null);
