// Calm, honest status banners for host connectivity, host crashes/fences, and engine rate/usage-limit exhaustion
// (Wave 2C). Follows DESIGN.md rules: neutral Paper surface (#F7F7F8), hairline border (#ECECEE), ink text (#111113),
// and explicit text/glyph state so every status is readable without relying on color alone.
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { strainedMachines, useFleetLoad } from "../hostLoad.ts";
import { localMachineLabel } from "../environment.ts";
import { useNavigate } from "~/npm-shims/tanstack-react-router.tsx";
import { isKnownTurnItem } from "@goat2/contracts-rs";
import type { ConnectionState } from "../host/transport.ts";
import type { LogLine, ThreadCard } from "../host/wire.ts";
import type { UsageSelection } from "../agents/usageSelection.ts";
import {
  COMPOSER_USAGE_THRESHOLD_PERCENT,
  deriveComposerUsageThreshold,
  type ComposerUsageThresholdLevel,
  type ComposerUsageThresholdState,
} from "../composer/usageThreshold.ts";
import { requestToggleModelPicker } from "../ui-state/v1ShortcutsDispatch.ts";
import { getWebLocale, t as webT, useWebT, type WebLocale } from "../i18n/index.ts";
import { Fragment, useSyncExternalStore, type MouseEvent, type ReactNode } from "react";
import type { HostStatus } from "../host/hostStatus.ts";

export {
  COMPOSER_USAGE_THRESHOLD_PERCENT,
  deriveComposerUsageThreshold,
  type ComposerUsageThresholdLevel,
  type ComposerUsageThresholdState,
};

export type StatusBannerKind = "offline" | "reconnecting" | "host-crash" | "fenced" | "disk-full" | "rate-limit" | "pressure-hold";

type DiskStatusClient = {
  readonly watchHostStatus?: (cb: (status: HostStatus | null) => void) => () => void;
};

interface DiskCriticalStore {
  subscribe: (listener: () => void) => () => void;
  getSnapshot: () => boolean | null;
}

const diskCriticalStores = new WeakMap<object, DiskCriticalStore>();
const EMPTY_DISK_STORE: DiskCriticalStore = { subscribe: () => () => {}, getSnapshot: () => null };

function readDiskCritical(status: HostStatus | null): boolean | null {
  if (!status) return null;
  if (status.disk?.level === "critical") return true;
  if (status.pressure?.reasons?.some((r) => r.signal === "disk" && r.level === "critical")) return true;
  return status.disk ? false : null;
}

function diskStoreFor(client: DiskStatusClient | null | undefined): DiskCriticalStore {
  if (!client || typeof client.watchHostStatus !== "function") return EMPTY_DISK_STORE;
  const cached = diskCriticalStores.get(client);
  if (cached) return cached;
  let critical: boolean | null = null;
  let unwatch: (() => void) | null = null;
  const listeners = new Set<() => void>();
  const store: DiskCriticalStore = {
    getSnapshot: () => critical,
    subscribe: (listener) => {
      listeners.add(listener);
      if (!unwatch && client.watchHostStatus) {
        unwatch = client.watchHostStatus((status) => {
          const next = readDiskCritical(status);
          if (next === critical) return;
          critical = next;
          for (const fn of listeners) fn();
        });
      }
      return () => {
        listeners.delete(listener);
        if (listeners.size === 0 && unwatch) {
          unwatch();
          unwatch = null;
          critical = null;
        }
      };
    },
  };
  diskCriticalStores.set(client, store);
  return store;
}

/** Subscribes to live host_status disk pressure without useEffect or useMemo. */
function useHostDiskCritical(client: DiskStatusClient | null | undefined): boolean | null {
  const store = diskStoreFor(client);
  return useSyncExternalStore(store.subscribe, store.getSnapshot, () => null);
}

