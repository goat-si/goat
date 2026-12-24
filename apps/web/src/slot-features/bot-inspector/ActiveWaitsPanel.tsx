import { useId, useState, useSyncExternalStore, type ReactNode } from "react";
import { HintTooltip } from "../../HintTooltip.tsx";
import "../../bot-home/botHome.css";
import { useHostSelector, useOptionalHostClient, useOptionalHostNow } from "../../host/HostProvider.tsx";
import { useWebT, type WebTranslationKey, type WebTranslationVars } from "../../i18n/index.ts";
import { HostErrorText } from "../../i18n/HostErrorText.tsx";
import { shortTime } from "../../lib/format.ts";
import { useLatestRef } from "../../lib/useLatest.ts";
import { visibleInterval } from "../../lib/visibleInterval.ts";
import { overviewConnection, type OverviewConnection } from "../../bot-home/taskListState.ts";
import type { BotPendingWakeItem, BotWaitItem } from "@goat2/contracts-rs";
import {
  cleanWaitText,
  createBotWaitsResource,
  createHostBotWaitsStore,
  sanitizeWaitTarget,
  truncateWaitTarget,
  type BotWaitsCancelResult,
  type BotWaitsStorePort,
} from "./activeWaitsClient.ts";

/** The host pushes no wait events, so a visible card asks again this often and when the window is shown again. */
export const ACTIVE_WAITS_REFRESH_MS = 30_000;

type WebTranslate = (key: WebTranslationKey, vars?: WebTranslationVars) => string;

const PRIMARY_TEXT = {
  color: "var(--fg-primary)",
  fontSize: 12,
  fontWeight: 600,
  lineHeight: "16px",
} as const;

const MUTED_TEXT = {
  color: "var(--fg-muted)",
  fontSize: 12,
  lineHeight: "16px",
} as const;

const FAINT_TEXT = {
  color: "var(--fg-faint)",
  fontSize: 12,
  lineHeight: "16px",
} as const;

const DANGER_TEXT = {
  color: "var(--signal-danger)",
  fontSize: 12,
  lineHeight: "16px",
} as const;

export interface ActiveWaitsPanelProps {
  readonly store: BotWaitsStorePort;
  readonly botId: string | null;
  readonly connection: OverviewConnection;
  readonly now: () => Date;
  readonly onOpenThread?: (threadId: string) => void;
  readonly variant?: "inspector" | "panel";
  readonly collapseWhenEmpty?: boolean;
}

function waitKindKey(kind: string): WebTranslationKey {
  switch (kind) {
    case "url_contains":
      return "botHome.waits.kind.url_contains";
    case "url_missing":
      return "botHome.waits.kind.url_missing";
    case "file_exists":
      return "botHome.waits.kind.file_exists";
    case "file_missing":
      return "botHome.waits.kind.file_missing";
    case "file_changed":
      return "botHome.waits.kind.file_changed";
    case "process_gone":
      return "botHome.waits.kind.process_gone";
    case "thread_idle":
      return "botHome.waits.kind.thread_idle";
    default:
      return "botHome.waits.kind.unknown";
  }
}

function waitIconKind(kind: string): string {
  switch (kind) {
    case "url_contains":
    case "url_missing":
    case "file_exists":
    case "file_missing":
    case "file_changed":
    case "process_gone":
    case "thread_idle":
      return kind;
    default:
      return "unknown";
  }
}

function formatWhen(iso: string | undefined, now: Date): string {
  if (!iso) return "";
  const ms = Date.parse(iso);
  if (!Number.isFinite(ms)) return "";
  return shortTime(iso, now);
}

function scopedItems<T extends { readonly botId: string }>(items: readonly T[], botId: string | null): readonly T[] {
  const scope = botId?.trim() ?? "";
  return scope ? items.filter((item) => item.botId === scope) : items;
}

