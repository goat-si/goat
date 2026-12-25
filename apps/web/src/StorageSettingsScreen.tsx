// GOAT 2 seam (Neon W8): Settings › Storage, adapted from GOAT 1 components/settings/StorageSettings.tsx,
// DiskUsageSettings.tsx, and DatabaseStorageNotice.tsx @ 916b5ccc1b2.
// Mounts P5-U2's DiskUsageSection (when host_status.disk is reported), WorktreeSettingsSection (single owner
// of Worktrees rules + updateStorageCleanupSettings), and WorktreeCleanupPreviewPanel inside id="storage-cleanup".
// Sections whose host endpoints are not wired yet render GOAT 1's verbatim titles with calm unavailable states
// and zero fake numbers or lying controls.
// The lazy English strings this screen names (src/i18n/groups, P14-4b): registered before any of its modules render.
import "./i18n/groups/settings.ts";
import { useState, type ReactNode } from "react";
import { useAtomValue } from "@effect/atom-react";
import { useGT, useLocale } from "gt-react";
import { useWebLocale, useWebT } from "./i18n/index.ts";
import type { HostDiskPressure, HostSettings, StorageCleanupReport, WorktreeCleanupRules } from "@goat2/contracts-rs";
import { FoldedSettingsSection } from "./components/settings/FoldedSettingsSection";
import { SettingsGroup } from "./components/settings/SettingsGroup";
import { SettingsPageContainer, SettingsRow, SettingsSection } from "./components/settings/settingsLayout";
import { SettingsSkeleton } from "./settings/SettingsPageShell.tsx";
import { storageRelativeTime } from "./components/settings/DiskUsageSettings.logic";
import { StatusPill } from "./settings/projects/styles.tsx";
import {
  AlertDialog,
  AlertDialogClose,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogPopup,
  AlertDialogTitle,
} from "./components/ui/alert-dialog";
import { useTranslatedSearchableSetting } from "./components/settings/useTranslatedSearchableSetting";
import { Button } from "./components/ui/button";
import { toastManager } from "./components/ui/toast";
import { useNowMinute } from "./hooks/useNowMinute";
import { formatBytes } from "./lib/formatBytes";
import { useOptionalHostClient } from "./host/HostProvider.tsx";
import { diskPressureAtom } from "./diskUsage";
import { V1DiskUsageSection } from "./DiskUsageSection";
import { GOAT2_ENVIRONMENT_ID, localMachineLabel } from "./environment";
import { useStorageMeasurement } from "./storageMeasurement";
import { StorageMeasurementRow } from "./StorageMeasurementRow";
import { useStorageCompaction } from "./settings/storage/storageCompaction.ts";
import { StorageCompactionRow } from "./settings/storage/StorageCompactionRow.tsx";
import { useHostSettingsFeed } from "./hostSettingsFeed.ts";
import { useHostStorageSettings } from "./storageSettingsHost";
import { FallbackToastProviders } from "./V1AppRootOverlay";
import { Goat2WorktreeCleanupPreviewPanel } from "./worktreeCleanup.tsx";
import { WorktreeAgentRulesPreview } from "./WorktreeAgentRulesPreview";
import { V1WorktreeSettingsSection } from "./WorktreeSettingsSection";
import { V1WorktreeTableSection } from "./WorktreeTableSection";

