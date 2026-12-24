import { cardsSubscribeOf } from "../lib/cardsSubscribe.ts";
import { useWebT } from "../i18n/index.ts";
// Seam (G20) for v1 apps/web/src/hooks/useForkPaletteItems.tsx @916b5ccc1b2:
// Wires CommandPalette "Fork thread" / "Fork thread in new worktree" actions to GOAT 2's live `fork_thread` host command.
import { createElement, useRef, useState, useSyncExternalStore } from "react";
import { findThreadCard, threadKey } from "../host/threadIdentity.ts";
import { scopeThreadRef } from "@goat2/client/scoped-refs";
import { ThreadId, type EnvironmentId } from "@goat2/contracts";
import type { ForkWorktreeOptions, ThreadCard } from "@goat2/contracts-rs";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { remoteActionDetail } from "../host/remoteAction.ts";
import { ITEM_ICON_CLASS, type CommandPaletteActionItem } from "../components/CommandPalette.logic";
import { GitBranchIcon, GitForkIcon } from "../components/solar";
import { toastManager } from "../components/ui/toast";
import { buildThreadRouteParams } from "../threadRoutes";
import { currentPalettePort, subscribePalettePort, usePalettePort } from "../palette/palettePort";
import { forkOperation } from "../forkOperation";
import { useNavigate } from "../npm-shims/tanstack-react-router";
import { useCheckpointRollbackStore } from "../state/checkpointRollback.ts";
import type { HostClient } from "../host/client.ts";

const EMPTY: ReadonlyArray<CommandPaletteActionItem> = [];
const SEARCH_TERMS = ["fork", "copy", "duplicate", "branch off", "thread"];
const NO_SUBSCRIBE = () => () => {};
const READ_NULL = (): ThreadCard | null => null;
const READ_FALSE = (): boolean => false;
const READ_NULL_FLAG = (): boolean | null => null;

// React Compiler cannot compile a hook holding try/finally, so the fork runs in this module function. It is the
// handler's body moved as is: inFlightRef clears in the same microtask as before.
async function forkFromPalette(
  client: HostClient,
  card: ThreadCard,
  worktree: ForkWorktreeOptions | undefined,
  { activeThread, navigate, inFlightRef, setForking }: {
    activeThread: { readonly environmentId: EnvironmentId; readonly id: ThreadId };
    navigate: ReturnType<typeof useNavigate>;
    inFlightRef: { current: boolean };
    setForking: (forking: boolean) => void;
  },
): Promise<void> {
  inFlightRef.current = true;
  setForking(true);
  try {
    // The machine-scoped key: HostClient sends a remote thread's fork to its machine, never a same-id local thread.
    await forkOperation({ client, threadId: threadKey(card.id, card.machine), ...(worktree ? { worktree } : {}), open: (forkedId) => {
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
}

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
    client ? cardsSubscribeOf(client) : NO_SUBSCRIBE,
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
  // The palette port's cards change outside React with no event of their own: useSyncExternalStore reads this snapshot on
  // every render (as before) and also on a port swap. The host flag is subscribed to.
  const portCard = useSyncExternalStore(
    subscribePalettePort,
    () => (activeThread === null || hostCard != null ? undefined : port?.cards()[activeThread.id]),
    () => undefined,
  );
  const remoteSideChatFork = useSyncExternalStore(
    client ? (onChange) => client.watchHostStatus(() => onChange()) : NO_SUBSCRIBE,
    client ? () => client.remoteSideChatFork() : READ_NULL_FLAG,
    READ_NULL_FLAG,
  );

  if (activeThread === null) return EMPTY;
  const card = hostCard ?? portCard ?? null;
  if (card === null || card.sideChatOf || card.kind === "bot") return EMPTY;

  const connected = client !== null ? hostConnected : (port?.connected ?? false);
  const forkLabel = card.workspace?.worktreePath ? t("fork.sameWorktree") : t("fork.thread");
  // A thread on another machine forks there when this host forwards fork_thread (host_status remoteSideChatFork).
  const remoteBlocked = card.machine != null && remoteSideChatFork !== true;
  // Not connected says so first; a connected host that has not sent its status yet is waited for, not called old.
  const disabled = remoteBlocked && card.machine && connected && client !== null
    ? { disabled: true as const, description: remoteActionDetail(forkLabel, card.machine, remoteSideChatFork ?? null) }
    : forking
    ? { disabled: true as const, description: t("fork.forking") }
    : !connected || client === null
      ? { disabled: true as const, description: t("settings.machines.notConnected") }
      : {};
  // This client's checkpoint cache reads this machine's folders: a remote thread's card says whether it is in git.
  const canForkIntoWorktree = !remoteBlocked &&
    (card.machine == null && checkpointsCache?.loaded
      ? checkpointsCache.isGitRepo
      : Boolean(card.workspace?.branch || card.workspace?.worktreePath));

  const runFork = async (worktree?: ForkWorktreeOptions) => {
    if (remoteBlocked || inFlightRef.current) return;
    if (!client) {
      toastManager.add({
        type: "error",
        title: t("fork.failed"),
        description: t("settings.machines.notConnected"),
      });
      return;
    }
    await forkFromPalette(client, card, worktree, { activeThread, navigate, inFlightRef, setForking });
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
