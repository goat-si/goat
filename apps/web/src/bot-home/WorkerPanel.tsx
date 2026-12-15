// Work Peek: a worker thread in the bot home's right panel (UX-AGENT-ACTION-01, owner D3/D4 2026-12-04). The bot chat no
// longer shows task cards, so this panel carries them: what the task is for (the brief the bot gave it), where it is (the
// latest humanized step, a live elapsed time), a Stop that says what stays, the result first once it ends, and the
// activity anchored to the bottom-most latest work with tool batches collapsed by default, plus "Open in Threads" for the
// full log. Loading, out of reach, a missing task and a failed load each say so (UX-STATE-01).
import { goatBotPreviewText } from "@goat2/client/goat-bot-preview-text";
import { useId, useLayoutEffect, useRef, useState, useSyncExternalStore, type ReactNode } from "react";
import { isKnownTurnItem } from "@goat2/contracts-rs";
import * as P from "../paper/parts.tsx";
import { useClient, useHostContext, useHostSelector, useThread, useThreadView } from "../host/HostProvider.tsx";
import { cardsSettled } from "../host/store.ts";
import type { TranscriptEntry } from "../host/deriveThread.ts";
import { effectiveThreadCwd } from "../host/threadCwd.ts";
import type { LogLine, ThreadCard, TurnItem } from "../host/wire.ts";
import { duration } from "../lib/format.ts";
import { secondTick } from "../lib/clock.ts";
import { generalWorkCopy, V1BotMarkdown } from "../surfaces.ts";
import { HintTooltip } from "../HintTooltip.tsx";
import { useWebLocale, webT } from "../i18n/index.ts";
import { localizeHostError } from "../i18n/hostErrors.ts";
import { fillCopy, useBotHomeCopy, type BotHomeCopy } from "./copy.ts";
import { taskListState } from "./taskListState.ts";
import "../motion/microMotion.css";
import {
  isWorkerToolTurnItem,
  presentTurnItemStep,
  presentWorkStep,
  turnItemStepKey,
  type PresentedWorkerStep,
} from "./workerStepPresentation.ts";
import "./botHome.css";
import { GeneralWorkTimeline } from "./GeneralWorkTimeline.tsx";

type Outcome = { readonly label: string; readonly detail: string | null; readonly next: string | null };

function outcomeOf(card: ThreadCard, ranBefore: boolean, copy: BotHomeCopy): Outcome | null {
  const excerpt = card.latestAnswerExcerpt || null;
  if (card.status === "needs_you") return { label: copy.peekOutcomeNeedsYou, detail: card.needsYou?.summary ?? excerpt, next: null };
  if (card.status === "failed" || card.latestRunOutcome === "failed") return { label: copy.peekOutcomeFailed, detail: excerpt, next: copy.peekFailedNext };
  // goat2_p7_host_events S1: the bot's tools were narrowed; the host's run.finished reason says so (v1
  // channelBotToolRevocation.ts:31 "Stopped: <name>'s tools changed").
  if (card.latestRunOutcome === "tools_changed") return { label: copy.peekOutcomeToolsChanged, detail: card.latestRunReason?.trim() || excerpt, next: null };
  if (card.latestRunOutcome === "interrupted" || card.latestRunOutcome === "stopped_by_person") return { label: copy.peekOutcomeStopped, detail: excerpt, next: null };
  if (card.latestRunOutcome === "completed" || ranBefore) return { label: copy.peekOutcomeDone, detail: excerpt, next: null };
  return null;
}

function indexRawTurnItems(
  lines: ReadonlyArray<LogLine> | undefined,
  running: Readonly<Record<string, TurnItem>> | undefined,
): { readonly byKey: ReadonlyMap<string, TurnItem>; readonly runningTools: ReadonlyArray<TurnItem> } {
  const byKey = new Map<string, TurnItem>();
  if (lines) {
    for (const line of lines) {
      if (line.type === "item.completed" && isKnownTurnItem(line.item)) {
        byKey.set(turnItemStepKey(line.item), line.item);
      }
    }
  }
  const runningTools: TurnItem[] = [];
  if (running) {
    for (const item of Object.values(running)) {
      if (!isKnownTurnItem(item)) continue;
      byKey.set(turnItemStepKey(item), item);
      if (isWorkerToolTurnItem(item)) {
        runningTools.push(item);
      }
    }
    runningTools.sort((a, b) => (a.ordinal ?? 0) - (b.ordinal ?? 0));
  }
  return { byKey, runningTools };
}