function CleanupResults({
  report,
  environmentLabel,
}: {
  readonly report: StorageCleanupReport;
  readonly environmentLabel: string;
}) {
  const gt = useGT();
  return (
    <>
      {report.entries.map((entry, index) => {
        const name =
          entry.kind === "worktree"
            ? ((entry.threadId === null
                ? entry.path
                : entry.path?.split(/[\\/]/).findLast(Boolean)) ?? gt("Worktrees"))
            : entry.kind === "logs"
              ? gt("Rotated logs")
              : gt("Browser artifacts");
        return (
          <SettingsRow
            key={`${entry.path ?? entry.kind}:${entry.threadId ?? index}`}
            title={<span className="wrap-anywhere select-text">{name}</span>}
            description={
              <span className="block space-y-2 wrap-anywhere select-text">
                <span className={`block ${entry.outcome === "failed" ? "text-destructive" : ""}`}>
                  {entry.planned ? gt("Will be cleaned up") : entry.reason}
                  {entry.outcome === "removed" && entry.snapshotRef
                    ? " · " + gt("Snapshot saved")
                    : ""}
                </span>
                <span className="grid grid-cols-[auto_minmax(0,1fr)] gap-x-3 gap-y-1 border-l border-border/60 pl-3">
                  <span>{gt("Machine")}</span>
                  <span className="text-foreground/80">{environmentLabel}</span>
                  {entry.projectPath && (
                    <>
                      <span>{gt("Project")}</span>
                      <code className="text-foreground/80">{entry.projectPath}</code>
                    </>
                  )}
                  {entry.path && (
                    <>
                      <span>{gt("Folder")}</span>
                      <code className="text-foreground/80">{entry.path}</code>
                    </>
                  )}
                  {entry.threadTitle && (
                    <>
                      <span>{gt("Thread")}</span>
                      <span>{entry.threadTitle}</span>
                    </>
                  )}
                </span>
              </span>
            }
            control={
              (entry.outcome === "removed" ||
                (entry.outcome === "kept" && entry.bytes !== null)) && (
                <span className="text-xs text-muted-foreground">
                  {[
                    entry.kind !== "worktree" && entry.files !== null
                      ? entry.files === 1
                        ? gt("1 file")
                        : gt("{count} files", { count: entry.files })
                      : null,
                    entry.bytes !== null ? formatBytes(entry.bytes) : null,
                  ]
                    .filter(Boolean)
                    .join(" · ")}
                </span>
              )
            }
          />
        );
      })}
      {report.omittedCount > 0 && (
        <p className="px-3 py-2.5 text-xs text-muted-foreground sm:px-4">
          {gt(
            "{omitted, plural, one {{environment}: {count} more result.} other {{environment}: {count} more results.}}",
            {
              omitted: report.omittedCount,
              environment: environmentLabel,
              count: report.omittedCount,
            },
          )}
        </p>
      )}
      {report.entries.length === 0 && report.omittedCount === 0 && (
        <p className="px-3 py-2.5 text-xs text-muted-foreground sm:px-4">
          {gt("{environment}: Nothing needed cleanup.", { environment: environmentLabel })}
        </p>
      )}
    </>
  );
}

/** Free space on the machine the page shows: host_status.disk here, the fleet feed's sample for another machine. */
function FreeSpace({ disk, remote }: { readonly disk: Pick<HostDiskPressure, "level" | "availableBytes" | "totalBytes"> | null; readonly remote: boolean }) {
  const gt = useGT();
  const summary =
    disk !== null && disk.totalBytes > 0
      ? {
          free: formatBytes(disk.availableBytes),
          total: formatBytes(disk.totalBytes),
          percent: Math.round((disk.availableBytes / disk.totalBytes) * 100),
        }
      : null;
  const level = disk?.level === "critical" ? "danger" : disk?.level === "elevated" ? "warn" : null;
  return (
    <SettingsRow
      title={gt("Free space")}
      data-disk-usage-remote={remote ? "" : undefined}
      data-disk-usage-free={remote ? undefined : ""}
      description={
        <span className="flex flex-wrap items-center gap-1.5">
          {summary
            ? gt("{free} free of {total} ({percent}%)", {
                free: summary.free,
                total: summary.total,
                percent: summary.percent,
              })
            : gt("Free space not reported")}
          {level !== null && (
            <StatusPill dot tone={level} label={level === "danger" ? gt("Almost full") : gt("Running low")} />
          )}
        </span>
      }
    />
  );
}

/** The rules a cleanup run applies: the machine's own override when it has one (off = none), else its storage rules.
 * Same order as `rules` in crates/goat2-host-worktree/src/worktree/cleanup_core.rs. */