export function DiskPressureBanner({ popout = false, fence }: {
  readonly popout?: boolean;
  readonly fence?: { machine: string; row: ReactNode };
} = {}) {
  const client = useOptionalHostClient();
  const local = useHostDiskCritical(client);
  const { snapshot, connected } = useFleetLoad();
  const navigate = useNavigate();
  const t = useWebT();
  const targets = new Map<string, string>();
  if (connected && local) targets.set("", localMachineLabel());
  for (const machine of strainedMachines(snapshot, connected)) {
    if (machine.local && local !== null) continue;
    if (machine.kinds.includes("disk")) targets.set(machine.local ? "" : machine.nodeId, machine.name);
  }
  if (fence) return targets.has(fence.machine) ? null : fence.row;
  if (targets.size === 0) return null;
  return (
    <div role="alert" data-status-banner="disk-full" style={{
      display: "flex", alignItems: "center", gap: 8, padding: "6px 14px", flexShrink: 0,
      fontSize: 13, color: "var(--fg-primary)", background: "var(--surface-sidebar)", overflowX: "auto",
    }}>
      <strong style={{ flexShrink: 0 }}>{t("status.diskFull.label")}</strong>
      {[...targets].map(([scopeMachine, name]) => popout ? (
        <span key={scopeMachine} style={{ flexShrink: 0 }}>{name}</span>
      ) : (
        <button key={scopeMachine} type="button" data-status-banner-action="open-storage"
          style={RECOVERY_BUTTON_STYLE}
          onClick={() => void navigate({ to: "/settings/storage", search: { scopeMachine }, hash: "storage-disk-usage" })}>
          {name} · {t("diskWarning.freeUpSpace")}
        </button>
      ))}
    </div>
  );
}

export interface StatusBannerItem {
  readonly id: string;
  readonly kind: StatusBannerKind;
  readonly label: string;
  readonly detail: string;
  readonly urgent?: boolean;
  readonly recovery?: "switch-model" | "retry-or-switch" | "reconnect" | "open-storage" | undefined;
}

const RATE_LIMIT_RE =
  /\b(?:rate[\s_-]*limit(?:ed)?|usage[\s_-]*limit|quota[\s_-]*(?:exceeded|exhausted|reached)|too many requests|429|capacity exhausted|overloaded_error)\b/i;

/** Extracts a rate-limit / usage-limit reason from the latest run's log lines when that run failed. */
export function detectRunRateLimitMessage(
  lines: ReadonlyArray<LogLine> | undefined,
  cardStatus?: ThreadCard["status"] | null,
  locale?: WebLocale,
): string | null {
  if (!lines || lines.length === 0) return null;
  let lastRunId: string | null = null;
  let lastRunOutcome: string | null = null;
  let lastRunReason: string | null = null;
  for (let i = lines.length - 1; i >= 0; i--) {
    const line = lines[i];
    if (line === undefined) continue;
    if (line.type === "run.finished") {
      lastRunId = line.runId;
      lastRunOutcome = line.outcome;
      lastRunReason = line.reason?.trim() || null;
      break;
    }
    if (line.type === "run.started") {
      // A newer run has started since any previous failure; don't show a stale rate-limit banner.
      return null;
    }
  }
  if (lastRunOutcome !== "failed" && cardStatus !== "failed") return null;
  if (lastRunReason && RATE_LIMIT_RE.test(lastRunReason)) {
    return lastRunReason;
  }
  if (lastRunId) {
    for (let i = lines.length - 1; i >= 0; i--) {
      const line = lines[i];
      if (line === undefined) continue;
      if (line.type === "item.completed" && line.runId === lastRunId && isKnownTurnItem(line.item)) {
        if (line.item.type === "error") {
          const failure = line.item.failure;
          const failureClass = (failure as { class?: string } | undefined)?.class ?? "";
          const failureCode = (failure as { code?: string | null } | undefined)?.code ?? "";
          const failureMsg = (failure as { message?: string } | undefined)?.message ?? "";
          if (
            failureClass === "rate_limit" ||
            failureClass === "usage_limit" ||
            RATE_LIMIT_RE.test(failureCode) ||
            RATE_LIMIT_RE.test(failureMsg)
          ) {
            return failureMsg.trim() || webT("status.rateLimit.fallbackDetail", undefined, locale);
          }
        }
      }
    }
  }
  return null;
}

