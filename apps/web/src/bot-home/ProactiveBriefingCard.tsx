// Quiet monochrome Proactive Briefing & Contextual Nudge card mounted above the composer in BotChat.
// Renders only when the active main bot has an unread briefing. Neutral controls. Colour is only the
// unread dot (--signal-unread) and external links (--fg-link) (DESIGN.md FE-COLOR-RESTRAINT-01).
import { SummaryPreview } from "../CardPreview.tsx";
import { lazy, Suspense, useEffect, useState, type ReactNode } from "react";
import type {
  ProactiveBriefing,
  ProactiveBriefingItem,
  ProactiveDraft,
  ProactiveStatusSnapshot,
} from "@goat2/contracts-rs";
import { computeProactiveSnoozeUntilMs, type ProactiveSnoozePreset } from "@goat2/client";
import { useClient, useHostContext, useHostSelector } from "../host/HostProvider.tsx";
import "../i18n/groups/bot.ts";
import { useWebT } from "../i18n/index.ts";
import { localizeHostError } from "../i18n/hostErrors.ts";
import { useNavigate } from "~/npm-shims/tanstack-react-router.tsx";
import { ProactiveControlRow } from "./ProactiveControls.tsx";
import {
  proactiveSourceLabelKey,
  runProactiveAction,
} from "./proactiveClient.ts";

// Opens on a click, so the bot chat's first frame does not carry it.
const ProactiveDraftModal = lazy(() => import("./ProactiveDraftModal.tsx").then((module) => ({ default: module.ProactiveDraftModal })));

export interface ProactiveBriefingCardProps {
  readonly onOpenThread: (threadId: string) => void;
}

const SNOOZE_PRESETS: readonly ProactiveSnoozePreset[] = ["1h", "4h", "tomorrow_morning"];
const COLLAPSED_ITEMS = 3;

function isSafeHttpUrl(url: string | undefined): url is string {
  return typeof url === "string" && /^https?:\/\//iu.test(url.trim());
}

