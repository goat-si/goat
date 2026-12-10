import {
  AuthTerminalOperateScope,
  AuthTerminalReadScope,
  sessionGrantsScope,
  type EnvironmentId,
} from "@goat/contracts";

import { environmentSession } from "../../state/session";
import { useEnvironmentQuery } from "../../state/query";

/** Whether this connection may watch (read) or drive (operate) the environment's terminals. */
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
