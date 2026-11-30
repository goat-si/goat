// GOAT 2 seam (#6D): Settings › Developer — Live Client & Host Diagnostics.
// Uses verbatim-lifted GOAT 1 diagnostic primitives (StatsGrid, formatDuration) from
// apps/web/src/v1/components/settings/{DiagnosticsStatsGrid,diagnosticsDuration} (@916b5ccc1b2)
// inside GOAT 1's SettingsPageContainer / SettingsSection / SettingsGroup visual system,
// backed by live GOAT 2 client, store, build, and provider health data.
import { useEffect, useMemo, useState } from "react";
import { CheckIcon, CopyIcon, InfoIcon } from "../../components/solar";
import { StatsGrid } from "../../components/settings/DiagnosticsStatsGrid";
import { formatDuration } from "../../components/settings/diagnosticsDuration";
import { providerClients } from "../../components/settings/providerDriverMeta";
import { SettingsPageContainer, SettingsRow, SettingsSection } from "../../components/settings/settingsLayout";
import { Alert, AlertDescription, AlertTitle } from "../../components/ui/alert";
import { Badge } from "../../components/ui/badge";
import { Button } from "../../components/ui/button";
import { ScrollArea } from "../../components/ui/scroll-area";
import { toastManager } from "../../components/ui/toast";
import { useCopyToClipboard } from "../../hooks/useCopyToClipboard";
import { cn } from "../../lib/utils";
import { FallbackToastProviders } from "./V1AppRootOverlay";
import {
  resolveConnectionStatus,
  serializeRedactedDiagnosticSnapshot,
  summarizeProvidersByDriver,
  type DeveloperConnectionStatus,
  type DeveloperDiagnosticsData,
} from "./developerDiagnostics";

const NUMBER_FORMAT = new Intl.NumberFormat();

function formatCount(value: number): string {
  return NUMBER_FORMAT.format(value);
}

const CONNECTION_META: Readonly<
  Record<
    DeveloperConnectionStatus,
    {
      readonly label: string;
      readonly badgeVariant: "success" | "info" | "warning" | "error";
      readonly tone: "default" | "warning" | "danger";
    }
  >
> = {
  connected: { label: "Connected", badgeVariant: "success", tone: "default" },
  demo: { label: "Demo", badgeVariant: "info", tone: "default" },
  connecting: { label: "Connecting", badgeVariant: "warning", tone: "warning" },
  disconnected: { label: "Disconnected", badgeVariant: "error", tone: "danger" },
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
      <div className="truncate text-2xs font-medium uppercase tracking-widest text-muted-foreground/70">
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
        <div className="mt-0.5 truncate text-2xs text-muted-foreground">{hint}</div>
      ) : null}
    </div>
  );
}

export interface DeveloperSettingsScreenProps {
  readonly data: DeveloperDiagnosticsData;
  readonly onSnapshotCopied?: (json: string) => void;
}