/** The settings page and section a host's link names, or null for anything else. */
function settingsTarget(link: string | undefined): { readonly to: string; readonly hash?: string } | null {
  const [, to, hash] = /^(\/settings\/[a-z-]+)(?:#([a-z-]+))?$/u.exec(link ?? "") ?? [];
  if (to === undefined) return null;
  return hash === undefined ? { to } : { to, hash };
}

function isPullRequestUrl(url: string): boolean {
  return /\/(?:pull|merge_requests|pull-requests)\/\d+/iu.test(url);
}

export function ProactiveBriefingCard({ onOpenThread }: ProactiveBriefingCardProps): ReactNode {
  const tr = useWebT();
  const client = useClient();
  const { now } = useHostContext();
  const navigate = useNavigate();
  const connection = useHostSelector((s) => s.connection, Object.is);
  const proactiveStatus = useHostSelector((s) => s.state.proactiveStatus, Object.is);

  const [fetchedBriefing, setFetchedBriefing] = useState<ProactiveBriefing | null>(null);
  const [draftsById, setDraftsById] = useState<Readonly<Record<string, ProactiveDraft>>>({});
  const [dismissedIds, setDismissedIds] = useState<ReadonlySet<string>>(() => new Set());
  const [hiddenCauses, setHiddenCauses] = useState<ReadonlySet<string>>(() => new Set());
  const [provenanceOpen, setProvenanceOpen] = useState(false);
  const [snoozeOpenKey, setSnoozeOpenKey] = useState<string | null>(null);
  const [activeDraft, setActiveDraft] = useState<ProactiveDraft | null>(null);
  const [busyKey, setBusyKey] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [expandedId, setExpandedId] = useState<string | null>(null);
  // A briefing this card marked read by opening one of its items stays up, so the other items remain reachable.
  const [openedBriefing, setOpenedBriefing] = useState<ProactiveBriefing | null>(null);

  const statusBriefingId = proactiveStatus?.latestBriefing?.id ?? null;
  const statusBriefingStatus = proactiveStatus?.latestBriefing?.status ?? null;
  const statusPendingDrafts = proactiveStatus?.pendingDrafts ?? 0;

  // oxlint-disable-next-line goat/react-effect-budget -- Hydrate unread briefings and pending drafts from host on connect or status snapshot updates.
  useEffect(() => {
    if (connection !== "open") return;
    let active = true;
    void runProactiveAction(client, { action: "list_briefings", limit: 10 }).then(
      (res) => {
        if (!active || !res.ok || !res.result) return;
        const unread =
          res.result.briefings?.find((entry) => entry.status === "unread") ?? null;
        setFetchedBriefing(unread);
        if (res.result.drafts) {
          const map: Record<string, ProactiveDraft> = {};
          for (const d of res.result.drafts) {
            map[d.id] = d;
          }
          setDraftsById(map);
        }
      },
      () => undefined,
    );
    return () => {
      active = false;
    };
  }, [client, connection, statusBriefingId, statusBriefingStatus, statusPendingDrafts]);

  const statusLatest =
    proactiveStatus?.latestBriefing?.status === "unread"
      ? proactiveStatus.latestBriefing
      : null;
  const fetchedSuperseded =
    fetchedBriefing !== null &&
    proactiveStatus?.latestBriefing?.id === fetchedBriefing.id &&
    proactiveStatus.latestBriefing.status !== "unread";
  const unreadBriefing = statusLatest ?? (fetchedSuperseded || fetchedBriefing?.status !== "unread" ? null : fetchedBriefing);
  const briefing = unreadBriefing ?? openedBriefing;

  if (!briefing || dismissedIds.has(briefing.id)) {
    return null;
  }

  const visibleItems = briefing.items.filter((item) => !hiddenCauses.has(item.causeKey));
  if (visibleItems.length === 0) {
    return null;
  }
  const expanded = expandedId === briefing.id;
  const shownItems = expanded ? visibleItems : visibleItems.slice(0, COLLAPSED_ITEMS);
  const foldedCount = visibleItems.length - COLLAPSED_ITEMS;

  const markRead = async () => {
    setOpenedBriefing({ ...briefing, status: "read" });
    if (briefing.status !== "unread") return;
    setError(null);
    try {
      const res = await runProactiveAction(client, { action: "mark_briefing_read", briefingId: briefing.id });
      if (!res.ok) setError(res.errorMessage ?? tr("botHome.proactive.actionFailed"));
    } catch (err: unknown) {
      setError(err instanceof Error ? localizeHostError(err.message) : tr("botHome.proactive.actionFailed"));
    }
  };

  const handleDismiss = async () => {
    if (busyKey !== null) return;
    setBusyKey("dismiss");
    setError(null);
    try {
      const res = await runProactiveAction(client, {
        action: "dismiss_briefing",
        briefingId: briefing.id,
      });
      setBusyKey(null);
      if (!res.ok) {
        setError(res.errorMessage ?? tr("botHome.proactive.actionFailed"));
        return;
      }
      setDismissedIds((prev) => new Set(prev).add(briefing.id));
      // An older briefing kept up after opening an item must not come back once a newer one is dismissed.
      setOpenedBriefing(null);
    } catch (err: unknown) {
      setBusyKey(null);
      setError(err instanceof Error ? localizeHostError(err.message) : tr("botHome.proactive.actionFailed"));
    }
  };

  const handleSnooze = async (item: ProactiveBriefingItem, preset: ProactiveSnoozePreset) => {
    if (busyKey !== null) return;
    setBusyKey(`snooze:${item.causeKey}`);
    setError(null);
    try {
      const untilMs = computeProactiveSnoozeUntilMs(now().getTime(), preset);
      const res = await runProactiveAction(client, {
        action: "snooze_item",
        causeKey: item.causeKey,
        untilMs,
      });
      setBusyKey(null);
      if (!res.ok) {
        setError(res.errorMessage ?? tr("botHome.proactive.actionFailed"));
        return;
      }
      setSnoozeOpenKey(null);
      setHiddenCauses((prev) => new Set(prev).add(item.causeKey));
    } catch (err: unknown) {
      setBusyKey(null);
      setError(err instanceof Error ? localizeHostError(err.message) : tr("botHome.proactive.actionFailed"));
    }
  };

  const handleMute = async (item: ProactiveBriefingItem) => {
    if (busyKey !== null) return;
    setBusyKey(`mute:${item.causeKey}`);
    setError(null);
    try {
      const res = await runProactiveAction(client, {
        action: "mute_source",
        kind: item.sourceKind,
        sourceId: item.muteSourceId,
        muted: true,
      });
      setBusyKey(null);
      if (!res.ok) {
        setError(res.errorMessage ?? tr("botHome.proactive.actionFailed"));
        return;
      }
      setHiddenCauses((prev) => {
        const next = new Set(prev);
        for (const entry of briefing.items) {
          if (entry.muteSourceId === item.muteSourceId) next.add(entry.causeKey);
        }
        return next;
      });
    } catch (err: unknown) {
      setBusyKey(null);
      setError(err instanceof Error ? localizeHostError(err.message) : tr("botHome.proactive.actionFailed"));
    }
  };

  const handleOpenDraft = async (draftId: string) => {
    const cached = draftsById[draftId];
    if (cached) {
      setActiveDraft(cached);
      return;
    }
    if (busyKey !== null) return;
    setBusyKey(`draft:${draftId}`);
    setError(null);
    try {
      const res = await runProactiveAction(client, { action: "list_briefings", limit: 20 });
      setBusyKey(null);
      if (!res.ok) {
        setError(res.errorMessage ?? tr("botHome.proactive.actionFailed"));
        return;
      }
      const drafts = res.result?.drafts ?? [];
      const map: Record<string, ProactiveDraft> = {};
      for (const d of drafts) map[d.id] = d;
      setDraftsById(map);
      const found = map[draftId];
      if (!found) {
        setError(tr("botHome.proactive.draftUnavailable"));
        return;
      }
      setActiveDraft(found);
    } catch (err: unknown) {
      setBusyKey(null);
      setError(err instanceof Error ? localizeHostError(err.message) : tr("botHome.proactive.actionFailed"));
    }
  };

  const handleDraftResolved = (
    resolved: ProactiveDraft | null,
    _status?: ProactiveStatusSnapshot,
  ) => {
    if (!resolved) return;
    setDraftsById((prev) => ({ ...prev, [resolved.id]: resolved }));
  };

  const snoozePresetLabel = (preset: ProactiveSnoozePreset): string => {
    if (preset === "1h") return tr("botHome.proactive.snooze1h");
    if (preset === "4h") return tr("botHome.proactive.snooze4h");
    return tr("botHome.proactive.snoozeTomorrow");
  };

  return (
    <div
      data-proactive-briefing-card={briefing.id}
      data-composer-lane=""
      style={{ paddingBottom: 8 }}
    >
      <section
        aria-label={briefing.title}
        style={{
          backgroundColor: "var(--surface-code-well)",
          border: "1px solid var(--border-subtle)",
          borderRadius: "var(--radius-card)",
          boxSizing: "border-box",
          color: "var(--fg-primary)",
          display: "flex",
          flexDirection: "column",
          fontFamily: "var(--font-sans)",
          overflow: "hidden",
        }}
      >
        <div
          style={{
            alignItems: "flex-start",
            display: "flex",
            flexWrap: "wrap",
            gap: 8,
            justifyContent: "space-between",
            padding: "10px 12px",
          }}
        >
          <div style={{ display: "flex", flex: "1 1 240px", flexDirection: "column", gap: 2, minWidth: 0 }}>
            <div style={{ alignItems: "center", display: "flex", gap: 7, minWidth: 0 }}>
              {briefing.status === "unread" ? (
                <span
                  aria-hidden="true"
                  data-proactive-unread-dot=""
                  style={{
                    backgroundColor: "var(--signal-unread)",
                    borderRadius: 999,
                    flexShrink: 0,
                    height: 7,
                    width: 7,
                  }}
                />
              ) : null}
              <h3
                style={{
                  color: "var(--fg-primary)",
                  fontSize: 13,
                  fontWeight: 600,
                  lineHeight: "18px",
                  margin: 0,
                  overflow: "hidden",
                  textOverflow: "ellipsis",
                  whiteSpace: "nowrap",
                }}
              >
                {briefing.title}
              </h3>
            </div>
            <div
              style={{
                color: "var(--fg-muted)",
                fontSize: 12,
                lineHeight: "16px",
              }}
            >
              <SummaryPreview text={briefing.summary} />
            </div>
          </div>

          <div style={{ alignItems: "center", display: "flex", gap: 4, flexShrink: 0 }}>
            <button
              type="button"
              className="bh-button"
              data-variant="quiet"
              data-proactive-why-toggle=""
              aria-expanded={provenanceOpen}
              onClick={() => setProvenanceOpen((open) => !open)}
            >
              {tr("botHome.proactive.whyThisFired")}
            </button>
            <button
              type="button"
              className="bh-button"
              data-variant="quiet"
              data-proactive-dismiss=""
              disabled={busyKey !== null}
              onClick={() => void handleDismiss()}
            >
              {tr("botHome.proactive.dismiss")}
            </button>
          </div>
        </div>

        {provenanceOpen ? (
          <div
            data-proactive-provenance=""
            style={{
              borderTop: "1px solid var(--border-subtle)",
              color: "var(--fg-muted)",
              display: "flex",
              flexDirection: "column",
              fontSize: 12,
              fontVariantNumeric: "tabular-nums",
              gap: 4,
              lineHeight: "17px",
              padding: "8px 12px",
            }}
          >
            <div>
              {tr("botHome.proactive.provenanceMeta", {
                trigger: briefing.provenance.triggerKind,
                firingId: briefing.provenance.firingId,
                timezone: briefing.provenance.timezone,
              })}
            </div>
            <div>
              {tr("botHome.proactive.provenanceSources", {
                scanned: briefing.provenance.sourcesScanned.join(", ") || tr("botHome.proactive.none"),
                tokens: briefing.provenance.tokenCostEst,
              })}
            </div>
            {briefing.provenance.incompleteSources.length > 0 ? (
              <div>
                {tr("botHome.proactive.provenanceIncomplete", {
                  sources: briefing.provenance.incompleteSources.join(", "),
                })}
              </div>
            ) : null}
            {briefing.provenance.lateCatchUp ? (
              <div>{tr("botHome.proactive.provenanceLateCatchUp")}</div>
            ) : null}
          </div>
        ) : null}

        {/* The card sits above the composer: a long list scrolls here so the conversation stays in view. */}
        <div data-proactive-items="" style={{ maxHeight: "44vh", overflowY: "auto" }}>
          {shownItems.map((item) => {
            const draft = item.draftId ? draftsById[item.draftId] : undefined;
            const draftActionable =
              item.draftId !== undefined &&
              (draft === undefined || draft.status === "pending");
            const snoozeExpanded = snoozeOpenKey === item.causeKey;
            const ruleSettings = settingsTarget(item.watch?.settingsDeepLink);
            return (
              <div
                key={item.causeKey}
                data-proactive-item={item.causeKey}
                style={{
                  borderTop: "1px solid var(--border-subtle)",
                  display: "flex",
                  flexDirection: "column",
                  gap: 6,
                  padding: "9px 12px",
                }}
              >
                <div style={{ alignItems: "center", display: "flex", flexWrap: "wrap", gap: 6 }}>
                  <span
                    className="bh-chip"
                    data-tone="compact"
                    data-proactive-source={item.sourceKind}
                  >
                    {tr(item.watch?.kind === "web" ? "botHome.proactive.source.web" : proactiveSourceLabelKey(item.sourceKind))}
                  </span>
                  <span
                    style={{
                      color: "var(--fg-muted)",
                      fontSize: 12,
                      lineHeight: "16px",
                    }}
                  >
                    {item.sourceLabel}
                  </span>
                </div>

                <div style={{ display: "flex", flexDirection: "column", gap: 2 }}>
                  <div
                    style={{
                      color: "var(--fg-primary)",
                      fontSize: 13,
                      fontWeight: 500,
                      lineHeight: "18px",
                    }}
                  >
                    {item.title}
                  </div>
                  <div
                    style={{
                      color: "var(--fg-muted)",
                      fontSize: 12,
                      lineHeight: "17px",
                    }}
                  >
                    <SummaryPreview text={item.summary} />
                  </div>
                  {item.whySurfaced ? (
                    <div
                      data-proactive-why-surfaced=""
                      style={{ color: "var(--fg-faint)", fontSize: 12, lineHeight: "16px" }}
                    >
                      {item.whySurfaced}
                    </div>
                  ) : null}
                </div>

                <div style={{ alignItems: "center", display: "flex", flexWrap: "wrap", gap: 6 }}>
                  {item.threadId ? (
                    <button
                      type="button"
                      className="bh-button"
                      data-variant="outline"
                      data-proactive-open-thread={item.threadId}
                      onClick={() => {
                        void markRead();
                        onOpenThread(item.threadId ?? "");
                      }}
                    >
                      {tr("botHome.proactive.openThread")}
                    </button>
                  ) : null}

                  {isSafeHttpUrl(item.externalUrl) ? (
                    <a
                      href={item.externalUrl}
                      target="_blank"
                      rel="noopener noreferrer"
                      className="bh-button"
                      data-variant="outline"
                      data-proactive-open-pr=""
                      onClick={() => void markRead()}
                      style={{
                        color: "var(--fg-link)",
                        textDecoration: "none",
                      }}
                    >
                      {tr(isPullRequestUrl(item.externalUrl) ? "botHome.proactive.openPr" : "botHome.proactive.openLink")}
                    </a>
                  ) : null}

                  {ruleSettings ? (
                    <button
                      type="button"
                      className="bh-button"
                      data-variant="quiet"
                      data-proactive-rule-settings=""
                      onClick={() => void navigate(ruleSettings)}
                    >
                      {tr("botHome.proactive.openRule")}
                    </button>
                  ) : null}

                  {draftActionable && item.draftId ? (
                    <button
                      type="button"
                      data-proactive-draft-reply={item.draftId}
                      disabled={busyKey !== null}
                      onClick={() => void handleOpenDraft(item.draftId ?? "")}
                      style={{
                        alignItems: "center",
                        appearance: "none",
                        backgroundColor: "var(--fg-primary)",
                        border: "1px solid var(--fg-primary)",
                        borderRadius: "calc(var(--radius-control) - 2px)",
                        color: "var(--fg-on-primary)",
                        cursor: busyKey === null ? "pointer" : "default",
                        display: "inline-flex",
                        fontFamily: "var(--font-sans)",
                        fontSize: 12,
                        fontWeight: 500,
                        lineHeight: "16px",
                        minHeight: 28,
                        padding: "4px 10px",
                      }}
                    >
                      {tr("botHome.proactive.draftReply")}
                    </button>
                  ) : null}

                  <button
                    type="button"
                    className="bh-button"
                    data-variant="quiet"
                    data-proactive-snooze-toggle={item.causeKey}
                    aria-expanded={snoozeExpanded}
                    disabled={busyKey !== null}
                    onClick={() =>
                      setSnoozeOpenKey((current) =>
                        current === item.causeKey ? null : item.causeKey,
                      )
                    }
                  >
                    {tr("botHome.proactive.snooze")}
                  </button>

                  <button
                    type="button"
                    className="bh-button"
                    data-variant="quiet"
                    data-proactive-mute={item.causeKey}
                    disabled={busyKey !== null}
                    onClick={() => void handleMute(item)}
                  >
                    {tr("botHome.proactive.mute")}
                  </button>
                </div>

                {snoozeExpanded ? (
                  <div
                    data-proactive-snooze-menu={item.causeKey}
                    style={{ alignItems: "center", display: "flex", flexWrap: "wrap", gap: 6 }}
                  >
                    {SNOOZE_PRESETS.map((preset) => (
                      <button
                        key={preset}
                        type="button"
                        className="bh-button"
                        data-variant="outline"
                        data-proactive-snooze-preset={preset}
                        disabled={busyKey !== null}
                        onClick={() => void handleSnooze(item, preset)}
                      >
                        {snoozePresetLabel(preset)}
                      </button>
                    ))}
                  </div>
                ) : null}
              </div>
            );
          })}
        </div>

        {foldedCount > 0 ? (
          <div style={{ borderTop: "1px solid var(--border-subtle)", padding: "4px 6px" }}>
            <button
              type="button"
              className="bh-button"
              data-variant="quiet"
              data-proactive-show-more=""
              aria-expanded={expanded}
              onClick={() => setExpandedId(expanded ? null : briefing.id)}
              style={{ width: "100%" }}
            >
              {expanded ? tr("botHome.proactive.showLess") : tr("botHome.proactive.showMore", { count: foldedCount })}
            </button>
          </div>
        ) : null}

        <div style={{ borderTop: "1px solid var(--border-subtle)", padding: "4px 6px" }}>
          <ProactiveControlRow />
        </div>

        {error ? (
          <div
            role="alert"
            data-proactive-error=""
            style={{
              borderTop: "1px solid var(--border-subtle)",
              color: "var(--signal-danger-text)",
              fontSize: 12,
              lineHeight: "16px",
              padding: "8px 12px",
            }}
          >
            {error}
          </div>
        ) : null}
      </section>

      {activeDraft ? (
        <Suspense fallback={null}>
          <ProactiveDraftModal
            draft={activeDraft}
            onClose={() => setActiveDraft(null)}
            onResolved={handleDraftResolved}
          />
        </Suspense>
      ) : null}
    </div>
  );
}
