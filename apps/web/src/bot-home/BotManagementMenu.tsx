import { useEffect, useRef, useState, type KeyboardEvent, type MouseEvent, type ReactNode } from "react";
import type { ContextMenuItem } from "@goat2/contracts";
import type { MachineRef } from "@goat2/contracts-rs";
import { contextMenuForEvent, openContextMenuFromKeyboard } from "../contextMenuSource.ts";
import { showContextMenuFallback } from "../contextMenuFallback.ts";
import { useClient, useHostSelector } from "../host/HostProvider.tsx";
import type { BotRowData } from "../host/store.ts";
import { useWebT } from "../i18n/index.ts";
import { toastManager } from "../components/ui/toast";
import { DeleteBotDialog } from "../settings/bot/DeleteBotDialog.tsx";
import { ArchiveBotConfirmation } from "../settings/bot/ArchiveBotConfirmation.tsx";
import { useBotSidebarCopy } from "./sidebarCopy.ts";
import { threadKey } from "../host/threadIdentity.ts";
import { poolMainReaderFor } from "./poolMainBot.ts";

type BotManagementAction = "pin" | "settings" | "archive" | "delete";

type DeleteTarget = {
  readonly bot: BotRowData;
  readonly machine: MachineRef | null;
  readonly archived: boolean;
};

type ArchiveTarget = {
  readonly bot: BotRowData;
  readonly machine: MachineRef | null;
};

export type BotManagementTrigger = {
  readonly onContextMenu: (event: MouseEvent<HTMLElement>) => void;
  readonly onKeyboardContextMenu: (event: KeyboardEvent<HTMLElement>) => void;
  readonly moreButton: ReactNode;
};

export type BotManagementController = {
  readonly triggerFor: (bot: BotRowData, pinned: boolean, onTogglePin: () => void, className?: string, options?: { readonly allowLifecycle?: boolean; readonly allowPin?: boolean }) => BotManagementTrigger;
  readonly dialog: ReactNode;
};

function botMachine(bot: BotRowData): MachineRef | null {
  if (bot.card?.machine) return bot.card.machine;
  if (bot.avatarMachineId && bot.poolProfile) return { nodeId: bot.avatarMachineId, name: bot.avatarMachineId };
  return null;
}

function isRemotePoolBot(bot: BotRowData): boolean {
  // poolKey also identifies a local Hub roster. avatarMachineId is the verified
  // remote marker assigned by poolMainRows when the roster belongs elsewhere.
  return bot.avatarMachineId !== undefined;
}

function botManagementReady(bot: BotRowData, machine: MachineRef | null): boolean {
  return !isRemotePoolBot(bot) || machine !== null;
}

function botRosterSettled(bot: BotRowData, client: ReturnType<typeof useClient>): boolean {
  if (!bot.avatarMachineId || !bot.poolKey) return true;
  const reader = poolMainReaderFor(client);
  const pool = reader.snapshot();
  if (reader.refreshing() || pool === "waiting" || !pool || pool.key !== bot.poolKey) return false;
  const profile = pool.members?.find((candidate) => candidate.botId === bot.botId);
  return Boolean(profile && profile.name === bot.name && profile.archivedAt === bot.poolProfile?.archivedAt);
}

function archiveState(bot: BotRowData, client: ReturnType<typeof useClient>): boolean {
  if (bot.poolProfile) return Boolean(bot.poolProfile.archivedAt);
  const live = client.getSnapshot().state.bots[bot.botId];
  return Boolean(bot.card?.archivedAt || live?.archivedAt);
}

