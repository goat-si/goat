import { useBotRoutineEdit } from "../../host/useBotRoutineEdit.ts";
import { useLatestRef } from "../../lib/useLatest.ts";
import { visibleInterval } from "../../lib/visibleInterval.ts";
import { Suspense, useEffect, useId, useState } from "react";
import { useHostSelector, useOptionalHostClient, useOptionalHostNow } from "../../host/HostProvider.tsx";
import { useHostCapability } from "../../host/hostCapabilityHook.ts";
import { useWebLocale, useWebT } from "../../i18n/index.ts";
import { HostErrorText } from "../../i18n/HostErrorText.tsx";
import { shortTime } from "../../lib/format.ts";
import * as P from "../../paper/parts.tsx";
import type { ThreadSidePanelSlotProps } from "../../feature-sdk/slots.ts";
import { createHostRoutinesStore } from "../../settings/routines/hostAdapter.ts";
import { remoteRoutinesClient } from "../../host/remoteBotsClient.ts";
import type { MachineRef } from "@goat2/contracts-rs";
import { isCompletedOneShot } from "./oneShotRoutine.ts";
import { formatRoutineSchedule, type RoutineEntry, type RoutineLastRunStatus, type RoutinesStorePort } from "../../settings/routines/types.ts";
import { ClockChromeIcon, EditChromeIcon, PlusChromeIcon } from "../../bot-home/BotChromeChips.tsx";
import { fillCopy, useBotHomeCopy, type BotHomeCopy } from "../../bot-home/copy.ts";
import { overviewConnection, type OverviewConnection } from "../../bot-home/taskListState.ts";
import { VisibleSpin } from "./VisibleSpin.tsx";
import "../../bot-home/botHome.css";
import { HintTooltip } from "../../HintTooltip.tsx";

export const BOT_ROUTINES_ROW_LIMIT = 2;
/** The host pushes no scheduled-task events, so a visible card asks again this often (and when the window shows again). */
export const BOT_ROUTINES_REFRESH_MS = 30_000;

const FONT = 'var(--font-sans)';
const INK = "var(--goat2-ink, #0D0D0D)";
const MUTED = "var(--goat2-muted, #5D5D5D)";
const DANGER = "var(--goat2-danger, #D83A3A)";

type LoadState =
  | { readonly kind: "loading" }
  | { readonly kind: "ready"; readonly routines: readonly RoutineEntry[]; readonly timeZone: string | null }
  | { readonly kind: "unavailable" }
  | { readonly kind: "error"; readonly message: string | null };

function replaceRoutine(state: LoadState, id: string, patch: Partial<RoutineEntry>): LoadState {
  return state.kind === "ready"
    ? { ...state, routines: state.routines.map((item) => item.id === id ? { ...item, ...patch } : item) }
    : state;
}

function RoutinesSkeleton({ label }: { readonly label: string }) {
  return (
    <div className="bh-group-card" data-routines-loading="" role="status" aria-label={label} aria-busy="true">
      {[0, 1].map((i) => (
        <div key={i} aria-hidden="true" className="bh-group-row" data-divider={i > 0 ? "true" : undefined}>
          <span style={{ backgroundColor: "var(--goat2-surface-muted, #F3F3F3)", borderRadius: 999, flexShrink: 0, height: 14, width: 14 }} />
          <span style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", gap: 4 }}>
            <span style={{ backgroundColor: "var(--goat2-surface-muted, #F3F3F3)", borderRadius: "max(0px, calc(var(--radius-mark) - 2px))", display: "block", height: 12, width: i === 0 ? "64%" : "52%" }} />
            <span style={{ backgroundColor: "var(--goat2-surface-muted, #F3F3F3)", borderRadius: "max(0px, calc(var(--radius-mark) - 2px))", display: "block", height: 10, width: "34%" }} />
          </span>
          <span style={{ backgroundColor: "var(--goat2-surface-muted, #F3F3F3)", borderRadius: 99, flexShrink: 0, height: 18, width: 32 }} />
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
      return routine.enabled && routine.startsAt && Date.parse(routine.startsAt) > now.getTime()
        ? fillCopy(copy.routineStarts, { time: shortTime(routine.startsAt, now) })
        : copy.routineNeverRun;
  }
}

/** A 32x18 pill toggle inside a 24px-tall hit area (WCAG 2.2 target size); ink when on, neutral track when off. */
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
          backgroundColor: on ? INK : "var(--goat2-toggle-off, #D4D6DC)",
          borderRadius: 99,
          boxSizing: "border-box",
          display: "flex",
          height: 18,
          justifyContent: on ? "flex-end" : "flex-start",
          opacity: inactive ? 0.5 : 1,
          padding: 2,
          transition: "background-color 120ms ease",
          width: 32,
        }}
      >
        <span style={{ backgroundColor: "var(--goat2-primary-ink, #FFFFFF)", borderRadius: 99, boxShadow: "var(--goat2-shadow-switch-thumb, 0 1px 2px rgb(0 0 0 / 12%))", height: 14, width: 14 }} />
      </span>
    </button>
  );
}

