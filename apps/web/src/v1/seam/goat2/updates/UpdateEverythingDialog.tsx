// GOAT 1 parity Fleet Update modal (`App & servers` | `Runtimes` + `Sync OpenCodex` + `Update N` + SSH prepare).
import { useEffect, useRef, useState, type KeyboardEvent } from "react";
import type {
  FleetAppOrServerUpdateItem,
  FleetRuntimeUpdateItem,
  FleetUpdateCheckResult,
  OpenCodexSyncResult,
} from "../../../../host/fleetUpdateRpc.ts";
import { useOptionalHostClient } from "../../../../host/HostProvider.tsx";
import { useWebT } from "../../../../i18n/index.ts";
import {
  CircleAlertIcon,
  CircleCheckIcon,
  RefreshCwIcon,
  ServerIcon,
  XIcon,
} from "../../../components/solar";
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
  countFleetUpdateTabs,
  countSelectedActionable,
  formatMachineDisplayName,
  formatVersionDelta,
  isNeedsPrepareItem,
  isOpenCodexRuntime,
  isSelectableAppServerItem,
  isSelectableRuntimeItem,
  mergeFleetUpdateCheckSelection,
  orderSelectedTargetsForApply,
  resolveDefaultActiveTab,
  sortAppServerItemsForDisplay,
  sortRuntimeItemsForDisplay,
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
  /** Interval in ms for background polling while `checkingMore` is true (default 2500ms). */
  readonly checkingMorePollMs?: number;
}

type OpenCodexSyncState =
  | { readonly status: "idle" }
  | { readonly status: "syncing" }
  | { readonly status: "succeeded"; readonly result: OpenCodexSyncResult }
  | { readonly status: "failed"; readonly message: string };

const TAB_ORDER: ReadonlyArray<FleetUpdateTab> = ["app_and_servers", "runtimes"];
const DEFAULT_CHECKING_MORE_POLL_MS = 2_500;

function RowStatusIndicator({
  progress,
  onRetry,
  disabled,
}: {
  readonly progress: RowProgressState | undefined;
  readonly onRetry: () => void;
  readonly disabled: boolean;
}) {
  const t = useWebT();
  if (!progress || progress.status === "idle") return null;

  if (progress.status === "updating") {
    return (
      <span
        data-row-status="updating"
        className="inline-flex shrink-0 items-center gap-1.5 text-xs text-muted-foreground"
      >
        <Spinner size="xs" tone="muted" />
        <span>{t("fleetUpdates.dialog.statusUpdating")}</span>
      </span>
    );
  }

  if (progress.status === "succeeded") {
    return (
      <span
        data-row-status="succeeded"
        className="inline-flex shrink-0 items-center gap-1 text-xs font-medium text-success-foreground"
      >
        <CircleCheckIcon className="size-3.5" aria-hidden />
        <span>{t("fleetUpdates.dialog.statusUpdated")}</span>
      </span>
    );
  }

  return (
    <div data-row-status="failed" className="flex shrink-0 items-center gap-2">
      <span className="inline-flex items-center gap-1 text-xs font-medium text-error-foreground">
        <CircleAlertIcon className="size-3.5" aria-hidden />
        <span>{t("fleetUpdates.dialog.statusFailed")}</span>
      </span>
      <Button
        type="button"
        size="xs"
        variant="outline"
        disabled={disabled}
        onClick={onRetry}
        data-row-retry=""
      >
        {t("fleetUpdates.dialog.retry")}
      </Button>
    </div>
  );
}