function GlyphPaths({ kind }: { readonly kind: string }): ReactNode {
  switch (kind) {
    case "url_contains":
      return (
        <>
          <circle cx="12" cy="12" r="8" />
          <path d="M4 12h16" />
          <path d="M12 4c2.4 2.2 2.4 13.6 0 16" />
          <path d="M12 4c-2.4 2.2-2.4 13.6 0 16" />
        </>
      );
    case "url_missing":
      return (
        <>
          <circle cx="12" cy="12" r="8" />
          <path d="M4 12h16" />
          <path d="M6 6l12 12" />
        </>
      );
    case "file_exists":
      return (
        <>
          <path d="M14 3.5H7a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8.5z" />
          <path d="M14 3.5v5h5" />
          <path d="M12 12.5v5M9.5 15h5" />
        </>
      );
    case "file_missing":
      return (
        <>
          <path d="M14 3.5H7a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8.5z" />
          <path d="M14 3.5v5h5" />
          <path d="M9.5 15h5" />
        </>
      );
    case "file_changed":
      return (
        <>
          <path d="M14 3.5H7a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8.5z" />
          <path d="M14 3.5v5h5" />
          <path d="M9 15h5.5" />
          <path d="M12.5 13l2 2-2 2" />
        </>
      );
    case "process_gone":
      return (
        <>
          <rect x="4" y="4.5" width="10" height="10" rx="2" />
          <path d="M13 14.5L19.5 19" />
          <path d="M15.5 19H19.5V15" />
        </>
      );
    case "thread_idle":
      return (
        <>
          <path d="M5 8h14" />
          <path d="M5 12h8" />
          <path d="M5 16h4" />
          <path d="M15.5 15.2l1.6 1.6 3.2-3.4" />
        </>
      );
    default:
      return (
        <>
          <circle cx="12" cy="12" r="8" />
          <circle cx="12" cy="12" r="1.2" fill="currentColor" stroke="none" />
        </>
      );
  }
}

function WaitGlyph({ kind }: { readonly kind: string }) {
  const icon = waitIconKind(kind);
  return (
    <svg
      width={16}
      height={16}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth={1.75}
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
      focusable="false"
      data-wait-icon={icon}
      style={{ color: "var(--fg-muted)", flexShrink: 0 }}
    >
      <GlyphPaths kind={icon} />
    </svg>
  );
}

function RefreshGlyph() {
  return (
    <svg
      width={13}
      height={13}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth={1.75}
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
      focusable="false"
    >
      <path d="M20 12a8 8 0 1 1-2.34-5.66" />
      <path d="M20 4.5v4h-4" />
    </svg>
  );
}

function WaitsSkeleton({ label }: { readonly label: string }) {
  return (
    <div className="bh-group-card" data-waits-loading="" role="status" aria-label={label} aria-busy="true">
      {[0, 1].map((row) => (
        <div key={row} aria-hidden="true" className="bh-group-item" data-divider={row > 0 ? "true" : undefined} style={{ gap: 6 }}>
          <span style={{ backgroundColor: "var(--border-subtle)", borderRadius: "max(0px, calc(var(--radius-mark) - 2px))", display: "block", height: 12, width: row === 0 ? "64%" : "48%" }} />
          <span style={{ backgroundColor: "var(--border-subtle)", borderRadius: "max(0px, calc(var(--radius-mark) - 2px))", display: "block", height: 12, width: "34%" }} />
        </div>
      ))}
    </div>
  );
}

function StatusCard({ marker, role, children }: { readonly marker: string; readonly role: "status" | "alert"; readonly children: ReactNode }) {
  return (
    <div className="bh-group-card">
      <div data-waits-status={marker} role={role} className="bh-group-empty" style={MUTED_TEXT}>
        {children}
      </div>
    </div>
  );
}