function RoutineSummary({ routine, runLine, cadence }: { routine: RoutineEntry; runLine: string; cadence: string }) {
  return (
    <>
      <span style={{ paddingTop: 2 }}><RunGlyph status={routine.lastRunStatus} /></span>
      <span style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", gap: 4, minWidth: 0 }}>
        <span
          style={{ color: routine.enabled ? INK : MUTED, fontFamily: FONT, fontSize: 13, fontWeight: 500, lineHeight: "17px", overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}
        >
          {routine.title}
        </span>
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
            <span className="bh-fact" data-routine-cadence="">
              <ClockChromeIcon size={11} />
              <span className="bh-fact-text">{cadence}</span>
            </span>
          ) : null}
        </span>
      </span>
    </>
  );
}

export interface BotOverviewRoutinesProps {
  readonly store: RoutinesStorePort;
  readonly machine?: MachineRef | null;
  readonly RoutineEdit: ThreadSidePanelSlotProps["RoutineEdit"];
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

function useBotRoutines(
  store: RoutinesStorePort, botThreadId: string | null, open: boolean, onRoutineCount: BotOverviewRoutinesProps["onRoutineCount"],
) {
  const [load, setLoad] = useState<LoadState>({ kind: "loading" });
  const [reloadNonce, setReloadNonce] = useState(0);
  const countRef = useLatestRef(onRoutineCount);
  const [confirmed, setConfirmed] = useState(false);
  const retry = () => setReloadNonce((n) => n + 1);

  // ratchet-allow react-effect-hooks -- asks the host for its routines when the link opens, on Retry, on a bot switch, every BOT_ROUTINES_REFRESH_MS while the window is visible and when it shows again (no host push exists); offline sends nothing
  useEffect(() => {
    if (!open) { setConfirmed(false); return; }
    let active = true;
    setLoad((prev) => (prev.kind === "ready" ? prev : { kind: "loading" }));
    const ask = (quiet: boolean) => {
      store
        .listRoutines()
        .then((result) => {
          if (!active) return;
          if (result.ok) {
            setConfirmed(true);
            setLoad({ kind: "ready", routines: result.routines, timeZone: result.timeZone ?? null });
            countRef.current?.(botOwnedRoutines(result.routines, botThreadId).length);
          } else if (result.kind === "unavailable") setLoad({ kind: "unavailable" });
          // A failed background refresh keeps the rows it already showed; the first load says what went wrong.
          else if (!quiet) setLoad({ kind: "error", message: result.message ?? null });
        })
        .catch((error: unknown) => {
          if (active && !quiet) setLoad({ kind: "error", message: error instanceof Error ? error.message : null });
        });
    };
    ask(false);
    // Refreshes only while the page shows (no timer runs while it is hidden), and once at once when it shows again.
    const stop = visibleInterval(() => ask(true), BOT_ROUTINES_REFRESH_MS);
    return () => {
      active = false;
      stop();
    };
  }, [store, open, reloadNonce, botThreadId]);

  return { load, setLoad, confirmed, retry };
}

export function BotOverviewRoutines({ store, machine = null, RoutineEdit, botThreadId, connection, now, onOpenRoutines, onRoutineCount }: BotOverviewRoutinesProps) {
  const copy = useBotHomeCopy();
  const locale = useWebLocale();
  const webT = useWebT();
  const titleId = useId();
  const open = connection === "open";
  const { load, setLoad, confirmed, retry } = useBotRoutines(store, botThreadId, open, onRoutineCount);
  const [showAll, setShowAll] = useState(false);
  // Completed one-time routines (oneShotRoutine.ts) fold away until asked for.
  const [showDone, setShowDone] = useState(false);
  const [pending, setPending] = useState<ReadonlySet<string>>(() => new Set());
  const [toggleErrors, setToggleErrors] = useState<ReadonlyMap<string, string>>(() => new Map());
  // A new store is another host (or client): drop its rows, pending switches and errors so nothing stale can be
  // clicked, and let only answers from the current store land (storeRef below).
  const [boundStore, setBoundStore] = useState(store);
  if (boundStore !== store) {
    setBoundStore(store);
    setLoad({ kind: "loading" });
    setPending(new Set());
    setToggleErrors(new Map());
    setShowAll(false);
    setShowDone(false);
  }
  // Another bot: its own list starts collapsed, with no error left from this bot's rows.
  const [boundBot, setBoundBot] = useState(botThreadId);
  if (boundBot !== botThreadId) {
    setBoundBot(botThreadId);
    setToggleErrors(new Map());
    setShowAll(false);
    setShowDone(false);
  }
  const storeRef = useLatestRef(store);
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
      setLoad((prev) => replaceRoutine(prev, routine.id, updated ?? { enabled }));
    };
    store
      .setRoutineEnabled(routine.id, enabled)
      .then((result) => settle(result.ok ? null : result.message, result.ok ? (result.routine ?? null) : null))
      .catch((error: unknown) => settle(error instanceof Error ? error.message : String(error), null));
  };

  const routines = load.kind === "ready" ? botOwnedRoutines(load.routines, botThreadId) : [];
  const { editing, editPlace, setEditing } = useBotRoutineEdit(machine, botThreadId, routines);
  const nowDate = now();
  const timeZone = load.kind === "ready" ? load.timeZone : null;
  // A row with a failed switch stays in view with its reason.
  const done = routines.filter((routine) => !toggleErrors.has(routine.id) && isCompletedOneShot(routine, nowDate.getTime(), timeZone));
  const current = routines.filter((routine) => !done.includes(routine));
  const visible = showAll ? current : current.slice(0, BOT_ROUTINES_ROW_LIMIT);
  const hiddenCount = current.length - BOT_ROUTINES_ROW_LIMIT;

  // No routines: only the way to make one, without a section around nothing (DESIGN.md 4.4).
  if (!editing && load.kind === "ready" && open && routines.length === 0) {
    return (
      <div data-bot-routines="" data-routines-empty="">
        <button type="button" className="bh-section-action" data-routines-new="" aria-label={copy.routinesNewLabel} onClick={onOpenRoutines}>
          <PlusChromeIcon size={12} />
          {copy.routinesNew}
        </button>
      </div>
    );
  }

  const update: RoutinesStorePort["updateRoutine"] = async (id, input) => {
    const result = await store.updateRoutine(id, input);
    if (result.ok && storeRef.current === store) {
      const saved = result.routine;
      if (saved) setLoad((prev) => replaceRoutine(prev, id, saved));
      retry();
    }
    return result;
  };

  const row = (routine: RoutineEntry) => {
    const busy = pending.has(routine.id);
    const error = toggleErrors.get(routine.id) ?? null;
    // Run result first, then the schedule cadence chip so both stay scannable in the 320 px panel.
    const runLine = [routine.enabled ? null : copy.routinePaused, runText(routine, nowDate, copy)].filter((part): part is string => Boolean(part)).join(" · ");
    const cadence = formatRoutineSchedule(routine.schedule, locale);
    return (
      <li key={routine.id} data-routine-row={routine.id} className="bh-group-item">
        <div style={{ alignItems: "flex-start", display: "flex", gap: 10, minHeight: 36 }}>
          <RoutineSummary routine={routine} runLine={runLine} cadence={cadence} />
          <button type="button" aria-haspopup="dialog" className="bh-section-icon-btn" disabled={!open || busy || !confirmed}
            aria-label={webT("settings.routines.editButton") + " · " + routine.title} onClick={() => setEditing(routine)}>
            <EditChromeIcon />
          </button>
          <ScheduleSwitch
            on={routine.enabled}
            busy={busy}
            disabled={!open || !confirmed}
            label={fillCopy(copy.routineSwitchLabel, { title: routine.title })}
            onToggle={() => toggle(routine)}
          />
        </div>
        {error !== null ? (
          <div role="alert" style={{ color: DANGER, fontFamily: FONT, fontSize: 12, lineHeight: "16px", paddingLeft: 24 }}>{error}</div>
        ) : null}
      </li>
    );
  };

  let body;
  if (load.kind === "ready" && routines.length > 0) {
    body = (
        <div className="bh-group-card">
          {!open ? <div data-routines-offline="" role="status" className="bh-group-status-bar">{copy.routinesOfflineSaved}</div> : null}
          {visible.length > 0 ? <ul data-routines-list="" className="bh-group-list">
            {visible.map(row)}
          </ul> : null}
          {hiddenCount > 0 ? (
            <button type="button" className="bh-group-footer" data-routines-more="" aria-expanded={showAll} onClick={() => setShowAll((v) => !v)}>
              {showAll ? copy.routinesShowLess : fillCopy(copy.routinesShowMore, { count: hiddenCount })}
            </button>
          ) : null}
          {done.length > 0 ? (
            <button type="button" className="bh-group-footer" data-routines-completed="" aria-expanded={showDone} onClick={() => setShowDone((v) => !v)}>
              {fillCopy(copy.routinesCompleted, { count: done.length })}
            </button>
          ) : null}
          {showDone && done.length > 0 ? <ul data-routines-completed-list="" className="bh-group-list">{done.map(row)}</ul> : null}
        </div>
      );
  } else if (!open && connection === "offline") {
    body = (
      <div className="bh-group-card">
        <div data-routines-offline="" role="status" className="bh-group-empty">{copy.routinesOffline}</div>
      </div>
    );
  } else if (load.kind === "unavailable" && !editing) {
    // Nothing to list and nothing to add on this host: one quiet line at the panel's end (botHome.css) instead of a section.
    return <p data-bot-routines="" data-routines-unavailable="" role="status" className="bh-inspector-footnote">{copy.routinesUnavailable}</p>;
  } else if (load.kind === "error") {
    body = (
      <div className="bh-group-card">
        <div data-routines-error="" role="alert" className="bh-group-empty">
          <span style={{ display: "flex", flexDirection: "column", minWidth: 0 }}>
            <span style={{ color: INK }}>{copy.routinesError}</span>
            {load.message ? <span data-routines-error-reason="" style={{ overflowWrap: "anywhere" }}><HostErrorText message={load.message} /></span> : null}
          </span>
          <button type="button" className="bh-button" data-variant="outline" data-routines-retry="" onClick={retry}>
            {copy.routinesRetry}
          </button>
        </div>
      </div>
    );
  } else {
    body = <RoutinesSkeleton label={copy.routinesLoading} />;
  }

  const listed = routines.some((item) => item.id === editing?.id);
  const blocked = !open ? webT("settings.routines.error.notConnected")
    : load.kind === "error" ? load.message || copy.routinesError
    : load.kind === "loading" || (!confirmed && load.kind === "ready") ? webT("settings.routines.loadingLabel")
    : !listed ? webT("settings.routines.error.updateFailed") : null;
  return (
    <section aria-labelledby={titleId} data-bot-routines="" className="bh-inspector-section">
      {editing && (
        <Suspense fallback={null}>
          <RoutineEdit key={editPlace} editPlace={editPlace} editing={editing} locale={locale} remoteMachine={machine} blocked={blocked}
            onUpdate={update} onCancel={() => setEditing(null)} onRetry={open && load.kind !== "loading" ? retry : undefined} />
        </Suspense>
      )}
      <div className="bh-section-header">
        <span className="bh-section-head-left">
          <h3 id={titleId} className="bh-section-label">{copy.routinesTitle}</h3>
          {load.kind === "ready" && routines.length > 0 ? (
            <span data-routines-count="" className="bh-section-count">
              {routines.length}
            </span>
          ) : (
            <span data-routines-count="" className="bh-section-count" />
          )}
        </span>
        <HintTooltip label={copy.routinesNew}>
          <button
            type="button"
            className="bh-section-icon-btn"
            data-routines-new=""
            aria-label={copy.routinesNewLabel}
            onClick={onOpenRoutines}
          >
            <PlusChromeIcon size={13} />
          </button>
        </HintTooltip>
      </div>
      {body}
    </section>
  );
}

