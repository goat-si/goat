import { useEffect, useId, useState, type CSSProperties } from "react";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { useWebLocale, useWebT } from "../i18n/index.ts";
import { FAINT, INK, MUTED, text } from "../providers/ui.tsx";
import {
  CARD_STYLE,
  INPUT_STYLE,
  PAGE_SHELL,
  PRIMARY_BUTTON,
  SECONDARY_BUTTON,
  SEGMENT_TRACK,
  segmentButtonStyle,
  SUBTLE_BOX_STYLE,
} from "./projects/styles.tsx";
import { getRoutinesCopy } from "./routines/copy.ts";
import { createHostRoutinesStore } from "./routines/hostAdapter.ts";
import { RoutineCreatePanel } from "./routines/RoutineCreatePanel.tsx";
import { RoutineCreationCard, type RoutineCreationCardProps } from "./routines/RoutineCreationCard.tsx";
import {
  RoutinesGlobalSettingsMain,
  type RoutinesGlobalSettingsMainProps,
} from "./routines/RoutinesGlobalSettingsMain.tsx";
import { RoutineRowCard } from "./routines/RoutineRowCard.tsx";
import { SETTINGS_ROUTINES_PATH } from "./SettingsMode.tsx";
import "./routines/routines.css";
import {
  filterRoutines,
  formatRoutineSchedule,
  MIN_ROUTINE_INTERVAL_MS,
  summarizeRoutines,
  validateTimeOfDay,
  type CreateRoutineInput,
  type RoutineBotOption,
  type RoutineCreatorKind,
  type RoutineEntry,
  type RoutineFixedTimeSchedule,
  type RoutineIntervalSchedule,
  type RoutineLastRunStatus,
  type RoutineNotificationPolicy,
  type RoutineSchedule,
  type RoutineScheduleType,
  type RoutinesListResult,
  type RoutinesMutationResult,
  type RoutinesStorePort,
  type RoutineStatusFilter,
  type RoutineWebhookSchedule,
  type UpdateRoutineInput,
} from "./routines/types.ts";

export {
  createHostRoutinesStore,
  formatRoutineSchedule,
  MIN_ROUTINE_INTERVAL_MS,
  RoutineCreationCard,
  RoutinesGlobalSettingsMain,
  SETTINGS_ROUTINES_PATH,
  validateTimeOfDay,
  type CreateRoutineInput,
  type RoutineBotOption,
  type RoutineCreationCardProps,
  type RoutinesGlobalSettingsMainProps,
  type RoutineCreatorKind,
  type RoutineEntry,
  type RoutineFixedTimeSchedule,
  type RoutineIntervalSchedule,
  type RoutineLastRunStatus,
  type RoutineNotificationPolicy,
  type RoutineSchedule,
  type RoutineScheduleType,
  type RoutinesListResult,
  type RoutinesMutationResult,
  type RoutinesStorePort,
  type RoutineStatusFilter,
  type RoutineWebhookSchedule,
  type UpdateRoutineInput,
};

const WIDE_PAGE_COLUMN: CSSProperties = {
  boxSizing: "border-box",
  width: "100%",
  maxWidth: 960,
  padding: "28px 32px 48px",
  display: "flex",
  flexDirection: "column",
  gap: 18,
};

const SUMMARY_GRID: CSSProperties = {
  display: "grid",
  gridTemplateColumns: "repeat(auto-fit, minmax(170px, 1fr))",
  gap: 10,
};

const METRIC_CARD: CSSProperties = {
  backgroundColor: "var(--goat2-surface, #FFFFFF)",
  border: "1px solid var(--goat2-border, #ECECEC)",
  borderRadius: 10,
  padding: "12px 14px",
  display: "flex",
  flexDirection: "column",
  gap: 4,
};

const STATUS_FILTERS: readonly RoutineStatusFilter[] = ["all", "active", "paused", "failed"];

type LoadState =
  | { readonly kind: "loading" }
  | { readonly kind: "ready"; readonly routines: readonly RoutineEntry[]; readonly timeZone?: string | null }
  | { readonly kind: "disconnected"; readonly message?: string }
  | { readonly kind: "unavailable"; readonly message?: string }
  | { readonly kind: "error"; readonly message?: string };

