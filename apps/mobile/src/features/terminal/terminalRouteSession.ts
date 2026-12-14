import {
  AuthTerminalOperateScope,
  AuthTerminalReadScope,
  sessionGrantsScope,
  type EnvironmentId,
  type ThreadId,
} from "@goat2/contracts";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";
import { AsyncResult } from "effect/reactivity";

import { appAtomRegistry } from "../../state/atom-registry";
import { useEnvironmentQuery } from "../../state/query";
import { environmentSession, readEnvironmentScope } from "../../state/session";
import { terminalEnvironment } from "../../state/terminal";
import { resolveTerminalSessionLabel, type TerminalMenuSession } from "./terminalMenu";

export class TerminalClipboardReadError extends Schema.TaggedError<TerminalClipboardReadError>()(
  "TerminalClipboardReadError",
  { terminalId: Schema.String, cause: Schema.Defect() },
) {
  override get message(): string {
    return `Failed to read the clipboard for a paste into terminal ${this.terminalId}.`;
  }
}

export function useTerminalAccess(environmentId: EnvironmentId | null) {
  const session = useEnvironmentQuery(
    environmentId === null ? null : environmentSession.sessionStateAtom(environmentId),
  );
  const isAuthenticated = session.error === null && session.data?.authenticated === true;
  return {
    session,
    isAuthenticated,
    canOperate:
      isAuthenticated &&
      session.data !== null &&
      sessionGrantsScope(session.data, AuthTerminalOperateScope),
    canRead:
      isAuthenticated &&
      session.data !== null &&
      sessionGrantsScope(session.data, AuthTerminalReadScope),
  };
}

export function readLiveTerminalSessions(
  environmentId: EnvironmentId,
  threadId: ThreadId,
): ReadonlyArray<TerminalMenuSession> {
  if (!readEnvironmentScope(environmentId, AuthTerminalReadScope)) return [];
  const result = appAtomRegistry.get(terminalEnvironment.metadata({ environmentId, input: null }));
  const summaries = Option.getOrElse(AsyncResult.value(result), () => []);
  return summaries
    .filter((summary) => summary.threadId === threadId)
    .map((summary) => ({
      terminalId: summary.terminalId,
      cwd: summary.cwd,
      status: summary.status,
      hasRunningSubprocess: summary.hasRunningSubprocess,
      displayLabel: resolveTerminalSessionLabel(summary.terminalId, summary),
      updatedAt: summary.updatedAt,
    }));
}