/** The Overview's Routines card on the live host: one host store per client, reloaded when the link reopens. With
 * `machine` the bot lives on another computer, whose routines are read and switched there (host_status remoteRoutines). */
export default function HostBotOverviewRoutines({ machine = null, ...props }: Omit<BotOverviewRoutinesProps, "store" | "connection" | "now">) {
  const client = useOptionalHostClient();
  const now = useOptionalHostNow();
  const nodeId = machine?.nodeId ?? null;
  const remoteRoutines = useHostCapability(machine ? client : null, "remoteRoutines");
  const storeOf = () => createHostRoutinesStore(client && machine ? remoteRoutinesClient(client, machine) : client);
  const [bound, setBound] = useState(() => ({ client, nodeId, store: storeOf(), generation: 0 }));
  if (bound.client !== client || bound.nodeId !== nodeId) setBound({ client, nodeId, store: storeOf(), generation: bound.generation + 1 });
  const connection = useHostSelector(
    (s) => overviewConnection({ connection: s.connection, everConnected: s.everConnected === true, fromCache: s.fromCache }),
    Object.is,
  );
  if (machine && remoteRoutines === false) return null;
  const link = machine && remoteRoutines === null && connection === "open" ? "connecting" : connection;
  return <BotOverviewRoutines key={bound.generation} store={bound.store} machine={machine} connection={link} now={now} {...props} />;
}
