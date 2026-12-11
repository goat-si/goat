import { useAtomValue } from "@effect/atom-react";
import { scopeThreadRef } from "@goat2/client-runtime/environment";
import { EMPTY_ENVIRONMENT_THREAD_STATE } from "@goat2/client-runtime/state/threads";
import type { EnvironmentId, ThreadId } from "@goat2/contracts";
import { Atom } from "effect/reactivity";
import { useMemo } from "react";

import { environmentThreadDetails } from "../../state/threads";
import type { ThreadFeedHistoryControls } from "../threads/ThreadFeedLoadEarlierControl";
import { useThreadHistoryControls } from "../threads/useThreadHistoryControls";

const NO_HISTORY = Atom.make(EMPTY_ENVIRONMENT_THREAD_STATE.history).pipe(
  Atom.withLabel("goat-bot-history-pages:none"),
);

/**
 * The earlier-history controls of the conversation a Bot chat shows, the same ones a coding thread's feed uses:
 * the store's page cursor and loading state, and a load whose failure stays for Retry. Undefined when the
 * conversation has no earlier history.
 */
export function useGoatBotHistoryControls(
  environmentId: EnvironmentId | null,
  threadId: ThreadId | null,
): ThreadFeedHistoryControls | undefined {
  const ref = useMemo(
    () => (environmentId === null || threadId === null ? null : scopeThreadRef(environmentId, threadId)),
    [environmentId, threadId],
  );
  const history = useAtomValue(ref === null ? NO_HISTORY : environmentThreadDetails.historyAtom(ref));
  const thread = useMemo(
    () => (environmentId === null || threadId === null ? null : { environmentId, id: threadId }),
    [environmentId, threadId],
  );
  return useThreadHistoryControls(thread, history);
}
