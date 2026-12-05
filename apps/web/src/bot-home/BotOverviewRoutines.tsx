// Bot Home Overview > Routines: this bot's routines, the host's scheduled tasks bound to the bot's own chat
// (boundThreadId === sessionThreadId, as GOAT 1 botRoutines.ts and mobile scope them), five rows then Show more, each
// with a schedule switch that sends update_scheduled_task and its last run as glyph plus text. Other bots' routines and
// coding-thread crons never show here. Loading, offline, unsupported and error each say so (UX-STATE-01); New routine
// opens the Routines page with a new routine for this bot.
import { useEffect, useId, useRef, useState } from "react";
import { useRoutineMissedSupported } from "../host/routineMissedCapability.ts";
import { useHostSelector, useOptionalHostClient, useOptionalHostNow } from "../host/HostProvider.tsx";
import { t, useWebLocale } from "../i18n/index.ts";
import { shortTime } from "../lib/format.ts";
import * as P from "../paper/parts.tsx";
import { createHostRoutinesStore } from "../settings/routines/hostAdapter.ts";
import { routineDetails, missedRoutineText, formatRoutineTimestamp, formatRoutineSchedule, type RoutineEntry, type RoutineLastRunStatus, type RoutinesStorePort } from "../settings/routines/types.ts";
import { ClockChromeIcon, PlusChromeIcon } from "./BotChromeChips.tsx";
import { fillCopy, useBotHomeCopy, type BotHomeCopy } from "./copy.ts";
import { overviewConnection, type OverviewConnection } from "./taskListState.ts";
import { VisibleSpin } from "./VisibleSpin.tsx";
import "./botHome.css";

export const BOT_ROUTINES_ROW_LIMIT = 5;
/** The host pushes no scheduled-task events, so a visible card asks again this often (and when the window shows again). */
export const BOT_ROUTINES_REFRESH_MS = 30_000;

const FONT = '"SF Pro", system-ui, sans-serif';
const INK = "var(--goat2-ink, #0D0D0D)";
const MUTED = "var(--goat2-muted, #5D5D5D)";
const DANGER = "var(--goat2-danger, #D83A3A)";

const noteStyle = { color: MUTED, fontFamily: FONT, fontSize: 12, lineHeight: "16px", padding: "6px 8px" } as const;
const quietButton = {
  appearance: "none",
  background: "transparent",
  border: "none",
  borderRadius: 6,
  color: INK,
  cursor: "pointer",
  fontFamily: FONT,
  fontSize: 12,
  fontWeight: 500,
  lineHeight: "16px",
  minHeight: 28,
  padding: "4px 8px",
} as const;

type LoadState =
  | { readonly kind: "loading" }
  | { readonly kind: "ready"; readonly routines: readonly RoutineEntry[] }
  | { readonly kind: "unavailable" }
  | { readonly kind: "error"; readonly message: string | null };

function RoutinesSkeleton({ label }: { readonly label: string }) {
  return (
    <div data-routines-loading="" role="status" aria-label={label} aria-busy="true" style={{ display: "flex", flexDirection: "column", gap: 2 }}>
      {[0, 1].map((i) => (
        <div key={i} aria-hidden="true" style={{ alignItems: "center", display: "flex", gap: 10, minHeight: 44, padding: "4px 8px" }}>
          <span style={{ backgroundColor: "var(--goat2-surface-muted, #F3F3F3)", borderRadius: 999, flexShrink: 0, height: 14, width: 14 }} />
          <span style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", gap: 4 }}>
            <span style={{ backgroundColor: "var(--goat2-surface-muted, #F3F3F3)", borderRadius: 4, display: "block", height: 12, width: i === 0 ? "64%" : "52%" }} />
            <span style={{ backgroundColor: "var(--goat2-surface-muted, #F3F3F3)", borderRadius: 4, display: "block", height: 10, width: "34%" }} />
          </span>
          <span style={{ backgroundColor: "var(--goat2-surface-muted, #F3F3F3)", borderRadius: 99, flexShrink: 0, height: 18, width: 30 }} />
        </div>
      ))}
    </div>
  );
}