export function deriveStatusBanners(input: {
  readonly connection: ConnectionState;
  readonly everConnected?: boolean | undefined;
  readonly disconnectCount?: number | undefined;
  readonly intentionallyClosed?: boolean | undefined;
  readonly demo?: string | null | undefined;
  readonly fenced?: boolean | undefined;
  readonly fencedReason?: string | null | undefined;
  readonly providerUsage?: UsageSelection | null | undefined;
  readonly usageLimitRecovery?: boolean | undefined;
  readonly lines?: ReadonlyArray<LogLine> | undefined;
  readonly cardStatus?: ThreadCard["status"] | null | undefined;
  readonly locale?: WebLocale | undefined;
}): ReadonlyArray<StatusBannerItem> {
  const locale = input.locale ?? getWebLocale();
  const items: StatusBannerItem[] = [];
  const everConnected = input.everConnected === true;
  const disconnectCount = input.disconnectCount ?? 0;

  if (input.connection === "closed") {
    if (input.intentionallyClosed === true) {
      // Clean client shutdown: do not show an alarming host-crash or reconnect banner.
    } else if (everConnected || disconnectCount > 0) {
      items.push({
        id: "host-crash",
        kind: "host-crash",
        label: webT("status.hostDisconnected.label", undefined, locale),
        detail:
          disconnectCount > 1
            ? webT("status.hostDisconnected.detailWithCount", { count: disconnectCount }, locale)
            : webT("status.hostDisconnected.detail", undefined, locale),
        urgent: true,
        recovery: "reconnect",
      });
    } else if (!input.demo) {
      items.push({
        id: "offline",
        kind: "offline",
        label: webT("status.offline.label", undefined, locale),
        detail: webT("status.offline.detail", undefined, locale),
        recovery: "reconnect",
      });
    }
  } else if (input.connection === "connecting" && everConnected) {
    items.push({
      id: "reconnecting",
      kind: "reconnecting",
      label: webT("status.reconnecting.label", undefined, locale),
      detail:
        disconnectCount > 0
          ? webT("status.reconnecting.detailWithAttempt", { count: disconnectCount }, locale)
          : webT("status.reconnecting.detail", undefined, locale),
      recovery: "reconnect",
    });
  }

  if (input.fenced && input.fencedReason === "disk_full") {
    items.push({
      id: "disk-full",
      kind: "disk-full",
      label: webT("status.diskFull.label", undefined, locale),
      detail: webT("status.diskFull.detail", undefined, locale),
      urgent: true,
      recovery: "open-storage",
    });
  } else if (input.fenced) {
    items.push({
      id: "fenced",
      kind: "fenced",
      label: webT("status.fenced.label", undefined, locale),
      detail: webT("status.fenced.detail", undefined, locale),
      urgent: true,
    });
  }

  const usageExhausted =
    input.providerUsage?.state === "value" &&
    !input.providerUsage.stale &&
    (input.providerUsage.exhausted || input.providerUsage.remainingPercent === 0);
  const runRateLimit = detectRunRateLimitMessage(input.lines, input.cardStatus, locale);

  if (usageExhausted && input.providerUsage) {
    const parsedReset = input.providerUsage.resetsAt ? Date.parse(input.providerUsage.resetsAt) : Number.NaN;
    const label = input.providerUsage.label ?? webT("status.usageLimit.defaultProvider", undefined, locale);
    const detail = Number.isFinite(parsedReset)
      ? webT(
          "status.usageLimit.detailWithReset",
          {
            label,
            resetTime: new Date(parsedReset).toLocaleString(locale),
          },
          locale,
        )
      : webT("status.usageLimit.detail", { label }, locale);
    items.push({
      id: "rate-limit-usage",
      kind: "rate-limit",
      label: webT("status.usageLimit.label", undefined, locale),
      detail,
      recovery: "switch-model",
    });
  } else if (runRateLimit && !input.usageLimitRecovery) {
    items.push({
      id: "rate-limit-run",
      kind: "rate-limit",
      label: webT("status.rateLimit.label", undefined, locale),
      detail: runRateLimit,
      recovery: "retry-or-switch",
    });
  }

  return items;
}

const RECOVERY_BUTTON_STYLE = {
  backgroundColor: "var(--goat2-bg, #FFFFFF)",
  border: "1px solid var(--goat2-card-border, #E2E2E2)",
  borderRadius: "var(--radius-mark)",
  color: "var(--goat2-ink, #111113)",
  cursor: "pointer",
  fontSize: 12,
  fontWeight: 500,
  lineHeight: "16px",
  padding: "2px 8px",
  whiteSpace: "nowrap",
} as const;

function openModelPickerForTrigger(
  event: MouseEvent<HTMLButtonElement>,
  onSwitchModel?: (() => void) | undefined,
): void {
  if (onSwitchModel) {
    onSwitchModel();
    return;
  }
  const target = event.currentTarget;
  const doc = target.ownerDocument ?? (typeof document !== "undefined" ? document : null);
  if (doc?.querySelector?.("[data-model-panel]")) {
    return;
  }
  const inSideChat = Boolean(
    target.closest?.('[data-side-chat-surface], [data-right-panel="side-chat"]'),
  );
  requestToggleModelPicker({ inSideChat, doc });
}

