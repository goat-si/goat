import { useEffect, useRef, useState, type ReactNode } from "react";
import type { MachineRef } from "@goat2/contracts-rs";
import type { BotRowData } from "../host/store.ts";
import { useClient } from "../host/HostProvider.tsx";
import { pinBot, unpinBot } from "../bot-home/botPins.ts";
import { pinnedBotIds } from "../bot-home/botHomeModel.ts";
import { useBotSidebarCopy } from "../bot-home/sidebarCopy.ts";
import { toastManager } from "../components/ui/toast";
import type { UiState } from "../ui-state/uiState.ts";
import { useBotManagementController, type BotManagementController } from "../bot-home/BotManagementMenu.tsx";
import { SETTINGS_BOTS_CHANNELS_PATH } from "../settings/SettingsMode.tsx";

type SetUi = (patch: Partial<UiState> | ((state: UiState) => Partial<UiState>)) => void;

type LifecycleOperation = {
  readonly botId: string;
  readonly machine: MachineRef | null;
  readonly shouldReturn: boolean;
  readonly originMode: UiState["mode"];
  commandConfirmed: boolean;
  restoreSucceeded: boolean;
  restoreReady: boolean;
  archiveRows: readonly BotRowData[] | null;
};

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
  mode,
  main,
  rows,
  setUi,
  closeRightPanel,
  closeSidebar,
}: {
  readonly bot: BotRowData | null;
  readonly selectedRow: BotRowData | null;
  readonly selectedBotId: string | null;
  readonly mode: UiState["mode"];
  readonly main: BotRowData | null;
  readonly rows: readonly BotRowData[];
  readonly setUi: SetUi;
  readonly closeRightPanel: () => void;
  readonly closeSidebar: () => void;
}): { readonly controller: BotManagementController; readonly headerManagement: ReactNode } {
  const client = useClient();
  const copy = useBotSidebarCopy();
  const rowsRef = useRef(rows);
  const returnToAfterArchive = useRef(new Set<string>());
  const archiveTargets = useRef(new Map<string, { readonly botId: string; readonly machine: MachineRef | null }>());
  const archiveObserved = useRef(new Set<string>());
  const archiveBeforeRoster = useRef(new Map<string, string>());
  const lifecycleOperations = useRef(new Map<string, LifecycleOperation>());
  const [restoreIntentVersion, setRestoreIntentVersion] = useState(0);
  const mainId = () => main?.botId ?? rows.find((row) => row.role === "main")?.botId ?? "main";
  const rowFor = (botId: string, machine: MachineRef | null): BotRowData | undefined => rowsRef.current.find((candidate) => candidate.botId === botId && rowMachineKey(candidate) === machineKey(machine));
  const isArchivedRow = (row: BotRowData | undefined): boolean => !row || Boolean(row.card?.archivedAt || row.poolProfile?.archivedAt);
  const isLifecycleOmission = (row: BotRowData | undefined): boolean => isArchivedRow(row) || Boolean(row && row.card === null && row.poolProfile === undefined);
  const isRestoredRow = (row: BotRowData | undefined): boolean => Boolean(row && !isArchivedRow(row) && (row.card !== null || row.poolProfile !== undefined));
  const rowSignatureFor = (source: readonly BotRowData[], botId: string, machine: MachineRef | null): string => {
    const row = source.find((candidate) => candidate.botId === botId && rowMachineKey(candidate) === machineKey(machine));
    if (!row) return "missing";
    return JSON.stringify([
      row.card?.archivedAt,
      row.poolProfile?.archivedAt,
      row.poolKey,
      row.logicalId,
      row.expectedPoolOwner?.clusterId,
      row.expectedPoolOwner?.generation,
      row.expectedPoolOwner?.rosterRevision,
    ]);
  };
  const rowSignature = (botId: string, machine: MachineRef | null): string => rowSignatureFor(rowsRef.current, botId, machine);
  const selectedManagementKey = selectedBotId && selectedRow
    ? managementKey(selectedBotId, { nodeId: rowMachineKey(selectedRow), name: rowMachineKey(selectedRow) })
    : selectedBotId ? managementKey(selectedBotId, null) : null;
  const selectedManagementKeyRef = useRef<string | null>(selectedManagementKey);
  const modeRef = useRef(mode);
  useEffect(() => {
    rowsRef.current = rows;
    selectedManagementKeyRef.current = selectedManagementKey;
    modeRef.current = mode;
  }, [rows, selectedBotId, selectedManagementKey, mode]);
  const mainRowForScope = (machine: MachineRef | null): BotRowData | undefined => rowsRef.current.find((row) => row.role === "main" && rowMachineKey(row) === machineKey(machine));
  const selectionCanFollowOperation = (key: string, operation: LifecycleOperation): boolean => {
    if (!operation.shouldReturn || modeRef.current !== "bots") return false;
    const mainRow = mainRowForScope(operation.machine);
    const mainKey = mainRow ? managementKey(mainRow.botId, { nodeId: rowMachineKey(mainRow), name: rowMachineKey(mainRow) }) : null;
    return mainKey !== null && (
      selectedManagementKeyRef.current === key ||
      selectedManagementKeyRef.current === mainKey || selectedManagementKeyRef.current === null
    );
  };
  useEffect(() => {
    for (const [key, target] of archiveTargets.current) {
      const operation = lifecycleOperations.current.get(key);
      if (operation?.commandConfirmed && returnToAfterArchive.current.has(key) && isLifecycleOmission(rows.find((candidate) => candidate.botId === target.botId && rowMachineKey(candidate) === machineKey(target.machine)))) {
        archiveObserved.current.add(key);
        lifecycleOperations.current.set(key, { ...operation, archiveRows: rows });
      }
    }
  }, [rows]);
  useEffect(() => {
    for (const [key, operation] of lifecycleOperations.current) {
      if (!operation.shouldReturn || !operation.commandConfirmed || !operation.restoreSucceeded) continue;
      const row = rows.find((candidate) => candidate.botId === operation.botId && rowMachineKey(candidate) === machineKey(operation.machine));
      if (!isRestoredRow(row)) continue;
      let activeOperation = operation;
      if (!activeOperation.restoreReady) {
        const before = archiveBeforeRoster.current.get(key);
        const signatureChanged = Boolean(before && rowSignatureFor(rows, activeOperation.botId, activeOperation.machine) !== before);
        const crossedArchiveState = archiveObserved.current.has(key) && operation.archiveRows !== rows;
        if (!signatureChanged && !crossedArchiveState) continue;
        activeOperation = { ...activeOperation, restoreReady: true };
        lifecycleOperations.current.set(key, activeOperation);
      }
      if (modeRef.current !== "bots" || activeOperation.originMode !== "bots") {
        lifecycleOperations.current.delete(key);
        returnToAfterArchive.current.delete(key);
        archiveTargets.current.delete(key);
        archiveObserved.current.delete(key);
        archiveBeforeRoster.current.delete(key);
        continue;
      }
      if (!selectionCanFollowOperation(key, activeOperation)) {
        lifecycleOperations.current.delete(key);
        returnToAfterArchive.current.delete(key);
        archiveTargets.current.delete(key);
        archiveObserved.current.delete(key);
        archiveBeforeRoster.current.delete(key);
        continue;
      }
      returnToAfterArchive.current.delete(key);
      archiveBeforeRoster.current.delete(key);
      archiveTargets.current.delete(key);
      archiveObserved.current.delete(key);
      lifecycleOperations.current.delete(key);
      setUi({ mode: "bots", botId: activeOperation.botId, panelThreadId: null });
    }
  }, [restoreIntentVersion, rows, selectedManagementKey, mode, setUi]);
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
  const onDeleted = (deletedId: string, machine: MachineRef | null) => {
    const key = managementKey(deletedId, machine);
    const operation = lifecycleOperations.current.get(key);
    const canNavigate = operation ? selectionCanFollowOperation(key, operation) : false;
    returnToAfterArchive.current.delete(key);
    archiveBeforeRoster.current.delete(key);
    archiveTargets.current.delete(key);
    archiveObserved.current.delete(key);
    lifecycleOperations.current.delete(key);
    if (!canNavigate) return;
    const fallback = mainId();
    closeRightPanel();
    setUi({ mode: "bots", botId: fallback, panelThreadId: null, splitThreadId: null, panelOpen: false });
  };
  const onArchiveStarted = (archivedId: string, machine: MachineRef | null) => {
    const key = managementKey(archivedId, machine);
    lifecycleOperations.current.set(key, {
      botId: archivedId,
      machine,
      shouldReturn: modeRef.current === "bots" && selectedManagementKeyRef.current === key,
      originMode: modeRef.current,
      commandConfirmed: false,
      restoreSucceeded: false,
      restoreReady: false,
      archiveRows: null,
    });
    archiveTargets.current.set(key, { botId: archivedId, machine });
    archiveObserved.current.delete(key);
    archiveBeforeRoster.current.set(key, rowSignature(archivedId, machine));
  };
  const onArchived = (archivedId: string, machine: MachineRef | null) => {
    const key = managementKey(archivedId, machine);
    const operation = lifecycleOperations.current.get(key);
    if (!operation) return;
    const confirmedOperation = { ...operation, commandConfirmed: true };
    lifecycleOperations.current.set(key, confirmedOperation);
    if (!confirmedOperation.shouldReturn) {
      lifecycleOperations.current.delete(key);
      returnToAfterArchive.current.delete(key);
      archiveTargets.current.delete(key);
      archiveBeforeRoster.current.delete(key);
      return;
    }
    returnToAfterArchive.current.add(key);
    const currentRow = rowFor(archivedId, machine);
    if (isLifecycleOmission(currentRow)) {
      archiveObserved.current.add(key);
      lifecycleOperations.current.set(key, { ...confirmedOperation, archiveRows: rowsRef.current });
    }
    if (selectionCanFollowOperation(key, confirmedOperation)) {
      closeRightPanel();
      setUi({ mode: "bots", botId: mainId(), panelThreadId: null, splitThreadId: null, panelOpen: false });
    }
  };
  const onArchiveFailed = (archivedId: string, machine: MachineRef | null) => {
    const key = managementKey(archivedId, machine);
    lifecycleOperations.current.delete(key);
    returnToAfterArchive.current.delete(key);
    archiveTargets.current.delete(key);
    archiveObserved.current.delete(key);
    archiveBeforeRoster.current.delete(key);
  };
  const onRestored = (restoredId: string, machine: MachineRef | null) => {
    const key = managementKey(restoredId, machine);
    const operation = lifecycleOperations.current.get(key);
    if (!operation || !returnToAfterArchive.current.has(key)) return;
    if (modeRef.current !== "bots" || operation.originMode !== "bots") {
      lifecycleOperations.current.delete(key);
      returnToAfterArchive.current.delete(key);
      archiveTargets.current.delete(key);
      archiveObserved.current.delete(key);
      archiveBeforeRoster.current.delete(key);
      return;
    }
    const row = rowFor(restoredId, machine);
    const before = archiveBeforeRoster.current.get(key);
    lifecycleOperations.current.set(key, {
      ...operation,
      restoreSucceeded: true,
      restoreReady: Boolean(isRestoredRow(row) && before && rowSignature(restoredId, machine) !== before),
    });
    setRestoreIntentVersion((version) => version + 1);
  };
  const controller = useBotManagementController({
    onOpenSettings: openSettings,
    onDeleted,
    onArchiveStarted,
    onArchived,
    onArchiveFailed,
    onRestored,
    resolveCurrentBot: (botId: string, machine: MachineRef | null) => rowFor(botId, machine) ?? null,
  });
  const headerPinned = bot ? pinnedBotIds(rows).includes(bot.botId) : false;
  const toggleHeaderPin = (botId: string) => {
    void (headerPinned ? unpinBot : pinBot)(client, rows, botId).catch(() => false).then((saved) => {
      if (!saved) toastManager.add({ type: "error", title: copy.pinFailed });
    });
  };
  const headerManagement = bot
    ? controller.triggerFor(
        bot,
        headerPinned,
        () => toggleHeaderPin(bot.botId),
        "goat2-chrome-btn",
        { allowPin: bot.role !== "main" && bot.card !== null },
      ).moreButton
    : null;
  return { controller, headerManagement };
}
