// Seam (G20) for v1 apps/web/src/hooks/useThreadActionMenu.ts @916b5ccc1b2:
// Bridges per-thread CommandPalette actions onto GOAT 2's live host commands, reusing sidebar/threadMenu.ts.
import { useLayoutEffect, useSyncExternalStore } from "react";
import { cardsSubscribeOf } from "../lib/cardsSubscribe.ts";
import { findThreadCard, threadKey } from "../host/threadIdentity.ts";
import { deletingHere } from "./threadsDeletedHere.ts";
import type { ContextMenuItem, ScopedThreadRef } from "@goat2/contracts";
import { pinOrderKeyBetween } from "@goat2/client/thread-sort";
import type { ThreadCard } from "@goat2/contracts-rs";

import type { HostClient } from "../host/client.ts";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { localizeHostError } from "../i18n/hostErrors.ts";
import { webT } from "../i18n/index.ts";
import { confirmClearSession } from "../threads/clearSessionConfirm.ts";
import {
  shouldConfirmThreadAction,
  threadConfirmationPrompt,
  type ThreadConfirmationAction,
  type ThreadDeletePromptContext,
} from "../threads/threadConfirmations.ts";
import {
  notifyDeleteReceiptsChanged,
  showThreadDeletedUndoToast,
} from "../sidebar/threadDeleteUndoToast.ts";
import { requestCustomSnooze } from "../components/CustomSnoozeDialogHost";
import {
  threadActionRequiresOperate,
  type ThreadActionMenuId,
} from "../components/threadActionMenu.logic";
import { stackedThreadToast, toastManager } from "../components/ui/toast";
import { confirmWithDialogFallback, isConfirmDialogActive } from "../confirmDialog";
import { useSnoozeSettings } from "../generalSnoozePrefs";
import { currentPalettePort, usePalettePort } from "../palette/palettePort";
import { requestThreadRename } from "../RenameThreadDialog";
import { hasThreadsBelow } from "../sidebar/threadCleanupStore.ts";
import { openFinishedThreadsBelow, openMoveToProject, runThreadMenuPick, THREAD_MENU_MORE_ID, threadMenuItems, withoutThreadMenuIds } from "../sidebar/threadMenu";
import { installTimelineHost } from "../timeline/hostItems.ts";
import { useNavigate } from "../npm-shims/tanstack-react-router";
import { getClientSettings, useClientSettings } from "../hooks/useSettings";

export interface ThreadActionMenuResult {
  readonly items: ReadonlyArray<ContextMenuItem<ThreadActionMenuId>>;
  readonly run: (id: ThreadActionMenuId) => Promise<void>;
}

const NO_SUBSCRIBE = () => () => {};
const READ_NULL = (): ThreadCard | null => null;
const READ_NULL_FLAG = (): boolean | null => null;
const READ_FALSE = (): boolean => false;
const notConnectedDetail = () => webT("thread.action.notConnected");

const GLOBAL_AGENT_HIDDEN: ReadonlySet<ThreadActionMenuId> = new Set(["regenerate-title"]);

function topPinOrderKey(cards: Readonly<Record<string, ThreadCard>>): string | null {
  let firstKey: string | null = null;
  for (const card of Object.values(cards)) {
    const key = card.pinnedAt != null ? card.pinOrderKey : null;
    if (key == null) continue;
    if (firstKey === null || key < firstKey) firstKey = key;
  }
  return pinOrderKeyBetween(null, firstKey);
}

function failureToast(title: string, message: string): void {
  toastManager.add(
    stackedThreadToast({
      type: "error",
      title,
      description: localizeHostError(message),
    }),
  );
}

type CopiedThing = "path" | "branch" | "threadLink" | "threadId";

function copiedThing(what: string): CopiedThing {
  switch (what) {
    case "branch":
      return "branch";
    case "thread link":
      return "threadLink";
    case "thread ID":
      return "threadId";
    default:
      return "path";
  }
}

function copyTitleFor(what: string): string {
  switch (what) {
    case "path":
      return webT("sidebar.copied.path");
    case "thread link":
      return webT("sidebar.copied.thread");
    case "thread ID":
      return webT("sidebar.copied.threadId");
    default:
      return webT("sidebar.copied.other");
  }
}

