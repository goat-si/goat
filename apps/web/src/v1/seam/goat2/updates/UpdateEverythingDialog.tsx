// GOAT 1 parity Fleet Update modal (`App & servers` | `Runtimes` + `Sync OpenCodex` + `Update N` + SSH prepare).
import { useEffect, useRef, useState, type KeyboardEvent } from "react";
import { useDesktopUpdates } from "../../../../desktop/desktopUpdates.ts";
import type {
  FleetAppOrServerUpdateItem,
  FleetUpdateCheckResult,
  OpenCodexSyncResult,
} from "../../../../host/fleetUpdateRpc.ts";
import { useOptionalHostClient } from "../../../../host/HostProvider.tsx";
import { fleetUpdateProbe } from "../../../../host/fleetUpdateProbe.ts";
import type { FleetUpdateCheckAnswer } from "../../../../host/fleetUpdateRpc.ts";
import { useWebT } from "../../../../i18n/index.ts";
import { RefreshCwIcon, XIcon } from "../../../components/solar";
import { Button } from "../../../components/ui/button";
import { Checkbox } from "../../../components/ui/checkbox";
import {
  Dialog,
  DialogFooter,
  DialogHeader,
  DialogPanel,
  DialogPopup,
  DialogTitle,
} from "../../../components/ui/dialog";
import { Spinner } from "../../../components/ui/spinner";
import { cn } from "../../../lib/utils";
import {
  AppServerRow,
  OutOfReachMachines,
  RuntimeMachineSection,
  RuntimeRow,
  UpToDateMachines,
} from "./UpdateEverythingRows.tsx";
import { DesktopAppRow } from "./DesktopAppRow.tsx";
import { AutoUpdateSwitches } from "./AutoUpdateParts.tsx";
import {
  countFleetUpdateTabs,
  countFleetUpdateMachines,
  countSelectedActionable,
  groupRuntimeItemsByMachine,
  isAppServerRowShown,
  isDesktopManagedAppItem,
  isThisMachineItem,
  listRuntimeMachines,
  mergeFleetUpdateCheckSelection,
  orderSelectedTargetsForApply,
  resolveDefaultActiveTab,
  selectAllState,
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

type OpenCodexSyncState =
  | { readonly status: "idle" }
  | { readonly status: "syncing" }
  | { readonly status: "succeeded"; readonly result: OpenCodexSyncResult }
  | { readonly status: "failed"; readonly message: string };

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
  const desktop = useDesktopUpdates();
  // Inside the desktop app, this machine's App row follows the app's own updater (DesktopAppRow).
  const inDesktopApp = typeof window !== "undefined" && !!window.goat2Desktop?.getUpdateState;
  const withAppRow = (value: FleetUpdateCheckResult): FleetUpdateCheckResult =>
    inDesktopApp ? withDesktopAppRow(value, t("fleetUpdates.dialog.thisMachine")) : value;
  const appStatus = inDesktopApp ? desktop.state?.status : undefined;
  const appHasUpdate = appStatus === "available" || appStatus === "downloading" || appStatus === "downloaded";
  const appReadyToRestart = inDesktopApp && desktop.summary.actionKind === "install";

  const [check, setCheck] = useState<FleetUpdateCheckResult | null>(() => initialCheck && withAppRow(initialCheck));
  const [selectedIds, setSelectedIds] = useState<Set<string>>(() =>
    initialCheck ? mergeFleetUpdateCheckSelection(null, withAppRow(initialCheck), new Set(), {}) : new Set(),
  );
  const [rowProgress, setRowProgress] = useState<RowProgressMap>({});
  const [activeTab, setActiveTab] = useState<FleetUpdateTab>(() =>
    initialTab ?? resolveDefaultActiveTab(initialCheck, {}),
  );
  const [userPickedTab, setUserPickedTab] = useState<boolean>(initialTab !== undefined);
  const [loadingCheck, setLoadingCheck] = useState<boolean>(false);
  const [checkError, setCheckError] = useState<string | null>(null);
  const [pollStopped, setPollStopped] = useState<boolean>(false);
  const [unsupported, setUnsupported] = useState<boolean>(false);
  const [isApplying, setIsApplying] = useState<boolean>(false);
  const [applyError, setApplyError] = useState<string | null>(null);
  const [applyUnknownOutcome, setApplyUnknownOutcome] = useState<boolean>(false);
  const [orderEnforced, setOrderEnforced] = useState<boolean>(false);
  const [syncState, setSyncState] = useState<OpenCodexSyncState>({ status: "idle" });
  // Machines opened on the Runtimes tab; every machine starts closed.
  const [expandedMachines, setExpandedMachines] = useState<ReadonlySet<string>>(() => new Set());

  const tabRefs = useRef<Array<HTMLButtonElement | null>>([]);
  const checkSeqRef = useRef<number>(0);
  const applyingRef = useRef<boolean>(false);
  const forcedCheckRef = useRef(false);
  const checkRef = useRef<FleetUpdateCheckResult | null>(check);
  const rowProgressRef = useRef<RowProgressMap>(rowProgress);
  const userPickedTabRef = useRef<boolean>(userPickedTab);
  const onSnapshotChangeRef = useRef(onSnapshotChange);

  checkRef.current = check;
  rowProgressRef.current = rowProgress;
  userPickedTabRef.current = userPickedTab;
  onSnapshotChangeRef.current = onSnapshotChange;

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
    const answer = await fleetUpdateProbe(client).request(opts?.force ? { force: true, ...(opts.hosts ? { hosts: opts.hosts } : {}) } : undefined);
    if (seq !== checkSeqRef.current) return;
    forcedCheckRef.current = false;
    applyAnswer(answer, opts);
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
      setActiveTab(resolveDefaultActiveTab(nextCheck, rowProgressRef.current));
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
  // The app's own update counts on its tab, as on the rail control (ProviderUpdatesAction).
  const tabCounts = appHasUpdate
    ? { ...fleetTabCounts, appAndServers: fleetTabCounts.appAndServers + 1, total: fleetTabCounts.total + 1 }
    : fleetTabCounts;
  const selectedCount = countSelectedActionable(check, selectedIds, rowProgress);
  // With nothing else picked, the dialog's main button restarts into the downloaded app update.
  const footerRestarts = selectedCount === 0 && appReadyToRestart && !isApplying;
  // The app's own updater needs no host answer: its row shows while the first check still runs.
  const appAndServerItems = check?.appAndServers
    ?? (inDesktopApp ? withAppRow({ checkedAt: "", checkingMore: true, appAndServers: [], runtimes: [] }).appAndServers : []);
  const sortedAppAndServers = sortAppServerItemsForDisplay(appAndServerItems);
  const shownAppAndServers = sortedAppAndServers.filter((item) => isAppServerRowShown(item, rowProgress[item.id]));
  const upToDateServers = upToDateAppServerMachines(sortedAppAndServers, rowProgress);
  const runtimeMachines = listRuntimeMachines(groupRuntimeItemsByMachine(check), rowProgress);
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
    setActiveTab(tab);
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

  const applyItemIds = async (idsToApply: ReadonlySet<string>) => {
    const currentCheck = checkRef.current;
    if (!client || !currentCheck || idsToApply.size === 0 || applyingRef.current) return;
    const payload = orderSelectedTargetsForApply(currentCheck, idsToApply, rowProgressRef.current);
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

    const answer = await client.fleetUpdateApply(payload);
    applyingRef.current = false;
    setIsApplying(false);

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
  };

  const handleApplySelected = () => {
    void applyItemIds(selectedIds);
  };

  const handleRetryRow = (id: string) => {
    setSelectedIds((prev) => {
      const next = new Set(prev);
      next.add(id);
      return next;
    });
    void applyItemIds(new Set([id]));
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

    const answer = await client.sshHostPrepare({
      host: item.sshHost ?? item.hostId,
      hostId: item.hostId,
    });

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
    const answer = await client.openCodexSync();
    if (!answer.ok) {
      setSyncState({
        status: "failed",
        message: answer.error?.message || t("fleetUpdates.dialog.syncError"),
      });
      return;
    }
    setSyncState({ status: "succeeded", result: answer.value });
  };

  const renderSyncFeedback = () => {
    if (syncState.status === "idle" || syncState.status === "syncing") return null;
    if (syncState.status === "failed") {
      return (
        <p data-opencodex-sync-status="failed" role="alert" className="mt-1 text-xs text-error-foreground">
          {syncState.message}
        </p>
      );
    }
    const { syncedHosts, failedHosts, deferredHosts, unknownHosts, modelsLoaded } = syncState.result;
    // Children not synced this time (P1-03.1): each one says why, and an unknown outcome says the sync may have run.
    const deferredReason = (reason: string): string => {
      switch (reason) {
        case "busy":
          return t("fleetUpdates.dialog.syncDeferredBusy");
        case "activity_unknown":
          return t("fleetUpdates.dialog.syncDeferredActivityUnknown");
        case "no_link":
          return t("fleetUpdates.dialog.syncDeferredNoLink");
        case "not_fenced":
          return t("fleetUpdates.dialog.syncDeferredNotFenced");
        case "child_too_old":
          return t("fleetUpdates.dialog.syncDeferredChildTooOld");
        case "opencodex_too_old":
          return t("fleetUpdates.dialog.syncDeferredOpencodexTooOld");
        default:
          return t("fleetUpdates.dialog.syncDeferredOther", { reason });
      }
    };
    const notSynced =
      failedHosts.length + deferredHosts.length + unknownHosts.length > 0 ? (
        <ul data-opencodex-sync-not-synced="" className="mt-1 list-none space-y-0.5 text-xs text-warning-foreground">
          {failedHosts.map((entry) => (
            <li key={"failed:" + entry.host} data-opencodex-sync-failed={entry.linkMismatch ?? "error"}>
              {entry.error
                ? t("fleetUpdates.dialog.syncDeferred", { host: entry.host, why: entry.error })
                : entry.host}
            </li>
          ))}
          {deferredHosts.map((entry) => (
            <li key={"deferred:" + entry.host} data-opencodex-sync-deferred={entry.reason}>
              {t("fleetUpdates.dialog.syncDeferred", {
                host: entry.host,
                why: deferredReason(entry.reason),
              })}
            </li>
          ))}
          {unknownHosts.map((entry) => (
            <li key={"unknown:" + entry.host} data-opencodex-sync-unknown={entry.cause}>
              {t("fleetUpdates.dialog.syncUnknown", { host: entry.host })}
            </li>
          ))}
        </ul>
      ) : null;
    if (failedHosts.length > 0) {
      const partialMessage =
        failedHosts.length === 1
          ? t("fleetUpdates.dialog.syncPartialFailureOne", {
              models: modelsLoaded,
              failed: failedHosts.length,
            })
          : t("fleetUpdates.dialog.syncPartialFailureOther", {
              models: modelsLoaded,
              failed: failedHosts.length,
            });
      return (
        <>
          <p data-opencodex-sync-status="partial" role="status" className="mt-1 text-xs text-warning-foreground">
            {partialMessage}
          </p>
          {notSynced}
        </>
      );
    }
    const hostCount = syncedHosts.length;
    const message =
      hostCount === 1
        ? t("fleetUpdates.dialog.syncSuccessOne", { models: modelsLoaded, hosts: hostCount })
        : t("fleetUpdates.dialog.syncSuccessOther", { models: modelsLoaded, hosts: hostCount });
    return (
      <>
        <p data-opencodex-sync-status="succeeded" role="status" className="mt-1 text-xs text-success-foreground">
          {message}
        </p>
        {notSynced}
      </>
    );
  };

  return (
    <Dialog open={open} onOpenChange={handleOpenChange}>
      <DialogPopup
        showCloseButton={false}
        className="max-w-xl"
        data-fleet-update-dialog=""
        onKeyDown={(event) => {
          if (event.key === "Escape") {
            event.stopPropagation();
            handleOpenChange(false);
          }
        }}
      >
        <DialogHeader className="gap-3 pb-3">
          <div className="flex items-center justify-between gap-2">
            <DialogTitle className="text-base font-semibold tracking-tight text-foreground">
              {t("fleetUpdates.dialog.title")}
            </DialogTitle>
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
                    "inline-flex items-center justify-center gap-2 rounded-md px-3 py-1.5 text-xs font-medium transition-colors",
                    "focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-ring",
                    selected
                      ? "bg-background text-foreground shadow-xs"
                      : "text-muted-foreground hover:text-foreground",
                  )}
                >
                  <span>{label}</span>
                  <span
                    data-fleet-tab-count={tab}
                    className={cn(
                      "inline-flex min-w-5 items-center justify-center rounded-full px-1.5 py-0.25 text-[11px] font-medium tabular-nums",
                      selected
                        ? "bg-muted text-foreground"
                        : "bg-background/60 text-muted-foreground",
                    )}
                  >
                    {count}
                  </span>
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

        <DialogPanel className="gap-3 pt-1">
          {check !== null && !unsupported ? (
            <AutoUpdateSwitches local={check.autoUpdate?.find((entry) => entry.host === "local")?.state ?? null} />
          ) : null}
          {activeTab === "runtimes" ? null : check?.timedOutHosts?.map((host) => (
            <div key={host} role="alert" data-fleet-timeout={host} className="flex items-center justify-between gap-3 rounded-lg border border-warning/40 bg-warning-surface px-3 py-2 text-xs text-warning-foreground">
              <span>{check.errors?.find((entry) => entry.host === host)?.error ?? host + ": " + t("fleetUpdates.dialog.checkError")}</span>
              <Button type="button" size="xs" variant="outline" disabled={loadingCheck} onClick={() => void runCheck({ force: true, hosts: [host] })}>
                {t("fleetUpdates.dialog.retry")}
              </Button>
            </div>
          ))}
          {unsupported ? (
            <div
              data-fleet-unsupported=""
              className="rounded-lg border border-border/75 bg-muted/30 px-4 py-6 text-center text-xs text-muted-foreground"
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
              {shownAppAndServers.length === 0 ? (
                <div
                  data-fleet-empty="app_and_servers"
                  className="flex flex-col items-center gap-2 rounded-lg border border-border/70 bg-muted/20 px-4 py-6 text-center"
                >
                  <p className="text-xs text-muted-foreground">
                    {t("fleetUpdates.dialog.emptyAppAndServers")}
                  </p>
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
              ) : (
                <div className="divide-y divide-border/65 overflow-hidden rounded-lg border border-border/75 bg-background">
                  {shownAppAndServers.map((item) => isDesktopManagedAppItem(item) ? (
                    <DesktopAppRow
                      key={item.id}
                      item={item}
                      desktop={inDesktopApp && isThisMachineItem(item) ? desktop : null}
                    />
                  ) : (
                    <AppServerRow
                      key={item.id}
                      item={item}
                      checked={selectedIds.has(item.id)}
                      progress={rowProgress[item.id]}
                      busyApplying={isApplying}
                      onToggle={handleToggleItem}
                      onPrepare={(target) => void handlePrepareSshHost(target)}
                      onRetryApply={handleRetryRow}
                      onCheckStatus={() => void runCheck({ force: true })}
                    />
                  ))}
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
                  className="flex flex-col items-center gap-2 rounded-lg border border-border/70 bg-muted/20 px-4 py-6 text-center"
                >
                  <p className="text-xs text-muted-foreground">
                    {runtimeMachines.outOfReach.length > 0
                      ? t("fleetUpdates.dialog.emptyRuntimesUnverified")
                      : t("fleetUpdates.dialog.emptyRuntimes")}
                  </p>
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
              ) : (
                <div className="flex flex-col gap-2">
                  {allRuntimeIds.length > 0 ? (
                    <label
                      data-fleet-select-all=""
                      className={cn(
                        "flex items-center gap-2.5 px-3 text-xs text-muted-foreground",
                        isApplying ? "cursor-default" : "cursor-pointer",
                      )}
                    >
                      <Checkbox
                        checked={allRuntimesState === "checked"}
                        indeterminate={allRuntimesState === "mixed"}
                        disabled={isApplying}
                        aria-label={t("fleetUpdates.dialog.selectAllRuntimes")}
                        onCheckedChange={() => handleToggleMany(allRuntimeIds, allRuntimesState !== "checked")}
                      />
                      <span className="tabular-nums">
                        {t("fleetUpdates.dialog.summary", {
                          machines: t(
                            machinesWithUpdates === 1 ? "fleetUpdates.dialog.machinesOne" : "fleetUpdates.dialog.machinesOther",
                            { count: machinesWithUpdates },
                          ),
                          updates: t(
                            allRuntimeIds.length === 1 ? "fleetUpdates.dialog.updatesOne" : "fleetUpdates.dialog.updatesOther",
                            { count: allRuntimeIds.length },
                          ),
                        })}
                      </span>
                    </label>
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
                      onRetryMachine={(host) => void runCheck({ force: true, hosts: [host] })}
                    >
                      {rows.map((item) => (
                        <RuntimeRow
                          key={item.id}
                          item={item}
                          checked={selectedIds.has(item.id)}
                          progress={rowProgress[item.id]}
                          busyApplying={isApplying}
                          onToggle={handleToggleItem}
                          onRetryApply={handleRetryRow}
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

              <div
                data-opencodex-sync-strip=""
                className="flex flex-wrap items-center justify-between gap-3 rounded-lg border border-border/75 bg-muted/35 px-3 py-2.5"
              >
                <div className="min-w-0 flex-1">
                  <p className="text-xs text-muted-foreground">
                    {t("fleetUpdates.dialog.openCodexSyncHelper")}
                  </p>
                  {renderSyncFeedback()}
                </div>
                <Button
                  type="button"
                  size="xs"
                  variant="outline"
                  disabled={syncState.status === "syncing" || unsupported}
                  onClick={() => void handleSyncOpenCodex()}
                  data-opencodex-sync-btn=""
                >
                  {syncState.status === "syncing" ? (
                    <>
                      <Spinner size="xs" tone="current" />
                      <span>{t("fleetUpdates.dialog.syncingOpenCodex")}</span>
                    </>
                  ) : (
                    t("fleetUpdates.dialog.syncOpenCodex")
                  )}
                </Button>
              </div>
            </div>
          )}

          {checkError && check !== null ? (
            <div
              role="alert"
              data-fleet-check-warning=""
              className="flex items-center justify-between gap-3 rounded-lg border border-border/75 bg-muted/35 px-3 py-2 text-xs text-muted-foreground"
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
        </DialogPanel>

        <DialogFooter className="flex-col gap-3 sm:flex-row sm:items-center sm:justify-between">
          <p className="text-xs leading-relaxed text-muted-foreground">
            {t("fleetUpdates.dialog.footerNote")}
          </p>
          <div className="flex shrink-0 items-center justify-end gap-2">
            <Button
              type="button"
              size="sm"
              variant="outline"
              onClick={() => handleOpenChange(false)}
              data-fleet-update-cancel=""
            >
              {t("fleetUpdates.dialog.cancel")}
            </Button>
            <Button
              type="button"
              size="sm"
              variant="default"
              data-slot="dialog-action"
              data-fleet-update-apply=""
              disabled={!footerRestarts && (selectedCount === 0 || isApplying || unsupported)}
              onClick={footerRestarts ? () => void desktop.installUpdate() : handleApplySelected}
            >
              {isApplying ? (
                <>
                  <Spinner size="xs" tone="current" />
                  <span>{t("fleetUpdates.dialog.updating")}</span>
                </>
              ) : footerRestarts ? (
                t("fleetUpdates.desktopApp.restart")
              ) : (
                t("fleetUpdates.dialog.updateCount", { count: selectedCount })
              )}
            </Button>
          </div>
        </DialogFooter>
      </DialogPopup>
    </Dialog>
  );
}