export function DeveloperSettingsScreen({ data, onSnapshotCopied }: DeveloperSettingsScreenProps) {
  const [mountedAt] = useState(() => Date.now());
  const [elapsedMs, setElapsedMs] = useState(0);

  useEffect(() => {
    const timer = window.setInterval(() => {
      setElapsedMs(Date.now() - mountedAt);
    }, 5_000);
    return () => window.clearInterval(timer);
  }, [mountedAt]);

  const connectionStatus = resolveConnectionStatus({
    transportState: data.transportState,
    demoMode: data.demoMode,
  });
  const connectionMeta = CONNECTION_META[connectionStatus];

  const providerSummary = useMemo(
    () => summarizeProvidersByDriver(data.providers, data.providersUnavailable),
    [data.providers, data.providersUnavailable],
  );

  const { copyToClipboard, isCopied } = useCopyToClipboard<string>({
    target: "diagnostic JSON",
    timeout: 1_800,
    onCopy: (copiedJson) => {
      onSnapshotCopied?.(copiedJson);
    },
    onError: (error) => {
      toastManager.add({
        type: "error",
        title: "Could not copy diagnostic JSON",
        description: error.message || "Clipboard access is unavailable.",
      });
    },
  });

  const handleCopySnapshot = () => {
    const json = serializeRedactedDiagnosticSnapshot({
      ...data,
      sessionUptimeMs: data.sessionUptimeMs ?? Math.max(0, Date.now() - mountedAt),
    });
    copyToClipboard(json, json);
  };

  const commitShort = data.build?.commit
    ? `${data.build.commit.slice(0, 7)}${data.build.dirty ? "+" : ""}`
    : null;

  return (
    <FallbackToastProviders>
      <SettingsPageContainer>
        <SettingsSection
          id="developer-connection"
          title="Connection & runtime"
          headerAction={
            <div className="flex items-center gap-2">
              <Badge variant={connectionMeta.badgeVariant} size="sm" data-testid="developer-connection-badge">
                {connectionMeta.label}
              </Badge>
              <Button
                variant="outline"
                size="sm"
                data-testid="developer-copy-json"
                onClick={handleCopySnapshot}
              >
                {isCopied ? <CheckIcon className="size-3.5" /> : <CopyIcon className="size-3.5" />}
                {isCopied ? "Copied diagnostic JSON" : "Copy diagnostic JSON"}
              </Button>
            </div>
          }
        >
          <StatsGrid>
            <StatCell
              label="Host status"
              value={connectionMeta.label}
              hint={data.desktop ? "Desktop host" : data.demoMode ? "In-page demo host" : "Web transport"}
              tone={connectionMeta.tone}
              testId="stat-host-status"
            />
            <StatCell
              label="Disconnects"
              value={formatCount(data.disconnectCount)}
              hint={data.everConnected ? "Session drops" : "Never opened"}
              tone={data.disconnectCount > 0 ? "warning" : "default"}
              testId="stat-disconnect-count"
            />
            <StatCell
              label="Outbox queue"
              value={formatCount(data.outboxLength)}
              hint={data.outboxLength > 0 ? "Waiting to send" : "Queue clear"}
              tone={data.outboxLength > 0 ? "warning" : "default"}
              testId="stat-outbox-length"
            />
            <StatCell
              label="View uptime"
              value={formatDuration(data.sessionUptimeMs ?? elapsedMs)}
              hint={data.fromCache ? "Showing cached cards" : data.cardsCaughtUp ? "Cards caught up" : "Syncing cards"}
              testId="stat-view-uptime"
            />
          </StatsGrid>
          <SettingsRow
            id="developer-snapshot"
            title="Redacted diagnostic snapshot"
            description="Copies build metadata, connection metrics, store counts, and per-driver health totals. Never includes prompts, messages, tokens, credentials, account emails, or file paths."
            control={
              <Button variant="outline" size="sm" onClick={handleCopySnapshot}>
                {isCopied ? <CheckIcon className="size-3.5" /> : <CopyIcon className="size-3.5" />}
                {isCopied ? "Copied" : "Copy JSON"}
              </Button>
            }
          />
        </SettingsSection>

        <SettingsSection id="developer-store" title="Live store counts">
          <StatsGrid>
            <StatCell
              label="Threads"
              value={formatCount(data.store.threads)}
              hint={
                data.store.needsYouThreads > 0
                  ? `${formatCount(data.store.needsYouThreads)} waiting on you`
                  : "Loaded thread cards"
              }
              testId="stat-store-threads"
            />
            <StatCell
              label="Active running"
              value={formatCount(data.store.activeRunningThreads)}
              hint={
                data.store.queuedThreads > 0
                  ? `${formatCount(data.store.queuedThreads)} queued`
                  : data.store.failedThreads > 0
                    ? `${formatCount(data.store.failedThreads)} failed`
                    : "Running now"
              }
              testId="stat-store-running"
            />
            <StatCell
              label="Bots"
              value={formatCount(data.store.bots)}
              hint="Configured bots"
              testId="stat-store-bots"
            />
            <StatCell
              label="Projects"
              value={data.store.projectsAvailable ? formatCount(data.store.projects) : "—"}
              hint={data.store.projectsAvailable ? "Workspace roots" : "Feed unavailable"}
              testId="stat-store-projects"
            />
          </StatsGrid>
        </SettingsSection>

        <SettingsSection id="developer-build" title="Build metadata">
          <StatsGrid>
            <StatCell
              label="Commit"
              value={commitShort ?? "—"}
              hint={data.build?.commit ? data.build.commit.slice(0, 12) : "No host build stamp"}
              testId="stat-build-commit"
            />
            <StatCell
              label="Branch"
              value={data.build?.branch ?? "—"}
              hint={data.build ? "Host build branch" : "Web prototype"}
              testId="stat-build-branch"
            />
            <StatCell
              label="Built at"
              value={data.build?.builtAt ? formatBuildTimestamp(data.build.builtAt) : "—"}
              hint={data.build?.builtAt ? "UTC timestamp" : "Not reported"}
              testId="stat-build-at"
            />
            <StatCell
              label="Working tree"
              value={data.build ? (data.build.dirty ? "Dirty" : "Clean") : "—"}
              hint={data.build?.dirty ? "Uncommitted host changes" : data.build ? "Matches commit" : "Not reported"}
              tone={data.build?.dirty ? "warning" : "default"}
              testId="stat-build-dirty"
            />
          </StatsGrid>
        </SettingsSection>

        <SettingsSection
          id="developer-providers"
          title="Provider health"
          headerAction={
            providerSummary.status === "loaded" ? (
              <span className="font-mono text-xs tabular-nums text-muted-foreground">
                {formatCount(providerSummary.totals.enabled)} enabled / {formatCount(providerSummary.totals.total)} total
              </span>
            ) : null
          }
        >
          <StatsGrid>
            <StatCell
              label="Ready"
              value={providerSummary.status === "loaded" ? formatCount(providerSummary.totals.ready) : "—"}
              hint="Authenticated & healthy"
              testId="stat-providers-ready"
            />
            <StatCell
              label="Needs sign-in"
              value={providerSummary.status === "loaded" ? formatCount(providerSummary.totals.needsSignIn) : "—"}
              hint="Unauthenticated"
              tone={providerSummary.totals.needsSignIn > 0 ? "warning" : "default"}
              testId="stat-providers-signin"
            />
            <StatCell
              label="Errors"
              value={providerSummary.status === "loaded" ? formatCount(providerSummary.totals.error) : "—"}
              hint="Probe error or missing CLI"
              tone={providerSummary.totals.error > 0 ? "danger" : "default"}
              testId="stat-providers-error"
            />
            <StatCell
              label="Disabled"
              value={providerSummary.status === "loaded" ? formatCount(providerSummary.totals.disabled) : "—"}
              hint={
                providerSummary.totals.warning > 0
                  ? `${formatCount(providerSummary.totals.warning)} warning`
                  : "Off for new threads"
              }
              testId="stat-providers-disabled"
            />
          </StatsGrid>

          {providerSummary.status === "unavailable" ? (
            <div className="px-4 py-4 text-xs text-muted-foreground sm:px-5" data-testid="developer-providers-unavailable">
              Provider health is unavailable on this host connection.
            </div>
          ) : providerSummary.status === "loading" ? (
            <div className="px-4 py-4 text-xs text-muted-foreground sm:px-5" data-testid="developer-providers-loading">
              Waiting for the host to report provider probes…
            </div>
          ) : providerSummary.byDriver.length === 0 ? (
            <div className="px-4 py-4 text-xs text-muted-foreground sm:px-5">
              No provider instances reported yet.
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
                <thead className="border-b border-border/60 text-2xs uppercase tracking-widest text-muted-foreground/70">
                  <tr>
                    <th className="whitespace-nowrap px-4 py-2.5 font-semibold sm:pl-5">Driver</th>
                    <th className="whitespace-nowrap px-3 py-2.5 text-right font-semibold">Ready</th>
                    <th className="whitespace-nowrap px-3 py-2.5 text-right font-semibold">Needs sign-in</th>
                    <th className="whitespace-nowrap px-3 py-2.5 text-right font-semibold">Warning</th>
                    <th className="whitespace-nowrap px-3 py-2.5 text-right font-semibold">Error</th>
                    <th className="whitespace-nowrap px-3 py-2.5 text-right font-semibold">Disabled</th>
                    <th className="whitespace-nowrap px-4 py-2.5 text-right font-semibold sm:pr-5">Total</th>
                  </tr>
                </thead>
                <tbody className="divide-y divide-border/60">
                  {providerSummary.byDriver.map((row) => (
                    <tr key={row.driver} className="hover:bg-muted/20" data-provider-driver={row.driver}>
                      <td className="px-4 py-2.5 align-middle font-medium text-foreground sm:pl-5">
                        <div className="flex items-center gap-2">
                          <span>{driverLabel(row.driver)}</span>
                          <span className="font-mono text-2xs text-muted-foreground">{row.driver}</span>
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

        <section id="developer-host-telemetry" aria-label="Planned host telemetry">
          <Alert variant="default" controlAlignment="first-line" data-testid="developer-p6h-notice">
            <InfoIcon className="size-4" />
            <AlertTitle className="text-xs font-medium text-foreground">
              Host process telemetry, trace spans, and log streaming
            </AlertTitle>
            <AlertDescription className="text-xs leading-relaxed text-muted-foreground">
              <p>
                Host process CPU and memory telemetry, live trace spans, and log tail streaming are not
                exposed by the host yet and will arrive with Rust{" "}
                <code className="font-mono text-foreground/85">P6-H</code> host diagnostics RPCs. All
                metrics above reflect live client state on this device.
              </p>
            </AlertDescription>
          </Alert>
        </section>
      </SettingsPageContainer>
    </FallbackToastProviders>
  );
}