export function StatusBanners(props: {
  readonly items: ReadonlyArray<StatusBannerItem>;
  readonly workspace?: ReactNode;
  /** Draws a rate-limit banner with its recovery choices in place of the plain one. */
  readonly renderRateLimit?: ((item: StatusBannerItem, openPicker: (event: MouseEvent<HTMLButtonElement>) => void) => ReactNode) | undefined;
  readonly onSwitchModel?: (() => void) | undefined;
  readonly onRetry?: (() => void) | undefined;
  readonly onReconnect?: (() => void) | undefined;
  readonly onOpenStorage?: ((scopeMachine: string) => void) | undefined;
  readonly fenceMachine?: string | undefined;
}) {
  const tr = useWebT();
  if (props.items.length === 0 && !props.workspace) return null;
  const handleSwitchModel = (event: MouseEvent<HTMLButtonElement>) =>
    openModelPickerForTrigger(event, props.onSwitchModel);
  return (
    <div
      data-status-banners=""
      data-composer-lane=""
      style={{ display: "flex", flexDirection: "column", gap: 6, marginBottom: 6 }}
    >
      {props.items.map((item) => {
        if (item.kind === "rate-limit" && props.renderRateLimit) return <Fragment key={item.id}>{props.renderRateLimit(item, handleSwitchModel)}</Fragment>;
        const showRateLimitRecovery =
          item.kind === "rate-limit" ||
          item.recovery === "switch-model" ||
          item.recovery === "retry-or-switch";
        const showReconnect = item.recovery === "reconnect" && props.onReconnect !== undefined;
        const showOpenStorage = item.recovery === "open-storage" && props.onOpenStorage !== undefined;
        const row = (
          <div
            key={item.id}
            role={item.urgent ? "alert" : "status"}
            data-status-banner={item.kind}
            data-thread-fenced={item.kind === "fenced" || item.kind === "disk-full" ? "" : undefined}
            style={{
              alignItems: "flex-start",
              backgroundColor: "var(--goat2-surface-subtle, #F7F7F8)",
              border: "1px solid var(--goat2-border, #ECECEE)",
              borderRadius: "var(--radius-card)",
              boxSizing: "border-box",
              color: "var(--goat2-ink, #111113)",
              display: "flex",
              fontFamily: '"SF Pro", system-ui, sans-serif',
              fontSize: 12,
              gap: 8,
              lineHeight: "17px",
              padding: "8px 14px",
            }}
          >
            <span
              aria-hidden="true"
              style={{
                backgroundColor: item.urgent ? "var(--goat2-danger, #D83A3A)" : "var(--goat2-muted, #5E5E64)",
                borderRadius: "50%",
                flexShrink: 0,
                height: 6,
                marginTop: 5.5,
                width: 6,
              }}
            />
            <span className="[&:lang(ko)]:break-keep" style={{ minWidth: 0, flex: 1 }}>
              <strong style={{ fontWeight: 600, marginRight: 6 }}>{item.label}</strong>
              <span style={{ color: "var(--goat2-muted, #5E5E64)" }}>{item.detail}</span>
            </span>
            {showRateLimitRecovery ? (
              <span
                style={{
                  alignItems: "center",
                  display: "inline-flex",
                  flexShrink: 0,
                  gap: 6,
                }}
              >
                {props.onRetry ? (
                  <button
                    type="button"
                    data-status-banner-action="retry"
                    onClick={props.onRetry}
                    style={RECOVERY_BUTTON_STYLE}
                  >
                    {tr("status.action.retry")}
                  </button>
                ) : null}
                <button
                  type="button"
                  data-status-banner-action="switch-model"
                  onClick={handleSwitchModel}
                  style={RECOVERY_BUTTON_STYLE}
                >
                  {tr("status.action.switchModel")}
                </button>
              </span>
            ) : null}
            {showReconnect ? (
              <button
                type="button"
                data-status-banner-action="reconnect"
                onClick={props.onReconnect}
                style={RECOVERY_BUTTON_STYLE}
              >
                {tr("status.action.reconnect")}
              </button>
            ) : null}
            {showOpenStorage ? (
              <button
                type="button"
                data-status-banner-action="open-storage"
                onClick={() => props.onOpenStorage?.(props.fenceMachine ?? "")}
                style={RECOVERY_BUTTON_STYLE}
              >
                {tr("status.action.openStorage")}
              </button>
            ) : null}
          </div>
        );
        return item.kind === "disk-full" ? <DiskPressureBanner key={item.id} fence={{ machine: props.fenceMachine ?? "", row }} /> : row;
      })}
      {props.workspace}
    </div>
  );
}
