import { useWebT } from "../../../i18n/index.ts";
// Seam (G20) for v1 apps/web/src/hooks/useForkPaletteItems.tsx @916b5ccc1b2:
// Wires CommandPalette "Fork thread" / "Fork thread in new worktree" actions to GOAT 2's live `fork_thread` host command.
import { createElement, useRef, useState, useSyncExternalStore } from "react";
import { findThreadCard } from "../../../host/threadIdentity.ts";
import { scopeThreadRef } from "@goat/client-runtime/environment";
import { ThreadId, type EnvironmentId } from "@goat/contracts";
import type { ForkWorktreeOptions, ThreadCard } from "@goat2/contracts-rs";
import { useOptionalHostClient } from "../../../host/HostProvider.tsx";
import { remoteActionDetail } from "../../../host/remoteAction.ts";
import { ITEM_ICON_CLASS, type CommandPaletteActionItem } from "../../components/CommandPalette.logic";
import { GitBranchIcon, GitForkIcon } from "../../components/solar";
import { toastManager } from "../../components/ui/toast";
import { buildThreadRouteParams } from "../../threadRoutes";
import { currentPalettePort, usePalettePort } from "../goat2/palette/palettePort";
import { forkOperation } from "../goat2/forkOperation";
import { useNavigate } from "../npm/tanstack-react-router";
import { useCheckpointRollbackStore } from "../state/checkpointRollback.ts";

const EMPTY: ReadonlyArray<CommandPaletteActionItem> = [];
const SEARCH_TERMS = ["fork", "copy", "duplicate", "branch off", "thread"];
const NO_SUBSCRIBE = () => () => {};
const READ_NULL = (): ThreadCard | null => null;
const READ_FALSE = (): boolean => false;

/** "Fork thread" and, where applicable, "Fork thread in new worktree" for the open thread. */
export function useForkPaletteItems(
  activeThread: { readonly environmentId: EnvironmentId; readonly id: ThreadId } | null,
): ReadonlyArray<CommandPaletteActionItem> {
  const t = useWebT();
  const client = useOptionalHostClient();
  const port = usePalettePort();
  const navigate = useNavigate();
  const inFlightRef = useRef(false);
  const [forking, setForking] = useState(false);

  const hostCard = useSyncExternalStore(
    client ? client.subscribe : NO_SUBSCRIBE,
    client && activeThread
      ? () => findThreadCard(client.getSnapshot().state.cards, activeThread.id)
      : READ_NULL,
    READ_NULL,
  );
  const hostConnected = useSyncExternalStore(
    client ? client.subscribe : NO_SUBSCRIBE,
    client ? () => client.getSnapshot().connection === "open" : READ_FALSE,
    READ_FALSE,
  );
  const checkpointsCache = useCheckpointRollbackStore((state) =>
    activeThread ? state.checkpointsByThread[activeThread.id] : undefined,
  );

  if (activeThread === null) return EMPTY;
  const card = hostCard ?? port?.cards()[activeThread.id] ?? null;
  if (card === null || card.sideChatOf || card.kind === "bot") return EMPTY;

  const connected = client !== null ? hostConnected : (port?.connected ?? false);
  const forkLabel = card.workspace?.worktreePath ? t("fork.sameWorktree") : t("fork.thread");
  const disabled = card.machine
    ? { disabled: true as const, description: remoteActionDetail(forkLabel, card.machine) }
    : forking
    ? { disabled: true as const, description: t("fork.forking") }
    : !connected || client === null
      ? { disabled: true as const, description: t("settings.machines.notConnected") }
      : {};
  const isRemoteThread = card.machine != null;
  const canForkIntoWorktree =
    !isRemoteThread &&
    (checkpointsCache?.loaded
      ? checkpointsCache.isGitRepo
      : Boolean(card.workspace?.branch || card.workspace?.worktreePath));

  const runFork = async (worktree?: ForkWorktreeOptions) => {
    if (card.machine || inFlightRef.current) return;
    if (!client) {
      toastManager.add({
        type: "error",
        title: t("fork.failed"),
        description: t("settings.machines.notConnected"),
      });
      return;
    }
    inFlightRef.current = true;
    setForking(true);
    try {
      await forkOperation({ client, threadId: card.id, ...(worktree ? { worktree } : {}), open: (forkedId) => {
        const currentPort = currentPalettePort();
        if (currentPort) {
          currentPort.openThread(forkedId);
        } else {
          void navigate({
            to: "/$environmentId/$threadId",
            params: buildThreadRouteParams(
              scopeThreadRef(activeThread.environmentId, ThreadId.make(forkedId)),
            ),
          });
        }
      } });
    } finally {
      inFlightRef.current = false;
      setForking(false);
    }
  };

  const current: CommandPaletteActionItem = {
    kind: "action",
    value: "action:fork-thread",
    title: forkLabel,
    searchTerms: SEARCH_TERMS,
    icon: createElement(GitForkIcon, { className: ITEM_ICON_CLASS }),
    ...disabled,
    run: () => runFork(),
  };

  if (!canForkIntoWorktree) return [current];
  return [
    current,
    {
      kind: "action",
      value: "action:fork-thread-worktree",
      title: t("fork.newWorktree"),
      searchTerms: [...SEARCH_TERMS, "worktree"],
      icon: createElement(GitBranchIcon, { className: ITEM_ICON_CLASS }),
      ...disabled,
      run: () => runFork({ includeUncommitted: true }),
    },
  ];
}
