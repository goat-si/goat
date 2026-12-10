import { localizeHostError } from "../../../../i18n/hostErrors";
// Row components for the Fleet Update modal (`App & servers` and `Runtimes` tabs).
import { Children, useId, useState, type ReactNode } from "react";
import type {
  FleetAppOrServerUpdateItem,
  FleetAutoUpdateState,
  FleetRuntimeUpdateItem,
} from "../../../../host/fleetUpdateRpc.ts";
import { useWebT } from "../../../../i18n/index.ts";
import {
  ChevronRightIcon,
  CircleAlertIcon,
  CircleCheckIcon,
  ServerIcon,
} from "../../../components/solar";
import { Button } from "../../../components/ui/button";
import { Checkbox } from "../../../components/ui/checkbox";
import { Spinner } from "../../../components/ui/spinner";
import { cn } from "../../../lib/utils";
import { AutoUpdateLine } from "./AutoUpdateParts.tsx";
import { WaitingStatus } from "./ForceUpdateNow.tsx";
import {
  describeFleetRowNote,
  formatMachineDisplayName,
  isLocalMachinePlaceholder,
  formatVersionDelta,
  isNeedsPrepareItem,
  isThisMachineItem,
  isSelectableAppServerItem,
  isSelectableRuntimeItem,
  selectAllState,
  type RuntimeMachineGroup,
  type RowProgressState,
} from "./updateEverything.logic.ts";

function RowNote({
  error,
  applyFailed,
  runtimeLabel,
  quiet = false,
}: {
  readonly error: string | null | undefined;
  readonly applyFailed: boolean;
  readonly runtimeLabel?: string;
  /** Say it in muted text, as a fact about the runtime rather than a failure. */
  readonly quiet?: boolean;
}) {
  const t = useWebT();
  const note = describeFleetRowNote(error);
  if (!note) return null;
  if (note.kind !== "error") {
    const text =
      note.kind === "no_feed"
        ? t("fleetUpdates.dialog.latestVersionNoFeed", { runtime: runtimeLabel ?? "" })
        : note.kind === "feed_unreachable"
          ? t("fleetUpdates.dialog.latestVersionFeedUnreachable")
          : note.kind === "platform_unknown"
            ? t("fleetUpdates.dialog.latestVersionPlatformUnknown")
            : note.kind === "update_on_machine"
              ? t("fleetUpdates.dialog.updateOnMachineRow")
              : t("fleetUpdates.dialog.latestVersionUnknown");
    return <p className="mt-1 text-xs text-muted-foreground">{text}</p>;
  }
  if (quiet && note.message !== null) {
    return <p className="mt-0.5 text-xs text-muted-foreground">{localizeHostError(note.message)}</p>;
  }
  const httpStatus = !applyFailed && note.message?.match(/\bHTTP(?:\/\d(?:\.\d)?)?\s+[45]\d\d\b/i)?.[0];
  if (httpStatus) {
    return <div role="alert" className="mt-1 space-y-1 text-xs">
      <p className="text-error-foreground">{t("fleetUpdates.dialog.checkError")} · {httpStatus}</p>
      <details className="text-muted-foreground">
        <summary className="cursor-pointer">{t("onboardingDiag.technicalDetails")}</summary>
        <p className="mt-1 break-words">{note.message}</p>
      </details>
    </div>;
  }
  return (
    <p className="mt-1 text-xs text-error-foreground" role="alert">
      {note.message ? localizeHostError(note.message) : t(applyFailed ? "fleetUpdates.dialog.applyError" : "fleetUpdates.dialog.checkError")}
    </p>
  );
}