function AppServerRow({
  item,
  checked,
  progress,
  busyApplying,
  onToggle,
  onPrepare,
  onRetryApply,
}: {
  readonly item: FleetAppOrServerUpdateItem;
  readonly checked: boolean;
  readonly progress: RowProgressState | undefined;
  readonly busyApplying: boolean;
  readonly onToggle: (id: string, nextChecked: boolean) => void;
  readonly onPrepare: (item: FleetAppOrServerUpdateItem) => void;
  readonly onRetryApply: (id: string) => void;
}) {
  const t = useWebT();
  const machineName = formatMachineDisplayName(item.hostName, item.hostSubtitle);
  const versionDelta = formatVersionDelta(item.currentVersion, item.targetVersion);
  const needsPrepare = isNeedsPrepareItem(item);
  const selectable = isSelectableAppServerItem(item, progress);

  if (needsPrepare) {
    const isPreparing = progress?.status === "updating";
    const isPrepared = progress?.status === "succeeded";
    const isPrepareFailed = progress?.status === "failed";
    const secondaryLine = isPrepared
      ? progress.version
        ? t("fleetUpdates.dialog.preparedReadyVersion", { version: progress.version })
        : t("fleetUpdates.dialog.preparedReady")
      : isPreparing && progress?.stage
        ? progress.stage
        : t("fleetUpdates.dialog.serverNeedsPrepare");

    return (
      <div
        data-fleet-row={item.id}
        data-fleet-row-kind="prepare"
        className="flex items-start justify-between gap-3 px-3 py-2.5 transition-colors hover:bg-muted/25"
      >
        <div className="flex min-w-0 items-start gap-2.5">
          <span
            aria-hidden
            className="mt-0.5 inline-flex size-4.5 shrink-0 items-center justify-center rounded border border-border/80 bg-muted/40 text-muted-foreground sm:size-4"
          >
            <ServerIcon className="size-3" />
          </span>
          <div className="min-w-0">
            <div className="flex flex-wrap items-center gap-1.5">
              <span className="truncate text-sm font-medium text-foreground">{machineName}</span>
              {item.isHome ? (
                <span className="rounded bg-muted px-1.5 py-0.5 text-[10px] font-medium text-muted-foreground">
                  {t("fleetUpdates.dialog.badgeHome")}
                </span>
              ) : null}
            </div>
            <p className="mt-0.5 text-xs text-muted-foreground">{secondaryLine}</p>
            {isPrepareFailed && progress?.error ? (
              <p className="mt-1 text-xs text-error-foreground" role="alert">
                {progress.error}
              </p>
            ) : null}
          </div>
        </div>

        <div className="flex shrink-0 items-center gap-2 self-center">
          {isPrepared ? (
            <span
              data-row-status="succeeded"
              className="inline-flex items-center gap-1 text-xs font-medium text-success-foreground"
            >
              <CircleCheckIcon className="size-3.5" aria-hidden />
              <span>
                {progress.version
                  ? t("fleetUpdates.dialog.preparedReadyVersion", { version: progress.version })
                  : t("fleetUpdates.dialog.preparedReady")}
              </span>
            </span>
          ) : (
            <Button
              type="button"
              size="xs"
              variant="outline"
              disabled={isPreparing}
              onClick={() => onPrepare(item)}
              data-ssh-prepare={item.hostId}
            >
              {isPreparing ? (
                <>
                  <Spinner size="xs" tone="current" />
                  <span>{t("fleetUpdates.dialog.preparingServer")}</span>
                </>
              ) : isPrepareFailed ? (
                t("fleetUpdates.dialog.retry")
              ) : (
                t("fleetUpdates.dialog.prepareServer")
              )}
            </Button>
          )}
        </div>
      </div>
    );
  }

  const kindLabel =
    item.kind === "app"
      ? t("fleetUpdates.dialog.appSubtitle")
      : t("fleetUpdates.dialog.serverSubtitle");
  const secondaryText = versionDelta ? `${kindLabel} · ${versionDelta}` : kindLabel;
  const rowError = progress?.status === "failed" ? progress.error : item.error;

  return (
    <div
      data-fleet-row={item.id}
      data-fleet-row-kind={item.kind}
      className="flex items-start justify-between gap-3 px-3 py-2.5 transition-colors hover:bg-muted/25"
    >
      <div className="flex min-w-0 flex-1 items-start gap-2.5">
        <Checkbox
          className="mt-0.5"
          checked={checked && selectable}
          disabled={!selectable || busyApplying}
          aria-label={t("fleetUpdates.dialog.selectItemAria", { name: machineName })}
          onCheckedChange={(next) => onToggle(item.id, Boolean(next))}
        />
        <div
          className={cn("min-w-0 flex-1", selectable && !busyApplying ? "cursor-pointer" : "")}
          onClick={() => {
            if (selectable && !busyApplying) {
              onToggle(item.id, !checked);
            }
          }}
        >
          <div className="flex flex-wrap items-center gap-1.5">
            <span className="truncate text-sm font-medium text-foreground">{machineName}</span>
            {item.kind === "app" ? (
              <span className="rounded bg-muted px-1.5 py-0.5 text-[10px] font-medium text-muted-foreground">
                {t("fleetUpdates.dialog.badgeApp")}
              </span>
            ) : item.isHome ? (
              <span className="rounded bg-muted px-1.5 py-0.5 text-[10px] font-medium text-muted-foreground">
                {t("fleetUpdates.dialog.badgeHome")}
              </span>
            ) : null}
          </div>
          <p className="mt-0.5 text-xs tabular-nums text-muted-foreground">{secondaryText}</p>
          {rowError ? (
            <p className="mt-1 text-xs text-error-foreground" role="alert">
              {rowError}
            </p>
          ) : null}
        </div>
      </div>

      <div className="self-center">
        <RowStatusIndicator
          progress={progress}
          disabled={busyApplying}
          onRetry={() => onRetryApply(item.id)}
        />
      </div>
    </div>
  );
}

