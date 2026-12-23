// GOAT 2 seam (#6D): Settings › Developer — Live Client & Host Diagnostics.
// Uses verbatim-lifted GOAT 1 diagnostic primitives (StatsGrid, formatDuration) from
// apps/web/src/components/settings/{DiagnosticsStatsGrid,diagnosticsDuration} (@916b5ccc1b2)
// inside GOAT 1's SettingsPageContainer / SettingsSection / SettingsGroup visual system,
// backed by live GOAT 2 client, store, build, and provider health data.
import { useState, useSyncExternalStore } from "react";
import { CheckIcon, CopyIcon, DownloadIcon } from "./components/solar";
import { StatsGrid } from "./components/settings/DiagnosticsStatsGrid";
import { formatDuration } from "./components/settings/diagnosticsDuration";
import { providerClients } from "./components/settings/providerDriverMeta";
import { SettingsPageContainer, SettingsRow, SettingsSection } from "./components/settings/settingsLayout";
import { Badge } from "./components/ui/badge";
import { Button } from "./components/ui/button";
import { ScrollArea } from "./components/ui/scroll-area";
import { toastManager } from "./components/ui/toast";
import { useCopyToClipboard } from "./hooks/useCopyToClipboard";
import { cn } from "./lib/utils";
import { useWebLocale, useWebT, type WebTranslationKey } from "./i18n/index.ts";
import { FallbackToastProviders } from "./V1AppRootOverlay";
import { hostAuthToken, hostHttpBase } from "./host/hostHttpBase.ts";
import {
  fetchDiagnosticBundle,
  resolveConnectionStatus,
  serializeRedactedDiagnosticSnapshot,
  summarizeProvidersByDriver,
  type DiagnosticBundleResult,
  type DeveloperConnectionStatus,
  type DeveloperDiagnosticsData,
} from "./developerDiagnostics";

const CONNECTION_META: Readonly<
  Record<
    DeveloperConnectionStatus,
    {
      readonly labelKey: WebTranslationKey;
      readonly badgeVariant: "success" | "info" | "warning" | "error";
      readonly tone: "default" | "warning" | "danger";
    }
  >
> = {
  connected: { labelKey: "settings.developer.status.connected", badgeVariant: "success", tone: "default" },
  demo: { labelKey: "settings.developer.status.demo", badgeVariant: "info", tone: "default" },
  connecting: { labelKey: "settings.developer.status.connecting", badgeVariant: "warning", tone: "warning" },
  disconnected: { labelKey: "settings.developer.status.disconnected", badgeVariant: "error", tone: "danger" },
};

const DRIVER_LABELS: Readonly<Record<string, string>> = Object.fromEntries(
  providerClients.definitions.map((definition) => [definition.driverKind, definition.label]),
);

function driverLabel(driver: string): string {
  return DRIVER_LABELS[driver] ?? driver;
}

function formatBuildTimestamp(iso: string | null | undefined): string {
  if (!iso) return "—";
  const parsed = Date.parse(iso);
  if (Number.isNaN(parsed)) return iso;
  return new Date(parsed).toISOString().replace("T", " ").replace(/\.\d+Z$/, " UTC");
}

function StatCell({
  label,
  value,
  hint,
  tone = "default",
  testId,
}: {
  readonly label: string;
  readonly value: string;
  readonly hint?: string;
  readonly tone?: "default" | "warning" | "danger";
  readonly testId?: string;
}) {
  return (
    <div className="min-w-0 border-border/60 px-4 py-3 sm:px-5" data-testid={testId}>
      <div className="truncate text-xs font-medium uppercase tracking-widest text-muted-foreground/70">
        {label}
      </div>
      <div
        className={cn(
          "mt-1 truncate font-mono text-lg font-semibold tabular-nums text-foreground",
          tone === "warning" && "text-warning-foreground",
          tone === "danger" && "text-destructive",
        )}
      >
        {value}
      </div>
      {hint ? (
        <div className="mt-0.5 truncate text-xs text-muted-foreground">{hint}</div>
      ) : null}
    </div>
  );
}

export interface DeveloperSettingsScreenProps {
  readonly data: DeveloperDiagnosticsData;
  readonly onSnapshotCopied?: (json: string) => void;
}