function disableOperateItems(
  items: ReadonlyArray<ContextMenuItem<ThreadActionMenuId>>,
): ReadonlyArray<ContextMenuItem<ThreadActionMenuId>> {
  return items.map((item) => {
    const children = item.children ? disableOperateItems(item.children) : undefined;
    // More is a container: its read-only rows (Mark unread, Filter by project, Project settings) stay reachable offline.
    if (!threadActionRequiresOperate(item.id) || item.id === THREAD_MENU_MORE_ID) {
      return children ? { ...item, children } : item;
    }
    return {
      ...item,
      disabled: true,
      // Away from the host its reason wins over one the menu chose from flags it can no longer vouch for.
      detail: notConnectedDetail(),
      ...(children ? { children } : {}),
    };
  });
}

async function runHostCommand(
  client: HostClient | null,
  body: Parameters<HostClient["command"]>[0],
  failureTitle: string,
): Promise<boolean> {
  if (client === null || client.getSnapshot().connection !== "open") {
    failureToast(failureTitle, notConnectedDetail());
    return false;
  }
  const result = await client.command(body);
  if (!result.ok) {
    failureToast(failureTitle, result.error?.message ?? webT("pullRequestPanel.genericError"));
    return false;
  }
  return true;
}

async function confirmIfNeeded(
  action: ThreadConfirmationAction,
  title: string,
  deleteContext: ThreadDeletePromptContext = {},
): Promise<boolean> {
  const settings = getClientSettings();
  if (
    !shouldConfirmThreadAction(action, {
      confirmThreadUnpin: settings.confirmThreadUnpin,
      confirmThreadArchive: settings.confirmThreadArchive,
      confirmThreadDelete: settings.confirmThreadDelete,
    })
  ) {
    return true;
  }
  if (isConfirmDialogActive()) return false;
  const prompt = threadConfirmationPrompt(action, title, deleteContext);
  return confirmWithDialogFallback(
    prompt.message,
    prompt.variant === "destructive" ? { variant: prompt.variant } : undefined,
  );
}