export function RowStatusIndicator({
  progress,
  onRetry,
  onCheckStatus,
  disabled,
}: {
  readonly progress: RowProgressState | undefined;
  readonly onRetry: () => void;
  readonly onCheckStatus: () => void;
  readonly disabled: boolean;
}) {
  const t = useWebT();
  if (!progress || progress.status === "idle") return null;

  if (progress.status === "waiting") return <WaitingStatus progress={progress} />;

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

  if (progress.status === "skipped") {
    return (
      <span
        data-row-status="skipped"
        className="inline-flex shrink-0 items-center gap-1 text-xs font-medium text-muted-foreground"
      >
        <span>{t("fleetUpdates.dialog.statusSkipped")}</span>
      </span>
    );
  }

  if (progress.status === "unknown_outcome") {
    return (
      <div data-row-status="unknown_outcome" className="flex shrink-0 items-center gap-2">
        <span className="inline-flex items-center gap-1 text-xs font-medium text-warning-foreground">
          <CircleAlertIcon className="size-3.5" aria-hidden />
          <span>{t("fleetUpdates.dialog.statusUnknownOutcome")}</span>
        </span>
        <Button
          type="button"
          size="xs"
          variant="outline"
          disabled={disabled}
          onClick={onCheckStatus}
          data-row-check-status=""
        >
          {t("fleetUpdates.dialog.checkStatus")}
        </Button>
      </div>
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

export function AppServerRow({
  item,
  checked,
  progress,
  busyApplying,
  blockedByHub = false,
  onToggle,
  onPrepare,
  onRetryApply,
  onCheckStatus,
}: {
  readonly item: FleetAppOrServerUpdateItem;
  readonly checked: boolean;
  readonly progress: RowProgressState | undefined;
  readonly busyApplying: boolean;
  readonly blockedByHub?: boolean;
  readonly onToggle: (id: string, nextChecked: boolean) => void;
  readonly onPrepare: (item: FleetAppOrServerUpdateItem) => void;
  readonly onRetryApply: (id: string) => void;
  readonly onCheckStatus: () => void;
}) {
  const t = useWebT();
  const machineName = formatMachineDisplayName(item.hostName, item.hostSubtitle);
  const versionDelta = formatVersionDelta(item.currentVersion, item.targetVersion);
  const needsPrepare = isNeedsPrepareItem(item);
  const selectable = isSelectableAppServerItem(item, progress, { hubNeedsUpdate: blockedByHub });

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
              disabled={isPreparing || busyApplying}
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
  const local = isThisMachineItem(item) && !item.hostSubtitle &&
    isLocalMachinePlaceholder(item.hostName, t("fleetUpdates.dialog.thisMachine"));
  const secondaryText = local ? versionDelta : versionDelta ? `${kindLabel} · ${versionDelta}` : kindLabel;
  const rowError = progress?.status === "failed" ? progress.error : item.error;
  const checkboxId = `fleet-update-checkbox-${item.id}`;

  return (
    <div
      data-fleet-row={item.id}
      data-fleet-row-kind={item.kind}
      className="flex items-start justify-between gap-3 px-3 py-2.5 transition-colors hover:bg-muted/25"
    >
      <div className="flex min-w-0 flex-1 items-start gap-2.5">
        <Checkbox
          id={checkboxId}
          className="mt-0.5"
          checked={checked && selectable}
          disabled={!selectable || busyApplying}
          aria-label={t("fleetUpdates.dialog.selectItemAria", { name: local ? kindLabel : machineName })}
          onCheckedChange={(next) => onToggle(item.id, Boolean(next))}
        />
        <div className="min-w-0 flex-1">
          <label
            htmlFor={checkboxId}
            className={cn("block", selectable && !busyApplying ? "cursor-pointer" : "cursor-default")}
          >
            <div className="flex flex-wrap items-center gap-1.5">
              <span className="truncate text-sm font-medium text-foreground">{local ? kindLabel : machineName}</span>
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
          </label>
          {blockedByHub && item.status === "update_available" && !rowError ? (
            <p data-hub-first-blocked="" className="mt-1 text-xs text-warning-foreground">
              {t("fleetUpdates.dialog.hubFirstChildBlocked")}
            </p>
          ) : null}
          <RowNote error={rowError} applyFailed={progress?.status === "failed"} />
        </div>
      </div>

      <div className="self-center">
        <RowStatusIndicator
          progress={progress}
          disabled={busyApplying || blockedByHub}
          onRetry={() => onRetryApply(item.id)}
          onCheckStatus={onCheckStatus}
        />
      </div>
    </div>
  );
}

export function RuntimeRow({
  item,
  checked,
  progress,
  busyApplying,
  onToggle,
  onRetryApply,
  onCheckStatus,
}: {
  readonly item: FleetRuntimeUpdateItem;
  readonly checked: boolean;
  readonly progress: RowProgressState | undefined;
  readonly busyApplying: boolean;
  readonly onToggle: (id: string, nextChecked: boolean) => void;
  readonly onRetryApply: (id: string) => void;
  readonly onCheckStatus: () => void;
}) {
  const t = useWebT();
  const machineName = formatMachineDisplayName(item.hostName, item.hostSubtitle);
  const versionDelta = formatVersionDelta(item.currentVersion, item.targetVersion);
  const selectable = isSelectableRuntimeItem(item, progress);
  const rowError = progress?.status === "failed" ? progress.error : item.error;
  const checkboxId = `fleet-update-checkbox-${item.id}`;

  return (
    <div
      data-fleet-row={item.id}
      data-fleet-runtime={item.runtime}
      className="flex items-start justify-between gap-3 py-2 pr-3 pl-9 transition-colors hover:bg-muted/25"
    >
      <div className="flex min-w-0 flex-1 items-start gap-2.5">
        <Checkbox
          id={checkboxId}
          className="mt-0.5"
          checked={checked && selectable}
          disabled={!selectable || busyApplying}
          aria-label={t("fleetUpdates.dialog.selectItemAria", {
            name: `${machineName} ${item.runtimeLabel}`,
          })}
          onCheckedChange={(next) => onToggle(item.id, Boolean(next))}
        />
        <div className="min-w-0 flex-1">
          <label
            htmlFor={checkboxId}
            className={cn(
              "flex min-w-0 items-baseline justify-between gap-3",
              selectable && !busyApplying ? "cursor-pointer" : "cursor-default",
            )}
          >
            <span className="truncate text-sm text-foreground">{item.runtimeLabel}</span>
            {versionDelta ? (
              <span className="shrink-0 text-xs tabular-nums text-muted-foreground">{versionDelta}</span>
            ) : null}
          </label>
          <RowNote error={rowError} applyFailed={progress?.status === "failed"} runtimeLabel={item.runtimeLabel} />
          {item.migrateFrom ? (
            <p data-fleet-migrate={item.id} className="mt-1 text-xs text-muted-foreground">
              {t("fleetUpdates.dialog.migrateNote", { from: item.migrateFrom })}
            </p>
          ) : null}
        </div>
      </div>

      <div className="self-center">
        <RowStatusIndicator
          progress={progress}
          disabled={busyApplying}
          onRetry={() => onRetryApply(item.id)}
          onCheckStatus={onCheckStatus}
        />
      </div>
    </div>
  );
}

/** The open/closed arrow of a disclosure button. */
function DisclosureChevron({ expanded }: { readonly expanded: boolean }) {
  return (
    <ChevronRightIcon
      aria-hidden
      className={cn("size-3.5 shrink-0 text-muted-foreground transition-transform", expanded && "rotate-90")}
    />
  );
}

const DISCLOSURE_BUTTON =
  "flex min-w-0 flex-1 items-center gap-1.5 rounded-sm text-left focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-ring";

/**
 * One machine on the Runtimes tab. Closed it is one line: its checkbox (every update on it), its
 * name and how many updates it has. Opening it shows its server and automatic-update lines and
 * one row per runtime.
 */
export function RuntimeMachineSection({
  group,
  selectableIds,
  selectedIds,
  checkFailed,
  expanded,
  busyApplying,
  retrying,
  onToggleExpanded,
  onToggleMany,
  onRetryMachine,
  waitingIds = [],
  onForce,
  children,
}: {
  readonly group: RuntimeMachineGroup;
  readonly selectableIds: ReadonlyArray<string>;
  readonly selectedIds: ReadonlySet<string>;
  readonly checkFailed: boolean;
  readonly expanded: boolean;
  readonly busyApplying: boolean;
  readonly retrying: boolean;
  readonly onToggleExpanded: (host: string) => void;
  readonly onToggleMany: (ids: ReadonlyArray<string>, nextChecked: boolean) => void;
  readonly onRetryMachine: (host: string) => void;
  /** Rows of this machine that waited for its threads (#4750); with onForce, the header offers Force update now. */
  readonly waitingIds?: ReadonlyArray<string>;
  readonly onForce?: (ids: ReadonlyArray<string>) => void;
  readonly children: ReactNode;
}) {
  const t = useWebT();
  const bodyId = useId();
  const state = selectAllState(selectableIds, selectedIds);
  const hasRows = Children.count(children) > 0;
  // A failed automatic update stays in sight on the closed line; any other result is inside.
  const autoFailed = group.autoUpdate?.outcome === "failed";
  const innerAutoUpdate = autoFailed ? null : group.autoUpdate;
  const hasBody = hasRows || group.serverUpdate !== null || innerAutoUpdate !== null;
  const unreachable = group.offline || (group.status !== null && group.items.length === 0);
  // Any check failure on the machine, even beside rows that did answer, can be retried here.
  const retryable = group.offline || group.status !== null;
  const count = selectableIds.length;
  const localLabel = t("fleetUpdates.dialog.thisMachine");
  const placeholder = group.isThisMachine && isLocalMachinePlaceholder(group.name, localLabel);
  const name = placeholder ? localLabel : group.name;
  const title = (
    <>
      <span className="truncate text-sm font-medium text-foreground">{name}</span>
      {group.isThisMachine && !placeholder ? (
        <span className="shrink-0 text-xs text-muted-foreground">{t("fleetUpdates.dialog.thisMachine")}</span>
      ) : null}
      {group.openCodexRole ? (
        <span className="shrink-0 rounded bg-muted px-1.5 py-0.5 text-[10px] font-medium text-muted-foreground">
          {group.openCodexRole === "home"
            ? t("fleetUpdates.dialog.badgeHome")
            : t("fleetUpdates.dialog.badgeChild")}
        </span>
      ) : null}
      {count > 0 ? (
        <span data-fleet-machine-count="" className="ml-auto shrink-0 pl-2 text-xs tabular-nums text-muted-foreground">
          {t(count === 1 ? "fleetUpdates.dialog.updatesOne" : "fleetUpdates.dialog.updatesOther", { count })}
        </span>
      ) : checkFailed ? (
        <span className="ml-auto shrink-0 pl-2 text-xs text-muted-foreground">{t("fleetUpdates.dialog.checkError")}</span>
      ) : null}
    </>
  );
  return (
    <section
      data-fleet-machine={group.key}
      aria-label={name}
      className="overflow-hidden rounded-lg border border-border/75 bg-background"
    >
      <div data-fleet-machine-header="" className="bg-muted/30 px-3 py-2">
        <div className="flex items-center gap-2.5">
          <Checkbox
            checked={state === "checked"}
            indeterminate={state === "mixed"}
            disabled={selectableIds.length === 0 || busyApplying}
            aria-label={t("fleetUpdates.dialog.selectMachineAria", { name })}
            onCheckedChange={() => onToggleMany(selectableIds, state !== "checked")}
          />
          {hasBody ? (
            <button
              type="button"
              aria-expanded={expanded}
              aria-controls={bodyId}
              data-fleet-machine-toggle={group.key}
              onClick={() => onToggleExpanded(group.key)}
              className={DISCLOSURE_BUTTON}
            >
              <DisclosureChevron expanded={expanded} />
              {title}
            </button>
          ) : (
            <div className="flex min-w-0 flex-1 items-center gap-1.5">{title}</div>
          )}
          {retryable ? (
            <Button
              type="button"
              size="xs"
              variant="outline"
              disabled={retrying}
              onClick={() => onRetryMachine(group.key)}
              data-fleet-machine-retry={group.key}
            >
              {t("fleetUpdates.dialog.retry")}
            </Button>
          ) : null}
          {onForce && waitingIds.length > 0 ? (
            <Button
              type="button"
              size="xs"
              variant="outline"
              disabled={busyApplying}
              onClick={() => onForce(waitingIds)}
              data-fleet-machine-force={group.key}
            >
              {t("fleetUpdates.dialog.forceNow")}
            </Button>
          ) : null}
        </div>
        {group.status !== null || group.offline ? (
          <p
            role={unreachable ? "alert" : undefined}
            className={cn("mt-0.5 pl-6.5 text-xs", unreachable ? "text-warning-foreground" : "text-muted-foreground")}
          >
            {group.status ?? t("fleetUpdates.dialog.machineNoAnswer")}
          </p>
        ) : null}
        {autoFailed && group.autoUpdate ? (
          <div className="pl-6.5">
            <AutoUpdateLine state={group.autoUpdate} />
          </div>
        ) : null}
      </div>
      {hasBody ? (
        <div id={bodyId} hidden={!expanded} data-fleet-machine-body="" className="border-t border-border/65">
          {group.serverUpdate || innerAutoUpdate ? (
            <div className="py-2 pr-3 pl-9">
              {group.serverUpdate ? (
                <p className="text-xs tabular-nums text-muted-foreground">
                  {t("fleetUpdates.dialog.serverOutdated", {
                    current: group.serverUpdate.currentVersion ?? "?",
                    target: group.serverUpdate.targetVersion,
                  })}
                </p>
              ) : null}
              {innerAutoUpdate ? <AutoUpdateLine state={innerAutoUpdate} /> : null}
            </div>
          ) : null}
          {hasRows ? (
            <div
              className={cn(
                "divide-y divide-border/65",
                (group.serverUpdate || innerAutoUpdate) && "border-t border-border/65",
              )}
            >
              {children}
            </div>
          ) : null}
        </div>
      ) : null}
    </section>
  );
}

/** One line that names a set of machines when opened. */
function MachineSummaryLine({
  marker,
  icon,
  label,
  children,
}: {
  readonly marker: "up-to-date" | "out-of-reach";
  readonly icon: ReactNode;
  readonly label: string;
  readonly children: ReactNode;
}) {
  const listId = useId();
  const [expanded, setExpanded] = useState(false);
  return (
    <div
      {...(marker === "up-to-date" ? { "data-fleet-up-to-date": "" } : { "data-fleet-not-checked": "" })}
      className="px-3 text-xs text-muted-foreground"
    >
      <button
        type="button"
        aria-expanded={expanded}
        aria-controls={listId}
        onClick={() => setExpanded((open) => !open)}
        className={DISCLOSURE_BUTTON}
      >
        <DisclosureChevron expanded={expanded} />
        {icon}
        <span>{label}</span>
      </button>
      <ul id={listId} hidden={!expanded} className="mt-1.5 flex flex-col gap-1.5 pl-6.5">
        {children}
      </ul>
    </div>
  );
}

function MachineName({ name, isThisMachine }: { readonly name: string; readonly isThisMachine: boolean }) {
  const t = useWebT();
  const localLabel = t("fleetUpdates.dialog.thisMachine");
  const placeholder = isThisMachine && isLocalMachinePlaceholder(name, localLabel);
  return (
    <>
      <span className="text-foreground">{placeholder ? localLabel : name}</span>
      {isThisMachine && !placeholder ? <span> · {localLabel}</span> : null}
    </>
  );
}

/** Machines with nothing to update: one line with their count, which opens to name them. */
export function UpToDateMachines({
  machines,
}: {
  readonly machines: ReadonlyArray<{
    readonly key: string;
    readonly name: string;
    readonly isThisMachine?: boolean;
    readonly autoUpdate?: FleetAutoUpdateState | null;
  }>;
}) {
  const t = useWebT();
  if (machines.length === 0) return null;
  const count = machines.length;
  return (
    <MachineSummaryLine
      marker="up-to-date"
      icon={<CircleCheckIcon aria-hidden className="size-3.5 shrink-0 text-success-foreground" />}
      label={t(count === 1 ? "fleetUpdates.dialog.upToDateMachinesOne" : "fleetUpdates.dialog.upToDateMachinesOther", { count })}
    >
      {machines.map((machine) => (
        <li key={machine.key} data-fleet-up-to-date-machine={machine.key}>
          <MachineName name={machine.name} isThisMachine={machine.isThisMachine === true} />
          {machine.autoUpdate ? <AutoUpdateLine state={machine.autoUpdate} /> : null}
        </li>
      ))}
    </MachineSummaryLine>
  );
}

/** Banner explaining why remote Child server updates wait until the Hub finishes updating. */
export function HubFirstGuardBanner() {
  const t = useWebT();
  return (
    <div
      role="status"
      data-fleet-hub-first-guard=""
      className="flex items-center gap-2 rounded-lg border border-warning/40 bg-warning-surface px-3 py-2 text-xs text-warning-foreground"
    >
      <CircleAlertIcon className="size-3.5 shrink-0" aria-hidden />
      <span>{t("fleetUpdates.dialog.hubFirstGuard")}</span>
    </div>
  );
}

/** Tab-scoped select-all bar for either App & servers or Runtimes. */
export function TabSelectAllBar({
  state,
  ariaLabel,
  summary,
  disabled,
  onToggle,
}: {
  readonly state: "checked" | "unchecked" | "mixed";
  readonly ariaLabel: string;
  readonly summary: string;
  readonly disabled: boolean;
  readonly onToggle: () => void;
}) {
  return (
    <label
      data-fleet-select-all=""
      className={cn(
        "flex items-center gap-2.5 px-3 text-xs text-muted-foreground",
        disabled ? "cursor-default" : "cursor-pointer",
      )}
    >
      <Checkbox
        checked={state === "checked"}
        indeterminate={state === "mixed"}
        disabled={disabled}
        aria-label={ariaLabel}
        onCheckedChange={onToggle}
      />
      <span className="tabular-nums">{summary}</span>
    </label>
  );
}

/**
 * Machines with nothing to update here but a runtime this dialog cannot check or update (no
 * version feed, or managed elsewhere): one line, which opens to name each runtime and why.
 */
export function OutOfReachMachines({
  machines,
}: {
  readonly machines: ReadonlyArray<{
    readonly key: string;
    readonly name: string;
    readonly isThisMachine?: boolean;
    readonly rows: ReadonlyArray<FleetRuntimeUpdateItem>;
  }>;
}) {
  const t = useWebT();
  if (machines.length === 0) return null;
  const count = machines.length;
  return (
    <MachineSummaryLine
      marker="out-of-reach"
      icon={<CircleAlertIcon aria-hidden className="size-3.5 shrink-0" />}
      label={t(count === 1 ? "fleetUpdates.dialog.outOfReachMachinesOne" : "fleetUpdates.dialog.outOfReachMachinesOther", { count })}
    >
      {machines.map((machine) => (
        <li key={machine.key} data-fleet-not-checked-machine={machine.key}>
          <MachineName name={machine.name} isThisMachine={machine.isThisMachine === true} />
          {machine.rows.map((item) => {
            const versions = formatVersionDelta(item.currentVersion, item.targetVersion);
            return (
              <div key={item.id} data-fleet-not-checked-row={item.id} className="mt-0.5 pl-3">
                <p>
                  <span className="text-foreground">{item.runtimeLabel}</span>
                  {versions ? <span className="tabular-nums"> · {versions}</span> : null}
                </p>
                <RowNote error={item.error} applyFailed={false} runtimeLabel={item.runtimeLabel} quiet />
              </div>
            );
          })}
        </li>
      ))}
    </MachineSummaryLine>
  );
}
