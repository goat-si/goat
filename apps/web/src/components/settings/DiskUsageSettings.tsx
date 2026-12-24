import { useGT, useLocale, useMessages } from "gt-react";
import { RegistryContext, useAtomValue } from "@effect/atom-react";
import {
  isAtomCommandInterrupted,
  squashAtomCommandFailure,
} from "~/lib/atomCommands.ts";
import type { EnvironmentId, StorageCleanResult, StorageItem } from "@goat2/contracts";
import { useContext, useState } from "react";

import { formatBytes } from "../../lib/formatBytes";
import { serverEnvironment } from "../../state/server";
import { useAtomCommand } from "../../state/use-atom-command";

import { Badge } from "../ui/badge";
import { Button } from "../ui/button";
import { Checkbox } from "../ui/checkbox";
import {
  Dialog,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogPanel,
  DialogPopup,
  DialogTitle,
} from "../ui/dialog";
import {
  cleanupBatches,
  confirmationFiles,
  diskSummary,
  initialSelection,
  largestWorktrees,
  mergeCleanResults,
  selectionSummary,
  STORAGE_KIND_LABELS,
  STORAGE_STATE_LABELS,
  storageTotals,
  storageRelativeTime,
} from "./DiskUsageSettings.logic";
import { SettingsRow, SettingsSection } from "./settingsLayout";
import { useSettingsScope } from "./SettingsScopeContext";
import { settingsScopeEnvironmentLabel } from "./settingsScopeAxis";
import { localizeHostError } from "../../i18n/hostErrors.ts";

const failureText = (failure: unknown) =>
  localizeHostError(failure instanceof Error && failure.message.length > 0 ? failure.message : String(failure));

/**
 * Free disk space and what GOAT's own folders hold on each selected machine, with the cleanup a
 * person confirms item by item. Machines whose server predates it show nothing here.
 */
export function DiskUsageSection() {
  const gt = useGT();
  const { connectedEnvironments } = useSettingsScope();
  const supported = connectedEnvironments.filter(
    (environment) => environment.serverConfig?.environment.capabilities.storageUsage === true,
  );
  if (supported.length === 0) return null;
  return (
    <SettingsSection id="storage-disk-usage" title={gt("Disk usage")}>
      {supported.map((environment) => (
        <EnvironmentDiskUsage
          key={environment.environmentId}
          environmentId={environment.environmentId}
          label={
            supported.length > 1
              ? settingsScopeEnvironmentLabel(environment, connectedEnvironments)
              : null
          }
          scanAvailable={environment.serverConfig?.environment.capabilities.storageScan !== false}
        />
      ))}
    </SettingsSection>
  );
}

const LEVEL_BADGE = { ok: null, elevated: "warning", critical: "error" } as const;