/** How long the screen has been open, as an external store that moves every 5 s while someone reads it. */
function createElapsedClock() {
  const mountedAt = Date.now();
  let elapsedMs = 0;
  return {
    mountedAt,
    read: () => elapsedMs,
    subscribe: (onChange: () => void) => {
      const timer = window.setInterval(() => {
        elapsedMs = Date.now() - mountedAt;
        onChange();
      }, 5_000);
      return () => window.clearInterval(timer);
    },
  };
}

export function DeveloperSettingsScreen({ data, onSnapshotCopied }: DeveloperSettingsScreenProps) {
  const webT = useWebT();
  const locale = useWebLocale();
  const numberFormat = new Intl.NumberFormat(locale);
  const formatCount = (value: number): string => numberFormat.format(value);
  const [clock] = useState(createElapsedClock);
  const elapsedMs = useSyncExternalStore(clock.subscribe, clock.read, clock.read);

  const connectionStatus = resolveConnectionStatus({
    transportState: data.transportState,
    demoMode: data.demoMode,
  });
  const connectionMeta = CONNECTION_META[connectionStatus];
  const connectionLabel = webT(connectionMeta.labelKey);

  const providerSummary = summarizeProvidersByDriver(data.providers, data.providersUnavailable);

  const { copyToClipboard, isCopied } = useCopyToClipboard<string>({
    target: "diagnostic JSON",
    timeout: 1_800,
    onCopy: (copiedJson) => {
      onSnapshotCopied?.(copiedJson);
    },
    onError: (error) => {
      toastManager.add({
        type: "error",
        title: webT("settings.developer.copyFailedTitle"),
        description: error.message || webT("settings.developer.clipboardUnavailable"),
      });
    },
  });

  const handleCopySnapshot = () => {
    const json = serializeRedactedDiagnosticSnapshot({
      ...data,
      sessionUptimeMs: data.sessionUptimeMs ?? Math.max(0, Date.now() - clock.mountedAt),
    });
    copyToClipboard(json, json);
  };

  // The host builds and redacts the bundle; without a live host (demo, offline) there is none to ask.
  const bundleHost = data.demoMode ? null : hostHttpBase();
  const bundleToken = bundleHost ? hostAuthToken() : null;
  const [bundleBusy, setBundleBusy] = useState(false);
  const bundleFailure = (result: Extract<DiagnosticBundleResult, { ok: false }>): string =>
    result.reason === "unreachable"
      ? webT("settings.developer.downloadBundleUnreachable")
      : result.reason === "not_zip"
        ? webT("settings.developer.downloadBundleNotZip")
        : webT("settings.developer.downloadBundleRefused", { status: String(result.status ?? 0) });
  const handleDownloadBundle = async () => {
    if (!bundleHost || !bundleToken || bundleBusy) return;
    setBundleBusy(true);
    // fetchDiagnosticBundle never rejects: every failure comes back as a reason.
    const result = await fetchDiagnosticBundle(bundleHost, bundleToken, (url, init) => fetch(url, init));
    setBundleBusy(false);
    if (!result.ok) {
      toastManager.add({
        type: "error",
        title: webT("settings.developer.downloadBundleFailedTitle"),
        description: bundleFailure(result),
      });
      return;
    }
    const url = URL.createObjectURL(result.blob);
    const link = document.createElement("a");
    link.href = url;
    link.download = result.fileName;
    link.rel = "noopener";
    document.body.append(link);
    link.click();
    link.remove();
    window.setTimeout(() => URL.revokeObjectURL(url), 0);
  };

  const commitShort = data.build?.commit
    ? `${data.build.commit.slice(0, 7)}${data.build.dirty ? "+" : ""}`
    : null;

  return (
    <FallbackToastProviders>
      <SettingsPageContainer>
        <SettingsSection
          id="developer-connection"
          title={webT("settings.developer.connectionTitle")}
          headerAction={
            <div className="flex items-center gap-2">
              <Badge variant={connectionMeta.badgeVariant} size="sm" data-testid="developer-connection-badge">
                {connectionLabel}
              </Badge>
              <Button
                variant="outline"
                size="sm"
                data-testid="developer-download-bundle"
                disabled={!bundleHost || !bundleToken || bundleBusy}
                title={bundleHost && bundleToken ? undefined : webT("settings.developer.downloadBundleNoHost")}
                onClick={() => void handleDownloadBundle()}
              >
                <DownloadIcon className="size-3.5" />
                {bundleBusy ? webT("settings.developer.downloadingBundle") : webT("settings.developer.downloadBundle")}
              </Button>
              <Button
                variant="outline"
                size="sm"
                data-testid="developer-copy-json"
                onClick={handleCopySnapshot}
              >
                {isCopied ? <CheckIcon className="size-3.5" /> : <CopyIcon className="size-3.5" />}
                {isCopied ? webT("settings.developer.copiedDiagnosticJson") : webT("settings.developer.copyDiagnosticJson")}
              </Button>
            </div>
          }
        >
          <StatsGrid>
            <StatCell
              label={webT("settings.developer.hostStatus")}
              value={connectionLabel}
              hint={
                data.desktop
                  ? webT("settings.developer.hostDesktop")
                  : data.demoMode
                    ? webT("settings.developer.hostDemo")
                    : webT("settings.developer.hostWeb")
              }
              tone={connectionMeta.tone}
              testId="stat-host-status"
            />
            <StatCell
              label={webT("settings.developer.disconnects")}
              value={formatCount(data.disconnectCount)}
              hint={data.everConnected ? webT("settings.developer.sessionDrops") : webT("settings.developer.neverOpened")}
              tone={data.disconnectCount > 0 ? "warning" : "default"}
              testId="stat-disconnect-count"
            />
            <StatCell
              label={webT("settings.developer.outboxQueue")}
              value={formatCount(data.outboxLength)}
              hint={data.outboxLength > 0 ? webT("settings.developer.waitingToSend") : webT("settings.developer.queueClear")}
              tone={data.outboxLength > 0 ? "warning" : "default"}
              testId="stat-outbox-length"
            />
            <StatCell
              label={webT("settings.developer.viewUptime")}
              value={formatDuration(data.sessionUptimeMs ?? elapsedMs)}
              hint={
                data.fromCache
                  ? webT("settings.developer.showingCachedCards")
                  : data.cardsCaughtUp
                    ? webT("settings.developer.cardsCaughtUp")
                    : webT("settings.developer.syncingCards")
              }
              testId="stat-view-uptime"
            />
          </StatsGrid>
          {!data.pen ? null : (
            <SettingsRow
              id="developer-pen"
              title={webT("settings.developer.penTitle")}
              description={webT("settings.developer.penRuns", { program: data.pen.program })}
              status={
                data.pen.noteKey === null ? undefined : (
                  <>
                    <span className="block">{webT(data.pen.noteKey)}</span>
                    {data.pen.detail === null ? null : <code className="block break-words font-mono">{data.pen.detail}</code>}
                  </>
                )
              }
            />
          )}
          <SettingsRow
            id="developer-snapshot"
            title={webT("settings.developer.snapshotTitle")}
            description={webT("settings.developer.snapshotDescription")}
            control={
              <Button variant="outline" size="sm" onClick={handleCopySnapshot}>
                {isCopied ? <CheckIcon className="size-3.5" /> : <CopyIcon className="size-3.5" />}
                {isCopied ? webT("settings.developer.copied") : webT("settings.developer.copyJson")}
              </Button>
            }
          />
        </SettingsSection>

        <SettingsSection id="developer-store" title={webT("settings.developer.storeTitle")}>
          <StatsGrid>
            <StatCell
              label={webT("settings.developer.threads")}
              value={formatCount(data.store.threads)}
              hint={
                data.store.needsYouThreads > 0
                  ? webT("settings.developer.waitingOnYou", { count: formatCount(data.store.needsYouThreads) })
                  : webT("settings.developer.loadedThreadCards")
              }
              testId="stat-store-threads"
            />
            <StatCell
              label={webT("settings.developer.activeRunning")}
              value={formatCount(data.store.activeRunningThreads)}
              hint={
                data.store.queuedThreads > 0
                  ? webT("settings.developer.queuedCount", { count: formatCount(data.store.queuedThreads) })
                  : data.store.failedThreads > 0
                    ? webT("settings.developer.failedCount", { count: formatCount(data.store.failedThreads) })
                    : webT("settings.developer.runningNow")
              }
              testId="stat-store-running"
            />
            <StatCell
              label={webT("settings.developer.bots")}
              value={formatCount(data.store.bots)}
              hint={webT("settings.developer.configuredBots")}
              testId="stat-store-bots"
            />
            <StatCell
              label={webT("settings.developer.projects")}
              value={data.store.projectsAvailable ? formatCount(data.store.projects) : "—"}
              hint={data.store.projectsAvailable ? webT("settings.developer.workspaceRoots") : webT("settings.developer.feedUnavailable")}
              testId="stat-store-projects"
            />
          </StatsGrid>
        </SettingsSection>

        <SettingsSection id="developer-build" title={webT("settings.developer.buildTitle")}>
          <StatsGrid>
            <StatCell
              label={webT("settings.developer.commit")}
              value={commitShort ?? "—"}
              hint={data.build?.commit ? data.build.commit.slice(0, 12) : webT("settings.developer.noBuildStamp")}
              testId="stat-build-commit"
            />
            <StatCell
              label={webT("settings.developer.branch")}
              value={data.build?.branch ?? "—"}
              hint={data.build ? webT("settings.developer.hostBuildBranch") : webT("settings.developer.webPrototype")}
              testId="stat-build-branch"
            />
            <StatCell
              label={webT("settings.developer.builtAt")}
              value={data.build?.builtAt ? formatBuildTimestamp(data.build.builtAt) : "—"}
              hint={data.build?.builtAt ? webT("settings.developer.utcTimestamp") : webT("settings.developer.notReported")}
              testId="stat-build-at"
            />
            <StatCell
              label={webT("settings.developer.workingTree")}
              value={data.build ? (data.build.dirty ? webT("settings.developer.dirty") : webT("settings.developer.clean")) : "—"}
              hint={
                data.build?.dirty
                  ? webT("settings.developer.uncommittedChanges")
                  : data.build
                    ? webT("settings.developer.matchesCommit")
                    : webT("settings.developer.notReported")
              }
              tone={data.build?.dirty ? "warning" : "default"}
              testId="stat-build-dirty"
            />
          </StatsGrid>
        </SettingsSection>

        <SettingsSection
          id="developer-providers"
          title={webT("settings.developer.providersTitle")}
          headerAction={
            providerSummary.status === "loaded" ? (
              <span className="font-mono text-xs tabular-nums text-muted-foreground">
                {webT("settings.developer.providerTotals", {
                  enabled: formatCount(providerSummary.totals.enabled),
                  total: formatCount(providerSummary.totals.total),
                })}
              </span>
            ) : null
          }
        >
          <StatsGrid>
            <StatCell
              label={webT("settings.developer.ready")}
              value={providerSummary.status === "loaded" ? formatCount(providerSummary.totals.ready) : "—"}
              hint={webT("settings.developer.readyHint")}
              testId="stat-providers-ready"
            />
            <StatCell
              label={webT("settings.developer.needsSignIn")}
              value={providerSummary.status === "loaded" ? formatCount(providerSummary.totals.needsSignIn) : "—"}
              hint={webT("settings.developer.unauthenticated")}
              tone={providerSummary.totals.needsSignIn > 0 ? "warning" : "default"}
              testId="stat-providers-signin"
            />
            <StatCell
              label={webT("settings.developer.errors")}
              value={providerSummary.status === "loaded" ? formatCount(providerSummary.totals.error) : "—"}
              hint={webT("settings.developer.errorsHint")}
              tone={providerSummary.totals.error > 0 ? "danger" : "default"}
              testId="stat-providers-error"
            />
            <StatCell
              label={webT("settings.developer.disabled")}
              value={providerSummary.status === "loaded" ? formatCount(providerSummary.totals.disabled) : "—"}
              hint={
                providerSummary.totals.warning > 0
                  ? webT("settings.developer.warningCount", { count: formatCount(providerSummary.totals.warning) })
                  : webT("settings.developer.offForNewThreads")
              }
              testId="stat-providers-disabled"
            />
          </StatsGrid>

          {providerSummary.status === "unavailable" ? (
            <div className="px-4 py-4 text-xs text-muted-foreground sm:px-5" data-testid="developer-providers-unavailable">
              {webT("settings.developer.providersUnavailable")}
            </div>
          ) : providerSummary.status === "loading" ? (
            <div className="px-4 py-4 text-xs text-muted-foreground sm:px-5" data-testid="developer-providers-loading">
              {webT("settings.developer.providersLoading")}
            </div>
          ) : providerSummary.byDriver.length === 0 ? (
            <div className="px-4 py-4 text-xs text-muted-foreground sm:px-5">
              {webT("settings.developer.providersEmpty")}
            </div>
          ) : (
            <ScrollArea
              radius="none"
              chainVerticalScroll
              scrollFade
              hideScrollbars
              className="w-full max-w-full"
            >
              <table className="w-full min-w-[580px] text-left text-xs" data-testid="developer-provider-table">
                <thead className="border-b border-border/60 text-xs uppercase tracking-widest text-muted-foreground/70">
                  <tr>
                    <th className="whitespace-nowrap px-4 py-2.5 font-semibold sm:pl-5">{webT("settings.developer.table.driver")}</th>
                    <th className="whitespace-nowrap px-3 py-2.5 text-right font-semibold">{webT("settings.developer.ready")}</th>
                    <th className="whitespace-nowrap px-3 py-2.5 text-right font-semibold">{webT("settings.developer.needsSignIn")}</th>
                    <th className="whitespace-nowrap px-3 py-2.5 text-right font-semibold">{webT("settings.developer.table.warning")}</th>
                    <th className="whitespace-nowrap px-3 py-2.5 text-right font-semibold">{webT("settings.developer.table.error")}</th>
                    <th className="whitespace-nowrap px-3 py-2.5 text-right font-semibold">{webT("settings.developer.disabled")}</th>
                    <th className="whitespace-nowrap px-4 py-2.5 text-right font-semibold sm:pr-5">{webT("settings.developer.table.total")}</th>
                  </tr>
                </thead>
                <tbody className="divide-y divide-border/60">
                  {providerSummary.byDriver.map((row) => (
                    <tr key={row.driver} className="hover:bg-muted/20" data-provider-driver={row.driver}>
                      <td className="px-4 py-2.5 align-middle font-medium text-foreground sm:pl-5">
                        <div className="flex items-center gap-2">
                          <span>{driverLabel(row.driver)}</span>
                          <span className="font-mono text-xs text-muted-foreground">{row.driver}</span>
                        </div>
                      </td>
                      <td className="px-3 py-2.5 text-right align-middle font-mono tabular-nums">
                        {row.ready > 0 ? (
                          <Badge variant="success" size="sm">
                            {formatCount(row.ready)}
                          </Badge>
                        ) : (
                          <span className="text-muted-foreground">0</span>
                        )}
                      </td>
                      <td className="px-3 py-2.5 text-right align-middle font-mono tabular-nums">
                        {row.needsSignIn > 0 ? (
                          <Badge variant="warning" size="sm">
                            {formatCount(row.needsSignIn)}
                          </Badge>
                        ) : (
                          <span className="text-muted-foreground">0</span>
                        )}
                      </td>
                      <td className="px-3 py-2.5 text-right align-middle font-mono tabular-nums">
                        {row.warning > 0 ? (
                          <Badge variant="warning" size="sm">
                            {formatCount(row.warning)}
                          </Badge>
                        ) : (
                          <span className="text-muted-foreground">0</span>
                        )}
                      </td>
                      <td className="px-3 py-2.5 text-right align-middle font-mono tabular-nums">
                        {row.error > 0 ? (
                          <Badge variant="error" size="sm">
                            {formatCount(row.error)}
                          </Badge>
                        ) : (
                          <span className="text-muted-foreground">0</span>
                        )}
                      </td>
                      <td className="px-3 py-2.5 text-right align-middle font-mono tabular-nums text-muted-foreground">
                        {formatCount(row.disabled)}
                      </td>
                      <td className="px-4 py-2.5 text-right align-middle font-mono font-medium tabular-nums text-foreground sm:pr-5">
                        {formatCount(row.total)}
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </ScrollArea>
          )}
        </SettingsSection>
      </SettingsPageContainer>
    </FallbackToastProviders>
  );
}