export interface RoutinesSettingsMainProps {
  readonly store?: RoutinesStorePort;
  readonly onOpenThread?: (threadId: string) => void;
  /** Bots a routine can belong to (Main Bot and active members); each row says which one owns it. */
  readonly bots?: readonly RoutineBotOption[];
  /** Opened from a bot's New routine: the new routine form opens bound to this bot chat. */
  readonly draftBotThreadId?: string | null;
  /** The draft was used (saved or cancelled), so a later visit opens no form. */
  readonly onDraftDone?: () => void;
  /** Optional return link when Routines was entered from a bot chat. */
  readonly returnBanner?: {
    readonly targetId: string;
    readonly label: string;
    readonly onReturn: () => void;
    readonly onDismiss: () => void;
  } | null;
}

function RoutinesLoadingSkeleton({ label }: { readonly label: string }) {
  return (
    <div role="status" aria-live="polite" style={{ display: "flex", flexDirection: "column", gap: 10 }}>
      <span style={text(12, MUTED)}>{label}</span>
      {[0, 1, 2].map((index) => (
        <div
          key={index}
          aria-hidden="true"
          style={{
            ...CARD_STYLE,
            gap: 10,
            opacity: 0.65,
          }}
        >
          <div style={{ display: "flex", justifyContent: "space-between", gap: 12 }}>
            <div
              style={{
                width: "38%",
                height: 16,
                borderRadius: 6,
                backgroundColor: "var(--goat2-surface-muted, #F3F3F3)",
              }}
            />
            <div
              style={{
                width: 150,
                height: 22,
                borderRadius: 6,
                backgroundColor: "var(--goat2-surface-muted, #F3F3F3)",
              }}
            />
          </div>
          <div
            style={{
              width: "64%",
              height: 12,
              borderRadius: 6,
              backgroundColor: "var(--goat2-surface-muted, #F3F3F3)",
            }}
          />
        </div>
      ))}
    </div>
  );
}