function EnvironmentDiskUsage(props: {
  readonly environmentId: EnvironmentId;
  readonly label: string | null;
  readonly scanAvailable: boolean;
}) {
  const gt = useGT();
  const m = useMessages();
  const locale = useLocale();
  const target = { environmentId: props.environmentId, input: {} };
  const usage = useAtomValue(serverEnvironment.storageUsage(target));
  const pressure = useAtomValue(serverEnvironment.diskPressure(target));
  const allowed = useAtomValue(
    serverEnvironment.cleanUpStorageItems.permissionAtom(props.environmentId),
  );
  const scan = useAtomCommand(serverEnvironment.scanStorage, { reportFailure: false });
  const registry = useContext(RegistryContext);
  const [scanning, setScanning] = useState(false);
  const [scanError, setScanError] = useState<string | null>(null);
  const [cleaning, setCleaning] = useState(false);
  const report = usage._tag === "Success" ? usage.value : null;
  const live = pressure._tag === "Success" ? pressure.value : null;
  const disk = diskSummary(report?.disk ?? null, live);
  const refresh = () => registry.refresh(serverEnvironment.storageUsage(target));
  const rescan = async () => {
    setScanning(true);
    setScanError(null);
    const result = await scan({ environmentId: props.environmentId, input: { rescan: true } });
    if (result._tag === "Failure" && !isAtomCommandInterrupted(result))
      setScanError(failureText(squashAtomCommandFailure(result)));
    setScanning(false);
    refresh();
  };
  const prefix = props.label === null ? "" : props.label + ": ";
  const totals = report === null ? [] : storageTotals(report.items);
  const removable = report?.items.filter((item) => item.state === "removable") ?? [];
  const badge = disk?.level == null ? null : LEVEL_BADGE[disk.level];
  return (
    <>
      <SettingsRow
        title={prefix + gt("Free space")}
        description={
          <span className="flex flex-wrap items-center gap-1.5">
            {disk
              ? gt("{free} free of {total} ({percent}%)", {
                  free: disk.free,
                  total: disk.total,
                  percent: disk.percent,
                })
              : gt("Free space not reported")}
            {badge !== null && (
              <Badge variant={badge} size="sm">
                {disk?.level === "critical" ? gt("Almost full") : gt("Running low")}
              </Badge>
            )}
          </span>
        }
        control={
          props.scanAvailable ? (
            <Button variant="outline" size="xs" disabled={scanning} onClick={() => void rescan()}>
              {scanning ? gt("Scanning…") : gt("Scan again")}
            </Button>
          ) : undefined
        }
      />
      {!props.scanAvailable ? (
        <SettingsRow
          title={prefix + gt("GOAT folders")}
          description={gt("Storage scanning is not available on this host yet.")}
        />
      ) : (
      <SettingsRow
        title={prefix + gt("GOAT folders")}
        description={
          scanError !== null
            ? gt("Could not scan: {error}", { error: scanError })
            : usage._tag === "Failure"
              ? gt("Could not load the last scan.")
              : report === null
                ? gt("Scanning GOAT's folders…")
                : gt("Scanned {time}. {size} can be removed.", {
                    time: storageRelativeTime(report.scannedAt, locale),
                    size: formatBytes(removable.reduce((sum, item) => sum + (item.bytes ?? 0), 0)),
                  })
        }
        control={
          <Button
            variant="outline"
            size="xs"
            disabled={report === null || removable.length === 0 || !allowed}
            onClick={() => setCleaning(true)}
          >
            {gt("Clean up…")}
          </Button>
        }
      >
        {report !== null && (
          <div className="mt-2 flex flex-col gap-2 text-xs">
            <ul className="grid grid-cols-[1fr_auto] gap-x-4 gap-y-0.5">
              {totals.map((total) => (
                <li key={total.kind} className="contents">
                  <span className="text-muted-foreground">
                    {m(total.label)} ({total.count})
                  </span>
                  <span className="tabular-nums">{formatBytes(total.bytes)}</span>
                </li>
              ))}
            </ul>
            {largestWorktrees(report.items, 5).length > 0 && (
              <ul className="flex flex-col gap-0.5">
                {largestWorktrees(report.items, 5).map((item) => (
                  <li key={item.id} className="flex min-w-0 items-center gap-2">
                    <span className="min-w-0 flex-1 truncate">{item.label}</span>
                    <span className="shrink-0 text-muted-foreground">
                      {m(STORAGE_STATE_LABELS[item.state])}
                    </span>
                    <span className="w-16 shrink-0 text-right tabular-nums">
                      {item.bytes === null ? "–" : formatBytes(item.bytes)}
                    </span>
                  </li>
                ))}
              </ul>
            )}
            {report.notes.map((note) => (
              <p key={note} className="text-muted-foreground">
                {note}
              </p>
            ))}
          </div>
        )}
      </SettingsRow>
      )}
      {cleaning && report !== null && (
        <StorageCleanupDialog
          environmentId={props.environmentId}
          items={report.items}
          onClose={() => {
            setCleaning(false);
            refresh();
          }}
        />
      )}
    </>
  );
}