export function useThreadActionMenu(input: {
  readonly threadRef: ScopedThreadRef | null;
  readonly projectCwd: string | null;
  readonly globalAgent?: boolean;
  readonly canShareWithGuest?: boolean;
}): { readonly readMenu: () => ThreadActionMenuResult | null } {
  const client = useOptionalHostClient();
  const port = usePalettePort();
  const navigate = useNavigate();
  const snoozeSettings = useSnoozeSettings();
  const timestampFormat = useClientSettings((settings) => settings.timestampFormat);

  // ratchet-allow react-effect-hooks -- bridges HostProvider client to non-hook threadEnvironment.stopSession AtomCommand
  useLayoutEffect(() => (client ? installTimelineHost(client) : undefined), [client]);

  const threadId = input.threadRef?.threadId ?? null;

  const hostCard = useSyncExternalStore(
    client ? cardsSubscribeOf(client) : NO_SUBSCRIBE,
    client && threadId !== null ? () => findThreadCard(client.getSnapshot().state.cards, threadId) : READ_NULL,
    READ_NULL,
  );
  const hostConnected = useSyncExternalStore(
    client ? client.subscribe : NO_SUBSCRIBE,
    client ? () => client.getSnapshot().connection === "open" : READ_FALSE,
    READ_FALSE,
  );

  // The palette reads the menu while rendering, so these follow the host status itself (client.subscribe need not fire for one).
  const subscribeStatus = client ? (onChange: () => void) => client.watchHostStatus(() => onChange()) : NO_SUBSCRIBE;
  const remoteThreadCommands = useSyncExternalStore(subscribeStatus, client ? () => client.remoteThreadCommands() : READ_NULL_FLAG, READ_NULL_FLAG);
  const remoteSideChatFork = useSyncExternalStore(subscribeStatus, client ? () => client.remoteSideChatFork() : READ_NULL_FLAG, READ_NULL_FLAG);

  const readMenu = (): ThreadActionMenuResult | null => {
    if (threadId === null) return null;
    const card = hostCard ?? port?.cards()[threadId] ?? null;
    if (card === null || card.kind === "bot") return null;

    const now = new Date();
    const menuOptions = {
      fromSearch: true,
      allowRename: true,
      presets: snoozeSettings.snoozePresets,
      timestampFormat,
      // As the host said them: null until its host status arrives (threadMenu.ts picks the wait sentence then).
      remoteThreadCommands,
      remoteSideChatFork,
      threadsBelow: client !== null && hasThreadsBelow(card, client.getSnapshot().state.cards),
    };
    // The machine-scoped key for a remote card: HostClient sends forwarded commands to that machine.
    const cmdThreadId = card.machine ? threadKey(card.id, card.machine) : card.id;
    const { items: rawItems, snoozePresets } = threadMenuItems(card, now, menuOptions);
    const filteredItems = input.globalAgent
      ? withoutThreadMenuIds(rawItems, GLOBAL_AGENT_HIDDEN)
      : rawItems;
    const connected = client !== null && hostConnected;
    const items = connected ? filteredItems : disableOperateItems(filteredItems);

    const run = async (action: ThreadActionMenuId): Promise<void> => {
      let pending: Promise<void> = Promise.resolve();
      const track = (work: Promise<unknown>) => {
        pending = work.then(() => undefined);
      };

      runThreadMenuPick(
        action,
        card,
        snoozePresets,
        new Date(),
        {
          pin: () => {
            const allCards = client?.getSnapshot().state.cards ?? port?.cards() ?? {};
            const orderKey = topPinOrderKey(allCards);
            track(
              runHostCommand(
                client,
                orderKey !== null
                  ? { type: "pin_thread", threadId: cmdThreadId, orderKey }
                  : { type: "pin_thread", threadId: cmdThreadId },
                webT("thread.action.pinFailed"),
              ),
            );
          },
          unpin: () => {
            track(
              (async () => {
                if (!(await confirmIfNeeded("unpin", card.title))) return;
                await runHostCommand(
                  client,
                  { type: "unpin_thread", threadId: cmdThreadId },
                  webT("thread.action.unpinFailed"),
                );
              })(),
            );
          },
          settle: () => {
            track(
              runHostCommand(
                client,
                { type: "settle_thread", threadId: cmdThreadId },
                webT("thread.action.settleFailed"),
              ),
            );
          },
          unsettle: () => {
            track(
              runHostCommand(
                client,
                { type: "unsettle_thread", threadId: cmdThreadId },
                webT("thread.action.reopenFailed"),
              ),
            );
          },
          snooze: (snoozedUntil) => {
            track(
              runHostCommand(
                client,
                { type: "snooze_thread", threadId: cmdThreadId, snoozedUntil },
                webT("thread.action.snoozeFailed"),
              ),
            );
          },
          customSnooze: () => {
            track(
              (async () => {
                const choice = await requestCustomSnooze();
                if (!choice) return;
                await runHostCommand(
                  client,
                  { type: "snooze_thread", threadId: cmdThreadId, snoozedUntil: choice.snoozedUntil },
                  webT("thread.action.snoozeFailed"),
                );
              })(),
            );
          },
          unsnooze: () => {
            track(
              runHostCommand(
                client,
                { type: "unsnooze_thread", threadId: cmdThreadId },
                webT("thread.action.wakeFailed"),
              ),
            );
          },
          setAutoSettle: (enabled) => {
            track(
              runHostCommand(
                client,
                { type: "set_auto_settle", threadId: cmdThreadId, enabled },
                webT("thread.action.autoSettleFailed"),
              ),
            );
          },
          rename: () => {
            track(
              (async () => {
                const nextTitle = await requestThreadRename(card.title);
                if (nextTitle === null || nextTitle === card.title.trim()) return;
                await runHostCommand(
                  client,
                  { type: "rename_thread", threadId: cmdThreadId, title: nextTitle },
                  webT("thread.rename.failedTitle"),
                );
              })(),
            );
          },
          regenerateTitle: () => {
            if (card.titleRegeneration != null) return;
            track(
              runHostCommand(
                client,
                { type: "regenerate_thread_title", threadId: cmdThreadId },
                webT("thread.action.regenerateFailed"),
              ),
            );
          },
          archive: () => {
            track(
              (async () => {
                if (!(await confirmIfNeeded("archive", card.title, { machine: card.machine ?? null }))) return;
                await runHostCommand(
                  client,
                  { type: "archive_thread", threadId: card.id, archived: true, ...(card.machine ? { machine: card.machine } : {}) },
                  webT("thread.action.archiveFailed"),
                );
              })(),
            );
          },
          clearSession: () => {
            track(
              (async () => {
                const latest = () => client?.getSnapshot().state.cards[cmdThreadId] ?? card;
                if (!(await confirmClearSession({ title: card.title, action: webT("sidebar.menu.clearSession"), card: latest }))) return;
                await runHostCommand(
                  client,
                  {
                    type: "clear_session",
                    threadId: card.id,
                    reason: card.kind === "bot" ? "bot_session_reset" : "user_clear",
                    ...(card.machine ? { machine: card.machine } : {}),
                  },
                  webT("thread.clearSessionFailed"),
                );
              })(),
            );
          },
          delete: () => {
            track(
              (async () => {
                const deleteContext = {
                  softDeleteReceipts: client?.softDeleteReceipts() ?? null,
                  machine: card.machine ?? null,
                };
                if (!(await confirmIfNeeded("delete", card.title, deleteContext))) return;
                if (!client) {
                  failureToast(webT("thread.action.deleteFailed"), notConnectedDetail());
                  return;
                }
                const wasActive = currentPalettePort()?.activeThreadId === card.id;
                try {
                  const res = await deletingHere(threadKey(card.id, card.machine), () => client.command({ type: "delete_thread", threadId: card.id, ...(card.machine ? { machine: card.machine } : {}) }));
                  if (!res.ok) {
                    failureToast(
                      webT("thread.action.deleteFailed"),
                      res.error?.message ?? webT("thread.action.refused"),
                    );
                    return;
                  }
                  const activePort = currentPalettePort();
                  if (activePort?.activeThreadId === card.id) {
                    activePort.openNewThread();
                  }
                  notifyDeleteReceiptsChanged();
                  if (res.value?.deleteReceipt) {
                    showThreadDeletedUndoToast({
                      client,
                      receipt: res.value.deleteReceipt,
                      title: card.title,
                      onRestored: (restoredId) => {
                        if (wasActive) {
                          currentPalettePort()?.openThread(restoredId);
                        }
                      },
                    });
                  }
                } catch (err) {
                  failureToast(
                    webT("thread.action.deleteFailed"),
                    err instanceof Error ? err.message : webT("thread.action.refused"),
                  );
                }
              })(),
            );
          },
          deleteFinished: () => openFinishedThreadsBelow(client, card, (message) => failureToast(webT("sidebar.menu.deleteFinished"), message)),
          moveToProject: () => openMoveToProject(client, card, (message) => failureToast(webT("sidebar.move.failed"), message)),
          copy: (text, what) => {
            const value = text || (what === "path" ? (input.projectCwd ?? "") : "");
            if (!value) {
              failureToast(
                what === "path" ? webT("thread.copy.pathUnavailable") : webT(`thread.copy.failed.${copiedThing(what)}`),
                what === "path"
                  ? webT("thread.copy.noPath")
                  : webT(`thread.copy.nothing.${copiedThing(what)}`),
              );
              return;
            }
            track(
              (async () => {
                if (typeof navigator === "undefined" || !navigator.clipboard) {
                  failureToast(webT(`thread.copy.failed.${copiedThing(what)}`), webT("thread.copy.clipboardUnavailable"));
                  return;
                }
                try {
                  await navigator.clipboard.writeText(value);
                  toastManager.add({
                    type: "success",
                    title: copyTitleFor(what),
                    description: value,
                  });
                } catch (error) {
                  failureToast(
                    webT(`thread.copy.failed.${copiedThing(what)}`),
                    error instanceof Error ? error.message : webT("thread.copy.clipboardUnavailable"),
                  );
                }
              })(),
            );
          },
          openProjectSettings: (projectId) => {
            track(
              navigate({
                to: "/settings/projects",
                search: projectId ? { projectId } : {},
              }),
            );
          },
        },
        { presets: snoozeSettings.snoozePresets, timestampFormat, remoteThreadCommands: menuOptions.remoteThreadCommands, remoteSideChatFork: menuOptions.remoteSideChatFork },
      );

      await pending;
    };

    return { items, run };
  };

  return { readMenu };
}
