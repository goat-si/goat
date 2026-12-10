import {
  resolveLensToggle,
  type LensTerminal,
  type LensTerminalStatus,
  type MobileLens,
} from "@goat2/client";
import { AuthTerminalOperateScope, type EnvironmentId, type ThreadId } from "@goat/contracts";
import { useEffect, useRef } from "react";
import { Platform } from "react-native";

import * as Dialog from "../../../components/ui/Dialog";
import { useSafeGT } from "../../../i18n/safeGT";
import { scopedThreadKey } from "../../../lib/scopedEntities";
import { uuidv4 } from "../../../lib/uuid";
import { readEnvironmentScope } from "../../../state/session";
import { useKnownTerminalSessions } from "../../../state/use-terminal-session";
import { nextOpenTerminalId } from "../terminalMenu";
import { useTerminalAccess } from "../useTerminalAccess";
import {
  clearThreadLens,
  readThreadLens,
  reconcileThreadLens,
  showLensChat,
  showLensTerminal,
  terminalsRemovedSince,
  useThreadLens,
  type ListedTerminalsBaseline,
  type ThreadLensSnapshot,
} from "./threadLensStore";

function lensStatus(status: string): LensTerminalStatus {
  return status === "starting" || status === "running" || status === "exited" || status === "error"
    ? status
    : "unknown";
}

/** The thread lens is for phones and foldables; an iPad keeps its terminal route beside the chat. */
export function threadLensSupported(platform: { readonly OS: string; readonly isPad?: boolean }): boolean {
  return platform.OS === "android" || (platform.OS === "ios" && platform.isPad !== true);
}

export interface ThreadTerminalLens {
  readonly enabled: boolean;
  readonly key: string;
  readonly environmentId: EnvironmentId | null;
  readonly threadId: ThreadId | null;
  readonly snapshot: ThreadLensSnapshot;
  readonly terminals: ReadonlyArray<LensTerminal>;
  readonly labels: ReadonlyMap<string, string>;
  /** Each listed terminal's folder from the host's summary, for a restart from the picker. */
  readonly cwds: ReadonlyMap<string, string>;
  readonly canOperate: boolean;
  readonly canRead: boolean;
  /** The [chat | terminal] segment was tapped. */
  readonly select: (lens: MobileLens) => void;
  /** Show this terminal, or (null) the one the segment would pick. */
  readonly showTerminal: (terminalId: string | null) => void;
  readonly createTerminal: () => void;
}

/**
 * Lens controller for one thread (Part 7 MUX-4). 0 terminals: opens one with no dialog (or explains read-only access);
 * 1: shows it; 2+: shows the last active one and the picker. Showing the chat never closes a terminal.
 */
export function useThreadTerminalLens(input: {
  readonly environmentId: EnvironmentId | null;
  readonly threadId: ThreadId | null;
  readonly available: boolean;
}): ThreadTerminalLens {
  const gt = useSafeGT();
  const key =
    input.environmentId !== null && input.threadId !== null
      ? scopedThreadKey(input.environmentId, input.threadId)
      : "";
  const enabled = input.available && key !== "" && threadLensSupported(Platform);
  const snapshot = useThreadLens(key);
  const access = useTerminalAccess(enabled ? input.environmentId : null);
  const known = useKnownTerminalSessions({
    environmentId: enabled ? input.environmentId : null,
    threadId: input.threadId,
  });
  const sessions = known.sessions ?? [];
  const terminals: ReadonlyArray<LensTerminal> = sessions.map((session) => ({
    terminalId: session.target.terminalId,
    status: lensStatus(session.state.status),
    lastActiveAt:
      snapshot.lastActive[session.target.terminalId] ??
      (session.state.updatedAt ? Date.parse(session.state.updatedAt) || 0 : 0),
  }));
  const labels = new Map(
    sessions.map((session, index) => [session.target.terminalId, gt("Terminal {n}", { n: index + 1 })]),
  );
  const cwds = new Map(
    sessions.flatMap((session) =>
      session.state.summary?.cwd ? [[session.target.terminalId, session.state.summary.cwd] as const] : [],
    ),
  );
  const listedIds = terminals.map((terminal) => terminal.terminalId);

  const baselineRef = useRef<ListedTerminalsBaseline | null>(null);
  // oxlint-disable-next-line goat/react-effect-budget -- a terminal closed on another device leaves the lens store here
  useEffect(() => {
    if (!enabled || known.sessions === null) return;
    const { baseline, removed } = terminalsRemovedSince(baselineRef.current, key, listedIds);
    baselineRef.current = baseline;
    if (removed.length > 0) reconcileThreadLens(key, terminals, removed);
  }, [enabled, key, known.sessions]);
  // oxlint-disable-next-line goat/react-effect-budget -- leaving the thread unmounts its terminal views (the PTYs live on)
  useEffect(() => () => clearThreadLens(key), [key]);

  const spawn = () => {
    if (!enabled || input.environmentId === null) return;
    if (!readEnvironmentScope(input.environmentId, AuthTerminalOperateScope)) {
      Dialog.alert(
        gt("Terminal is read-only"),
        gt("This connection can watch terminals but cannot open one."),
      );
      return;
    }
    const terminalId = nextOpenTerminalId({
      listedTerminalIds: listedIds,
      ...(known.sessions === null ? { uniqueSuffix: uuidv4() } : {}),
    });
    showLensTerminal(key, terminalId, [...listedIds, terminalId], Date.now());
  };

  const showTerminal = (terminalId: string | null) => {
    if (!enabled) return;
    if (terminalId !== null) {
      showLensTerminal(key, terminalId, listedIds, Date.now());
      return;
    }
    const current = readThreadLens(key);
    const action = resolveLensToggle("chat", {
      terminals,
      lastActiveTerminalId: current.activeTerminalId,
      canOperate: access.canOperate,
    });
    if (action.kind === "spawn") spawn();
    else if (action.kind === "show") showLensTerminal(key, action.terminalId, listedIds, Date.now());
    else if (action.kind === "read-only-notice") {
      Dialog.alert(
        access.canRead ? gt("No terminal yet") : gt("Terminal access unavailable"),
        access.canRead
          ? gt("This connection can watch terminals but cannot open one. Existing terminals appear here when another device opens one.")
          : gt("This connection does not have permission to view terminals."),
      );
    }
  };

  return {
    enabled,
    key,
    environmentId: input.environmentId,
    threadId: input.threadId,
    snapshot,
    terminals,
    labels,
    cwds,
    canOperate: access.canOperate,
    canRead: access.canRead,
    select: (lens) => {
      if (lens === "chat") showLensChat(key);
      else if (readThreadLens(key).lens !== "terminal") showTerminal(null);
    },
    showTerminal,
    createTerminal: spawn,
  };
}