function RunGlyph({ status }: { readonly status: RoutineLastRunStatus }) {
  if (status === "running") {
    return (
      <VisibleSpin data-routine-glyph="running">
        <P.TaskRunningIcon />
      </VisibleSpin>
    );
  }
  const box = { alignItems: "center", display: "inline-flex", flexShrink: 0, height: 14, justifyContent: "center", width: 14 } as const;
  if (status === "succeeded") {
    return (
      <span data-routine-glyph="succeeded" aria-hidden="true" style={box}>
        <P.TaskDoneIcon />
      </span>
    );
  }
  if (status === "failed") {
    return (
      <span data-routine-glyph="failed" aria-hidden="true" style={box}>
        <svg width="14" height="14" viewBox="0 0 16 16" xmlns="http://www.w3.org/2000/svg">
          <circle cx="8" cy="8" r="6" fill="none" stroke={DANGER} strokeWidth="1.75" />
          <path d="M8 4.75v3.75" fill="none" stroke={DANGER} strokeWidth="1.75" strokeLinecap="round" />
          <circle cx="8" cy="11.25" r="0.95" fill={DANGER} />
        </svg>
      </span>
    );
  }
  return (
    <span data-routine-glyph="never" aria-hidden="true" style={box}>
      <svg width="14" height="14" viewBox="0 0 16 16" xmlns="http://www.w3.org/2000/svg">
        <circle cx="8" cy="8" r="5.5" fill="none" stroke={MUTED} strokeWidth="1.5" strokeDasharray="2.5 2.5" />
      </svg>
    </span>
  );
}

function runText(routine: RoutineEntry, now: Date, copy: BotHomeCopy): string {
  const when = routine.lastRunAt ? shortTime(routine.lastRunAt, now) : "";
  const withWhen = (label: string) => (when ? `${label} · ${when}` : label);
  switch (routine.lastRunStatus) {
    case "running":
      return copy.routineRunning;
    case "succeeded":
      return withWhen(copy.routineSucceeded);
    case "failed":
      return withWhen(copy.routineFailed);
    case "never":
      return copy.routineNeverRun;
  }
}

/** A 30x18 track inside a 24px-tall hit area (WCAG 2.2 target size); ink when on, the neutral off track when off. */
function ScheduleSwitch({ on, busy, disabled, label, onToggle }: { readonly on: boolean; readonly busy: boolean; readonly disabled: boolean; readonly label: string; readonly onToggle: () => void }) {
  const inactive = disabled || busy;
  return (
    <button
      type="button"
      role="switch"
      className="bh-switch"
      aria-checked={on}
      aria-label={label}
      aria-busy={busy || undefined}
      disabled={inactive}
      onClick={onToggle}
      style={{ alignItems: "center", appearance: "none", background: "transparent", border: "none", borderRadius: 99, cursor: inactive ? "default" : "pointer", display: "inline-flex", flexShrink: 0, height: 24, justifyContent: "center", padding: "0 2px" }}
    >
      <span
        aria-hidden="true"
        style={{
          alignItems: "center",
          backgroundColor: on ? INK : "var(--goat2-toggle-off, #D9D9D9)",
          borderRadius: 99,
          boxSizing: "border-box",
          display: "flex",
          height: 18,
          justifyContent: on ? "flex-end" : "flex-start",
          opacity: inactive ? 0.5 : 1,
          padding: 2,
          width: 30,
        }}
      >
        <span style={{ backgroundColor: "var(--goat2-primary-ink, #FFFFFF)", borderRadius: 99, height: 14, width: 14 }} />
      </span>
    </button>
  );
}

export interface BotOverviewRoutinesProps {
  readonly showMissed?: boolean;
  readonly store: RoutinesStorePort;
  /** The bot's own chat (its sessionThreadId): only routines bound to it show. Null while the bot has no chat. */
  readonly botThreadId: string | null;
  readonly connection: OverviewConnection;
  readonly now: () => Date;
  /** Opens the Routines page with a new routine for this bot. */
  readonly onOpenRoutines: () => void;
  /** Told how many routines this bot has after each successful read (the inspector's Suggested reads it). */
  readonly onRoutineCount?: ((count: number) => void) | undefined;
}

/** The routines a bot owns: those whose runs post into its own chat. */
export function botOwnedRoutines(routines: readonly RoutineEntry[], botThreadId: string | null): readonly RoutineEntry[] {
  return botThreadId === null ? [] : routines.filter((routine) => routine.boundThreadId === botThreadId);
}