function botIsBusy(bot: BotRowData, client: ReturnType<typeof useClient>): boolean {
  if (!bot.card) return true;
  const card = bot.card;
  if (bot.state !== "idle" || card?.status === "running" || card?.status === "queued" || card?.status === "needs_you" || (card?.children.running ?? 0) > 0 || (card?.openAsks ?? 0) > 0) return true;
  const snapshot = client.getSnapshot().state;
  if (Object.values(snapshot.cards).some((candidate) => candidate?.botId === bot.botId && (
    candidate.status === "running" || candidate.status === "queued" || candidate.status === "needs_you" ||
    candidate.activeRunId != null || (candidate.children.running ?? 0) > 0 || (candidate.openAsks ?? 0) > 0
  ))) return true;
  let profile = bot.poolProfile ?? snapshot.bots[bot.botId];
  if (bot.avatarMachineId && bot.poolKey) {
    const poolReader = poolMainReaderFor(client);
    const pool = poolReader.snapshot();
    if (poolReader.refreshing() || pool === "waiting" || !pool || pool.key !== bot.poolKey) return true;
    profile = pool.members?.find((candidate) => candidate.botId === bot.botId);
    // A remote roster that cannot prove the current member is unsafe to archive
    // without the explicit confirmation dialog.
    if (!profile) return true;
  }
  if (!profile) return false;
  const machine = botMachine(bot);
  const openThreads = [profile.sessionThreadId, ...(profile.chatTabs ?? []).map((tab) => tab.threadId)];
  return openThreads.some((threadId) => {
    const candidate = snapshot.cards[threadKey(threadId, machine)];
    // A roster can name a live chat before its card arrives. Treat that unknown
    // state as busy because archive_bot stops and drains every owned session.
    if (!candidate) return true;
    return candidate.status === "running" || candidate.status === "queued" || candidate.status === "needs_you" ||
      candidate.activeRunId != null || (candidate.children.running ?? 0) > 0 || (candidate.openAsks ?? 0) > 0;
  });
}

function MoreIcon() {
  return (
    <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" aria-hidden="true" focusable="false">
      <circle cx="5" cy="12" r="2" />
      <circle cx="12" cy="12" r="2" />
      <circle cx="19" cy="12" r="2" />
    </svg>
  );
}

function moreButtonClass(className: string | undefined): string {
  return className ?? "bh-pin-action bh-more-action";
}

async function ensureBotCatalog(): Promise<void> {
  await import("../i18n/groups/bot.ts");
}