export function RoutinesSettingsMain({ store, onOpenThread, bots = [], draftBotThreadId = null, onDraftDone, returnBanner = null }: RoutinesSettingsMainProps = {}) {
  const locale = useWebLocale();
  const webT = useWebT();
  const copy = getRoutinesCopy(locale);
  const hostClient = useOptionalHostClient();
  const searchId = useId();

  const [loadState, setLoadState] = useState<LoadState>({ kind: "loading" });
  const [reloadNonce, setReloadNonce] = useState(0);
  const [statusFilter, setStatusFilter] = useState<RoutineStatusFilter>("all");
  const [searchQuery, setSearchQuery] = useState("");
  const [createOpen, setCreateOpen] = useState(draftBotThreadId !== null);
  const [defaultsOpen, setDefaultsOpen] = useState(false);
  const [statusNotice, setStatusNotice] = useState<string | null>(null);
  // The draft's bot can resolve after the page mounted (a reload restores Routines before the host's bots load): open
  // the form then, bound to that bot (the panel is keyed by the draft, so an already open form takes the bot too).
  const [seenDraft, setSeenDraft] = useState(draftBotThreadId);
  if (seenDraft !== draftBotThreadId) {
    setSeenDraft(draftBotThreadId);
    if (draftBotThreadId !== null) setCreateOpen(true);
  }

  const closeCreate = () => {
    setCreateOpen(false);
    if (draftBotThreadId !== null) onDraftDone?.();
  };

  const activeStore = store ?? createHostRoutinesStore(hostClient);

  // oxlint-disable-next-line goat/react-effect-budget -- loads scheduled routines from the injected or host store on mount and retry
  useEffect(() => {
    let active = true;
    const resolvedStore = store ?? createHostRoutinesStore(hostClient);
    setLoadState({ kind: "loading" });
    void resolvedStore
      .listRoutines()
      .then((result) => {
        if (!active) return;
        if (result.ok) {
          setLoadState({
            kind: "ready",
            routines: result.routines,
            ...(result.timeZone ? { timeZone: result.timeZone } : {}),
          });
        } else {
          setLoadState({
            kind: result.kind,
            ...(result.message ? { message: result.message } : {}),
          });
        }
      })
      .catch((error: unknown) => {
        if (!active) return;
        const message = error instanceof Error ? error.message : undefined;
        setLoadState({ kind: "error", ...(message ? { message } : {}) });
      });
    return () => {
      active = false;
    };
  }, [store, hostClient, reloadNonce]);

  const handleCreateRoutine = async (
    input: CreateRoutineInput,
  ): Promise<RoutinesMutationResult<RoutineEntry>> => {
    const result = await activeStore.createRoutine(input);
    if (result.ok) {
      if (result.routine) {
        const created = result.routine;
        setLoadState((prev) =>
          prev.kind === "ready"
            ? {
                ...prev,
                routines: [created, ...prev.routines.filter((item) => item.id !== created.id)],
              }
            : { kind: "ready", routines: [created] },
        );
      } else {
        setReloadNonce((n) => n + 1);
      }
      closeCreate();
      setStatusNotice(copy.statusCreated(input.title));
    }
    return result;
  };

  const handleChangeBot = async (
    id: string,
    input: UpdateRoutineInput,
  ): Promise<RoutinesMutationResult<RoutineEntry>> => {
    const result = await activeStore.updateRoutine(id, input);
    if (result.ok) {
      setLoadState((prev) => {
        if (prev.kind !== "ready") return prev;
        return {
          ...prev,
          routines: prev.routines.map((item) => {
            if (item.id !== id) return item;
            return (
              result.routine ?? {
                ...item,
                ...(input.boundThreadId !== undefined ? { boundThreadId: input.boundThreadId } : {}),
                ...(input.notificationPolicy ? { notificationPolicy: input.notificationPolicy } : {}),
              }
            );
          }),
        };
      });
    }
    return result;
  };

  const handleToggleEnabled = async (
    id: string,
    enabled: boolean,
  ): Promise<RoutinesMutationResult<RoutineEntry>> => {
    const result = await activeStore.setRoutineEnabled(id, enabled);
    if (result.ok) {
      setLoadState((prev) => {
        if (prev.kind !== "ready") return prev;
        return {
          ...prev,
          routines: prev.routines.map((item) => {
            if (item.id !== id) return item;
            return result.routine ?? { ...item, enabled };
          }),
        };
      });
    }
    return result;
  };

  const handleRunNow = async (id: string): Promise<RoutinesMutationResult<RoutineEntry>> => {
    const result = await activeStore.runRoutineNow(id);
    if (result.ok) {
      let startedTitle = id;
      setLoadState((prev) => {
        if (prev.kind !== "ready") return prev;
        return {
          ...prev,
          routines: prev.routines.map((item) => {
            if (item.id !== id) return item;
            startedTitle = result.routine?.title ?? item.title;
            return result.routine ?? { ...item, lastRunStatus: "running" };
          }),
        };
      });
      setStatusNotice(copy.statusRunStarted(startedTitle));
    }
    return result;
  };

  const handleDelete = async (id: string): Promise<RoutinesMutationResult> => {
    const result = await activeStore.deleteRoutine(id);
    if (result.ok) {
      let deletedTitle = id;
      setLoadState((prev) => {
        if (prev.kind !== "ready") return prev;
        const found = prev.routines.find((item) => item.id === id);
        if (found) deletedTitle = found.title;
        return {
          ...prev,
          routines: prev.routines.filter((item) => item.id !== id),
        };
      });
      setStatusNotice(copy.statusDeleted(deletedTitle));
    }
    return result;
  };

  const routines = loadState.kind === "ready" ? loadState.routines : [];
  const summary = summarizeRoutines(routines);
  const filteredRoutines = filterRoutines(routines, statusFilter, searchQuery);
  const canCreate = loadState.kind === "ready";

  const filterCounts: Readonly<Record<RoutineStatusFilter, number>> = {
    all: summary.total,
    active: summary.active,
    paused: summary.paused,
    failed: summary.failed,
  };

  return (
    <main data-routines-settings="" aria-label={copy.pageTitle} style={PAGE_SHELL}>
      <div style={WIDE_PAGE_COLUMN}>
        {returnBanner ? (
          <div
            role="navigation"
            aria-label={webT("settings.nav.backTo", { target: returnBanner.label })}
            data-return-banner={returnBanner.targetId}
            style={{ display: "flex", alignItems: "center", gap: 6 }}
          >
            <button
              type="button"
              data-return-banner-back=""
              onClick={returnBanner.onReturn}
              style={{ ...SECONDARY_BUTTON, display: "inline-flex", alignItems: "center", gap: 6, borderRadius: 8 }}
            >
              <svg width="14" height="14" viewBox="0 0 24 24" aria-hidden="true">
                <path d="M19 12H5m6-6-6 6 6 6" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" />
              </svg>
              <span>{webT("settings.nav.backTo", { target: returnBanner.label })}</span>
            </button>
            <button
              type="button"
              data-return-banner-dismiss=""
              aria-label={webT("botSidebar.returnDismiss")}
              onClick={returnBanner.onDismiss}
              style={{ ...SECONDARY_BUTTON, padding: "5px 7px", borderRadius: 8 }}
            >
              <svg width="12" height="12" viewBox="0 0 24 24" aria-hidden="true">
                <path d="M6 6l12 12M18 6 6 18" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" />
              </svg>
            </button>
          </div>
        ) : null}
        <header
          style={{
            display: "flex",
            alignItems: "flex-start",
            justifyContent: "space-between",
            gap: 16,
            flexWrap: "wrap",
          }}
        >
          <div style={{ display: "flex", flexDirection: "column", gap: 4, minWidth: 0 }}>
            <h1 style={{ ...text(20, INK, 600), margin: 0 }}>{copy.pageTitle}</h1>
            <p style={{ ...text(13, MUTED), margin: 0, maxWidth: "65ch" }}>{copy.pageSubtitle}</p>
          </div>
          <div style={{ display: "flex", alignItems: "center", gap: 8, flexShrink: 0 }}>
            <button
              type="button"
              aria-expanded={defaultsOpen}
              data-routines-defaults-toggle=""
              onClick={() => setDefaultsOpen((open) => !open)}
              style={SECONDARY_BUTTON}
            >
              {copy.globalDefaultsTitle}
            </button>
            {canCreate ? (
              <button
                type="button"
                data-routine-btn={createOpen ? "secondary" : "primary"}
                onClick={() => {
                  setStatusNotice(null);
                  if (createOpen) closeCreate();
                  else setCreateOpen(true);
                }}
                style={createOpen ? SECONDARY_BUTTON : PRIMARY_BUTTON}
              >
                {createOpen ? copy.closeFormButton : copy.createRoutineButton}
              </button>
            ) : null}
          </div>
        </header>
        {defaultsOpen ? (
          <div data-routines-defaults-sheet="" style={{ border: "1px solid var(--goat2-border, #ECECEC)", borderRadius: 12, overflow: "hidden" }}>
            <RoutinesGlobalSettingsMain />
          </div>
        ) : null}

        {statusNotice ? (
          <div
            role="status"
            aria-live="polite"
            style={{
              ...SUBTLE_BOX_STYLE,
              flexDirection: "row",
              alignItems: "center",
              justifyContent: "space-between",
              padding: "8px 12px",
            }}
          >
            <span style={text(12, INK)}>{statusNotice}</span>
            <button
              type="button"
              data-routine-btn="secondary"
              onClick={() => setStatusNotice(null)}
              style={{ ...SECONDARY_BUTTON, padding: "2px 8px" }}
            >
              {copy.closeFormButton}
            </button>
          </div>
        ) : null}

        {createOpen && canCreate ? (
          <RoutineCreatePanel
            key={draftBotThreadId ?? ""}
            locale={locale}
            copy={copy}
            bots={bots}
            initialBotThreadId={draftBotThreadId}
            onSubmit={handleCreateRoutine}
            onCancel={closeCreate}
          />
        ) : null}

        {loadState.kind === "loading" ? (
          <RoutinesLoadingSkeleton label={copy.loadingLabel} />
        ) : loadState.kind === "disconnected" ||
          loadState.kind === "unavailable" ||
          loadState.kind === "error" ? (
          <section
            role="alert"
            style={{
              ...CARD_STYLE,
              border:
                loadState.kind === "error"
                  ? "1px solid var(--goat2-danger-border, #F2C9C9)"
                  : "1px solid var(--goat2-border, #ECECEC)",
            }}
          >
            <div style={text(14, INK, 600)}>
              {loadState.kind === "disconnected"
                ? copy.disconnectedTitle
                : loadState.kind === "unavailable"
                  ? copy.unavailableTitle
                  : copy.errorTitle}
            </div>
            <p style={{ ...text(13, MUTED), margin: 0, maxWidth: "65ch" }}>
              {loadState.message ??
                (loadState.kind === "disconnected"
                  ? copy.disconnectedBody
                  : loadState.kind === "unavailable"
                    ? copy.unavailableBody
                    : copy.errorBody)}
            </p>
            <div>
              <button
                type="button"
                data-routine-btn="secondary"
                onClick={() => setReloadNonce((n) => n + 1)}
                style={SECONDARY_BUTTON}
              >
                {copy.retryButton}
              </button>
            </div>
          </section>
        ) : (
          <>
            {routines.length > 0 ? (
              <section aria-label={copy.summaryTotalLabel} style={SUMMARY_GRID}>
                <div style={METRIC_CARD}>
                  <span style={text(11, FAINT, 500)}>{copy.summaryActiveLabel}</span>
                  <span style={{ ...text(18, INK, 600), fontVariantNumeric: "tabular-nums" }}>
                    {summary.active}
                  </span>
                </div>
                <div style={METRIC_CARD}>
                  <span style={text(11, FAINT, 500)}>{copy.summaryPausedLabel}</span>
                  <span style={{ ...text(18, INK, 600), fontVariantNumeric: "tabular-nums" }}>
                    {summary.paused}
                  </span>
                </div>
                <div style={METRIC_CARD}>
                  <span style={text(11, FAINT, 500)}>{copy.summaryFailedLabel}</span>
                  <span
                    style={{
                      ...text(
                        18,
                        summary.failed > 0 ? "var(--goat2-danger, #D83A3A)" : INK,
                        600,
                      ),
                      fontVariantNumeric: "tabular-nums",
                    }}
                  >
                    {summary.failed}
                  </span>
                </div>
                <div style={METRIC_CARD}>
                  <span style={text(11, FAINT, 500)}>{copy.summaryTotalLabel}</span>
                  <span style={{ ...text(18, INK, 600), fontVariantNumeric: "tabular-nums" }}>
                    {summary.total}
                  </span>
                </div>
              </section>
            ) : null}

            {routines.length > 0 ? (
              <section
                aria-label={copy.statusFilterLabel}
                style={{
                  display: "flex",
                  alignItems: "center",
                  justifyContent: "space-between",
                  gap: 12,
                  flexWrap: "wrap",
                }}
              >
                <div
                  role="tablist"
                  aria-label={copy.statusFilterLabel}
                  style={{ ...SEGMENT_TRACK, flexWrap: "wrap" }}
                >
                  {STATUS_FILTERS.map((filterItem) => {
                    const active = statusFilter === filterItem;
                    return (
                      <button
                        key={filterItem}
                        type="button"
                        role="tab"
                        aria-selected={active}
                        onClick={() => setStatusFilter(filterItem)}
                        style={{
                          ...segmentButtonStyle(active),
                          display: "inline-flex",
                          alignItems: "center",
                          gap: 5,
                          fontVariantNumeric: "tabular-nums",
                        }}
                      >
                        <span>{copy.statusFilters[filterItem]}</span>
                        <span style={text(11, active ? MUTED : FAINT)}>
                          {filterCounts[filterItem]}
                        </span>
                      </button>
                    );
                  })}
                </div>

                <div style={{ flex: "1 1 220px", maxWidth: 320, minWidth: 0 }}>
                  <label
                    htmlFor={searchId}
                    style={{
                      position: "absolute",
                      width: 1,
                      height: 1,
                      overflow: "hidden",
                      clipPath: "inset(50%)",
                    }}
                  >
                    {copy.searchLabel}
                  </label>
                  <input
                    id={searchId}
                    type="search"
                    value={searchQuery}
                    placeholder={copy.searchPlaceholder}
                    onChange={(event) => setSearchQuery(event.target.value)}
                    style={{ ...INPUT_STYLE, width: "100%" }}
                  />
                </div>
              </section>
            ) : null}

            {routines.length === 0 ? (
              <section style={{ ...CARD_STYLE, padding: "24px 20px" }}>
                <div style={text(15, INK, 600)}>{copy.emptyTitle}</div>
                <p style={{ ...text(13, MUTED), margin: 0, maxWidth: "65ch" }}>{copy.emptyBody}</p>
                {!createOpen ? (
                  <div>
                    <button
                      type="button"
                      onClick={() => setCreateOpen(true)}
                      style={PRIMARY_BUTTON}
                    >
                      {copy.createRoutineButton}
                    </button>
                  </div>
                ) : null}
              </section>
            ) : filteredRoutines.length === 0 ? (
              <section style={CARD_STYLE}>
                <div style={text(14, INK, 600)}>{copy.filteredEmptyTitle}</div>
                <p style={{ ...text(13, MUTED), margin: 0, maxWidth: "65ch" }}>
                  {copy.filteredEmptyBody}
                </p>
                <div>
                  <button
                    type="button"
                    data-routine-btn="secondary"
                    onClick={() => {
                      setStatusFilter("all");
                      setSearchQuery("");
                    }}
                    style={SECONDARY_BUTTON}
                  >
                    {copy.clearFiltersButton}
                  </button>
                </div>
              </section>
            ) : (
              <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
                {filteredRoutines.map((routine) => (
                  <RoutineRowCard
                    key={routine.id}
                    routine={routine}
                    locale={locale}
                    copy={copy}
                    onToggleEnabled={handleToggleEnabled}
                    onRunNow={handleRunNow}
                    onDelete={handleDelete}
                    bots={bots}
                    onChangeBot={handleChangeBot}
                    {...(onOpenThread ? { onOpenThread } : {})}
                  />
                ))}
              </div>
            )}
          </>
        )}
      </div>
    </main>
  );
}

export const RoutinesSettingsPage = RoutinesSettingsMain;