export function BotOverviewRoutines({ showMissed, store, botThreadId, connection, now, onOpenRoutines, onRoutineCount }: BotOverviewRoutinesProps) {
  const copy = useBotHomeCopy();
  const locale = useWebLocale();
  const titleId = useId();
  const [load, setLoad] = useState<LoadState>({ kind: "loading" });
  const [reloadNonce, setReloadNonce] = useState(0);
  const [showAll, setShowAll] = useState(false);
  const [pending, setPending] = useState<ReadonlySet<string>>(() => new Set());
  const [toggleErrors, setToggleErrors] = useState<ReadonlyMap<string, string>>(() => new Map());
  const open = connection === "open";
  // A new store is another host (or client): drop its rows, pending switches and errors so nothing stale can be
  // clicked, and let only answers from the current store land (storeRef below).
  const [boundStore, setBoundStore] = useState(store);
  if (boundStore !== store) {
    setBoundStore(store);
    setLoad({ kind: "loading" });
    setPending(new Set());
    setToggleErrors(new Map());
    setShowAll(false);
  }
  // Another bot: its own list starts collapsed, with no error left from this bot's rows.
  const [boundBot, setBoundBot] = useState(botThreadId);
  if (boundBot !== botThreadId) {
    setBoundBot(botThreadId);
    setToggleErrors(new Map());
    setShowAll(false);
  }
  const storeRef = useRef(store);
  storeRef.current = store;
  const countRef = useRef(onRoutineCount);
  countRef.current = onRoutineCount;

  // ratchet-allow react-effect-hooks -- asks the host for its routines when the link opens, on Retry, on a bot switch, every BOT_ROUTINES_REFRESH_MS while the window is visible and when it shows again (no host push exists); offline sends nothing
  useEffect(() => {
    if (!open) return;
    let active = true;
    setLoad((prev) => (prev.kind === "ready" ? prev : { kind: "loading" }));
    const ask = (quiet: boolean) => {
      store
        .listRoutines()
        .then((result) => {
          if (!active) return;
          if (result.ok) {
            setLoad({ kind: "ready", routines: result.routines });
            countRef.current?.(botOwnedRoutines(result.routines, botThreadId).length);
          } else if (result.kind === "unavailable") setLoad({ kind: "unavailable" });
          // A failed background refresh keeps the rows it already showed; the first load says what went wrong.
          else if (quiet) return;
          else if (result.kind === "disconnected") setLoad((prev) => (prev.kind === "ready" ? prev : { kind: "loading" }));
          else setLoad({ kind: "error", message: result.message ?? null });
        })
        .catch((error: unknown) => {
          if (active && !quiet) setLoad({ kind: "error", message: error instanceof Error ? error.message : null });
        });
    };
    ask(false);
    const hidden = () => typeof document !== "undefined" && document.visibilityState === "hidden";
    const timer = setInterval(() => {
      if (!hidden()) ask(true);
    }, BOT_ROUTINES_REFRESH_MS);
    const onVisibility = () => {
      if (!hidden()) ask(true);
    };
    document.addEventListener("visibilitychange", onVisibility);
    return () => {
      active = false;
      clearInterval(timer);
      document.removeEventListener("visibilitychange", onVisibility);
    };
  }, [store, open, reloadNonce, botThreadId]);

  const toggle = (routine: RoutineEntry) => {
    const enabled = !routine.enabled;
    setPending((prev) => new Set(prev).add(routine.id));
    setToggleErrors((prev) => {
      const next = new Map(prev);
      next.delete(routine.id);
      return next;
    });
    const sentTo = store;
    const settle = (error: string | null, updated: RoutineEntry | null) => {
      // An answer from a store this card no longer shows belongs to another host's list: drop it.
      if (storeRef.current !== sentTo) return;
      setPending((prev) => {
        const next = new Set(prev);
        next.delete(routine.id);
        return next;
      });
      if (error !== null) {
        setToggleErrors((prev) => new Map(prev).set(routine.id, fillCopy(copy.routineToggleFailed, { title: routine.title, reason: error })));
        return;
      }
      setLoad((prev) =>
        prev.kind === "ready"
          ? { kind: "ready", routines: prev.routines.map((item) => (item.id === routine.id ? (updated ?? { ...item, enabled }) : item)) }
          : prev,
      );
    };
    store
      .setRoutineEnabled(routine.id, enabled)
      .then((result) => settle(result.ok ? null : result.message, result.ok ? (result.routine ?? null) : null))
      .catch((error: unknown) => settle(error instanceof Error ? error.message : String(error), null));
  };

  const routines = load.kind === "ready" ? botOwnedRoutines(load.routines, botThreadId) : [];
  const visible = showAll ? routines : routines.slice(0, BOT_ROUTINES_ROW_LIMIT);
  const hiddenCount = routines.length - BOT_ROUTINES_ROW_LIMIT;
  const nowDate = now();

  let body;
  if (load.kind === "ready" && (open || routines.length > 0)) {
    body =
      routines.length === 0 ? (
        <div style={{ display: "flex", flexDirection: "column" }}>
          <div data-routines-empty="" style={{ ...noteStyle, color: INK, paddingBottom: 2 }}>{copy.routinesEmpty}</div>
          <div data-routines-empty-hint="" style={{ ...noteStyle, paddingTop: 0 }}>{copy.routinesEmptyHint}</div>
        </div>
      ) : (
        <div style={{ display: "flex", flexDirection: "column", gap: 2 }}>
          {!open ? <div data-routines-offline="" role="status" style={noteStyle}>{copy.routinesOfflineSaved}</div> : null}
          <ul data-routines-list="" style={{ display: "flex", flexDirection: "column", gap: 2, listStyle: "none", margin: 0, padding: 0 }}>
            {visible.map((routine) => {
              const error = toggleErrors.get(routine.id) ?? null;
              // Run result first, then the schedule cadence chip so both stay scannable in the 320 px panel.
              const runLine = [routine.enabled ? null : copy.routinePaused, showMissed && routine.missedAt && routine.lastRunStatus === "never" ? null : runText(routine, nowDate, copy)].filter((part): part is string => Boolean(part)).join(" · ");
              const cadence = formatRoutineSchedule(routine.schedule, locale);
              return (
                <li key={routine.id} data-routine-row={routine.id} style={{ display: "flex", flexDirection: "column", padding: "5px 8px" }}>
                  <div style={{ alignItems: "flex-start", display: "flex", gap: 10, minHeight: 38 }}>
                    <span style={{ paddingTop: 2 }}><RunGlyph status={routine.lastRunStatus} /></span>
                    <span style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", gap: 4, minWidth: 0 }}>
                      <span
                        style={{ color: routine.enabled ? INK : MUTED, fontFamily: FONT, fontSize: 13, fontWeight: 500, lineHeight: "17px", overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}
                      >
                        {routine.title}
                      </span>
                      {routineDetails(routine, locale).map((detail) => <span key={detail} style={noteStyle}>{detail}</span>)}
                      <span style={noteStyle}>{t("settings.routines.nextRunLabel", undefined, locale)}: {formatRoutineTimestamp(routine.nextRunAt, locale)}</span>
                      {showMissed && routine.missedAt ? <span data-routine-missed="" style={noteStyle}>{missedRoutineText(routine.missedAt, locale, routine.missedCount, routine.timeZone, nowDate)}</span> : null}
                      <span
                        data-routine-status=""
                        style={{
                          alignItems: "center",
                          display: "flex",
                          flexWrap: "wrap",
                          gap: 6,
                          minWidth: 0,
                        }}
                      >
                        <span
                          className="bh-tabular"
                          style={{
                            color: routine.lastRunStatus === "failed" ? DANGER : MUTED,
                            fontFamily: FONT,
                            fontSize: 12,
                            lineHeight: "16px",
                            minWidth: 0,
                            overflow: "hidden",
                            textOverflow: "ellipsis",
                            whiteSpace: "nowrap",
                          }}
                        >
                          {runLine}
                        </span>
                        {cadence ? (
                          <span className="bh-chip" data-tone="compact" data-chrome-chip="cadence">
                            <ClockChromeIcon size={11} />
                            <span className="bh-chip-text">{cadence}</span>
                          </span>
                        ) : null}
                      </span>
                    </span>
                    <ScheduleSwitch
                      on={routine.enabled}
                      busy={pending.has(routine.id)}
                      disabled={!open}
                      label={fillCopy(copy.routineSwitchLabel, { title: routine.title })}
                      onToggle={() => toggle(routine)}
                    />
                  </div>
                  {error !== null ? (
                    <div role="alert" style={{ color: DANGER, fontFamily: FONT, fontSize: 12, lineHeight: "16px", paddingLeft: 24 }}>{error}</div>
                  ) : null}
                </li>
              );
            })}
          </ul>
          {hiddenCount > 0 ? (
            <button type="button" data-routines-more="" aria-expanded={showAll} onClick={() => setShowAll((v) => !v)} style={{ ...quietButton, color: MUTED, textAlign: "left" }}>
              {showAll ? copy.routinesShowLess : fillCopy(copy.routinesShowMore, { count: hiddenCount })}
            </button>
          ) : null}
        </div>
      );
  } else if (!open && connection === "offline") {
    body = <div data-routines-offline="" role="status" style={noteStyle}>{copy.routinesOffline}</div>;
  } else if (load.kind === "unavailable") {
    body = <div data-routines-unavailable="" role="status" style={noteStyle}>{copy.routinesUnavailable}</div>;
  } else if (load.kind === "error") {
    body = (
      <div data-routines-error="" role="alert" style={{ ...noteStyle, alignItems: "center", display: "flex", gap: 8, justifyContent: "space-between" }}>
        <span style={{ display: "flex", flexDirection: "column", minWidth: 0 }}>
          <span style={{ color: INK }}>{copy.routinesError}</span>
          {load.message ? <span data-routines-error-reason="" style={{ overflowWrap: "anywhere" }}>{load.message}</span> : null}
        </span>
        <button type="button" data-routines-retry="" onClick={() => setReloadNonce((n) => n + 1)} style={{ ...quietButton, border: "1px solid var(--goat2-border-strong, #DFDFDF)", flexShrink: 0 }}>
          {copy.routinesRetry}
        </button>
      </div>
    );
  } else {
    body = <RoutinesSkeleton label={copy.routinesLoading} />;
  }

  return (
    <section aria-labelledby={titleId} data-bot-routines="" style={{ display: "flex", flexDirection: "column", gap: 2 }}>
      <div style={{ alignItems: "center", display: "flex", gap: 8, height: 28, justifyContent: "space-between" }}>
        <span style={{ alignItems: "center", display: "flex", gap: 6 }}>
          <h3 id={titleId} className="bh-section-title">{copy.routinesTitle}</h3>
          {load.kind === "ready" && routines.length > 0 ? (
            <span className="bh-chip" data-tone="compact" data-chrome-chip="count" data-routines-count="">
              {routines.length}
            </span>
          ) : (
            <span data-routines-count="" style={{ color: MUTED, fontFamily: FONT, fontSize: 12, lineHeight: "16px" }} />
          )}
        </span>
        <button type="button" className="bh-button" data-variant="quiet" data-routines-new="" aria-label={copy.routinesNewLabel} onClick={onOpenRoutines} style={{ color: INK, padding: "4px 8px" }}>
          <PlusChromeIcon size={12} />
          {copy.routinesNew}
        </button>
      </div>
      {body}
    </section>
  );
}

/** The Overview's Routines card on the live host: one host store per client, reloaded when the link reopens. */
export function HostBotOverviewRoutines({ botThreadId, onOpenRoutines, onRoutineCount }: { readonly botThreadId: string | null; readonly onOpenRoutines: () => void; readonly onRoutineCount?: ((count: number) => void) | undefined }) {
  const client = useOptionalHostClient();
  const now = useOptionalHostNow();
  const missedSupported = useRoutineMissedSupported(client);
  const [bound, setBound] = useState(() => ({ client, store: createHostRoutinesStore(client), generation: 0 }));
  if (bound.client !== client) setBound({ client, store: createHostRoutinesStore(client), generation: bound.generation + 1 });
  const connection = useHostSelector(
    (s) => overviewConnection({ connection: s.connection, everConnected: s.everConnected === true, fromCache: s.fromCache }),
    Object.is,
  );
  // Keyed by client: another client remounts the card, so no row, switch or late answer of the old one survives.
  return <BotOverviewRoutines showMissed={missedSupported === true} key={bound.generation} store={bound.store} botThreadId={botThreadId} connection={connection} now={now} onOpenRoutines={onOpenRoutines} onRoutineCount={onRoutineCount} />;
}