function effectiveCleanupRules(settings: HostSettings): WorktreeCleanupRules | null {
  const override = settings.worktreeCleanup;
  if (override?.mode === "off") return null;
  return override?.mode === "custom" ? override.rules : settings.storageCleanup;
}

function activeRuleLabels(rules: WorktreeCleanupRules | null, t: ReturnType<typeof useWebT>): ReadonlyArray<string> {
  if (rules === null) return [];
  return [
    rules.worktreeAfterDays !== null && t("settings.storage.cleanupConfirm.rule.afterDays", { days: rules.worktreeAfterDays }),
    rules.worktreeSettledAfterDays !== null && t("settings.storage.cleanupConfirm.rule.settled", { days: rules.worktreeSettledAfterDays }),
    rules.worktreeKeepRecent !== null && t("settings.storage.cleanupConfirm.rule.keepRecent", { count: rules.worktreeKeepRecent }),
    rules.worktreeOnArchive && t("settings.storage.cleanupConfirm.rule.onArchive"),
    rules.worktreeOnMerge && t("settings.storage.cleanupConfirm.rule.merged"),
    rules.worktreeOnDelete && t("settings.storage.cleanupConfirm.rule.onDelete"),
    rules.worktreeUnchanged && t("settings.storage.cleanupConfirm.rule.unchanged"),
  ].filter((label) => label !== false);
}

/** What happens to local files. A keep rule this client does not know keeps any local file, as the host treats it. */
function localFilesLine(rules: WorktreeCleanupRules, t: ReturnType<typeof useWebT>): string {
  const { worktreeKeepWhen: keepWhen } = rules;
  if (keepWhen !== "uncommitted-changes" && keepWhen !== "tracked-changes") return t("settings.storage.cleanupConfirm.keepAny");
  if (rules.worktreeSnapshotChanges) return t("settings.storage.cleanupConfirm.snapshot");
  return keepWhen === "tracked-changes"
    ? t("settings.storage.cleanupConfirm.keepTracked")
    : t("settings.storage.cleanupConfirm.keepUncommitted");
}

function CleanupConfirmDialog({
  open,
  remoteLabel,
  rules,
  previewOn,
  disabled,
  onClose,
  onConfirm,
}: {
  readonly open: boolean;
  /** The other machine the run goes to; null for this one, which each language names in its own form. */
  readonly remoteLabel: string | null;
  readonly rules: WorktreeCleanupRules | null;
  readonly previewOn: boolean;
  readonly disabled: boolean;
  readonly onClose: () => void;
  readonly onConfirm: () => void;
}) {
  const t = useWebT();
  return (
    <AlertDialog open={open} onOpenChange={(next) => { if (!next) onClose(); }}>
      <AlertDialogPopup data-storage-cleanup-confirm="">
        <AlertDialogHeader>
          <AlertDialogTitle>
            {remoteLabel !== null
              ? t("settings.storage.cleanupConfirm.title", { environment: remoteLabel })
              : t("settings.storage.cleanupConfirm.titleLocal")}
          </AlertDialogTitle>
          {/* The rules belong to the description: read out with it, and inside its scroll limit. */}
          <AlertDialogDescription render={<div />} className="space-y-3">
            <p>{t("settings.storage.cleanupConfirm.description")}</p>
            <ul
              aria-label={t("settings.storage.cleanupConfirm.rulesLabel")}
              className="list-disc space-y-1 ps-5 text-foreground"
            >
              {activeRuleLabels(rules, t).map((label) => (
                <li key={label}>{label}</li>
              ))}
            </ul>
            {rules !== null ? <p>{localFilesLine(rules, t)}</p> : null}
            {previewOn ? <p>{t("settings.storage.cleanupConfirm.preview")}</p> : null}
          </AlertDialogDescription>
        </AlertDialogHeader>
        <AlertDialogFooter>
          <AlertDialogClose render={<Button variant="outline" />}>
            {t("settings.storage.cleanupConfirm.cancel")}
          </AlertDialogClose>
          <Button variant="destructive" disabled={disabled} onClick={onConfirm}>
            {t("settings.storage.cleanupConfirm.action")}
          </Button>
        </AlertDialogFooter>
      </AlertDialogPopup>
    </AlertDialog>
  );
}