function RuntimeRow({
  item,
  checked,
  progress,
  busyApplying,
  onToggle,
  onRetryApply,
}: {
  readonly item: FleetRuntimeUpdateItem;
  readonly checked: boolean;
  readonly progress: RowProgressState | undefined;
  readonly busyApplying: boolean;
  readonly onToggle: (id: string, nextChecked: boolean) => void;
  readonly onRetryApply: (id: string) => void;
}) {
  const t = useWebT();
  const machineName = formatMachineDisplayName(item.hostName, item.hostSubtitle);
  const versionDelta = formatVersionDelta(item.currentVersion, item.targetVersion);
  const selectable = isSelectableRuntimeItem(item, progress);
  const isOpenCodex = isOpenCodexRuntime(item);
  const secondaryText = versionDelta ? `${item.runtimeLabel} · ${versionDelta}` : item.runtimeLabel;
  const rowError = progress?.status === "failed" ? progress.error : item.error;

  return (
    <div
      data-fleet-row={item.id}
      data-fleet-runtime={item.runtime}
      data-fleet-home={item.isHome ? "true" : "false"}
      className="flex items-start justify-between gap-3 px-3 py-2.5 transition-colors hover:bg-muted/25"
    >
      <div className="flex min-w-0 flex-1 items-start gap-2.5">
        <Checkbox
          className="mt-0.5"
          checked={checked && selectable}
          disabled={!selectable || busyApplying}
          aria-label={t("fleetUpdates.dialog.selectItemAria", {
            name: `${machineName} ${item.runtimeLabel}`,
          })}
          onCheckedChange={(next) => onToggle(item.id, Boolean(next))}
        />
        <div
          className={cn("min-w-0 flex-1", selectable && !busyApplying ? "cursor-pointer" : "")}
          onClick={() => {
            if (selectable && !busyApplying) {
              onToggle(item.id, !checked);
            }
          }}
        >
          <div className="flex flex-wrap items-center gap-1.5">
            <span className="truncate text-sm font-medium text-foreground">{machineName}</span>
            {isOpenCodex ? (
              <span className="rounded bg-muted px-1.5 py-0.5 text-[10px] font-medium text-muted-foreground">
                {item.isHome
                  ? t("fleetUpdates.dialog.badgeHome")
                  : t("fleetUpdates.dialog.badgeChild")}
              </span>
            ) : null}
          </div>
          <p className="mt-0.5 text-xs tabular-nums text-muted-foreground">{secondaryText}</p>
          {rowError ? (
            <p className="mt-1 text-xs text-error-foreground" role="alert">
              {rowError}
            </p>
          ) : null}
        </div>
      </div>

      <div className="self-center">
        <RowStatusIndicator
          progress={progress}
          disabled={busyApplying}
          onRetry={() => onRetryApply(item.id)}
        />
      </div>
    </div>
  );
}

