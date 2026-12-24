// Bot Inspector Activity tab section for Proactive Bot Briefings and pending channel drafts.
// Collapses completely when proactive is disabled and no briefings or pending drafts exist.
import { goatBotPreviewText } from "@goat2/client/goat-bot-preview-text";
import { useEffect, useId, useState, type ReactNode } from "react";
import type {
  ProactiveBriefing,
  ProactiveDraft,
  ProactiveStatusSnapshot,
} from "@goat2/contracts-rs";
import { useClient, useHostContext, useHostSelector } from "../../host/HostProvider.tsx";
import { useWebLocale, useWebT } from "../../i18n/index.ts";
import { HintTooltip } from "../../HintTooltip.tsx";
import { PauseIcon, PlayIcon, SettingsIcon } from "../../components/solar/index.tsx";
import { ProactiveDraftModal } from "../../bot-home/ProactiveDraftModal.tsx";
import {
  formatProactiveDateTime,
  formatProactiveTimestamp,
  runProactiveAction,
  useProactiveControls,
} from "../../bot-home/proactiveClient.ts";

const ICON_STYLE = { height: 14, width: 14 } as const;

export function ProactiveInspectorSection(): ReactNode {
  const tr = useWebT();
  const client = useClient();
  const { now } = useHostContext();
  const locale = useWebLocale();
  const titleId = useId();
  const controls = useProactiveControls();
  const connection = useHostSelector((s) => s.connection, Object.is);
  const liveStatus = useHostSelector((s) => s.state.proactiveStatus, Object.is);

  const [status, setStatus] = useState<ProactiveStatusSnapshot | null>(null);
  const [briefings, setBriefings] = useState<readonly ProactiveBriefing[]>([]);
  const [drafts, setDrafts] = useState<readonly ProactiveDraft[]>([]);
  const [running, setRunning] = useState(false);
  const [runFeedback, setRunFeedback] = useState<string | null>(null);
  const [activeDraft, setActiveDraft] = useState<ProactiveDraft | null>(null);

  const liveUnread = liveStatus?.unreadBriefings ?? -1;
  const livePending = liveStatus?.pendingDrafts ?? -1;
  const liveEnabled = liveStatus?.enabled ?? false;
  const liveLastRun = liveStatus?.lastRunAtMs ?? 0;
  const pausedSetting = controls.settings?.paused === true;
  const pausedUntilSetting = controls.settings?.pausedUntilMs;

  // oxlint-disable-next-line goat/react-effect-budget -- Load recent proactive briefings and pending drafts when connected or when live status changes.
  useEffect(() => {
    if (connection !== "open") return;
    let active = true;
    void runProactiveAction(client, { action: "list_briefings", limit: 5 }).then(
      (res) => {
        if (!active || !res.ok || !res.result) return;
        if (res.result.status) setStatus(res.result.status);
        if (res.result.briefings) setBriefings(res.result.briefings);
        if (res.result.drafts) setDrafts(res.result.drafts);
      },
      () => undefined,
    );
    return () => {
      active = false;
    };
  }, [client, connection, liveEnabled, liveUnread, livePending, liveLastRun, controls.enabled, pausedSetting, pausedUntilSetting]);

  const effectiveStatus = liveStatus ?? status;
  const enabled = controls.settings?.enabled ?? effectiveStatus?.enabled ?? false;
  const pendingDrafts = drafts.filter((d) => d.status === "pending");
  const visibleBriefings = briefings.filter((b) => b.status !== "dismissed").slice(0, 3);

  // Collapse completely when disabled and nothing exists (DESIGN.md §4.4 empty-section collapse).
  const hasItems = visibleBriefings.length > 0 || pendingDrafts.length > 0;
  if (!enabled && !hasItems) {
    return null;
  }

  const nowMs = now().getTime();
  const pausedIndefinitely = controls.settings?.paused ?? effectiveStatus?.paused ?? false;
  const pausedUntilMs = controls.settings ? controls.settings.pausedUntilMs : effectiveStatus?.pausedUntilMs;
  const isPausedUntil = pausedUntilMs !== undefined && pausedUntilMs > nowMs;
  const paused = pausedIndefinitely || isPausedUntil;
  const compact = enabled && !hasItems;
  const statusLine = !enabled
    ? tr("botHome.proactive.inspectorDisabled")
    : pausedIndefinitely
      ? tr("botHome.proactive.inspectorPaused")
      : isPausedUntil
        ? tr("botHome.proactive.inspectorPausedUntil", { time: formatProactiveTimestamp(pausedUntilMs) })
        : effectiveStatus?.nextBriefingAtMs === undefined
          ? tr("botHome.proactive.inspectorActive")
          : compact
            // One line in a narrow panel: the weekday and time of the next briefing.
            ? new Date(effectiveStatus.nextBriefingAtMs).toLocaleString(locale, {
                weekday: "short",
                hour: "2-digit",
                minute: "2-digit",
              })
            : tr("botHome.proactive.inspectorNextBriefing", {
                time: formatProactiveDateTime(effectiveStatus.nextBriefingAtMs),
              });

  const handleRunNow = async () => {
    if (running || connection !== "open") return;
    setRunning(true);
    setRunFeedback(null);
    try {
      const res = await runProactiveAction(client, { action: "run_now", forceIncludeRecent: true });
      setRunning(false);
      if (!res.ok) {
        setRunFeedback(res.errorMessage ?? tr("botHome.proactive.actionFailed"));
        return;
      }
      if (res.result?.status) setStatus(res.result.status);
      if (res.result?.runOutcome === "surfaced") {
        const count = res.result.briefings?.[0]?.items.length ?? 0;
        setRunFeedback(tr("botHome.proactive.runSurfaced", { count }));
      } else if (res.result?.runOutcome === "nothing_to_do") {
        setRunFeedback(tr("botHome.proactive.runNothingNew"));
      } else if (res.result?.runOutcome === "paused") {
        setRunFeedback(tr("botHome.proactive.inspectorPaused"));
      } else if (res.result?.message) {
        setRunFeedback(res.result.message);
      }
      const listRes = await runProactiveAction(client, { action: "list_briefings", limit: 5 });
      if (listRes.ok && listRes.result) {
        if (listRes.result.briefings) setBriefings(listRes.result.briefings);
        if (listRes.result.drafts) setDrafts(listRes.result.drafts);
      }
    } catch (err: unknown) {
      setRunning(false);
      setRunFeedback(err instanceof Error ? err.message : tr("botHome.proactive.actionFailed"));
    }
  };

  const runButton = (
    <button
      type="button"
      className="bh-section-action"
      data-proactive-inspector-run=""
      disabled={running || connection !== "open" || !enabled}
      onClick={() => void handleRunNow()}
    >
      {running
        ? tr("botHome.proactive.running")
        : compact ? tr("botHome.proactive.runNowShort") : tr("botHome.proactive.runNow")}
    </button>
  );
  const pauseLabel = paused ? tr("botHome.proactive.resume") : tr("botHome.proactive.pause4h");
  const iconButtons = (
    <span style={{ alignItems: "center", display: "inline-flex", flexShrink: 0, gap: 2 }}>
      {enabled ? (
        <HintTooltip label={pauseLabel}>
          <button
            type="button"
            className="bh-section-icon-btn"
            data-proactive-inspector-pause={paused ? "resume" : "pause"}
            aria-label={pauseLabel}
            disabled={controls.busy || connection !== "open"}
            onClick={() => void (paused ? controls.resume() : controls.pause4h())}
          >
            {paused ? <PlayIcon aria-hidden="true" style={ICON_STYLE} /> : <PauseIcon aria-hidden="true" style={ICON_STYLE} />}
          </button>
        </HintTooltip>
      ) : null}
      <HintTooltip label={tr("botHome.proactive.openSettings")}>
        <button
          type="button"
          className="bh-section-icon-btn"
          data-proactive-inspector-settings=""
          aria-label={tr("botHome.proactive.openSettings")}
          onClick={controls.openSettings}
        >
          <SettingsIcon aria-hidden="true" style={ICON_STYLE} />
        </button>
      </HintTooltip>
    </span>
  );
  const controlError = controls.error ? (
    <div role="alert" className="proactive-controls-error" style={{ fontSize: 12, lineHeight: "16px" }}>
      {controls.error}
    </div>
  ) : null;

  if (compact) {
    return (
      <section aria-label={tr("botHome.proactive.inspectorTitle")} data-inspector-section="proactive" className="bh-inspector-section">
        <div
          data-proactive-inspector-compact=""
          className="bh-tabular"
          style={{
            alignItems: "center",
            backgroundColor: "var(--surface-code-well)",
            borderRadius: 10,
            color: "var(--fg-muted)",
            display: "flex",
            flexWrap: "wrap",
            fontFamily: "var(--font-sans)",
            fontSize: 12,
            gap: 4,
            lineHeight: "16px",
            padding: "4px 6px 4px 12px",
          }}
        >
          <span data-proactive-inspector-status="" style={{ flex: "1 1 120px", minWidth: 0 }}>
            {tr("botHome.proactive.compactLine", { status: statusLine })}
          </span>
          {runButton}
          {iconButtons}
        </div>
        {runFeedback ? (
          <div role="status" data-proactive-inspector-feedback="" className="bh-group-status-bar" style={{ borderBottom: "none" }}>
            {runFeedback}
          </div>
        ) : null}
        {controlError}
      </section>
    );
  }

  return (
    <section
      aria-labelledby={titleId}
      data-inspector-section="proactive"
      className="bh-inspector-section"
    >
      <div className="bh-section-header">
        <h3 id={titleId} className="bh-section-label">
          {tr("botHome.proactive.inspectorTitle")}
        </h3>
        <span style={{ alignItems: "center", display: "inline-flex", gap: 2 }}>
          {runButton}
          {iconButtons}
        </span>
      </div>

      {controlError}

      <div
        className="bh-group-card"
        style={{
          backgroundColor: "var(--surface-code-well)",
          borderRadius: 10,
        }}
      >
        <div
          className="bh-group-status-bar bh-tabular"
          data-proactive-inspector-status=""
          style={{
            borderBottom:
              visibleBriefings.length > 0 || pendingDrafts.length > 0 || runFeedback !== null
                ? "1px solid var(--border-subtle)"
                : "none",
          }}
        >
          {statusLine}
        </div>

        {runFeedback ? (
          <div
            role="status"
            data-proactive-inspector-feedback=""
            className="bh-group-status-bar"
            style={{
              borderBottom:
                visibleBriefings.length > 0 || pendingDrafts.length > 0
                  ? "1px solid var(--border-subtle)"
                  : "none",
              color: "var(--fg-secondary)",
            }}
          >
            {runFeedback}
          </div>
        ) : null}

        {pendingDrafts.map((draft, idx) => (
          <div
            key={draft.id}
            className="bh-group-item"
            data-proactive-inspector-draft={draft.id}
            data-divider={idx > 0 ? "true" : undefined}
            style={{ gap: 6 }}
          >
            <div style={{ alignItems: "center", display: "flex", gap: 6, justifyContent: "space-between" }}>
              <span
                style={{
                  color: "var(--fg-primary)",
                  fontSize: 12,
                  fontWeight: 500,
                  lineHeight: "16px",
                  overflow: "hidden",
                  textOverflow: "ellipsis",
                  whiteSpace: "nowrap",
                }}
              >
                {tr("botHome.proactive.pendingDraftLabel", {
                  channel: draft.channelName || draft.channelId,
                })}
              </span>
              <button
                type="button"
                className="bh-button"
                data-variant="outline"
                data-proactive-review-draft={draft.id}
                onClick={() => setActiveDraft(draft)}
              >
                {tr("botHome.proactive.reviewDraft")}
              </button>
            </div>
            <div
              style={{
                color: "var(--fg-muted)",
                fontSize: 12,
                lineHeight: "16px",
                overflow: "hidden",
                textOverflow: "ellipsis",
                whiteSpace: "nowrap",
              }}
            >
              {goatBotPreviewText(draft.sourceExcerpt)}
            </div>
          </div>
        ))}

        {visibleBriefings.map((briefing, idx) => (
          <div
            key={briefing.id}
            className="bh-group-item"
            data-proactive-inspector-briefing={briefing.id}
            data-divider={idx > 0 || pendingDrafts.length > 0 ? "true" : undefined}
            style={{ gap: 2 }}
          >
            <div style={{ alignItems: "center", display: "flex", gap: 6, justifyContent: "space-between" }}>
              <span style={{ alignItems: "center", display: "inline-flex", gap: 6, minWidth: 0 }}>
                {briefing.status === "unread" ? (
                  <span
                    aria-hidden="true"
                    style={{
                      backgroundColor: "var(--blue, var(--goat2-accent-blue, #0169CC))",
                      borderRadius: 999,
                      flexShrink: 0,
                      height: 6,
                      width: 6,
                    }}
                  />
                ) : null}
                <span
                  style={{
                    color: "var(--fg-primary)",
                    fontSize: 12,
                    fontWeight: 500,
                    lineHeight: "16px",
                    overflow: "hidden",
                    textOverflow: "ellipsis",
                    whiteSpace: "nowrap",
                  }}
                >
                  {briefing.title}
                </span>
              </span>
              <span
                className="bh-tabular"
                style={{
                  color: "var(--fg-faint)",
                  flexShrink: 0,
                  fontSize: 12,
                  lineHeight: "16px",
                }}
              >
                {formatProactiveTimestamp(briefing.createdAtMs)}
              </span>
            </div>
            <div
              style={{
                color: "var(--fg-muted)",
                fontSize: 12,
                lineHeight: "16px",
                overflow: "hidden",
                textOverflow: "ellipsis",
                whiteSpace: "nowrap",
              }}
            >
              {goatBotPreviewText(briefing.summary)}
            </div>
          </div>
        ))}
      </div>

      {activeDraft ? (
        <ProactiveDraftModal
          draft={activeDraft}
          onClose={() => setActiveDraft(null)}
          onResolved={(resolved, nextStatus) => {
            if (nextStatus) setStatus(nextStatus);
            if (resolved) {
              setDrafts((prev) =>
                prev.map((d) => (d.id === resolved.id ? resolved : d)),
              );
            }
          }}
        />
      ) : null}
    </section>
  );
}

export default ProactiveInspectorSection;