export interface StorageSettingsScreenProps {
  /** Mounted for Disk usage when host_status.disk is reported (P5-U2's exported DiskUsageSection). */
  readonly diskUsageSection?: ReactNode;
  /** Mounted for the live Worktrees rules section (P5-U2's exported WorktreeSettingsSection), receiving the leading Worktree location row. */
  readonly renderWorktreeSection?: (leadingRow: ReactNode) => ReactNode;
  /** Mounted inside id="storage-cleanup" (P5-U2's exported WorktreeCleanupPreviewPanel). */
  readonly previewPanel?: ReactNode;
}

export function StorageSettingsScreen({
  diskUsageSection,
  renderWorktreeSection,
  previewPanel,
}: StorageSettingsScreenProps) {
  const gt = useGT();
  const t = useWebT();
  const webLocale = useWebLocale();
  const locale = useLocale();
  const setting = useTranslatedSearchableSetting();
  const nowMinute = useNowMinute();
  const nowMs = Date.parse(`${nowMinute}:00.000Z`);
  const diskPressure = useAtomValue(diskPressureAtom(GOAT2_ENVIRONMENT_ID));
  const hasLiveDiskUsage = diskPressure._tag === "Success" && diskPressure.value !== null;
  const hostClient = useOptionalHostClient();
  const measurement = useStorageMeasurement(hostClient);
  const compaction = useStorageCompaction(hostClient);

  const {
    status,
    unavailableReason,
    isRemoteScope,
    targetLabel,
    cleanupFeed,
    runUnavailable,
    runPending,
    runCleanup,
    remoteMachine,
    remoteRefusal,
    remoteDisk,
  } = useHostStorageSettings();
  const { liveSettings, scopeKey, scopeGeneration } = useHostSettingsFeed();
  const cleanupRules = liveSettings !== null ? effectiveCleanupRules(liveSettings) : null;
  const hasRules = activeRuleLabels(cleanupRules, t).length > 0;
  // The dialog, toasts and results name the one machine a run goes to (this one, or the remote machine shown here).
  const environmentLabel = isRemoteScope ? (remoteMachine?.name ?? targetLabel) : localMachineLabel(undefined, webLocale);
  // The scope the open confirmation was asked for. Another machine, another host or a lost connection closes it for good.
  const [confirmForEnv, setConfirmForEnv] = useState<string | null>(null);
  const confirmScope = `${scopeKey}#${scopeGeneration}`;
  if (confirmForEnv !== null && (confirmForEnv !== confirmScope || status !== "live")) setConfirmForEnv(null);

  if (status === "loading") {
    return (
      <FallbackToastProviders>
        <SettingsPageContainer>
          <SettingsSkeleton
            label={t("settings.storage.loading")}
            rows={4}
            dataAttr={{ "data-storage-loading": "" }}
          />
        </SettingsPageContainer>
      </FallbackToastProviders>
    );
  }

  if (status === "unavailable") {
    return (
      <FallbackToastProviders>
        <SettingsPageContainer>
          <p
            role="status"
            data-storage-unavailable=""
            className="px-3 text-sm text-muted-foreground sm:px-4"
          >
            {unavailableReason ?? t("settings.storage.unavailable")}
          </p>
        </SettingsPageContainer>
      </FallbackToastProviders>
    );
  }

  const report = cleanupFeed.ready ? cleanupFeed.report : null;
  const countsSummary = report
    ? report.counts.failed > 0
      ? gt("{removed} removed, {kept} kept, {failed} failed", report.counts)
      : gt("{removed} removed, {kept} kept", {
          removed: report.counts.removed,
          kept: report.counts.kept,
        })
    : "";

  const deleteNowDescription = !cleanupFeed.ready
    ? isRemoteScope
      ? (remoteRefusal ?? t("settings.storage.loading"))
      : t("settings.storage.cleanupRunnerUnavailable")
    : !hasRules
      ? liveSettings?.worktreeCleanup?.mode === "off"
        ? t("settings.storage.cleanupTurnedOff")
        : gt("Turn on a cleanup rule to use this.")
      : report !== null
        ? [
            gt("Last run {time}. {size} recovered.", {
              time: storageRelativeTime(report.finishedAt, locale, nowMs),
              size: formatBytes(report.bytesFreed),
            }),
            report.counts.failed > 0
              ? gt("Could not remove: {count}.", { count: report.counts.failed })
              : null,
          ]
            .filter(Boolean)
            .join(" ")
        : gt("Cleanup hasn't run yet.");

  const cleanupDisabled = !cleanupFeed.ready || !hasRules || runPending || runUnavailable;
  const handleDeleteNow = async () => {
    const outcome = await runCleanup();
    if (outcome.ok) {
      const firstFailure = outcome.report?.entries.find((entry) => entry.outcome === "failed");
      if (firstFailure) {
        toastManager.add({
          type: "error",
          title: gt("Cleanup failed on {environment}", { environment: environmentLabel }),
          description: firstFailure.reason,
        });
      }
      return;
    }
    if (!outcome.notAvailable && !outcome.ignored) {
      toastManager.add({
        type: "error",
        title: gt("Could not run cleanup on {environment}", {
          environment: environmentLabel,
        }),
        description: outcome.error,
      });
    }
  };

  const worktreeLocationRow = (
    <SettingsRow
      {...setting("storage-worktrees-location")}
      description={gt(
        "Folder where new worktrees are created, on any drive, such as D:\\worktrees or ~/worktrees. Existing worktrees stay where they are. Leave empty to use the GOAT home folder.",
      )}
      status={t("settings.storage.worktreeLocationUnavailable")}
      data-worktrees-directory-unavailable=""
    />
  );

  return (
    <FallbackToastProviders>
      <SettingsPageContainer>
        {/* GOAT 1 DiskUsageSettings.tsx:55 — Disk usage (live P5-U2 DiskUsageSection when host_status.disk is reported; calm unavailable state otherwise) */}
        {isRemoteScope ? (
          <SettingsSection id="storage-disk-usage" title={gt("Disk usage")}>
            <FreeSpace disk={remoteDisk} remote />
          </SettingsSection>
        ) : measurement.capable === true ? (
          // A host with storage measurement: free space (when host_status.disk reports it) and GOAT's folders.
          <SettingsSection id="storage-disk-usage" title={gt("Disk usage")}>
            {diskPressure._tag === "Success" && diskPressure.value !== null ? (
              <FreeSpace disk={diskPressure.value} remote={false} />
            ) : (
              <SettingsRow
                title={gt("Free space")}
                description={t("settings.storage.freeSpaceUnavailable")}
                data-disk-usage-unavailable=""
              />
            )}
            <StorageMeasurementRow control={measurement} />
            {compaction.capable === true ? <StorageCompactionRow control={compaction} onCompacted={measurement.measure} /> : null}
          </SettingsSection>
        ) : hasLiveDiskUsage ? (
          diskUsageSection !== undefined ? diskUsageSection : <V1DiskUsageSection />
        ) : (
          <SettingsSection id="storage-disk-usage" title={gt("Disk usage")}>
            <SettingsRow
              title={gt("Free space")}
              description={t("settings.storage.freeSpaceUnavailable")}
              data-disk-usage-unavailable=""
            />
            <SettingsRow
              title={gt("GOAT folders")}
              description={t("settings.storage.foldersUnavailable")}
              data-disk-usage-folders-unavailable=""
            />
          </SettingsSection>
        )}

        {/* GOAT 1 StorageSettings.tsx:565-750 — Worktrees (Worktree location as Row 1 inside P5-U2's WorktreeSettingsSection, followed by the live worktree inventory table when the host serves it). */}
        {renderWorktreeSection !== undefined ? (
          renderWorktreeSection(worktreeLocationRow)
        ) : (
          <>
            <V1WorktreeSettingsSection leadingRow={worktreeLocationRow} />
            {!isRemoteScope ? <V1WorktreeTableSection /> : null}
          </>
        )}
        {/* P5-10: the pinned rules a host of this build adds to agents in managed worktrees; a remote machine runs its own build. */}
        <WorktreeAgentRulesPreview remote={isRemoteScope} />

        {/* GOAT 1 StorageSettings.tsx:764-798 — Artifacts and logs */}
        <SettingsSection id="storage-artifacts" title={gt("Artifacts and logs")}>
          <SettingsRow
            title={gt("Delete old browser artifacts")}
            description={gt(
              "Delete saved browser captures after this many days. Older capture links will no longer open.",
            )}
            status={t("settings.storage.artifactsUnavailable")}
            data-artifacts-unavailable=""
          />
          <SettingsRow
            title={gt("Delete old rotated logs")}
            description={gt(
              "Delete inactive rotated log files after this many days. Current logs are kept.",
            )}
            status={t("settings.storage.logsUnavailable")}
            data-logs-unavailable=""
          />
        </SettingsSection>

        {/* GOAT 1 StorageSettings.tsx:424,799 — Cleanup */}
        {
          <SettingsSection id="storage-cleanup" title={gt("Cleanup")} variant="plain">
            {/* The cleanup preview (confirm before removal) is answered on the machine that holds the worktrees. */}
            {isRemoteScope ? null : previewPanel !== undefined ? previewPanel : <Goat2WorktreeCleanupPreviewPanel />}
            <SettingsGroup>
              <SettingsRow
                {...setting("storage-delete-now")}
                status={
                  runUnavailable
                    ? t("settings.storage.manualCleanupUnavailable")
                    : undefined
                }
                description={
                  <span
                    data-cleanup-unavailable={!cleanupFeed.ready ? "" : undefined}
                    data-cleanup-remote={isRemoteScope ? "" : undefined}
                  >
                    {deleteNowDescription}
                    {isRemoteScope && report?.entries.some((entry) => entry.planned) ? (
                      <span className="block" data-cleanup-remote-preview="">
                        {t("settings.storage.remotePreviewPending", { environment: environmentLabel })}
                      </span>
                    ) : null}
                  </span>
                }
                control={
                  <Button
                    variant="outline"
                    size="sm"
                    disabled={cleanupDisabled}
                    onClick={() => setConfirmForEnv(confirmScope)}
                  >
                    {runPending ? gt("Deleting…") : gt("Delete now")}
                  </Button>
                }
              />
            </SettingsGroup>
            <CleanupConfirmDialog
              open={confirmForEnv === confirmScope}
              remoteLabel={isRemoteScope ? environmentLabel : null}
              rules={cleanupRules}
              previewOn={liveSettings?.storageCleanup.worktreeCleanupPreview === true}
              disabled={cleanupDisabled}
              onClose={() => setConfirmForEnv(null)}
              onConfirm={() => {
                setConfirmForEnv(null);
                void handleDeleteNow();
              }}
            />
            {report !== null && (
              <FoldedSettingsSection
                id="storage-cleanup-last-run"
                title={gt("Last run")}
                headerPlacement="inside"
                summary={countsSummary}
              >
                <CleanupResults report={report} environmentLabel={environmentLabel} />
              </FoldedSettingsSection>
            )}
          </SettingsSection>
        }

        {/* GOAT 1 DatabaseStorageNotice.tsx:37-44 & StorageSettings.tsx:800-807 — Database */}
        <SettingsSection id="storage-database" title={gt("Database")}>
          <SettingsRow
            title={gt("Reclaim freed database space")}
            description={t("settings.storage.databaseUnavailable")}
            data-database-storage-unavailable=""
          />
        </SettingsSection>
      </SettingsPageContainer>
    </FallbackToastProviders>
  );
}
