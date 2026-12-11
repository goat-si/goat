import { AuthTerminalOperateScope, type EnvironmentId, type ThreadId } from "@goat2/contracts";
import { AsyncResult } from "effect/reactivity";

import { readEnvironmentScope } from "../../state/session";
import { terminalEnvironment } from "../../state/terminal";
import { useAtomCommand } from "../../state/use-atom-command";
import { confirmTerminalClose } from "./terminalClose";
import type { TerminalMenuSession } from "./terminalMenu";

/**
 * Closes terminals picked in the thread's Terminal menu after one confirmation; the host's
 * terminal close ends each shell and drops its history, as the terminal screen's Close does.
 */
export function useCloseThreadTerminals(input: {
  readonly environmentId: EnvironmentId | null;
  readonly threadId: ThreadId | null;
  readonly sessions: ReadonlyArray<TerminalMenuSession>;
}) {
  const closeTerminal = useAtomCommand(terminalEnvironment.close, "terminal close");
  return (terminalIds: ReadonlyArray<string>) => {
    const { environmentId, threadId } = input;
    if (environmentId === null || threadId === null) return;
    const terminals = input.sessions
      .filter((session) => terminalIds.includes(session.terminalId))
      .map((session) => ({ terminalId: session.terminalId, label: session.displayLabel }));
    confirmTerminalClose({
      environmentId,
      threadId,
      terminals,
      canClose: () => readEnvironmentScope(environmentId, AuthTerminalOperateScope),
      close: async (request) => AsyncResult.isSuccess(await closeTerminal(request)),
      onClosed: () => {},
    });
  };
}