export function useBotManagementController({
  onOpenSettings,
  onDeleted,
  onArchiveStarted,
  onArchived,
  onArchiveFailed,
  onRestored,
  resolveCurrentBot,
}: {
  readonly onOpenSettings: (bot: BotRowData) => void;
  readonly onDeleted: (botId: string, machine: MachineRef | null) => void;
  readonly onArchiveStarted?: (botId: string, machine: MachineRef | null) => void;
  readonly onArchived?: (botId: string, machine: MachineRef | null) => void;
  readonly onArchiveFailed?: (botId: string, machine: MachineRef | null) => void;
  readonly onRestored?: (botId: string, machine: MachineRef | null) => void;
  readonly resolveCurrentBot?: (botId: string, machine: MachineRef | null) => BotRowData | null;
}): BotManagementController {
  const client = useClient();
  const t = useWebT();
  const copy = useBotSidebarCopy();
  const connected = useHostSelector((state) => state.connection === "open", Object.is);
  const [deleteTarget, setDeleteTarget] = useState<DeleteTarget | null>(null);
  const [deleteArchiveTarget, setDeleteArchiveTarget] = useState<DeleteTarget | null>(null);
  const [deleteNeedsArchiveConfirmation, setDeleteNeedsArchiveConfirmation] = useState(false);
  const [archiveTarget, setArchiveTarget] = useState<ArchiveTarget | null>(null);
  const [deleteBusy, setDeleteBusy] = useState(false);
  const [deleteError, setDeleteError] = useState<string | null>(null);
  const archiveToasts = useRef(new Map<string, string>());
  const resolveCurrentBotRef = useRef(resolveCurrentBot);
  useEffect(() => {
    resolveCurrentBotRef.current = resolveCurrentBot;
  }, [resolveCurrentBot]);

  const currentBot = (bot: BotRowData): BotRowData | null => resolveCurrentBotRef.current ? resolveCurrentBotRef.current(bot.botId, botMachine(bot)) : bot;

  const commandScope = (machine: MachineRef | null): { readonly machine?: MachineRef } => machine ? { machine } : {};
  const archiveToastKey = (bot: BotRowData, machine: MachineRef | null) => `${machine?.nodeId ?? "local"}:${bot.botId}`;

  const showFailure = (title: string, error: unknown) => {
    const description = typeof error === "string" ? error : error instanceof Error && error.message.trim() ? error.message : undefined;
    toastManager.add({
      type: "error",
      title,
      description,
    });
  };

  const restoreArchive = (bot: BotRowData, machine: MachineRef | null, toastId: string) => {
    void client.command({ type: "restore_bot", botId: bot.botId, ...commandScope(machine) }).then((result) => {
      if (result.ok) {
        onRestored?.(bot.botId, machine);
        return;
      }
      toastManager.add({
        type: "error",
        title: t("settings.bot.archived.restoreFailed"),
        description: result.error?.message,
      });
      toastManager.close(toastId);
    }, (error: unknown) => {
      toastManager.add({
        type: "error",
        title: t("settings.bot.archived.restoreFailed"),
        description: typeof error === "string" ? error : error instanceof Error ? error.message : undefined,
      });
      toastManager.close(toastId);
    });
  };

  const showArchiveUndo = (bot: BotRowData, machine: MachineRef | null) => {
    const key = archiveToastKey(bot, machine);
    const previousToast = archiveToasts.current.get(key);
    if (previousToast) toastManager.close(previousToast);
    const toastId = toastManager.add({
      type: "success",
      title: t("settings.bot.archived.title", { name: bot.name }),
      description: `${copy.archiveDetail} ${copy.archiveRestoreNote}`,
      timeout: 10_000,
      actionProps: {
        children: t("settings.bot.archived.restore"),
        onClick: () => {
          if (archiveToasts.current.get(key) !== toastId) return;
          archiveToasts.current.delete(key);
          toastManager.close(toastId);
          restoreArchive(bot, machine, toastId);
        },
      },
    });
    archiveToasts.current.set(key, toastId);
  };

  const archive = async (bot: BotRowData, confirmed = false) => {
    let current = currentBot(bot);
    if (!current) {
      showFailure(t("settings.bot.lifecycle.archiveFailed"), t("appError.doneOnMachine", { machine: bot.avatarMachineId ?? bot.botId }));
      return;
    }
    let currentMachine = botMachine(current);
    try {
      await ensureBotCatalog();
      current = currentBot(bot);
      if (!current) {
        showFailure(t("settings.bot.lifecycle.archiveFailed"), t("appError.doneOnMachine", { machine: bot.avatarMachineId ?? bot.botId }));
        return;
      }
      currentMachine = botMachine(current);
      if (!confirmed && botIsBusy(current, client)) {
        setArchiveTarget({ bot: current, machine: currentMachine });
        return;
      }
      onArchiveStarted?.(current.botId, currentMachine);
      const result = await client.command({ type: "archive_bot", botId: current.botId, ...commandScope(currentMachine) });
      if (!result.ok) {
        onArchiveFailed?.(current.botId, currentMachine);
        showFailure(t("settings.bot.lifecycle.archiveFailed"), result.error?.message);
        return;
      }
      onArchived?.(current.botId, currentMachine);
      showArchiveUndo(current, currentMachine);
    } catch (error) {
      if (current) onArchiveFailed?.(current.botId, currentMachine);
      showFailure(t("settings.bot.lifecycle.archiveFailed"), error);
    }
  };

  const finishDelete = async (target: DeleteTarget, archivedNow: boolean): Promise<void> => {
    try {
      const result = await client.command({ type: "delete_bot", botId: target.bot.botId, ...commandScope(target.machine) });
      if (!result.ok) {
        setDeleteError(archivedNow
          ? t("settings.bot.lifecycle.archivedNow", { name: target.bot.name, error: result.error?.message ?? t("settings.bot.lifecycle.deleteFailed") })
          : result.error?.message ?? t("settings.bot.lifecycle.deleteFailed"));
        setDeleteBusy(false);
        return;
      }
      const key = archiveToastKey(target.bot, target.machine);
      const toastId = archiveToasts.current.get(key);
      if (toastId) {
        toastManager.close(toastId);
        archiveToasts.current.delete(key);
      }
      setDeleteTarget(null);
      setDeleteArchiveTarget(null);
      setDeleteNeedsArchiveConfirmation(false);
      setDeleteBusy(false);
      onDeleted(target.bot.botId, target.machine);
    } catch (error) {
      setDeleteError(error instanceof Error && error.message.trim() ? error.message : t("settings.bot.lifecycle.deleteFailed"));
      setDeleteBusy(false);
    }
  };

  const archiveAndDelete = async (target: DeleteTarget) => {
    setDeleteBusy(true);
    setDeleteError(null);
    const current = currentBot(target.bot);
    if (!current) {
      setDeleteError(t("appError.doneOnMachine", { machine: target.bot.avatarMachineId ?? target.bot.botId }));
      setDeleteBusy(false);
      return;
    }
    const currentMachine = botMachine(current);
    const currentArchived = archiveState(current, client);
    if (!botRosterSettled(current, client) || current.name !== target.bot.name || currentArchived !== target.archived) {
      setDeleteArchiveTarget(null);
      setDeleteTarget({ bot: current, machine: currentMachine, archived: currentArchived });
      setDeleteNeedsArchiveConfirmation(target.archived && !currentArchived);
      setDeleteError(t("settings.bot.lifecycle.deleteFailed"));
      setDeleteBusy(false);
      return;
    }
    const activeTarget: DeleteTarget = { bot: current, machine: currentMachine, archived: currentArchived };
    try {
      if (!activeTarget.archived) {
        onArchiveStarted?.(activeTarget.bot.botId, activeTarget.machine);
        const archivedResult = await client.command({ type: "archive_bot", botId: activeTarget.bot.botId, ...commandScope(activeTarget.machine) });
        if (!archivedResult.ok) {
          onArchiveFailed?.(activeTarget.bot.botId, activeTarget.machine);
          setDeleteError(archivedResult.error?.message ?? t("settings.bot.lifecycle.archiveBeforeDeleteFailed"));
          setDeleteBusy(false);
          return;
        }
        onArchived?.(activeTarget.bot.botId, activeTarget.machine);
      }
      setDeleteArchiveTarget(null);
      setDeleteNeedsArchiveConfirmation(false);
      setDeleteTarget({ ...activeTarget, archived: true });
      await finishDelete(activeTarget, !activeTarget.archived);
    } catch (error) {
      onArchiveFailed?.(activeTarget.bot.botId, activeTarget.machine);
      setDeleteError(error instanceof Error && error.message.trim() ? error.message : t("settings.bot.lifecycle.deleteFailed"));
      setDeleteBusy(false);
    }
  };

  const deleteBot = async (target: DeleteTarget) => {
    setDeleteBusy(true);
    setDeleteError(null);
    const current = currentBot(target.bot);
    if (!current) {
      setDeleteError(t("appError.doneOnMachine", { machine: target.bot.avatarMachineId ?? target.bot.botId }));
      setDeleteBusy(false);
      return;
    }
    const currentMachine = botMachine(current);
    const currentArchived = archiveState(current, client);
    if (!botRosterSettled(current, client)) {
      setDeleteError(t("settings.bot.lifecycle.deleteFailed"));
      setDeleteBusy(false);
      return;
    }
    if (current.name !== target.bot.name || currentArchived !== target.archived) {
      setDeleteTarget({ bot: current, machine: currentMachine, archived: currentArchived });
      setDeleteNeedsArchiveConfirmation(target.archived && !currentArchived);
      setDeleteError(t("settings.bot.lifecycle.deleteFailed"));
      setDeleteBusy(false);
      return;
    }
    const activeTarget: DeleteTarget = { bot: current, machine: currentMachine, archived: currentArchived };
    if (deleteNeedsArchiveConfirmation && !activeTarget.archived && botIsBusy(current, client)) {
      setDeleteNeedsArchiveConfirmation(false);
      setDeleteTarget(null);
      setDeleteArchiveTarget(activeTarget);
      setDeleteBusy(false);
      return;
    }
    setDeleteNeedsArchiveConfirmation(false);
    try {
      onArchiveStarted?.(activeTarget.bot.botId, activeTarget.machine);
      if (!activeTarget.archived) {
        const archivedResult = await client.command({ type: "archive_bot", botId: activeTarget.bot.botId, ...commandScope(activeTarget.machine) });
        if (!archivedResult.ok) {
          onArchiveFailed?.(activeTarget.bot.botId, activeTarget.machine);
          setDeleteError(archivedResult.error?.message ?? t("settings.bot.lifecycle.archiveBeforeDeleteFailed"));
          setDeleteBusy(false);
          return;
        }
        onArchived?.(activeTarget.bot.botId, activeTarget.machine);
        setDeleteTarget({ ...activeTarget, archived: true });
      }
      await finishDelete(activeTarget, !activeTarget.archived);
    } catch (error) {
      onArchiveFailed?.(activeTarget.bot.botId, activeTarget.machine);
      setDeleteError(error instanceof Error && error.message.trim() ? error.message : t("settings.bot.lifecycle.deleteFailed"));
      setDeleteBusy(false);
    }
  };

  const execute = async (action: BotManagementAction, bot: BotRowData, pinned: boolean, onTogglePin: () => void, allowLifecycle: boolean) => {
    const target = currentBot(bot);
    if (action === "pin") {
      onTogglePin();
      return;
    }
    if (!target) {
      if (action === "archive" || action === "delete") {
        showFailure(t(action === "archive" ? "settings.bot.lifecycle.archiveFailed" : "settings.bot.lifecycle.deleteFailed"), t("appError.doneOnMachine", { machine: bot.avatarMachineId ?? bot.botId }));
      }
      return;
    }
    const machine = botMachine(target);
    const ready = botManagementReady(target, machine);
    if (action === "settings") {
      if (ready) onOpenSettings(target);
    } else if (action === "archive") {
      if (allowLifecycle && ready && connected && target.role !== "main") {
        if (botIsBusy(target, client)) {
          try {
            await ensureBotCatalog();
            setArchiveTarget({ bot: target, machine });
          } catch (error) {
            showFailure(copy.archiveFailed, error);
          }
        } else void archive(target);
      }
    } else if (action === "delete") {
      if (ready && connected && target.role !== "main") {
        try {
          await ensureBotCatalog();
          setDeleteError(null);
          setDeleteNeedsArchiveConfirmation(false);
          setDeleteTarget({ bot: target, machine, archived: archiveState(target, client) });
        } catch (error) {
          showFailure(copy.deleteFailed, error);
        }
      }
    }
  };

  const itemsFor = (bot: BotRowData, pinned: boolean, allowLifecycle: boolean, allowPin: boolean): ReadonlyArray<ContextMenuItem<BotManagementAction>> => {
    const machine = botMachine(bot);
    const ready = botManagementReady(bot, machine);
    const blockedDetail = !ready ? t("appError.doneOnMachine", { machine: bot.avatarMachineId ?? bot.botId }) : undefined;
    const items: ContextMenuItem<BotManagementAction>[] = [];
    if (allowPin) items.push({ id: "pin", label: t(pinned ? "botSidebar.unpin" : "botSidebar.pin"), icon: pinned ? "pin-off" : "pin" });
    items.push({ id: "settings", label: t("botSidebar.customizeAction"), icon: "settings", ...(blockedDetail ? { disabled: true, detail: blockedDetail } : {}) });
    if (allowLifecycle && bot.role !== "main") {
      items.push(
        { id: "archive", label: copy.archiveAction, icon: "archive", separatorBefore: true, disabled: !connected || !ready },
        { id: "delete", label: copy.deleteAction, icon: "trash", separatorBefore: true, destructive: true, disabled: !connected || !ready },
      );
    }
    return items;
  };

  const openAt = (bot: BotRowData, pinned: boolean, onTogglePin: () => void, allowLifecycle: boolean, allowPin: boolean, event: MouseEvent<HTMLElement>) => {
    event.preventDefault();
    const show = contextMenuForEvent(event);
    if (!show) return;
    const rect = event.currentTarget.getBoundingClientRect();
    const target = currentBot(bot) ?? bot;
    void show(itemsFor(target, pinned, allowLifecycle, allowPin), { x: event.clientX || rect.right, y: event.clientY || rect.bottom }).then((action) => {
      if (action) void execute(action, bot, pinned, onTogglePin, allowLifecycle);
    });
  };

  const openFromButton = (bot: BotRowData, pinned: boolean, onTogglePin: () => void, allowLifecycle: boolean, allowPin: boolean, event: MouseEvent<HTMLButtonElement>) => {
    event.preventDefault();
    event.stopPropagation();
    const rect = event.currentTarget.getBoundingClientRect();
    const target = currentBot(bot) ?? bot;
    void showContextMenuFallback(itemsFor(target, pinned, allowLifecycle, allowPin), { x: rect.right, y: rect.bottom }).then((action) => {
      if (action) void execute(action, bot, pinned, onTogglePin, allowLifecycle);
    });
  };

  const triggerFor = (bot: BotRowData, pinned: boolean, onTogglePin: () => void, className?: string, options?: { readonly allowLifecycle?: boolean; readonly allowPin?: boolean }): BotManagementTrigger => {
    const allowLifecycle = options?.allowLifecycle ?? true;
    const allowPin = options?.allowPin ?? true;
    return {
    onContextMenu: (event) => openAt(bot, pinned, onTogglePin, allowLifecycle, allowPin, event),
    onKeyboardContextMenu: (event) => openContextMenuFromKeyboard(event),
    moreButton: (
      <button
        type="button"
        className={moreButtonClass(className)}
        data-bot-more={bot.botId}
        {...(pinned ? { "data-unpin": bot.botId } : { "data-pin": bot.botId })}
        aria-label={copy.moreActionsLabel.replace("{name}", bot.name)}
        onClick={(event) => openFromButton(bot, pinned, onTogglePin, allowLifecycle, allowPin, event)}
      >
        <MoreIcon />
      </button>
    ),
    };
  };

  const dialog = deleteArchiveTarget ? (
    <ArchiveBotConfirmation
      botName={deleteArchiveTarget.bot.name}
      busy={deleteBusy}
      error={deleteError}
      onCancel={() => { if (!deleteBusy) { setDeleteArchiveTarget(null); setDeleteNeedsArchiveConfirmation(false); setDeleteError(null); } }}
      onArchive={() => void archiveAndDelete(deleteArchiveTarget)}
    />
  ) : archiveTarget ? (
    <ArchiveBotConfirmation
      botName={archiveTarget.bot.name}
      busy={deleteBusy}
      error={deleteError}
      onCancel={() => { if (!deleteBusy) { setArchiveTarget(null); setDeleteError(null); } }}
      onArchive={() => { setArchiveTarget(null); setDeleteError(null); void archive(archiveTarget.bot, true); }}
    />
  ) : deleteTarget ? (
    <DeleteBotDialog
      botName={deleteTarget.bot.name}
      archived={deleteTarget.archived}
      busy={deleteBusy}
      disabled={!connected || deleteBusy}
      error={deleteError}
      onTyping={() => setDeleteError(null)}
      onCancel={() => { if (!deleteBusy) { setDeleteTarget(null); setDeleteNeedsArchiveConfirmation(false); } }}
      onDelete={() => void deleteBot(deleteTarget)}
    />
  ) : null;

  return { triggerFor, dialog };
}