export function UpdateEverythingDialog({
  open,
  onOpenChange,
  initialTab,
  initialCheck = null,
  onSnapshotChange,
  checkingMorePollMs = DEFAULT_CHECKING_MORE_POLL_MS,
}: UpdateEverythingDialogProps) {
  const client = useOptionalHostClient();
  const t = useWebT();

  const [check, setCheck] = useState<FleetUpdateCheckResult | null>(initialCheck);
  const [selectedIds, setSelectedIds] = useState<Set<string>>(() =>
    initialCheck ? mergeFleetUpdateCheckSelection(null, initialCheck, new Set(), {}) : new Set(),
  );
  const [rowProgress, setRowProgress] = useState<RowProgressMap>({});
  const [activeTab, setActiveTab] = useState<FleetUpdateTab>(() =>
    initialTab ?? resolveDefaultActiveTab(initialCheck, {}),
  );
  const [userPickedTab, setUserPickedTab] = useState<boolean>(initialTab !== undefined);
  const [loadingCheck, setLoadingCheck] = useState<boolean>(false);
  const [checkError, setCheckError] = useState<string | null>(null);
  const [unsupported, setUnsupported] = useState<boolean>(false);
  const [isApplying, setIsApplying] = useState<boolean>(false);
  const [applyError, setApplyError] = useState<string | null>(null);
  const [orderEnforced, setOrderEnforced] = useState<boolean>(false);
  const [syncState, setSyncState] = useState<OpenCodexSyncState>({ status: "idle" });

  const tabRefs = useRef<Array<HTMLButtonElement | null>>([]);
  const checkSeqRef = useRef<number>(0);
  const checkRef = useRef<FleetUpdateCheckResult | null>(check);
  const rowProgressRef = useRef<RowProgressMap>(rowProgress);
  const userPickedTabRef = useRef<boolean>(userPickedTab);
  const onSnapshotChangeRef = useRef(onSnapshotChange);

  checkRef.current = check;
  rowProgressRef.current = rowProgress;
  userPickedTabRef.current = userPickedTab;
  onSnapshotChangeRef.current = onSnapshotChange;

  const publishSnapshot = (nextCheck: FleetUpdateCheckResult, nextProgress: RowProgressMap) => {
    onSnapshotChangeRef.current?.(nextCheck, countFleetUpdateTabs(nextCheck, nextProgress));
  };

  const runCheck = async (opts?: { readonly force?: boolean; readonly silent?: boolean }) => {
    if (!client) return;
    const seq = ++checkSeqRef.current;
    if (!opts?.silent) {
      setLoadingCheck(true);
      setCheckError(null);
    }
    const answer = await client.fleetUpdateCheck(opts?.force ? { force: true } : undefined);
    if (seq !== checkSeqRef.current) return;
    setLoadingCheck(false);

    if (!answer.ok) {
      if (answer.unsupported) {
        setUnsupported(true);
        setCheckError(null);
      } else {
        setCheckError(answer.error?.message || t("fleetUpdates.dialog.checkError"));
      }
      return;
    }

    setUnsupported(false);
    setCheckError(null);
    const prevCheck = checkRef.current;
    const nextCheck = answer.value;
    setCheck(nextCheck);
    setSelectedIds((prevSelected) =>
      mergeFleetUpdateCheckSelection(prevCheck, nextCheck, prevSelected, rowProgressRef.current),
    );
    if (!userPickedTabRef.current) {
      setActiveTab(resolveDefaultActiveTab(nextCheck, rowProgressRef.current));
    }
    publishSnapshot(nextCheck, rowProgressRef.current);
  };

  // ratchet-allow react-effect-hooks -- Synchronize fleet_update_check with host when modal opens and poll while checkingMore is streaming
  useEffect(() => {
    if (!open || !client) return;
    let active = true;
    void (async () => {
      if (!active) return;
      await runCheck({ silent: checkRef.current !== null });
    })();
    return () => {
      active = false;
      checkSeqRef.current += 1;
    };
  }, [open, client]);

  // ratchet-allow react-effect-hooks -- Poll fleet_update_check while checkingMore is true so streaming host results appear live
  useEffect(() => {
    if (!open || !client || !check?.checkingMore) return;
    const timer = setTimeout(() => {
      void runCheck({ silent: true });
    }, checkingMorePollMs);
    return () => clearTimeout(timer);
  }, [open, client, check?.checkingMore, check?.checkedAt, checkingMorePollMs]);

  const tabCounts = countFleetUpdateTabs(check, rowProgress);
  const selectedCount = countSelectedActionable(check, selectedIds, rowProgress);
  const sortedAppAndServers = sortAppServerItemsForDisplay(check?.appAndServers ?? []);
  const sortedRuntimes = sortRuntimeItemsForDisplay(check?.runtimes ?? []);
  const showCheckingMore = loadingCheck || check?.checkingMore === true;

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

  const applyItemIds = async (idsToApply: ReadonlySet<string>) => {
    if (!client || !check || idsToApply.size === 0 || isApplying) return;
    const payload = orderSelectedTargetsForApply(check, idsToApply, rowProgress);
    if (payload.itemIds.length === 0) return;

    setIsApplying(true);
    setApplyError(null);
    setOrderEnforced(false);
    setRowProgress((prev) => {
      const next: Record<string, RowProgressState> = { ...prev };
      for (const id of payload.itemIds) {
        next[id] = { status: "updating" };
      }
      return next;
    });

    const answer = await client.fleetUpdateApply(payload);
    setIsApplying(false);

    if (!answer.ok) {
      const message = answer.error?.message || t("fleetUpdates.dialog.applyError");
      setApplyError(message);
      setRowProgress((prev) => {
        const next: Record<string, RowProgressState> = { ...prev };
        for (const id of payload.itemIds) {
          next[id] = { status: "failed", error: message };
        }
        return next;
      });
      return;
    }

    const resultById = new Map(answer.value.results.map((entry) => [entry.id, entry]));
    const nextProgress: Record<string, RowProgressState> = { ...rowProgressRef.current };
    const succeededIds = new Set<string>();

    for (const id of payload.itemIds) {
      const entry = resultById.get(id);
      if (!entry) {
        nextProgress[id] = { status: "failed", error: t("fleetUpdates.dialog.applyError") };
      } else if (entry.ok && entry.status === "succeeded") {
        succeededIds.add(id);
        nextProgress[id] = {
          status: "succeeded",
          ...(entry.updatedVersion !== undefined ? { version: entry.updatedVersion } : {}),
        };
      } else {
        nextProgress[id] = {
          status: "failed",
          error: entry.error ?? t("fleetUpdates.dialog.applyError"),
        };
      }
    }

    setRowProgress(nextProgress);
    setSelectedIds((prev) => {
      const next = new Set(prev);
      for (const id of succeededIds) {
        next.delete(id);
      }
      return next;
    });
    if (answer.value.openCodexOrderEnforced) {
      setOrderEnforced(true);
    }
    publishSnapshot(check, nextProgress);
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
    if (!client) return;
    setRowProgress((prev) => ({
      ...prev,
      [item.id]: { status: "updating", stage: t("fleetUpdates.dialog.preparingServer") },
    }));

    const answer = await client.sshHostPrepare({
      host: item.sshHost ?? item.hostId,
      hostId: item.hostId,
    });

    if (!answer.ok) {
      const message = answer.error?.message || t("fleetUpdates.dialog.applyError");
      setRowProgress((prev) => ({
        ...prev,
        [item.id]: { status: "failed", error: message },
      }));
      return;
    }

    const res = answer.value;
    const isSuccess =
      (res.status === "ready" || res.status === "prepared") &&
      res.serverHealthy &&
      res.error === null;

    const nextEntry: RowProgressState = isSuccess
      ? { status: "succeeded", stage: res.stage, version: res.version }
      : {
          status: "failed",
          stage: res.stage,
          error: res.error ?? t("fleetUpdates.dialog.applyError"),
        };

    const nextProgress: RowProgressMap = {
      ...rowProgressRef.current,
      [item.id]: nextEntry,
    };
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
    const { syncedHosts, failedHosts, modelsLoaded } = syncState.result;
    if (failedHosts.length > 0) {
      return (
        <p data-opencodex-sync-status="partial" role="status" className="mt-1 text-xs text-warning-foreground">
          {t("fleetUpdates.dialog.syncPartialFailure", {
            models: modelsLoaded,
            failed: failedHosts.length,
          })}
        </p>
      );
    }
    const hostCount = syncedHosts.length;
    const message =
      hostCount === 1
        ? t("fleetUpdates.dialog.syncSuccessOne", { models: modelsLoaded, hosts: hostCount })
        : t("fleetUpdates.dialog.syncSuccessOther", { models: modelsLoaded, hosts: hostCount });
    return (
      <p data-opencodex-sync-status="succeeded" role="status" className="mt-1 text-xs text-success-foreground">
        {message}
      </p>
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
                  aria-controls={`fleet-update-panel-${tab}`}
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
              {sortedAppAndServers.length === 0 ? (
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
                  {sortedAppAndServers.map((item) => (
                    <AppServerRow
                      key={item.id}
                      item={item}
                      checked={selectedIds.has(item.id)}
                      progress={rowProgress[item.id]}
                      busyApplying={isApplying}
                      onToggle={handleToggleItem}
                      onPrepare={(target) => void handlePrepareSshHost(target)}
                      onRetryApply={handleRetryRow}
                    />
                  ))}
                </div>
              )}
            </div>
          ) : (
            <div
              id="fleet-update-panel-runtimes"
              role="tabpanel"
              aria-labelledby="fleet-update-tab-runtimes"
              data-fleet-panel="runtimes"
              className="flex flex-col gap-3"
            >
              {sortedRuntimes.length === 0 ? (
                <div
                  data-fleet-empty="runtimes"
                  className="flex flex-col items-center gap-2 rounded-lg border border-border/70 bg-muted/20 px-4 py-6 text-center"
                >
                  <p className="text-xs text-muted-foreground">
                    {t("fleetUpdates.dialog.emptyRuntimes")}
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
                  {sortedRuntimes.map((item) => (
                    <RuntimeRow
                      key={item.id}
                      item={item}
                      checked={selectedIds.has(item.id)}
                      progress={rowProgress[item.id]}
                      busyApplying={isApplying}
                      onToggle={handleToggleItem}
                      onRetryApply={handleRetryRow}
                    />
                  ))}
                </div>
              )}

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

          {applyError ? (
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
              disabled={selectedCount === 0 || isApplying || unsupported}
              onClick={handleApplySelected}
            >
              {isApplying ? (
                <>
                  <Spinner size="xs" tone="current" />
                  <span>{t("fleetUpdates.dialog.updating")}</span>
                </>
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