function TargetLine({ kind, target }: { readonly kind: string; readonly target: string }) {
  const sanitized = sanitizeWaitTarget(kind, target);
  if (!sanitized) return null;
  const shown = truncateWaitTarget(sanitized);
  const truncated = shown !== sanitized;
  return (
    <HintTooltip label={truncated ? sanitized : false} describe={truncated}>
      <span
        data-wait-target=""
        data-wait-target-full={sanitized}
        className="bh-tabular"
        style={{ ...MUTED_TEXT, maxWidth: "100%", overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}
      >
        {shown}
      </span>
    </HintTooltip>
  );
}

function WaitSource({
  workerThreadId,
  workerLabel,
  botLabel,
  onOpenThread,
}: {
  readonly workerThreadId: string | undefined;
  readonly workerLabel: string;
  readonly botLabel: string;
  readonly onOpenThread?: (threadId: string) => void;
}) {
  if (workerThreadId) {
    if (onOpenThread) {
      return (
        <button
          type="button"
          className="bh-fact-button"
          data-wait-source="worker"
          onClick={() => onOpenThread(workerThreadId)}
        >
          {workerLabel}
        </button>
      );
    }
    return (
      <span className="bh-fact" data-wait-source="worker">
        {workerLabel}
      </span>
    );
  }
  return (
    <span className="bh-fact" data-wait-source="bot">
      {botLabel}
    </span>
  );
}

function WaitRow({
  wait,
  open,
  cancelling,
  cancelError,
  now,
  tr,
  onCancel,
  onOpenThread,
}: {
  readonly wait: BotWaitItem;
  readonly open: boolean;
  readonly cancelling: boolean;
  readonly cancelError: string | null;
  readonly now: Date;
  readonly tr: WebTranslate;
  readonly onCancel: (waitId: string) => void;
  readonly onOpenThread?: (threadId: string) => void;
}) {
  const kindText = tr(waitKindKey(wait.kind));
  const labelText = wait.label ? cleanWaitText(wait.label) : "";
  const sanitized = sanitizeWaitTarget(wait.kind, wait.target);
  const shown = truncateWaitTarget(sanitized);
  const ariaTarget = labelText || kindText || shown;
  const expires = formatWhen(wait.expiresAt, now);
  const nextCheck = formatWhen(wait.nextPollAt, now);
  const lastError = wait.lastError ? cleanWaitText(wait.lastError) : "";
  return (
    <li data-wait-row={wait.waitId} className="bh-group-item" style={{ gap: 6 }}>
      <div style={{ alignItems: "flex-start", display: "flex", gap: 10, minWidth: 0 }}>
        <span style={{ paddingTop: 1 }}>
          <WaitGlyph kind={wait.kind} />
        </span>
        <span style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", gap: 4, minWidth: 0 }}>
          {labelText ? (
            <span data-wait-label="" style={PRIMARY_TEXT}>
              {labelText}
            </span>
          ) : null}
          {labelText ? null : (
            <span data-wait-kind-label="" style={PRIMARY_TEXT}>
              {kindText}
            </span>
          )}
          <span data-wait-facts="" style={{ ...MUTED_TEXT, alignItems: "center", display: "flex", flexWrap: "wrap", gap: 6, minWidth: 0 }}>
            {labelText ? (
              <>
                <span data-wait-kind-label="" className="bh-fact">
                  {kindText}
                </span>
                <span aria-hidden="true">·</span>
              </>
            ) : null}
            <WaitSource
              workerThreadId={wait.workerThreadId}
              workerLabel={tr("botHome.waits.sourceWorker")}
              botLabel={tr("botHome.waits.sourceBot")}
              {...(onOpenThread ? { onOpenThread } : {})}
            />
          </span>
          <TargetLine kind={wait.kind} target={wait.target} />
          <span style={{ alignItems: "center", display: "flex", flexWrap: "wrap", gap: 6, minWidth: 0 }}>
            {expires ? (
              <span data-wait-expiry="" className="bh-tabular" style={FAINT_TEXT}>
                {tr("botHome.waits.expiresAt", { time: expires })}
              </span>
            ) : null}
            {nextCheck ? (
              <span data-wait-next="" className="bh-tabular" style={FAINT_TEXT}>
                {tr("botHome.waits.nextCheck", { time: nextCheck })}
              </span>
            ) : null}
          </span>
        </span>
        <button
          type="button"
          className="bh-button"
          data-variant="quiet"
          data-wait-cancel=""
          data-waits-cancelling={cancelling ? "true" : undefined}
          disabled={!open || cancelling}
          aria-busy={cancelling || undefined}
          aria-label={tr("botHome.waits.cancelAria", { target: ariaTarget })}
          onClick={() => onCancel(wait.waitId)}
        >
          {cancelling ? tr("botHome.waits.cancelling") : tr("botHome.waits.cancel")}
        </button>
      </div>
      {lastError ? (
        <div role="alert" data-wait-error="" style={{ ...DANGER_TEXT, paddingLeft: 26 }}>
          {tr("botHome.waits.lastErrorPrefix")} {truncateWaitTarget(lastError, 180)}
        </div>
      ) : null}
      {cancelError ? (
        <div role="alert" data-wait-cancel-error="" style={{ ...DANGER_TEXT, paddingLeft: 26 }}>
          {cancelError}
        </div>
      ) : null}
    </li>
  );
}

function WakeRow({ wake, now, tr }: { readonly wake: BotPendingWakeItem; readonly now: Date; readonly tr: WebTranslate }) {
  const fired = formatWhen(wake.firedAt, now);
  const labelText = wake.label ? cleanWaitText(wake.label) : "";
  return (
    <li data-pending-wake={wake.waitId} className="bh-group-item" data-divider="true" style={{ gap: 4 }}>
      <span style={{ alignItems: "center", display: "flex", gap: 8, minWidth: 0 }}>
        <WaitGlyph kind={wake.kind} />
        <span data-pending-kind="" style={PRIMARY_TEXT}>
          {tr(waitKindKey(wake.kind))}
        </span>
      </span>
      {labelText ? (
        <span data-pending-label="" style={MUTED_TEXT}>
          {labelText}
        </span>
      ) : null}
      <span data-pending-reason="" style={MUTED_TEXT}>
        {cleanWaitText(wake.reason)}
      </span>
      <span style={{ alignItems: "center", display: "flex", flexWrap: "wrap", gap: 6 }}>
        <span data-pending-attempts="" className="bh-tabular" style={FAINT_TEXT}>
          {tr("botHome.waits.pendingWakeAttempts", { count: wake.attempts })}
        </span>
        {fired ? (
          <span data-pending-fired="" className="bh-tabular" style={FAINT_TEXT}>
            {fired}
          </span>
        ) : null}
      </span>
      <TargetLine kind={wake.kind} target={wake.target} />
    </li>
  );
}

function retainSet(prev: ReadonlySet<string>, ids: ReadonlySet<string>): ReadonlySet<string> {
  let changed = false;
  const next = new Set<string>();
  for (const id of prev) {
    if (ids.has(id)) next.add(id);
    else changed = true;
  }
  return changed ? next : prev;
}

function retainMap(prev: ReadonlyMap<string, string>, ids: ReadonlySet<string>): ReadonlyMap<string, string> {
  let changed = false;
  const next = new Map<string, string>();
  for (const [id, value] of prev) {
    if (ids.has(id)) next.set(id, value);
    else changed = true;
  }
  return changed ? next : prev;
}

export function ActiveWaitsPanel({
  store,
  botId,
  connection,
  now,
  onOpenThread,
  variant,
  collapseWhenEmpty,
}: ActiveWaitsPanelProps) {
  const tr = useWebT();
  const titleId = useId();
  const [cancelling, setCancelling] = useState<ReadonlySet<string>>(() => new Set());
  const [cancelErrors, setCancelErrors] = useState<ReadonlyMap<string, string>>(() => new Map());
  const open = connection === "open";
  const mode = variant ?? "inspector";
  const collapseEmpty = collapseWhenEmpty ?? mode === "inspector";
  const [bound, setBound] = useState(() => ({
    store,
    botId,
    open,
    resource: createBotWaitsResource(store, botId, open, (cb) => visibleInterval(cb, ACTIVE_WAITS_REFRESH_MS)),
  }));
  if (bound.store !== store || bound.botId !== botId || bound.open !== open) {
    const scopeChanged = bound.store !== store || bound.botId !== botId;
    const prevSnapshot = bound.resource.getSnapshot();
    const carrySnapshot = !scopeChanged && prevSnapshot.kind === "ready" ? prevSnapshot : undefined;
    setBound({
      store,
      botId,
      open,
      resource: createBotWaitsResource(
        store,
        botId,
        open,
        (cb) => visibleInterval(cb, ACTIVE_WAITS_REFRESH_MS),
        carrySnapshot,
      ),
    });
    if (scopeChanged) {
      setCancelling(new Set());
      setCancelErrors(new Map());
    }
  }
  const load = useSyncExternalStore(bound.resource.subscribe, bound.resource.getSnapshot);
  const storeRef = useLatestRef(store);
  const resourceRef = useLatestRef(bound.resource);

  const ready = load.kind === "ready" ? load : null;
  const waits = ready ? scopedItems(ready.waits, botId) : [];
  const pending = ready ? scopedItems(ready.pendingWakes, botId) : [];
  const hasRows = waits.length > 0 || pending.length > 0;
  if (collapseEmpty && ready !== null && !hasRows && open) return null;
  // A host without waits has none to show either; the panel variant still says why.
  if (collapseEmpty && load.kind === "unavailable" && open) return null;

  const nowDate = now();
  const cancel = (waitId: string) => {
    setCancelling((prev) => {
      const next = new Set(prev);
      next.add(waitId);
      return next;
    });
    setCancelErrors((prev) => {
      if (!prev.has(waitId)) return prev;
      const next = new Map(prev);
      next.delete(waitId);
      return next;
    });
    const sentTo = storeRef.current;
    resourceRef.current.beginCancel();
    sentTo
      .cancelWait(waitId)
      .then((result: BotWaitsCancelResult) => {
        if (storeRef.current !== sentTo) return;
        setCancelling((prev) => {
          if (!prev.has(waitId)) return prev;
          const next = new Set(prev);
          next.delete(waitId);
          return next;
        });
        if (result.ok) {
          resourceRef.current.removeWait(result.waitId);
          return;
        }
        const reason = result.message && result.message.trim().length > 0 ? result.message : result.kind;
        setCancelErrors((prev) => new Map(prev).set(waitId, tr("botHome.waits.cancelFailed", { reason })));
      })
      .catch((error: unknown) => {
        if (storeRef.current !== sentTo) return;
        setCancelling((prev) => {
          if (!prev.has(waitId)) return prev;
          const next = new Set(prev);
          next.delete(waitId);
          return next;
        });
        const reason = error instanceof Error && error.message.trim().length > 0 ? error.message : "error";
        setCancelErrors((prev) => new Map(prev).set(waitId, tr("botHome.waits.cancelFailed", { reason })));
      });
  };

  let body: ReactNode;
  if (ready && (open || hasRows)) {
    body = hasRows ? (
      <div className="bh-group-card">
        {!open && connection === "offline" ? (
          <div data-waits-offline="" role="status" className="bh-group-status-bar" style={MUTED_TEXT}>
            {tr("botHome.waits.offline")}
          </div>
        ) : null}
        {waits.length > 0 ? (
          <ul data-waits-list="" className="bh-group-list">
            {waits.map((wait) => (
              <WaitRow
                key={wait.waitId}
                wait={wait}
                open={open}
                cancelling={cancelling.has(wait.waitId)}
                cancelError={cancelErrors.get(wait.waitId) ?? null}
                now={nowDate}
                tr={tr}
                onCancel={cancel}
                {...(onOpenThread ? { onOpenThread } : {})}
              />
            ))}
          </ul>
        ) : null}
        {pending.length > 0 ? (
          <>
            <div data-pending-wakes="" className="bh-group-status-bar" style={{ ...MUTED_TEXT, alignItems: "center", display: "flex", gap: 6 }}>
              <span aria-hidden="true" style={{ backgroundColor: "var(--goat2-status-info)", borderRadius: 999, flexShrink: 0, height: 6, width: 6 }} />
              {tr("botHome.waits.pendingWakesHeading", { count: pending.length })}
            </div>
            <ul data-pending-wakes-list="" className="bh-group-list">
              {pending.map((wake) => (
                <WakeRow key={wake.waitId} wake={wake} now={nowDate} tr={tr} />
              ))}
            </ul>
          </>
        ) : null}
      </div>
    ) : (
      <StatusCard marker="empty" role="status">
        <span data-waits-empty="">{tr("botHome.waits.empty")}</span>
      </StatusCard>
    );
  } else if (!open && connection === "offline") {
    body = (
      <StatusCard marker="offline" role="status">
        <span data-waits-offline="">{tr("botHome.waits.offline")}</span>
      </StatusCard>
    );
  } else if (load.kind === "unavailable") {
    body = (
      <StatusCard marker="unavailable" role="status">
        <span data-waits-unavailable="">{tr("botHome.waits.unavailable")}</span>
      </StatusCard>
    );
  } else if (load.kind === "error") {
    body = (
      <StatusCard marker="error" role="alert">
        <span style={{ display: "flex", flexDirection: "column", minWidth: 0 }}>
          <span data-waits-error="" style={{ color: "var(--fg-primary)" }}>
            {tr("botHome.waits.error")}
          </span>
          {load.message ? (
            <span data-waits-error-reason="" style={{ overflowWrap: "anywhere" }}>
              <HostErrorText message={load.message} />
            </span>
          ) : null}
        </span>
        <button type="button" className="bh-button" data-variant="outline" data-waits-retry="" onClick={() => bound.resource.reload()}>
          {tr("botHome.waits.retry")}
        </button>
      </StatusCard>
    );
  } else {
    body = <WaitsSkeleton label={tr("botHome.waits.loading")} />;
  }

  return (
    <section aria-labelledby={titleId} aria-busy={load.kind === "loading" || undefined} data-active-waits="" data-variant={mode} data-waits-state={load.kind} className="bh-inspector-section">
      <div className="bh-section-header">
        <span className="bh-section-head-left">
          <h3 id={titleId} className="bh-section-label" style={{ color: "var(--fg-muted)" }}>
            {tr("botHome.waits.title")}
          </h3>
          {waits.length > 0 ? (
            <span className="bh-section-count" data-waits-count="">
              {waits.length}
            </span>
          ) : null}
        </span>
        <button
          type="button"
          className="bh-section-icon-btn"
          data-waits-refresh=""
          aria-label={tr("botHome.waits.refresh")}
          disabled={!open}
          onClick={() => bound.resource.reload()}
        >
          <RefreshGlyph />
        </button>
      </div>
      {body}
    </section>
  );
}

/** The inspector card on the live host. One store per client, remounted when the client or bot changes. */
export function HostActiveWaitsPanel({
  botId,
  onOpenThread,
  variant,
  collapseWhenEmpty,
}: {
  readonly botId: string | null;
  readonly onOpenThread?: (threadId: string) => void;
  readonly variant?: "inspector" | "panel";
  readonly collapseWhenEmpty?: boolean;
}) {
  const client = useOptionalHostClient();
  const now = useOptionalHostNow();
  const [bound, setBound] = useState(() => ({
    client,
    botId,
    store: createHostBotWaitsStore(client),
    generation: 0,
  }));
  if (bound.client !== client || bound.botId !== botId) {
    setBound({ client, botId, store: createHostBotWaitsStore(client), generation: bound.generation + 1 });
  }
  const connection = useHostSelector(
    (snapshot) => overviewConnection({ connection: snapshot.connection, everConnected: snapshot.everConnected === true, fromCache: snapshot.fromCache }),
    Object.is,
  );
  return (
    <ActiveWaitsPanel
      key={bound.generation + ":" + (botId ?? "")}
      store={bound.store}
      botId={botId}
      connection={connection}
      now={now}
      {...(onOpenThread ? { onOpenThread } : {})}
      {...(variant !== undefined ? { variant } : {})}
      {...(collapseWhenEmpty !== undefined ? { collapseWhenEmpty } : {})}
    />
  );
}

export default HostActiveWaitsPanel;