function latestStepText(
  entries: ReadonlyArray<TranscriptEntry>,
  rawByKey: ReadonlyMap<string, TurnItem>,
  runningTools: ReadonlyArray<TurnItem>,
): string | null {
  for (let i = runningTools.length - 1; i >= 0; i--) {
    const item = runningTools[i];
    if (!item) continue;
    const presented = presentTurnItemStep(item, { active: true });
    if (presented?.label) return presented.label;
  }
  for (let i = entries.length - 1; i >= 0; i--) {
    const e = entries[i];
    if (e?.kind !== "work") continue;
    const last = e.steps.at(-1);
    if (last) {
      const presented = presentWorkStep(last, rawByKey.get(last.key), { active: false });
      if (presented.label) return presented.label;
    }
  }
  return null;
}

function StepIcon({ kind }: { kind: PresentedWorkerStep["kind"] }) {
  if (kind === "read") {
    return (
      <svg width="13" height="13" viewBox="0 0 24 24" aria-hidden="true">
        <path d="M2.5 12s3.5-6.5 9.5-6.5S21.5 12 21.5 12s-3.5 6.5-9.5 6.5S2.5 12 2.5 12Z" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" />
        <circle cx="12" cy="12" r="2.5" fill="none" stroke="currentColor" strokeWidth="1.8" />
      </svg>
    );
  }
  if (kind === "edit") {
    return (
      <svg width="13" height="13" viewBox="0 0 24 24" aria-hidden="true">
        <path d="M12 20h9" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" />
        <path d="M16.5 3.5a2.12 2.12 0 1 1 3 3L7 19l-4 1 1-4Z" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" />
      </svg>
    );
  }
  return (
    <svg width="13" height="13" viewBox="0 0 24 24" aria-hidden="true">
      <path d="m6 9 4 3-4 3" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" />
      <path d="M12 15h6" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" />
    </svg>
  );
}

function WorkerStepRow({ step, live = false }: { step: PresentedWorkerStep; live?: boolean }) {
  return (
    <div className="bh-worker-step" data-worker-step-row="" data-step-live={live ? "true" : undefined}>
      <span className="bh-worker-step-icon">
        {live ? <span className="bh-worker-live-dot" aria-hidden="true" /> : <StepIcon kind={step.kind} />}
      </span>
      <span className="bh-worker-step-label">{step.label}</span>
    </div>
  );
}

function WorkerActivityFold({
  entry,
  nowIso,
  rawByKey,
  liveRunningSteps,
  copy,
}: {
  entry: Extract<TranscriptEntry, { kind: "work" }>;
  nowIso: string;
  rawByKey: ReadonlyMap<string, TurnItem>;
  liveRunningSteps: ReadonlyArray<PresentedWorkerStep>;
  copy: BotHomeCopy;
}) {
  // Default-collapsed so opening Activity shows a clean, scannable summary instead of dozens of raw tool rows.
  const [open, setOpen] = useState(false);
  const completedSteps = entry.steps.map((step) =>
    presentWorkStep(step, rawByKey.get(step.key), { active: false }),
  );
  const isRunningBatch = entry.finishedAt === null;
  const elapsed = duration(entry.startedAt, entry.finishedAt ?? nowIso);
  const heading = isRunningBatch
    ? fillCopy(copy.workerWorkingFor, { elapsed })
    : entry.outcome === "interrupted"
      ? fillCopy(copy.workerStoppedAfter, { elapsed })
      : fillCopy(copy.workerWorkedFor, { elapsed });
  const count = completedSteps.length;
  const countText =
    count > 0 ? fillCopy(count === 1 ? copy.workerStepsOne : copy.workerStepsOther, { count }) : null;
  const latestLive = isRunningBatch ? liveRunningSteps.at(-1) ?? null : null;

  return (
    <div className="bh-worker-fold">
      {count > 0 ? (
        <button
          type="button"
          className="bh-worker-fold-btn"
          aria-expanded={open}
          data-worker-fold={open ? "open" : "closed"}
          onClick={() => setOpen((v) => !v)}
        >
          <svg
            className="bh-worker-fold-chevron"
            width="12"
            height="12"
            viewBox="0 0 12 12"
            aria-hidden="true"
          >
            <path d="M4.25 2.75 7.75 6l-3.5 3.25" fill="none" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" strokeLinejoin="round" />
          </svg>
          <span>{heading}</span>
          {countText ? <span className="bh-worker-fold-count">· {countText}</span> : null}
        </button>
      ) : (
        <div className="bh-worker-note bh-tabular">{heading}</div>
      )}
      {open && count > 0 ? (
        <div className="bh-worker-fold-steps" data-worker-fold-steps="">
          {completedSteps.map((step) => (
            <WorkerStepRow key={step.key} step={step} />
          ))}
        </div>
      ) : null}
      {latestLive ? <WorkerStepRow step={latestLive} live /> : null}
    </div>
  );
}

