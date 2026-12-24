import { localizeHostError } from "../i18n/hostErrors";
// GOAT 1 parity Fleet Update modal (`App & servers` | `Runtimes` + `Sync OpenCodex` + `Update N` + SSH prepare).
import { useEffect, useRef, useState, type KeyboardEvent } from "react";
import { useLatestRef } from "../lib/useLatest.ts";
import { isErrorDesktopUpdateStatus, useDesktopUpdates } from "../desktop/desktopUpdates.ts";
import type {
  FleetAppOrServerUpdateItem,
  FleetUpdateCheckResult,
} from "../host/fleetUpdateRpc.ts";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { fleetUpdateProbe } from "../host/fleetUpdateProbe.ts";
import { requestFleetApply, requestFleetCheck } from "./fleetUpdateRequests.ts";
import type { FleetUpdateCheckAnswer } from "../host/fleetUpdateRpc.ts";
import { useWebT } from "../i18n/index.ts";
import { CodeIcon, RefreshCwIcon, XIcon } from "../components/solar";
import { Button } from "../components/ui/button";
import {
  Dialog,
  DialogFooter,
  DialogHeader,
  DialogPanel,
  DialogPopup,
  DialogTitle,
} from "../components/ui/dialog";
import { Spinner } from "../components/ui/spinner";
import { cn } from "../lib/utils";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import {
  AppServerRow,
  HubFirstGuardBanner,
  OutOfReachMachines,
  RuntimeMachineSection,
  RuntimeRow,
  TabSelectAllBar,
  UpToDateMachines,
} from "./UpdateEverythingRows.tsx";
import { DesktopAppRow } from "./DesktopAppRow.tsx";
import { HostCoreNotice } from "./HostCoreNotice.tsx";
import { AutoUpdateSwitches } from "./AutoUpdateParts.tsx";
import { ForceUpdateConfirm, WaitingUpdatesBanner, type ForceRequest } from "./ForceUpdateNow.tsx";
import { MachineCheckNotices, useFleetHostNotice } from "./MachineCheckNotices.tsx";
import { OpenCodexSyncStrip, type OpenCodexSyncState } from "./OpenCodexSyncStrip.tsx";
import {
  countFleetUpdateTabs,
  countFleetUpdateMachines,
  countSelectedActionable,
  groupRuntimeItemsByMachine,
  isAppServerRowShown,
  isChildServerItem,
  isDesktopManagedAppItem,
  isHubUpdatePending,
  isSelectableAppServerItem,
  isThisMachineItem,
  listRuntimeMachines,
  mergeFleetUpdateCheckSelection,
  orderSelectedTargetsForApply,
  resolveDefaultActiveTab,
  retryScope,
  selectAllState,
  selectableAppServerIds,
  selectableRuntimeIds,
  sortAppServerItemsForDisplay,
  upToDateAppServerMachines,
  withDesktopAppRow,
  type FleetUpdateTab,
  type RowProgressMap,
  type RowProgressState,
} from "./updateEverything.logic.ts";

export interface UpdateEverythingDialogProps {
  readonly open: boolean;
  readonly onOpenChange: (open: boolean) => void;
  readonly initialTab?: FleetUpdateTab;
  readonly initialCheck?: FleetUpdateCheckResult | null;
  readonly onSnapshotChange?: (
    snapshot: FleetUpdateCheckResult,
    counts: { readonly appAndServers: number; readonly runtimes: number; readonly total: number },
  ) => void;
}

const TAB_ORDER: ReadonlyArray<FleetUpdateTab> = ["app_and_servers", "runtimes"];