/** Lists every path the cleanup would delete, with its size, and deletes only what is ticked. */
function StorageCleanupDialog(props: {
  readonly environmentId: EnvironmentId;
  readonly items: ReadonlyArray<StorageItem>;
  readonly onClose: () => void;
}) {
  const gt = useGT();
  const m = useMessages();
  const [selected, setSelected] = useState(() => initialSelection(props.items));
  const [pending, setPending] = useState(false);
  const [result, setResult] = useState<StorageCleanResult | null>(null);
  const [error, setError] = useState<string | null>(null);
  const clean = useAtomCommand(serverEnvironment.cleanUpStorageItems, { reportFailure: false });
  const summary = selectionSummary(props.items, selected);
  const selectedSize = formatBytes(summary.bytes) + (summary.unmeasured > 0 ? "+" : "");
  const toggle = (id: string, on: boolean) =>
    setSelected((current) => {
      const next = new Set(current);
      if (on) next.add(id);
      else next.delete(id);
      return next;
    });
  const run = async () => {
    setPending(true);
    setError(null);
    // The server takes a limited number of items per request; larger selections go in turn, and
    // what finished before a failure is still shown.
    const finished: Array<StorageCleanResult> = [];
    for (const items of cleanupBatches(summary.items)) {
      const outcome = await clean({ environmentId: props.environmentId, input: { items } });
      if (outcome._tag === "Success") {
        finished.push(outcome.value);
        continue;
      }
      // A request that failed may still have removed the item the server was working on.
      if (!isAtomCommandInterrupted(outcome))
        setError(
          gt(
            "The cleanup stopped: {error}. Items in that request may already be gone, and later ones were not tried. Closing scans again.",
            { error: failureText(squashAtomCommandFailure(outcome)) },
          ),
        );
      break;
    }
    setResult(mergeCleanResults(finished));
    setPending(false);
  };
  const kinds = [...new Set(props.items.map((item) => item.kind))];
  return (
    <Dialog open onOpenChange={(open) => !open && !pending && props.onClose()}>
      <DialogPopup className="max-h-[85dvh] sm:max-w-2xl">
        <DialogHeader>
          <DialogTitle>{gt("Clean up GOAT storage")}</DialogTitle>
          <DialogDescription>
            {gt(
              "Deleting cannot be undone. Worktrees qualify only with no uncommitted changes, every commit on a remote and no thread using them, and each item is checked again right before it goes. GOAT servers share no lock, so a write another GOAT server makes to a checkout during its removal is not protected.",
            )}
          </DialogDescription>
        </DialogHeader>
        <DialogPanel>
          {result !== null ? (
            <ul className="flex flex-col gap-1 text-xs">
              <li className="font-medium">
                {gt("Freed {size}. Every deletion is logged in {path}.", {
                  size: formatBytes(result.freedBytes),
                  path: result.logPath,
                })}
              </li>
              {result.results.map((entry) => (
                <li key={entry.id} className="flex gap-2">
                  <span className={entry.outcome === "removed" ? "" : "text-muted-foreground"}>
                    {entry.outcome === "removed"
                      ? gt("Removed")
                      : entry.outcome === "skipped"
                        ? gt("Kept")
                        : gt("Failed")}
                  </span>
                  <span className="min-w-0 flex-1 break-all">{entry.path}</span>
                  {entry.outcome !== "removed" && (
                    <span className="text-muted-foreground">{entry.reason}</span>
                  )}
                </li>
              ))}
              {error !== null && (
                <li role="alert" className="text-destructive-foreground">
                  {error}
                </li>
              )}
            </ul>
          ) : (
            <div className="flex flex-col gap-4 text-xs">
              {kinds.map((kind) => (
                <section key={kind} className="flex flex-col gap-1">
                  <h3 className="font-medium text-sm">{m(STORAGE_KIND_LABELS[kind])}</h3>
                  {props.items
                    .filter((item) => item.kind === kind)
                    .map((item) => (
                      <label key={item.id} className="flex min-w-0 items-start gap-2">
                        <Checkbox
                          aria-label={gt("Delete {path}", { path: item.path })}
                          disabled={item.state !== "removable" || pending}
                          checked={item.state === "removable" && selected.has(item.id)}
                          onCheckedChange={(checked) => toggle(item.id, checked === true)}
                        />
                        <span className="flex min-w-0 flex-1 flex-col">
                          <span className="break-all">{item.path}</span>
                          <span className="text-muted-foreground">
                            {m(STORAGE_STATE_LABELS[item.state])} · {item.reason}
                            {item.detail === undefined ? "" : " · " + item.detail}
                          </span>
                          {confirmationFiles(item).length > 0 && (
                            <span className="max-h-32 overflow-y-auto text-muted-foreground">
                              {confirmationFiles(item).map((file) => (
                                <span key={file.path} className="flex gap-2">
                                  <span className="min-w-0 flex-1 break-all">{file.path}</span>
                                  <span className="shrink-0 tabular-nums">{file.size}</span>
                                </span>
                              ))}
                            </span>
                          )}
                        </span>
                        <span className="w-16 shrink-0 text-right tabular-nums">
                          {item.bytes === null ? "–" : formatBytes(item.bytes)}
                        </span>
                      </label>
                    ))}
                </section>
              ))}
              {error !== null && (
                <p role="alert" className="text-destructive-foreground">
                  {error}
                </p>
              )}
            </div>
          )}
        </DialogPanel>
        <DialogFooter>
          {result !== null ? (
            <Button onClick={props.onClose}>{gt("Done")}</Button>
          ) : (
            <>
              <Button variant="ghost" disabled={pending} onClick={props.onClose}>
                {gt("Cancel")}
              </Button>
              <Button
                variant="destructive"
                disabled={pending || summary.count === 0}
                onClick={() => void run()}
              >
                {pending
                  ? gt("Deleting…")
                  : summary.count === 1
                    ? gt("Delete 1 item · {size}", { size: selectedSize })
                    : gt("Delete {count} items · {size}", {
                        count: summary.count,
                        size: selectedSize,
                      })}
              </Button>
            </>
          )}
        </DialogFooter>
      </DialogPopup>
    </Dialog>
  );
}
