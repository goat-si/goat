import { useEffect, useRef, useState, type ReactNode } from "react";
import type { MachineRef } from "@goat2/contracts-rs";
import type { BotRowData } from "../host/store.ts";
import { useClient } from "../host/HostProvider.tsx";
import { pinBot, unpinBot } from "../bot-home/botPins.ts";
import { pinnedBotIds } from "../bot-home/botHomeModel.ts";
import type { UiState } from "../ui-state/uiState.ts";
import { useBotManagementController, type BotManagementController } from "../bot-home/BotManagementMenu.tsx";
import { SETTINGS_BOTS_CHANNELS_PATH } from "../settings/SettingsMode.tsx";

type SetUi = (patch: Partial<UiState> | ((state: UiState) => Partial<UiState>)) => void;

function machineKey(machine: MachineRef | null): string {
  return machine?.nodeId ?? "local";
}

function rowMachineKey(row: BotRowData): string {
  return row.card?.machine?.nodeId ?? row.avatarMachineId ?? "local";
}

function managementKey(botId: string, machine: MachineRef | null): string {
  return `${machineKey(machine)}:${botId}`;
}

export function useWorkspaceBotManagement({
  bot,
  selectedRow,
  selectedBotId,
  main,
  rows,
  setUi,
  closeRightPanel,
  closeSidebar,
}: {
  readonly bot: BotRowData | null;
  readonly selectedRow: BotRowData | null;
  readonly selectedBotId: string | null;
  readonly main: BotRowData | null;
  readonly rows: readonly BotRowData[];
  readonly setUi: SetUi;
  readonly closeRightPanel: () => void;
  readonly closeSidebar: () => void;
}): { readonly controller: BotManagementController; readonly headerManagement: ReactNode } {
  const client = useClient();
  const rowsRef = useRef(rows);
  const returnToAfterArchive = useRef(new Set<string>());
  const archiveTargets = useRef(new Map<string, { readonly botId: string; readonly machine: MachineRef | null }>());
  const archiveObserved = useRef(new Set<string>());
  const archiveBeforeRoster = useRef(new Map<string, string>());
  const pendingRestoreBots = useRef(new Map<string, { readonly botId: string; readonly machine: MachineRef | null; readonly baseline: string; sawArchive: boolean }>());
  const activeArchiveKey = useRef<string | null>(null);
  const [restoreIntentVersion, setRestoreIntentVersion] = useState(0);
  const mainId = () => main?.botId ?? rows.find((row) => row.role === "main")?.botId ?? "main";
  const rowFor = (botId: string, machine: MachineRef | null): BotRowData | undefined => rowsRef.current.find((candidate) => candidate.botId === botId && rowMachineKey(candidate) === machineKey(machine));
  const isArchivedRow = (row: BotRowData | undefined): boolean => !row || Boolean(row.card?.archivedAt || row.poolProfile?.archivedAt);
  const rowSignature = (botId: string, machine: MachineRef | null): string => {
    const row = rowFor(botId, machine);
    if (!row) return "missing";
    return JSON.stringify([
      row.card?.id,
      row.card?.archivedAt,
      row.poolProfile?.archivedAt,
      row.threadId,
      row.tabThreadId,
      row.expectedPoolOwner?.clusterId,
      row.expectedPoolOwner?.generation,
      row.expectedPoolOwner?.rosterRevision,
    ]);
  };
  useEffect(() => {
    for (const [key, target] of archiveTargets.current) {
      if (returnToAfterArchive.current.has(key) && isArchivedRow(rows.find((candidate) => candidate.botId === target.botId && rowMachineKey(candidate) === machineKey(target.machine)))) {
        archiveObserved.current.add(key);
      }
    }
  }, [rows]);
  useEffect(() => {
    for (const [key, intent] of pendingRestoreBots.current) {
      const row = rows.find((candidate) => candidate.botId === intent.botId && rowMachineKey(candidate) === machineKey(intent.machine));
      if (!intent.sawArchive) {
        if (archiveObserved.current.has(key) || isArchivedRow(row)) intent.sawArchive = true;
        if (!intent.sawArchive) continue;
      }
      if (!row || row.card?.archivedAt || row.poolProfile?.archivedAt) continue;
      pendingRestoreBots.current.delete(key);
      returnToAfterArchive.current.delete(key);
      archiveBeforeRoster.current.delete(key);
      archiveTargets.current.delete(key);
      archiveObserved.current.delete(key);
      setUi({ mode: "bots", botId: intent.botId, panelThreadId: null });
    }
  }, [restoreIntentVersion, rows, setUi]);
  const openSettings = (target: BotRowData) => {
    closeRightPanel();
    closeSidebar();
    const machineId = target.card?.machine?.nodeId ?? target.avatarMachineId;
    setUi((state) => ({
      mode: "settings",
      settingsPath: SETTINGS_BOTS_CHANNELS_PATH,
      settingsSearch: { botId: target.botId, ...(machineId ? { scopeMachine: machineId } : {}) },
      returnTo: state.mode === "bots" ? { botId: target.botId } : state.returnTo ?? null,
    }));
  };
  const selectedManagementKey = selectedBotId && selectedRow
    ? managementKey(selectedBotId, { nodeId: rowMachineKey(selectedRow), name: rowMachineKey(selectedRow) })
    : selectedBotId ? managementKey(selectedBotId, null) : null;
  const selectedBotIdRef = useRef<string | null>(selectedBotId);
  const selectedManagementKeyRef = useRef<string | null>(selectedManagementKey);
  useEffect(() => {
    rowsRef.current = rows;
    selectedBotIdRef.current = selectedBotId;
    selectedManagementKeyRef.current = selectedManagementKey;
  }, [rows, selectedBotId, selectedManagementKey]);
  const onDeleted = (deletedId: string, machine: MachineRef | null) => {
    const key = managementKey(deletedId, machine);
    if (selectedManagementKeyRef.current !== key) return;
    returnToAfterArchive.current.delete(key);
    pendingRestoreBots.current.delete(key);
    archiveBeforeRoster.current.delete(key);
    archiveTargets.current.delete(key);
    archiveObserved.current.delete(key);
    const fallback = mainId();
    closeRightPanel();
    setUi({ mode: "bots", botId: fallback, panelThreadId: null, splitThreadId: null, panelOpen: false });
  };
  const onArchiveStarted = (archivedId: string, machine: MachineRef | null) => {
    const key = managementKey(archivedId, machine);
    archiveTargets.current.set(key, { botId: archivedId, machine });
    archiveObserved.current.delete(key);
    archiveBeforeRoster.current.set(key, rowSignature(archivedId, machine));
    if (selectedBotIdRef.current === archivedId && selectedManagementKeyRef.current === key) activeArchiveKey.current = key;
  };
  const onArchived = (archivedId: string, machine: MachineRef | null) => {
    const key = managementKey(archivedId, machine);
    if (activeArchiveKey.current !== key && selectedManagementKeyRef.current !== key) return;
    returnToAfterArchive.current.add(key);
    const row = rowFor(archivedId, machine);
    if (isArchivedRow(row)) archiveObserved.current.add(key);
    closeRightPanel();
    setUi({ mode: "bots", botId: mainId(), panelThreadId: null, splitThreadId: null, panelOpen: false });
  };
  const onRestored = (restoredId: string, machine: MachineRef | null) => {
    const key = managementKey(restoredId, machine);
    if (!returnToAfterArchive.current.has(key)) return;
    if (!machine) {
      returnToAfterArchive.current.delete(key);
      archiveBeforeRoster.current.delete(key);
      archiveTargets.current.delete(key);
      archiveObserved.current.delete(key);
      setUi({ mode: "bots", botId: restoredId, panelThreadId: null });
      return;
    }
    const row = rowFor(restoredId, machine);
    pendingRestoreBots.current.set(key, { botId: restoredId, machine, baseline: rowSignature(restoredId, machine), sawArchive: archiveObserved.current.has(key) || isArchivedRow(row) });
    setRestoreIntentVersion((version) => version + 1);
  };
  const controller = useBotManagementController({
    onOpenSettings: openSettings,
    onDeleted,
    onArchiveStarted,
    onArchived,
    onRestored,
    resolveCurrentBot: (botId: string, machine: MachineRef | null) => rowFor(botId, machine) ?? null,
  });
  const headerPinned = bot ? pinnedBotIds(rows).includes(bot.botId) : false;
  const headerManagement = bot
    ? controller.triggerFor(
        bot,
        headerPinned,
        () => void (headerPinned ? unpinBot(client, rows, bot.botId) : pinBot(client, rows, bot.botId)),
        "goat2-chrome-btn",
        { allowPin: bot.role !== "main" && bot.card !== null },
      ).moreButton
    : null;
  return { controller, headerManagement };
}