function Section({ label, children, ...data }: { label: string; children: ReactNode } & Record<`data-${string}`, string>) {
  return (
    <div {...data} className="bh-worker-section">
      <div className="bh-worker-label">{label}</div>
      {children}
    </div>
  );
}

type StopState = { readonly pending: boolean; readonly error: string | null };

const NO_CLOCK_SUBSCRIBE = () => () => {};
const STATIC_CLOCK_SNAPSHOT = () => 0;
/** The host clock as ISO text; second only keys the read (see WorkerPanel). */
function clockAt(now: () => Date, second: number): string {
  void second;
  return now().toISOString();
}

/** threadId is the store key (threadKey: machine-scoped for a remote card); commands take card.id plus card.machine. */
export function WorkerPanel({ threadId, onBack, onOpen }: { threadId: string; onBack: () => void; onOpen: () => void }) {
  const client = useClient();
  const copy = useBotHomeCopy();
  const locale = useWebLocale();
  const card = useHostSelector((s) => s.state.cards[threadId], Object.is);
  const load = useHostSelector(
    (s) => taskListState({ connection: s.connection, everConnected: s.everConnected === true, fromCache: s.fromCache, settled: cardsSettled(s.state) }),
    Object.is,
  );
  const view = useThreadView(threadId);
  const { now } = useHostContext();
  const t = useThread(threadId);
  const stopNoteId = useId();
  const general = card?.botWorkKind === "general";
  const isRunning = card?.status === "running" || (general && !!card.activeRunId && card.status !== "needs_you");
  // Per task: a stop that settles after the person moved to another task updates only its own task (terra r1 P2).
  const [stops, setStops] = useState<Readonly<Record<string, StopState>>>({});
  // A running task's elapsed time follows the shared second clock (paused while the window is hidden). The second is an
  // argument of the clock read, so React Compiler reads the clock again each second; a private interval only re-rendered
  // the panel, and the compiled panel kept the cached time.
  const second = useSyncExternalStore(isRunning ? secondTick.subscribe : NO_CLOCK_SUBSCRIBE, isRunning ? secondTick.getSnapshot : STATIC_CLOCK_SNAPSHOT, STATIC_CLOCK_SNAPSHOT);
  const nowIso = clockAt(now, second);
  const run = t.lastRun;
  const activeStartedAt = isRunning ? (t.activeRunStartedAt ?? card?.activeRunStartedAt ?? null) : null;
  const state = isRunning
    ? copy.workerStatusWorking
    : card?.status === "failed"
      ? copy.peekOutcomeFailed
      : card?.status === "needs_you"
        ? copy.peekOutcomeNeedsYou
        : copy.peekOutcomeDone;
  const took = activeStartedAt ? duration(activeStartedAt, nowIso) : run ? duration(run.startedAt, run.finishedAt ?? nowIso) : null;
  const meta = [state, took, card?.engine.modelSelection.model].filter(Boolean).join(" · ");

  // Index raw TurnItems (completed + currently running) so step humanization sees full tool input & live state.
  const { byKey: rawByKey, runningTools } = indexRawTurnItems(view?.lines, view?.running);
  const liveRunningSteps: PresentedWorkerStep[] = [];
  for (const item of runningTools) {
    const presented = presentTurnItemStep(item, { active: true });
    if (presented) liveRunningSteps.push(presented);
  }

  // The goal: the first brief the thread got, when its log starts at the beginning (a trimmed log may not hold it).
  const brief = t.hasOlder ? undefined : t.entries.find((e): e is Extract<TranscriptEntry, { kind: "user" }> => e.kind === "user" && e.source !== "system");
  const activity = brief ? t.entries.filter((e) => e.key !== brief.key) : t.entries;
  const latestStep = isRunning ? (latestStepText(t.entries, rawByKey, runningTools) ?? copy.peekStarting) : null;
  const outcome = card && !isRunning ? outcomeOf(card, run !== null, copy) : null;
  const stopState = stops[threadId] ?? null;

  // Anchor the Activity scroll container to the bottom-most latest work on open and while pinned to bottom.
  const scrollRef = useRef<HTMLDivElement | null>(null);
  const pinnedToBottomRef = useRef(true);
  const lastThreadIdRef = useRef(threadId);
  const lastEntry = activity.at(-1);
  const activitySignature = `${card ? 1 : 0}:${activity.length}:${lastEntry?.key ?? ""}:${lastEntry?.kind === "bot" ? lastEntry.text.length : lastEntry?.kind === "work" ? lastEntry.steps.length : 0}:${liveRunningSteps.at(-1)?.key ?? ""}:${t.caughtUp ? 1 : 0}`;
  // ratchet-allow react-effect-hooks -- anchor worker activity drawer to latest work on open and while pinned to bottom
  useLayoutEffect(() => {
    if (lastThreadIdRef.current !== threadId) {
      lastThreadIdRef.current = threadId;
      pinnedToBottomRef.current = true;
    }
    const el = scrollRef.current;
    if (el && pinnedToBottomRef.current) {
      el.scrollTop = el.scrollHeight;
    }
  }, [threadId, activitySignature]);

  const handleActivityScroll = () => {
    const el = scrollRef.current;
    if (!el) return;
    pinnedToBottomRef.current = el.scrollHeight - el.scrollTop - el.clientHeight <= 24;
  };

  const requestStop = () => {
    if (!card || stopState?.pending) return;
    const key = threadId;
    const settle = (next: StopState) => setStops((prev) => ({ ...prev, [key]: next }));
    settle({ pending: true, error: null });
    client.command({ type: "stop_thread", threadId: card.id, ...(card.machine ? { machine: card.machine } : {}) }).then(
      (result) =>
        settle({
          pending: false,
          error: result.ok
            ? null
            : result.error?.message
              ? localizeHostError(result.error.message)
              : webT("app.hostRefused"),
        }),
      (error: unknown) =>
        settle({
          pending: false,
          error: error instanceof Error && error.message.trim() ? localizeHostError(error.message) : webT("app.hostRefused"),
        }),
    );
  };

  const header = (
    <div className="bh-worker-header">
      <HintTooltip label={copy.peekBack}>
        <button
          type="button"
          aria-label={copy.peekBack}
          onClick={onBack}
          className="bh-worker-icon-btn"
        >
          <svg width="16" height="16" viewBox="0 0 24 24" aria-hidden="true" style={{ flexShrink: 0 }}>
            <path d="m12 19-7-7 7-7" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
            <path d="M19 12H5" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
          </svg>
        </button>
      </HintTooltip>
      <div className="bh-worker-header-actions">
        {card ? (
          <button
            type="button"
            data-worker-open-in-threads=""
            data-variant="outline"
            onClick={onOpen}
            className="bh-button"
          >
            <svg width="14" height="14" viewBox="0 0 24 24" aria-hidden="true" style={{ flexShrink: 0 }}>
              <path d="M15 3h6v6" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
              <path d="m21 3-7 7" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
              <path d="m3 21 7-7" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
              <path d="M9 21H3v-6" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
            </svg>
            {general ? generalWorkCopy(locale).details : copy.peekOpenInThreads}
          </button>
        ) : null}
        <HintTooltip label={copy.peekCloseThread}>
          <button
            type="button"
            aria-label={copy.peekCloseThread}
            onClick={onBack}
            className="bh-worker-icon-btn"
          >
            <svg width="16" height="16" viewBox="0 0 24 24" aria-hidden="true" style={{ flexShrink: 0 }}>
              <path d="M18 6 6 18" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
              <path d="m6 6 12 12" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
            </svg>
          </button>
        </HintTooltip>
      </div>
    </div>
  );

  const frame = (children: ReactNode) => (
    <div className="bh-worker-frame" data-worker-frame="" data-goat-view-enter="">
      {header}
      {children}
    </div>
  );

  if (!card) {
    if (load === "loading") {
      return frame(
        <div
          data-worker-state="loading"
          role="status"
          aria-busy="true"
          style={{ display: "flex", flexDirection: "column", gap: 12, paddingTop: 4 }}
        >
          <span className="bh-sr-only">{copy.peekLoading}</span>
          <div data-goat-skeleton-delay="" aria-hidden="true" style={{ display: "flex", flexDirection: "column", gap: 10 }}>
            <span className="goat2-skeleton-bar" style={{ height: 18, width: "68%" }} />
            <span className="goat2-skeleton-bar" style={{ height: 12, width: "42%" }} />
            <span className="goat2-skeleton-bar" style={{ height: 12, width: "92%", marginTop: 8 }} />
            <span className="goat2-skeleton-bar" style={{ height: 12, width: "76%" }} />
          </div>
        </div>,
      );
    }
    return frame(
      <div data-worker-state={load === "offline" ? "offline" : "missing"} role="status" style={{ display: "flex", flexDirection: "column", gap: 10 }}>
        <div className="bh-worker-body">{load === "offline" ? copy.peekOfflineMissing : copy.peekMissing}</div>
        <button type="button" onClick={onBack} className="bh-button" data-variant="outline" style={{ alignSelf: "flex-start" }}>{copy.peekBack}</button>
      </div>,
    );
  }

  const lastActivityEntry = activity.at(-1);
  const lastActivityIsRunningWork = lastActivityEntry?.kind === "work" && lastActivityEntry.finishedAt === null;
  const trailingLiveStep = isRunning && !lastActivityIsRunningWork ? (liveRunningSteps.at(-1) ?? null) : null;

  const activityBody = view?.subscriptionError ? (
    <div data-worker-state="error" role="alert" style={{ display: "flex", flexDirection: "column", gap: 8 }}>
      <div className="bh-worker-body">{copy.peekLoadError}</div>
      <div className="bh-worker-note">{localizeHostError(view.subscriptionError)}</div>
      <button type="button" onClick={() => client.retryThreadView(threadId)} className="bh-button" data-variant="outline" style={{ alignSelf: "flex-start" }}>{copy.peekRetry}</button>
    </div>
  ) : !t.caughtUp && activity.length === 0 && !trailingLiveStep ? (
    load === "offline" ? (
      <div data-worker-state="offline-activity" role="status" className="bh-worker-note">
        {copy.peekOfflineActivity}
      </div>
    ) : (
      <div
        data-worker-state="loading-activity"
        role="status"
        aria-busy="true"
        style={{ display: "flex", flexDirection: "column", gap: 8, paddingTop: 4 }}
      >
        <span className="bh-sr-only">{copy.peekLoadingActivity}</span>
        <div data-goat-skeleton-delay="" aria-hidden="true" style={{ display: "flex", flexDirection: "column", gap: 8 }}>
          <span className="goat2-skeleton-bar" style={{ height: 12, width: "84%" }} />
          <span className="goat2-skeleton-bar" style={{ height: 12, width: "62%" }} />
          <span className="goat2-skeleton-bar" style={{ height: 12, width: "74%" }} />
        </div>
      </div>
    )
  ) : (
    <>
      {load === "offline" ? <div data-worker-state="offline-activity" role="status" className="bh-worker-note">{copy.peekOfflineActivity}</div> : null}
      {activity.map((e, idx) =>
        e.kind === "user" && e.source === "system" ? (
          <P.RoutineLine key={e.key} text={e.text} />
        ) : e.kind === "user" ? (
          <P.PanelUserBubble key={e.key} text={e.text} />
        ) : e.kind === "work" ? (
          <WorkerActivityFold
            key={`${threadId}:${e.key}`}
            entry={e}
            nowIso={nowIso}
            rawByKey={rawByKey}
            liveRunningSteps={idx === activity.length - 1 ? liveRunningSteps : []}
            copy={copy}
          />
        ) : e.kind === "bot" ? (
          <P.PanelAnswer
            key={e.key}
            text={
              <V1BotMarkdown
                text={e.text}
                streaming={e.streaming}
                streamingId={e.key.replace(/^stream-/, "")}
                threadId={threadId}
                cwd={effectiveThreadCwd(card)}
              />
            }
          />
        ) : null,
      )}
      {trailingLiveStep ? <WorkerStepRow step={trailingLiveStep} live /> : null}
    </>
  );

  const stopControl = (
    <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
      <button
        type="button"
        data-worker-stop=""
        data-variant="outline"
        onClick={requestStop}
        disabled={stopState?.pending === true}
        aria-describedby={stopNoteId}
        className="bh-button"
        style={{ alignSelf: "flex-start", cursor: stopState?.pending ? "default" : "pointer" }}
      >
        <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true" style={{ flexShrink: 0 }}>
          <rect x="1" y="1" width="8" height="8" rx="1.5" fill="currentColor" />
        </svg>
        {stopState?.pending ? copy.peekStopping : copy.peekStop}
      </button>
      <div id={stopNoteId} data-worker-stop-note="" className="bh-worker-note">{copy.peekStopNote}</div>
      {stopState?.error ? (
        <div data-worker-stop-error="" role="alert" className="bh-worker-note" style={{ color: "var(--goat2-danger)" }}>
          {copy.peekStopFailed.replace("{reason}", stopState.error)}
        </div>
      ) : null}
    </div>
  );

  if (general) {
    const last = view?.lines.findLast(line => line.type === "run.finished");
    const finished = last && (!card.latestRunCompletedAt || Date.parse(last.at) === Date.parse(card.latestRunCompletedAt))
      ? last.runId : null;
    const runId = card.status === "queued" ? null : card.activeRunId ?? t.activeRunId ?? (isRunning ? null : finished);
    const outcome = card.latestRunOutcome ?? last?.outcome;
    return frame(
      <GeneralWorkTimeline
        key={JSON.stringify([threadId, runId])}
        card={card}
        threadId={threadId}
        runId={runId}
        state={card.status === "needs_you" ? "waiting" : isRunning || card.status === "queued" ? "working"
          : card.status === "failed" || outcome === "failed" ? "failed"
          : outcome === "completed" ? "completed"
          : outcome === "interrupted" || outcome === "stopped_by_person" || outcome === "tools_changed" ? "stopped" : "unknown"}
        items={Array.from(rawByKey.values()).filter(isKnownTurnItem)}
        now={Date.parse(nowIso)}
        elapsed={took}
        notice={view?.subscriptionError ? activityBody : load === "offline" ? copy.peekOfflineActivity : null}
        stop={isRunning ? stopControl : null}
        open={onOpen}
      />,
    );
  }

  return frame(
    <>
      <div className="bh-worker-title-block">
        <div data-panel-title="" className="bh-worker-title">
          {card.title}
        </div>
        <div data-worker-meta="" className="bh-worker-meta">
          {meta}
        </div>
      </div>
      {brief ? (
        <Section label={copy.peekGoal} data-worker-goal="">
          <div className="bh-worker-body bh-worker-clamp-3">{brief.text}</div>
        </Section>
      ) : null}
      {latestStep !== null ? (
        <div style={{ display: "flex", flexDirection: "column", gap: 10, flexShrink: 0 }}>
          <Section label={copy.peekLatestStep} data-worker-step="">
            <div className="bh-worker-latest-row">
              <span className="bh-worker-live-dot" aria-hidden="true" />
              <span className="bh-worker-latest-text">{latestStep}</span>
            </div>
          </Section>
          {stopControl}
        </div>
      ) : null}
      {outcome ? (
        <Section label={copy.peekResult} data-worker-result="">
          <div data-worker-result-outcome="" className="bh-worker-body" style={{ fontVariationSettings: '"wght" 600', fontWeight: 600 }}>{outcome.label}</div>
          {outcome.detail ? <div className="bh-worker-body bh-worker-clamp-4">{goatBotPreviewText(outcome.detail)}</div> : null}
          {outcome.next ? <div className="bh-worker-note">{outcome.next}</div> : null}
        </Section>
      ) : null}
      <div className="bh-worker-divider" />
      <div className="bh-worker-activity-wrap">
        <div className="bh-worker-label">{copy.peekActivity}</div>
        <div
          ref={scrollRef}
          onScroll={handleActivityScroll}
          data-worker-panel={threadId}
          className="bh-worker-activity-scroll"
        >
          {activityBody}
        </div>
      </div>
    </>,
  );
}