export function UpdateEverythingDialog({
  open,
  onOpenChange,
  initialTab,
  initialCheck = null,
  onSnapshotChange,
}: UpdateEverythingDialogProps) {
  const client = useOptionalHostClient();
  const t = useWebT();
  const hostNotice = useFleetHostNotice();
  const desktop = useDesktopUpdates();
  // Inside the desktop app, this machine's App row follows the app's own updater (DesktopAppRow).
  const inDesktopApp = typeof window !== "undefined" && !!window.goat2Desktop?.getUpdateState;
  const withAppRow = (value: FleetUpdateCheckResult): FleetUpdateCheckResult =>
    inDesktopApp ? withDesktopAppRow(value, t("fleetUpdates.dialog.thisMachine")) : value;
  const appStatus = inDesktopApp ? desktop.state?.status : undefined;
  const appHasUpdate =
    appStatus === "available" || appStatus === "downloading" || appStatus === "staging" ||
    appStatus === "ready" || appStatus === "downloaded" || desktop.restartingPending;
  const hostCoreStale = inDesktopApp && !!desktop.state?.hostCore;
  const desktopAppNeedsUpdate =
    inDesktopApp && (appHasUpdate || (isErrorDesktopUpdateStatus(appStatus) &&
      (desktop.state?.errorContext === "download" || desktop.state?.errorContext === "install" || desktop.state?.availableVersion !== null)));
  const appReadyToRestart = inDesktopApp && (desktop.summary.actionKind === "install" || desktop.restartingPending);

  const [check, setCheck] = useState<FleetUpdateCheckResult | null>(() => initialCheck && withAppRow(initialCheck));
  const [selectedIds, setSelectedIds] = useState<Set<string>>(() =>
    initialCheck ? mergeFleetUpdateCheckSelection(null, withAppRow(initialCheck), new Set(), {}) : new Set(),
  );
  const [rowProgress, setRowProgress] = useState<RowProgressMap>({});
  const [inventoryTab, setInventoryTab] = useState<FleetUpdateTab>(() =>
    initialTab ?? resolveDefaultActiveTab(initialCheck, {}),
  );
  const [userPickedTab, setUserPickedTab] = useState<boolean>(initialTab !== undefined);
  const activeTab = !userPickedTab && (appHasUpdate || hostCoreStale) ? "app_and_servers" : inventoryTab;
  const [loadingCheck, setLoadingCheck] = useState<boolean>(false);
  const [checkError, setCheckError] = useState<string | null>(null);
  const [pollStopped, setPollStopped] = useState<boolean>(false);
  const [unsupported, setUnsupported] = useState<boolean>(false);
  const [isApplying, setIsApplying] = useState<boolean>(false);
  const [applyError, setApplyError] = useState<string | null>(null);
  const [applyUnknownOutcome, setApplyUnknownOutcome] = useState<boolean>(false);
  const [orderEnforced, setOrderEnforced] = useState<boolean>(false);
  const [syncState, setSyncState] = useState<OpenCodexSyncState>({ status: "idle" });
  // A Force update now waiting for the person's confirmation (#4750).
  const [forceRequest, setForceRequest] = useState<ForceRequest | null>(null);
  // Machines opened on the Runtimes tab; every machine starts closed.
  const [expandedMachines, setExpandedMachines] = useState<ReadonlySet<string>>(() => new Set());

  const tabRefs = useRef<Array<HTMLButtonElement | null>>([]);
  const checkSeqRef = useRef<number>(0);
  const applyingRef = useRef<boolean>(false);
  const forcedCheckRef = useRef(false);
  // Committed values for the handlers and probe listeners (handlers also write checkRef and rowProgressRef ahead).
  const checkRef = useLatestRef<FleetUpdateCheckResult | null>(check);
  const rowProgressRef = useLatestRef<RowProgressMap>(rowProgress);
  const userPickedTabRef = useLatestRef<boolean>(userPickedTab);
  const onSnapshotChangeRef = useLatestRef(onSnapshotChange);

  const publishSnapshot = (nextCheck: FleetUpdateCheckResult, nextProgress: RowProgressMap) => {
    const total = countFleetUpdateMachines(nextCheck, nextProgress);
    if (total === null) return;
    onSnapshotChangeRef.current?.(nextCheck, { ...countFleetUpdateTabs(nextCheck, nextProgress), total });
  };

  const runCheck = async (opts?: { readonly force?: boolean; readonly silent?: boolean; readonly hosts?: ReadonlyArray<string> }) => {
    if (!client) return;
    const seq = ++checkSeqRef.current;
    if (opts?.force) forcedCheckRef.current = true;
    if (!opts?.silent) {
      setPollStopped(false);
      setLoadingCheck(true);
      setCheckError(null);
      if (opts?.force) {
        setApplyUnknownOutcome(false);
        setApplyError(null);
        // Clear unknown_outcome rows so fresh status from host replaces them cleanly.
        const cleaned: Record<string, RowProgressState> = {};
        for (const [id, entry] of Object.entries(rowProgressRef.current)) {
          if (entry.status !== "unknown_outcome") {
            cleaned[id] = entry;
          }
        }
        rowProgressRef.current = cleaned;
        setRowProgress(cleaned);
      }
    }
    await requestFleetCheck(
      () => fleetUpdateProbe(client).request(opts?.force ? { force: true, ...(opts.hosts ? { hosts: opts.hosts } : {}) } : undefined),
      () => seq === checkSeqRef.current,
      (answer) => applyAnswer(answer, opts),
      (cause) => {
        setLoadingCheck(false);
        const raw = cause instanceof Error ? cause.message : "";
        setCheckError(raw || (opts?.silent ? t("fleetUpdates.dialog.checkingMoreFailed") : t("fleetUpdates.dialog.checkError")));
        if (opts?.silent) setPollStopped(true);
      },
      () => { if (seq === checkSeqRef.current) forcedCheckRef.current = false; },
    );
  };

  const applyAnswer = (answer: FleetUpdateCheckAnswer, opts?: { readonly silent?: boolean; readonly hosts?: ReadonlyArray<string> }) => {
    setLoadingCheck(false);

    if (!answer.ok) {
      if (answer.unsupported) {
        setUnsupported(true);
        setCheckError(null);
        setPollStopped(true);
      } else {
        setCheckError(
          answer.error?.message ||
            (opts?.silent
              ? t("fleetUpdates.dialog.checkingMoreFailed")
              : t("fleetUpdates.dialog.checkError")),
        );
        if (opts?.silent) {
          setPollStopped(true);
        }
      }
      return;
    }

    setUnsupported(false);
    setCheckError(null);
    const prevCheck = checkRef.current;
    const nextCheck = withAppRow(opts?.hosts && prevCheck ? {
      ...answer.value,
      appAndServers: [...prevCheck.appAndServers.filter((item) => !opts.hosts?.includes(item.hostId)), ...answer.value.appAndServers],
      runtimes: [...prevCheck.runtimes.filter((item) => !opts.hosts?.includes(item.hostId)), ...answer.value.runtimes],
      timedOutHosts: [...(prevCheck.timedOutHosts ?? []).filter((host) => !opts.hosts?.includes(host)), ...(answer.value.timedOutHosts ?? [])],
      errors: [...(prevCheck.errors ?? []).filter((error) => !opts.hosts?.includes(error.host)), ...(answer.value.errors ?? [])],
      autoUpdate: [
        ...(prevCheck.autoUpdate ?? []).filter(
          (entry) => !opts.hosts?.includes(entry.host) && !answer.value.autoUpdate?.some((next) => next.host === entry.host),
        ),
        ...(answer.value.autoUpdate ?? []),
      ],
      checkingMore: prevCheck.checkingMore || answer.value.checkingMore,
    } : answer.value);
    checkRef.current = nextCheck;
    setCheck(nextCheck);
    setSelectedIds((prevSelected) =>
      mergeFleetUpdateCheckSelection(prevCheck, nextCheck, prevSelected, rowProgressRef.current),
    );
    if (!userPickedTabRef.current) {
      setInventoryTab(resolveDefaultActiveTab(nextCheck, rowProgressRef.current));
    }
    setPollStopped(client ? fleetUpdateProbe(client).getSnapshot().stopped : false);
    publishSnapshot(nextCheck, rowProgressRef.current);
  };

  // ratchet-allow react-effect-hooks -- Synchronize the open dialog with the connection-scoped fleet probe.
  useEffect(() => {
    if (!open || !client) return;
    const probe = fleetUpdateProbe(client);
    let last = probe.getSnapshot().answer;
    const unsubscribe = probe.subscribe(() => {
      const state = probe.getSnapshot();
      setPollStopped(state.stopped);
      if (state.answer && state.answer !== last) {
        last = state.answer;
        if (!forcedCheckRef.current) applyAnswer(state.answer, { silent: true });
      }
    });
    void runCheck({ silent: checkRef.current !== null });
    return () => {
      unsubscribe();
      checkSeqRef.current += 1;
      forcedCheckRef.current = false;
    };
  }, [open, client]);

  const fleetTabCounts = countFleetUpdateTabs(check, rowProgress);
  // The app's own update and its stale host core count on its tab, as on the rail control (ProviderUpdatesAction).
  const own = Number(appHasUpdate) + Number(hostCoreStale);
  const tabCounts = { ...fleetTabCounts, appAndServers: fleetTabCounts.appAndServers + own, total: fleetTabCounts.total + own };
  const hubUpdatePending = isHubUpdatePending(check, rowProgress, desktopAppNeedsUpdate);
  const selectedCount = countSelectedActionable(check, selectedIds, rowProgress, {
    tab: activeTab,
    hubNeedsUpdate: hubUpdatePending,
  });
  // On the Apps tab with no server picked, the main button restarts into the downloaded app update.
  const footerRestarts = activeTab === "app_and_servers" && selectedCount === 0 && appReadyToRestart && !isApplying;
  // The app's own updater needs no host answer: its row shows while the first check still runs.
  const appAndServerItems = check?.appAndServers
    ?? (inDesktopApp ? withAppRow({ checkedAt: "", checkingMore: true, appAndServers: [], runtimes: [] }).appAndServers : []);
  const sortedAppAndServers = sortAppServerItemsForDisplay(appAndServerItems);
  const developmentApp = inDesktopApp && desktop.state?.channel === "dev" && desktop.state.status === "disabled"
    && !desktop.state.errorContext && !desktop.state.installationNotice && !desktop.actionError && !desktop.summary.failureNotice;
  // Only the local development host's explicit missing-feed response is expected. Keep release
  // builds, remote hosts, permission and network failures, and apply results visible.
  const developmentServer = developmentApp && sortedAppAndServers.find((item) => item.kind === "server" &&
    isThisMachineItem(item) && item.currentVersion === "0.0.0" && !item.targetVersion &&
    item.status === "error" && item.error === "release base URL not configured" && !rowProgress[item.id]);
  const shownAppAndServers = sortedAppAndServers.filter((item) => isAppServerRowShown(item, rowProgress[item.id]) &&
    item !== developmentServer && !(developmentApp && isDesktopManagedAppItem(item) && isThisMachineItem(item)));
  const allAppServerIds = selectableAppServerIds(sortedAppAndServers, rowProgress, { hubNeedsUpdate: hubUpdatePending });
  const allAppServersState = selectAllState(allAppServerIds, selectedIds);
  const hasBlockedChildServers =
    hubUpdatePending &&
    shownAppAndServers.some((item) => isChildServerItem(item) && isSelectableAppServerItem(item, rowProgress[item.id]));
  const upToDateServers = upToDateAppServerMachines(sortedAppAndServers, rowProgress);
  const runtimeMachines = listRuntimeMachines(groupRuntimeItemsByMachine(check, hostNotice), rowProgress);
  const allRuntimeIds = selectableRuntimeIds(check?.runtimes ?? [], rowProgress);
  const allRuntimesState = selectAllState(allRuntimeIds, selectedIds);
  const machinesWithUpdates = runtimeMachines.listed.filter((entry) => entry.updateIds.length > 0).length;
  const showCheckingMore = loadingCheck || (check?.checkingMore === true && !pollStopped);

  const handleOpenChange = (nextOpen: boolean) => {
    if (!nextOpen) {
      setApplyError(null);
    }
    onOpenChange(nextOpen);
  };

  const handleSelectTab = (tab: FleetUpdateTab) => {
    setUserPickedTab(true);
    setInventoryTab(tab);
  };

  const handleTabKeyDown = (event: KeyboardEvent<HTMLButtonElement>, index: number) => {
    const count = TAB_ORDER.length;
    let nextIndex: number | null = null;
    if (event.key === "ArrowRight") {
      nextIndex = (index + 1) % count;
    } else if (event.key === "ArrowLeft") {
      nextIndex = (index - 1 + count) % count;
    } else if (event.key === "Home") {
      nextIndex = 0;
    } else if (event.key === "End") {
      nextIndex = count - 1;
    }
    if (nextIndex === null) return;
    event.preventDefault();
    const nextTab = TAB_ORDER[nextIndex];
    if (!nextTab) return;
    handleSelectTab(nextTab);
    tabRefs.current[nextIndex]?.focus();
  };

  const handleToggleItem = (id: string, nextChecked: boolean) => {
    setSelectedIds((prev) => {
      const next = new Set(prev);
      if (nextChecked) {
        next.add(id);
      } else {
        next.delete(id);
      }
      return next;
    });
  };

  const handleToggleMany = (ids: ReadonlyArray<string>, nextChecked: boolean) => {
    setSelectedIds((prev) => {
      const next = new Set(prev);
      for (const id of ids) {
        if (nextChecked) next.add(id);
        else next.delete(id);
      }
      return next;
    });
  };

  const handleToggleMachine = (host: string) => {
    setExpandedMachines((prev) => {
      const next = new Set(prev);
      if (next.has(host)) next.delete(host);
      else next.add(host);
      return next;
    });
  };

  const applyItemIds = async (idsToApply: ReadonlySet<string>, tab: FleetUpdateTab, force = false) => {
    const currentCheck = checkRef.current;
    if (!client || !currentCheck || idsToApply.size === 0 || applyingRef.current) return;
    const hubNeedsUpdate = isHubUpdatePending(currentCheck, rowProgressRef.current, desktopAppNeedsUpdate);
    const payload = orderSelectedTargetsForApply(currentCheck, idsToApply, rowProgressRef.current, {
      tab,
      hubNeedsUpdate,
    });
    if (payload.itemIds.length === 0) return;

    const includedOpenCodex = (payload.targets ?? []).some(
      (target) => target.runtime?.toLowerCase() === "opencodex",
    );

    applyingRef.current = true;
    setIsApplying(true);
    setApplyError(null);
    setApplyUnknownOutcome(false);
    setOrderEnforced(false);
    setRowProgress((prev) => {
      const next: Record<string, RowProgressState> = { ...prev };
      for (const id of payload.itemIds) {
        next[id] = { status: "updating" };
      }
      rowProgressRef.current = next;
      return next;
    });

    await requestFleetApply(
      () => client.fleetUpdateApply(force ? { ...payload, force: true } : payload),
      (cause) => {
        const message = (cause instanceof Error && cause.message) || t("fleetUpdates.dialog.applyError");
        setApplyError(message);
        setRowProgress((prev) => {
          const next: Record<string, RowProgressState> = { ...prev };
          for (const id of payload.itemIds) {
            next[id] = { status: "failed", error: message };
          }
          rowProgressRef.current = next;
          return next;
        });
      },
      () => { applyingRef.current = false; setIsApplying(false); },
      (answer) => {
        if (!answer.ok) {
          if (answer.error?.code === "unknown_outcome") {
            setApplyUnknownOutcome(true);
            setApplyError(null);
            setRowProgress((prev) => {
              const next: Record<string, RowProgressState> = { ...prev };
              for (const id of payload.itemIds) {
                next[id] = { status: "unknown_outcome" };
              }
              rowProgressRef.current = next;
              return next;
            });
            return;
          }

          const message = answer.error?.message || t("fleetUpdates.dialog.applyError");
          setApplyError(message);
          setRowProgress((prev) => {
            const next: Record<string, RowProgressState> = { ...prev };
            for (const id of payload.itemIds) {
              next[id] = { status: "failed", error: message };
            }
            rowProgressRef.current = next;
            return next;
          });
          return;
        }

        const resultById = new Map(answer.value.results.map((entry) => [entry.id, entry]));
        const nextProgress: Record<string, RowProgressState> = { ...rowProgressRef.current };
        const settledIds = new Set<string>();

        for (const id of payload.itemIds) {
          const entry = resultById.get(id);
          if (!entry) {
            nextProgress[id] = { status: "failed", error: t("fleetUpdates.dialog.applyError") };
          } else if (entry.ok && entry.status === "succeeded") {
            settledIds.add(id);
            nextProgress[id] = {
              status: "succeeded",
              ...(entry.updatedVersion !== undefined ? { version: entry.updatedVersion } : {}),
            };
          } else if (entry.waiting !== undefined) {
            // Threads work on its machine: the row stays selected, and Force update now runs it.
            nextProgress[id] = { status: "waiting", waiting: entry.waiting, error: entry.error ?? null };
          } else if (entry.ok && entry.status === "skipped") {
            settledIds.add(id);
            nextProgress[id] = { status: "skipped" };
          } else {
            nextProgress[id] = {
              status: "failed",
              error: entry.error ?? t("fleetUpdates.dialog.applyError"),
            };
          }
        }

        rowProgressRef.current = nextProgress;
        setRowProgress(nextProgress);
        setSelectedIds((prev) => {
          const next = new Set(prev);
          for (const id of settledIds) {
            next.delete(id);
          }
          return next;
        });
        if (answer.value.openCodexOrderEnforced && includedOpenCodex) {
          setOrderEnforced(true);
        }
        if (checkRef.current) {
          publishSnapshot(checkRef.current, nextProgress);
        }
      },
    );
  };

  const handleApplySelected = () => {
    void applyItemIds(selectedIds, activeTab);
  };

  const handleRetryRow = (id: string, tab: FleetUpdateTab) => {
    setSelectedIds((prev) => {
      const next = new Set(prev);
      next.add(id);
      return next;
    });
    void applyItemIds(new Set([id]), tab);
  };

  // #4750: rows that waited for their machine's threads, on this tab, and the machines they are on.
  const runtimeRowIds = new Set((check?.runtimes ?? []).map((item) => item.id));
  const waitingIdsOn = (tab: FleetUpdateTab): string[] =>
    Object.entries(rowProgress)
      .filter(([id, progress]) => progress.status === "waiting" && (tab === "runtimes") === runtimeRowIds.has(id))
      .map(([id]) => id);
  const forceRequestFor = (ids: ReadonlyArray<string>): ForceRequest => {
    const names = new Map<string, string>();
    for (const item of [...(check?.runtimes ?? []), ...(check?.appAndServers ?? [])]) {
      if (ids.includes(item.id)) names.set(item.hostId, item.hostName);
    }
    return { ids, machines: [...names.values()] };
  };
  const handleForceConfirmed = (request: ForceRequest) => {
    setForceRequest(null);
    void applyItemIds(new Set(request.ids), activeTab, true);
  };

  const handlePrepareSshHost = async (item: FleetAppOrServerUpdateItem) => {
    if (!client || applyingRef.current) return;
    setRowProgress((prev) => {
      const next: RowProgressMap = {
        ...prev,
        [item.id]: { status: "updating", stage: t("fleetUpdates.dialog.preparingServer") },
      };
      rowProgressRef.current = next;
      return next;
    });

    let answer: Awaited<ReturnType<typeof client.sshHostPrepare>>;
    try {
      answer = await client.sshHostPrepare({
        host: item.sshHost ?? item.hostId,
        hostId: item.hostId,
      });
    } catch (cause) {
      const message = (cause instanceof Error && cause.message) || t("fleetUpdates.dialog.applyError");
      setRowProgress((prev) => {
        const next: RowProgressMap = { ...prev, [item.id]: { status: "failed", error: message } };
        rowProgressRef.current = next;
        return next;
      });
      return;
    }

    if (!answer.ok) {
      const message = answer.error?.message || t("fleetUpdates.dialog.applyError");
      setRowProgress((prev) => {
        const next: RowProgressMap = {
          ...prev,
          [item.id]: { status: "failed", error: message },
        };
        rowProgressRef.current = next;
        return next;
      });
      return;
    }

    const res = answer.value;
    let nextEntry: RowProgressState;
    if (res.status === "installing") {
      nextEntry = {
        status: "updating",
        stage: res.stage || t("fleetUpdates.dialog.preparingServer"),
      };
    } else if (
      (res.status === "ready" || res.status === "prepared") &&
      res.serverHealthy &&
      res.error === null
    ) {
      nextEntry = { status: "succeeded", stage: res.stage, version: res.version };
    } else {
      nextEntry = {
        status: "failed",
        stage: res.stage,
        error: res.error ?? t("fleetUpdates.dialog.applyError"),
      };
    }

    const nextProgress: RowProgressMap = {
      ...rowProgressRef.current,
      [item.id]: nextEntry,
    };
    rowProgressRef.current = nextProgress;
    setRowProgress(nextProgress);

    if (checkRef.current) {
      publishSnapshot(checkRef.current, nextProgress);
    }
  };

  const handleSyncOpenCodex = async () => {
    if (!client || syncState.status === "syncing") return;
    setSyncState({ status: "syncing" });
    try {
      const answer = await client.openCodexSync();
      if (!answer.ok) {
        setSyncState({
          status: "failed",
          message: (answer.error?.message ? localizeHostError(answer.error.message) : null) || t("fleetUpdates.dialog.syncError"),
        });
        return;
      }
      setSyncState({ status: "succeeded", result: answer.value });
    } catch (cause) {
      const raw = cause instanceof Error && cause.message ? localizeHostError(cause.message) : "";
      setSyncState({ status: "failed", message: raw || t("fleetUpdates.dialog.syncError") });
    }
  };

  return (
    <Dialog open={open} onOpenChange={handleOpenChange}>
      <DialogPopup
        showCloseButton={false}
        className="max-w-lg"
        data-fleet-update-dialog=""
        onKeyDown={(event) => {
          if (event.key === "Escape" && !isImeComposingEvent(event)) { event.stopPropagation(); handleOpenChange(false); }
        }}
      >
        <DialogHeader className="gap-3 px-5 pt-4 pb-2">
          <div className="flex items-center gap-2">
            <DialogTitle className="min-w-0 flex-1 text-base font-semibold tracking-tight text-foreground">
              {t("fleetUpdates.dialog.title")}
            </DialogTitle>
            <Button type="button" size="xs" variant="ghost-muted" data-fleet-refresh="" disabled={isApplying || unsupported}
              onClick={() => {
                void runCheck({ force: true });
                if (desktop.state?.enabled && !desktop.restartingPending &&
                  ["idle", "up-to-date", "up_to_date"].includes(desktop.state.status)) void desktop.checkForUpdate();
              }}>
              <RefreshCwIcon className="size-3.5" aria-hidden />
              {t("fleetUpdates.dialog.refresh")}
            </Button>
            <Button
              type="button"
              size="icon-xs"
              variant="ghost-muted"
              aria-label={t("fleetUpdates.dialog.close")}
              onClick={() => handleOpenChange(false)}
              data-fleet-update-close=""
            >
              <XIcon className="size-3.5" aria-hidden />
            </Button>
          </div>

          <div
            role="tablist"
            aria-label={t("fleetUpdates.dialog.tabsAriaLabel")}
            className="grid grid-cols-2 gap-1 rounded-lg border border-border/80 bg-muted/45 p-0.5"
          >
            {TAB_ORDER.map((tab, index) => {
              const selected = activeTab === tab;
              const label =
                tab === "app_and_servers"
                  ? t("fleetUpdates.dialog.tabAppAndServers")
                  : t("fleetUpdates.dialog.tabRuntimes");
              const count = tab === "app_and_servers" ? tabCounts.appAndServers : tabCounts.runtimes;
              return (
                <button
                  key={tab}
                  ref={(node) => {
                    tabRefs.current[index] = node;
                  }}
                  id={`fleet-update-tab-${tab}`}
                  type="button"
                  role="tab"
                  aria-selected={selected}
                  {...(selected ? { "aria-controls": `fleet-update-panel-${tab}` } : {})}
                  tabIndex={selected ? 0 : -1}
                  data-fleet-tab={tab}
                  onClick={() => handleSelectTab(tab)}
                  onKeyDown={(event) => handleTabKeyDown(event, index)}
                  className={cn(
                    "inline-flex cursor-pointer items-center justify-center gap-2 rounded-[6px] px-3 py-1.5 text-xs font-medium transition-colors duration-[90ms] ease-out hover:duration-0 motion-reduce:transition-none",
                    "focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-ring",
                    selected
                      ? "bg-[var(--surface-bevel-inner)] text-foreground shadow-xs"
                      : "text-muted-foreground hover:text-foreground",
                  )}
                >
                  <span>{label}</span>
                  {count > 0 && <span
                    data-fleet-tab-count={tab}
                    className={cn(
                      "inline-flex min-w-5 items-center justify-center rounded-full px-1.5 py-0.25 text-xs font-medium tabular-nums",
                      selected
                        ? "bg-[var(--goat2-overlay-kbd-bg)] text-foreground"
                        : "bg-[var(--goat2-overlay-item-hover)] text-muted-foreground",
                    )}
                  >
                    {count}
                  </span>}
                </button>
              );
            })}
          </div>

          {showCheckingMore ? (
            <div
              role="status"
              aria-live="polite"
              data-fleet-checking-more=""
              className="flex items-center gap-1.5 text-xs text-muted-foreground"
            >
              <Spinner size="xs" tone="muted" />
              <span>
                {check === null
                  ? t("fleetUpdates.dialog.checkingInitial")
                  : t("fleetUpdates.dialog.checkingMore")}
              </span>
            </div>
          ) : null}
        </DialogHeader>

        <DialogPanel className="space-y-3 px-5 pb-4 pt-1">
          {inDesktopApp ? <HostCoreNotice desktop={desktop} /> : null}
          {activeTab === "runtimes" || check === null ? null : (
            <MachineCheckNotices check={check} disabled={loadingCheck} onRetry={(host) => void runCheck({ force: true, ...retryScope(check, host) })} />
          )}
          {unsupported ? (
            <div
              data-fleet-unsupported=""
              className="rounded-[10px] border border-[var(--goat2-overlay-divider)] bg-[var(--surface-code-well)] px-4 py-6 text-center text-xs text-muted-foreground"
            >
              {t("fleetUpdates.dialog.unsupported")}
            </div>
          ) : checkError && check === null ? (
            <div
              role="alert"
              data-fleet-check-error=""
              className="flex items-center justify-between gap-3 rounded-lg border border-error/40 bg-error-surface px-3 py-2.5 text-xs text-error-foreground"
            >
              <span>{checkError}</span>
              <Button
                type="button"
                size="xs"
                variant="outline"
                onClick={() => void runCheck({ force: true })}
              >
                <RefreshCwIcon className="size-3" aria-hidden />
                {t("fleetUpdates.dialog.refresh")}
              </Button>
            </div>
          ) : activeTab === "app_and_servers" ? (
            <div
              id="fleet-update-panel-app_and_servers"
              role="tabpanel"
              aria-labelledby="fleet-update-tab-app_and_servers"
              data-fleet-panel="app_and_servers"
              className="flex flex-col gap-3"
            >
              {developmentApp && (
                <section data-fleet-development-build="" className="flex items-start gap-3 rounded-lg bg-muted/35 px-3 py-3">
                  <span className="grid size-8 shrink-0 place-items-center rounded-md border border-border/70 bg-background text-muted-foreground">
                    <CodeIcon className="size-4" aria-hidden />
                  </span>
                  <div className="min-w-0">
                    <h3 className="text-sm font-medium text-foreground">{t("fleetUpdates.desktopApp.development")}</h3>
                    <p className="mt-0.5 break-keep text-xs leading-relaxed text-muted-foreground">
                      {t(developmentServer ? "fleetUpdates.desktopApp.developmentLocal" : "fleetUpdates.desktopApp.developmentApp")}
                    </p>
                  </div>
                </section>
              )}
              {shownAppAndServers.length === 0 ? developmentApp ? null : (
                <div
                  data-fleet-empty="app_and_servers"
                  className="flex flex-col items-center gap-2 rounded-[10px] border border-[var(--goat2-overlay-divider)] bg-[var(--surface-code-well)] px-4 py-6 text-center"
                >
                  <p className="text-xs text-muted-foreground">
                    {t("fleetUpdates.dialog.emptyAppAndServers")}
                  </p>
                </div>
              ) : (
                <div className="flex flex-col gap-2">
                  {hasBlockedChildServers ? <HubFirstGuardBanner /> : null}
                  {allAppServerIds.length > 0 ? (
                    <TabSelectAllBar
                      state={allAppServersState}
                      ariaLabel={t("fleetUpdates.dialog.selectAllAppAndServers")}
                      summary={t(
                        allAppServerIds.length === 1 ? "fleetUpdates.dialog.updatesOne" : "fleetUpdates.dialog.updatesOther",
                        { count: allAppServerIds.length },
                      )}
                      disabled={isApplying}
                      onToggle={() => handleToggleMany(allAppServerIds, allAppServersState !== "checked")}
                    />
                  ) : null}
                  <div className="divide-y divide-[var(--goat2-overlay-divider)] overflow-hidden rounded-[10px] border border-[var(--goat2-overlay-divider)] bg-[var(--surface-code-well)]">
                    {shownAppAndServers.map((item) => isDesktopManagedAppItem(item) ? (
                      <DesktopAppRow
                        key={item.id}
                        item={item}
                        desktop={inDesktopApp && isThisMachineItem(item) ? desktop : null}
                        installInFooter={footerRestarts && isThisMachineItem(item)}
                      />
                    ) : (
                      <AppServerRow
                        key={item.id}
                        item={item}
                        checked={selectedIds.has(item.id)}
                        progress={rowProgress[item.id]}
                        busyApplying={isApplying}
                        blockedByHub={hubUpdatePending && isChildServerItem(item)}
                        onToggle={handleToggleItem}
                        onPrepare={(target) => void handlePrepareSshHost(target)}
                        onRetryApply={(id) => handleRetryRow(id, "app_and_servers")}
                        onCheckStatus={() => void runCheck({ force: true })}
                      />
                    ))}
                  </div>
                </div>
              )}
              <UpToDateMachines machines={upToDateServers} />
            </div>
          ) : (
            <div
              id="fleet-update-panel-runtimes"
              role="tabpanel"
              aria-labelledby="fleet-update-tab-runtimes"
              data-fleet-panel="runtimes"
              className="flex flex-col gap-3"
            >
              {runtimeMachines.listed.length === 0 ? (
                <div
                  data-fleet-empty="runtimes"
                  className="flex flex-col items-center gap-2 rounded-[10px] border border-[var(--goat2-overlay-divider)] bg-[var(--surface-code-well)] px-4 py-6 text-center"
                >
                  <p className="text-xs text-muted-foreground">
                    {runtimeMachines.outOfReach.length > 0
                      ? t("fleetUpdates.dialog.emptyRuntimesUnverified")
                      : t("fleetUpdates.dialog.emptyRuntimes")}
                  </p>
                </div>
              ) : (
                <div className="flex flex-col gap-2">
                  {allRuntimeIds.length > 0 ? (
                    <TabSelectAllBar
                      state={allRuntimesState}
                      ariaLabel={t("fleetUpdates.dialog.selectAllRuntimes")}
                      summary={t("fleetUpdates.dialog.summary", {
                        machines: t(
                          machinesWithUpdates === 1 ? "fleetUpdates.dialog.machinesOne" : "fleetUpdates.dialog.machinesOther",
                          { count: machinesWithUpdates },
                        ),
                        updates: t(
                          allRuntimeIds.length === 1 ? "fleetUpdates.dialog.updatesOne" : "fleetUpdates.dialog.updatesOther",
                          { count: allRuntimeIds.length },
                        ),
                      })}
                      disabled={isApplying}
                      onToggle={() => handleToggleMany(allRuntimeIds, allRuntimesState !== "checked")}
                    />
                  ) : null}
                  {runtimeMachines.listed.map(({ group, rows, updateIds, checkFailed }) => (
                    <RuntimeMachineSection
                      key={group.key}
                      group={group}
                      selectableIds={updateIds}
                      selectedIds={selectedIds}
                      checkFailed={checkFailed}
                      expanded={expandedMachines.has(group.key)}
                      busyApplying={isApplying}
                      retrying={loadingCheck}
                      onToggleExpanded={handleToggleMachine}
                      onToggleMany={handleToggleMany}
                      onRetryMachine={(host) => void runCheck({ force: true, ...retryScope(check, host) })}
                      waitingIds={rows.filter((item) => rowProgress[item.id]?.status === "waiting").map((item) => item.id)}
                      onForce={(ids) => setForceRequest(forceRequestFor(ids))}
                    >
                      {rows.map((item) => (
                        <RuntimeRow
                          key={item.id}
                          item={item}
                          checked={selectedIds.has(item.id)}
                          progress={rowProgress[item.id]}
                          busyApplying={isApplying}
                          onToggle={handleToggleItem}
                          onRetryApply={(id) => handleRetryRow(id, "runtimes")}
                          onCheckStatus={() => void runCheck({ force: true })}
                        />
                      ))}
                    </RuntimeMachineSection>
                  ))}
                </div>
              )}
              <OutOfReachMachines
                machines={runtimeMachines.outOfReach.map(({ group, rows }) => ({
                  key: group.key,
                  name: group.name,
                  isThisMachine: group.isThisMachine,
                  rows,
                }))}
              />
              <UpToDateMachines
                machines={runtimeMachines.upToDate.map((group) => ({
                  key: group.key,
                  name: group.name,
                  isThisMachine: group.isThisMachine,
                  autoUpdate: group.autoUpdate,
                }))}
              />

              <OpenCodexSyncStrip
                syncState={syncState}
                disabled={unsupported}
                onSync={() => void handleSyncOpenCodex()}
              />
            </div>
          )}

          <WaitingUpdatesBanner
            request={forceRequestFor(waitingIdsOn(activeTab))}
            disabled={isApplying}
            onForce={setForceRequest}
          />

          {checkError && check !== null ? (
            <div
              role="alert"
              data-fleet-check-warning=""
              className="flex items-center justify-between gap-3 rounded-[10px] border border-[var(--goat2-overlay-divider)] bg-[var(--surface-code-well)] px-3 py-2 text-xs text-muted-foreground"
            >
              <span>{checkError}</span>
              <Button
                type="button"
                size="xs"
                variant="outline"
                disabled={loadingCheck}
                onClick={() => void runCheck({ force: true })}
              >
                <RefreshCwIcon className="size-3" aria-hidden />
                {t("fleetUpdates.dialog.refresh")}
              </Button>
            </div>
          ) : null}

          {applyUnknownOutcome ? (
            <div
              role="status"
              data-fleet-apply-unknown=""
              className="flex items-center justify-between gap-3 rounded-lg border border-warning/40 bg-warning-surface px-3 py-2 text-xs text-warning-foreground"
            >
              <span>{t("fleetUpdates.dialog.applyUnknownOutcome")}</span>
              <Button
                type="button"
                size="xs"
                variant="outline"
                disabled={loadingCheck}
                onClick={() => void runCheck({ force: true })}
              >
                {t("fleetUpdates.dialog.checkStatus")}
              </Button>
            </div>
          ) : applyError ? (
            <p role="alert" data-fleet-apply-error="" className="text-xs text-error-foreground">
              {applyError}
            </p>
          ) : orderEnforced ? (
            <p role="status" data-fleet-order-enforced="" className="text-xs text-muted-foreground">
              {t("fleetUpdates.dialog.orderEnforcedNote")}
            </p>
          ) : null}
          {check !== null && !unsupported ? (
            <AutoUpdateSwitches local={check.autoUpdate?.find((entry) => entry.host === "local")?.state ?? null} />
          ) : null}
        </DialogPanel>

        {(footerRestarts || selectedCount > 0 || isApplying) && <DialogFooter className="flex-row justify-end gap-2 px-5 py-3">
          <div className="flex shrink-0 items-center justify-end gap-2">
            <Button type="button" size="sm" variant="outline" onClick={() => handleOpenChange(false)} data-fleet-update-cancel="">
              {t("fleetUpdates.dialog.cancel")}
            </Button>
            <Button
              type="button" size="sm" variant="default" data-slot="dialog-action" data-fleet-update-apply=""
              aria-busy={(footerRestarts && desktop.restartingPending) || isApplying || undefined}
              disabled={footerRestarts ? desktop.restartingPending : (selectedCount === 0 || isApplying || unsupported)}
              onClick={footerRestarts
                ? () => void (desktop.state?.status === "unlinked_bundle_restart_required" ? desktop.forceQuitAndRelaunch() : desktop.installUpdate())
                : handleApplySelected}
            >
              {isApplying ? <><Spinner size="xs" tone="current" /><span>{t("fleetUpdates.dialog.updating")}</span></>
                : footerRestarts && desktop.restartingPending ? <><Spinner size="xs" tone="current" /><span>{t("desktop.updates.restartingAction")}</span></>
                : footerRestarts ? (desktop.summary.actionLabel ?? t("desktop.updates.installAction"))
                : t("fleetUpdates.dialog.updateCount", { count: selectedCount })}
            </Button>
          </div>
        </DialogFooter>}
      </DialogPopup>
      <ForceUpdateConfirm request={forceRequest} onCancel={() => setForceRequest(null)} onConfirm={handleForceConfirmed} />
    </Dialog>
  );
}
