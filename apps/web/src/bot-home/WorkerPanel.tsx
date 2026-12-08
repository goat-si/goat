// Work Peek: a worker thread in the bot home's right panel (UX-AGENT-ACTION-01, owner D3/D4 2026-12-04). The bot chat no
// longer shows task cards, so this panel carries them: what the task is for (the brief the bot gave it), where it is (the
// latest step, a live elapsed time), a Stop that says what stays, the result first once it ends, and the activity as the
// evidence, with "Open in Threads" for the full log. Loading, out of reach, a missing task and a failed load each say so
// (UX-STATE-01); none of them renders as an empty panel.
import { useEffect, useId, useState, type ReactNode } from "react";
import * as P from "../paper/parts.tsx";
import { useClient, useHostContext, useHostSelector, useThread, useThreadView } from "../host/HostProvider.tsx";
import { cardsSettled } from "../host/store.ts";
import type { TranscriptEntry } from "../host/deriveThread.ts";
import { effectiveThreadCwd } from "../host/threadCwd.ts";
import type { ThreadCard } from "../host/wire.ts";
import { duration } from "../lib/format.ts";
import { WorkFold } from "../threads/ThreadMode.tsx";
import { V1BotMarkdown } from "@v1/surfaces";
import { HintTooltip } from "@v1/hint-tooltip";
import { useBotHomeCopy, type BotHomeCopy } from "./copy.ts";
import { taskListState } from "./taskListState.ts";

const FONT = '"SF Pro", system-ui, sans-serif';

const iconButtonStyle = {
  alignItems: "center",
  appearance: "none" as const,
  backgroundColor: "transparent",
  border: "none",
  borderRadius: 8,
  boxSizing: "border-box" as const,
  cursor: "pointer",
  display: "flex",
  flexShrink: 0,
  height: 32,
  justifyContent: "center",
  padding: 0,
  width: 32,
};

const sectionLabelStyle = {
  color: "var(--goat2-muted, #5D5D5D)",
  fontFamily: FONT,
  fontSize: 12,
  fontVariationSettings: '"wght" 500',
  fontWeight: 500,
  lineHeight: "16px",
} as const;

const bodyTextStyle = { color: "var(--goat2-ink, #0D0D0D)", fontFamily: FONT, fontSize: 13, lineHeight: "18px" } as const;
const noteStyle = { color: "var(--goat2-muted, #5D5D5D)", fontFamily: FONT, fontSize: 12, lineHeight: "16px" } as const;

/** Neutral bordered text button (FE-COLOR-RESTRAINT-01): ink on the canvas, a full 1px border, no hue. */
const textButtonStyle = {
  alignItems: "center",
  alignSelf: "flex-start",
  appearance: "none" as const,
  backgroundColor: "var(--goat2-canvas, #FFFFFF)",
  border: "1px solid var(--goat2-border, #ECECEC)",
  borderRadius: 8,
  boxSizing: "border-box" as const,
  color: "var(--goat2-ink, #0D0D0D)",
  cursor: "pointer",
  display: "inline-flex",
  fontFamily: FONT,
  fontSize: 13,
  fontVariationSettings: '"wght" 500',
  fontWeight: 500,
  gap: 6,
  height: 28,
  paddingInline: 12,
};

type Outcome = { readonly label: string; readonly detail: string | null; readonly next: string | null };

function outcomeOf(card: ThreadCard, ranBefore: boolean, copy: BotHomeCopy): Outcome | null {
  const excerpt = card.latestAnswerExcerpt.trim() || null;
  if (card.status === "needs_you") return { label: copy.peekOutcomeNeedsYou, detail: card.needsYou?.summary ?? excerpt, next: null };
  if (card.status === "failed" || card.latestRunOutcome === "failed") return { label: copy.peekOutcomeFailed, detail: excerpt, next: copy.peekFailedNext };
  // goat2_p7_host_events S1: the bot's tools were narrowed; the host's run.finished reason says so (v1
  // channelBotToolRevocation.ts:31 "Stopped: <name>'s tools changed").
  if (card.latestRunOutcome === "tools_changed") return { label: copy.peekOutcomeToolsChanged, detail: card.latestRunReason?.trim() || excerpt, next: null };
  if (card.latestRunOutcome === "interrupted" || card.latestRunOutcome === "stopped_by_person") return { label: copy.peekOutcomeStopped, detail: excerpt, next: null };
  if (card.latestRunOutcome === "completed" || ranBefore) return { label: copy.peekOutcomeDone, detail: excerpt, next: null };
  return null;
}

function stepText(entries: ReadonlyArray<TranscriptEntry>): string | null {
  for (let i = entries.length - 1; i >= 0; i--) {
    const e = entries[i];
    if (e?.kind !== "work") continue;
    const last = e.steps.at(-1);
    if (last) return [last.verb, last.detail].filter(Boolean).join(" ");
  }
  return null;
}

function Section({ label, children, ...data }: { label: string; children: ReactNode } & Record<`data-${string}`, string>) {
  return (
    <div {...data} style={{ boxSizing: "border-box", display: "flex", flexDirection: "column", gap: 4 }}>
      <div style={sectionLabelStyle}>{label}</div>
      {children}
    </div>
  );
}

type StopState = { readonly pending: boolean; readonly error: string | null };

/** threadId is the store key (threadKey: machine-scoped for a remote card); commands take card.id plus card.machine. */
export function WorkerPanel({ threadId, onBack, onOpen }: { threadId: string; onBack: () => void; onOpen: () => void }) {
  const client = useClient();
  const copy = useBotHomeCopy();
  const card = useHostSelector((s) => s.state.cards[threadId], Object.is);
  const load = useHostSelector(
    (s) => taskListState({ connection: s.connection, everConnected: s.everConnected === true, fromCache: s.fromCache, settled: cardsSettled(s.state) }),
    Object.is,
  );
  const view = useThreadView(threadId);
  const { now } = useHostContext();
  const t = useThread(threadId);
  const stopNoteId = useId();
  const isRunning = card?.status === "running";
  const [, setTick] = useState(0);
  // Per task: a stop that settles after the person moved to another task updates only its own task (terra r1 P2).
  const [stops, setStops] = useState<Readonly<Record<string, StopState>>>({});
  useEffect(() => {
    if (!isRunning) return;
    const id = setInterval(() => {
      if (typeof document === "undefined" || document.visibilityState === "visible") {
        setTick((n) => n + 1);
      }
    }, 1000);
    return () => clearInterval(id);
  }, [isRunning]);

  const nowIso = now().toISOString();
  const run = t.lastRun;
  const activeStartedAt = isRunning ? (t.activeRunStartedAt ?? card?.activeRunStartedAt ?? null) : null;
  const state = isRunning ? "Working" : card?.status === "failed" ? "Failed" : card?.status === "needs_you" ? "Needs you" : "Done";
  const took = activeStartedAt ? duration(activeStartedAt, nowIso) : run ? duration(run.startedAt, run.finishedAt ?? nowIso) : null;
  const meta = [state, took, card?.engine.modelSelection.model].filter(Boolean).join(" · ");

  // The goal: the first brief the thread got, when its log starts at the beginning (a trimmed log may not hold it).
  const brief = t.hasOlder ? undefined : t.entries.find((e): e is Extract<TranscriptEntry, { kind: "user" }> => e.kind === "user" && e.source !== "system");
  const activity = brief ? t.entries.filter((e) => e.key !== brief.key) : t.entries;
  const latestStep = isRunning ? (stepText(t.entries) ?? copy.peekStarting) : null;
  const outcome = card && !isRunning ? outcomeOf(card, run !== null, copy) : null;
  const stopState = stops[threadId] ?? null;

  const requestStop = () => {
    if (!card || stopState?.pending) return;
    const key = threadId;
    const settle = (next: StopState) => setStops((prev) => ({ ...prev, [key]: next }));
    settle({ pending: true, error: null });
    client.command({ type: "stop_thread", threadId: card.id, ...(card.machine ? { machine: card.machine } : {}) }).then(
      (result) => settle({ pending: false, error: result.ok ? null : (result.error?.message || result.error?.code || "unknown") }),
      (error: unknown) => settle({ pending: false, error: error instanceof Error ? error.message : String(error) }),
    );
  };

  const header = (
    <div style={{ alignItems: "center", boxSizing: "border-box", display: "flex", justifyContent: "space-between" }}>
      <HintTooltip label={copy.peekBack}>
        <button
          type="button"
          aria-label={copy.peekBack}
          onClick={onBack}
          style={{ ...iconButtonStyle, height: 28, width: 28 }}
        >
          <svg width="16" height="16" viewBox="0 0 24 24" aria-hidden="true" style={{ flexShrink: 0 }}>
            <path d="m12 19-7-7 7-7" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
            <path d="M19 12H5" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
          </svg>
        </button>
      </HintTooltip>
      <div style={{ boxSizing: "border-box", display: "flex", gap: 2 }}>
        {card ? (
          <button
            type="button"
            data-worker-open-in-threads=""
            onClick={onOpen}
            style={{ ...iconButtonStyle, backgroundColor: "var(--goat2-surface-muted, #F3F3F3)", color: "var(--goat2-ink, #0D0D0D)", fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: 12, fontWeight: 500, gap: 6, lineHeight: "16px", paddingInline: 10, width: "auto", whiteSpace: "nowrap" }}
          >
            <svg width="16" height="16" viewBox="0 0 24 24" aria-hidden="true" style={{ flexShrink: 0 }}>
              <path d="M15 3h6v6" fill="none" stroke="var(--goat2-ink, #0D0D0D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
              <path d="m21 3-7 7" fill="none" stroke="var(--goat2-ink, #0D0D0D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
              <path d="m3 21 7-7" fill="none" stroke="var(--goat2-ink, #0D0D0D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
              <path d="M9 21H3v-6" fill="none" stroke="var(--goat2-ink, #0D0D0D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
            </svg>
            {copy.peekOpenInThreads}
          </button>
        ) : null}
        <HintTooltip label={copy.peekCloseThread}>
          <button
            type="button"
            aria-label={copy.peekCloseThread}
            onClick={onBack}
            style={iconButtonStyle}
          >
            <svg width="16" height="16" viewBox="0 0 24 24" aria-hidden="true" style={{ flexShrink: 0 }}>
              <path d="M18 6 6 18" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
              <path d="m6 6 12 12" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
            </svg>
          </button>
        </HintTooltip>
      </div>
    </div>
  );

  const frame = (children: ReactNode) => (
    <div
      style={{
        // The pane divider every right panel shares (P.Panel): a neutral 1px column rule, not an accent strip.
        borderLeftColor: "var(--goat2-border, #ECECEC)",
        borderLeftStyle: "solid",
        borderLeftWidth: 1,
        boxSizing: "border-box",
        display: "flex",
        flexDirection: "column",
        flexShrink: 0,
        gap: 16,
        minWidth: 0,
        overflow: "clip",
        paddingBlock: 18,
        paddingInline: 16,
        // The bot panel's width (BotPanelDock.tsx); 320 px as an overlay sheet.
        width: "var(--goat2-bot-panel-width, 320px)",
      }}
    >
      {header}
      {children}
    </div>
  );

  if (!card) {
    if (load === "loading") return frame(<div data-worker-state="loading" role="status" style={noteStyle}>{copy.peekLoading}</div>);
    return frame(
      <div data-worker-state={load === "offline" ? "offline" : "missing"} role="status" style={{ display: "flex", flexDirection: "column", gap: 10 }}>
        <div style={bodyTextStyle}>{load === "offline" ? copy.peekOfflineMissing : copy.peekMissing}</div>
        <button type="button" onClick={onBack} style={textButtonStyle}>{copy.peekBack}</button>
      </div>,
    );
  }

  const activityBody = view?.subscriptionError ? (
    <div data-worker-state="error" role="alert" style={{ display: "flex", flexDirection: "column", gap: 8 }}>
      <div style={bodyTextStyle}>{copy.peekLoadError}</div>
      <div style={noteStyle}>{view.subscriptionError}</div>
      <button type="button" onClick={() => client.retryThreadView(threadId)} style={textButtonStyle}>{copy.peekRetry}</button>
    </div>
  ) : !t.caughtUp && activity.length === 0 ? (
    <div data-worker-state={load === "offline" ? "offline-activity" : "loading-activity"} role="status" style={noteStyle}>
      {load === "offline" ? copy.peekOfflineActivity : copy.peekLoadingActivity}
    </div>
  ) : (
    <>
      {load === "offline" ? <div data-worker-state="offline-activity" role="status" style={noteStyle}>{copy.peekOfflineActivity}</div> : null}
      {activity.map((e) => e.kind === "user" && e.source === "system" ? <P.RoutineLine key={e.key} text={e.text} />
        : e.kind === "user" ? <P.PanelUserBubble key={e.key} text={e.text} />
        : e.kind === "work" ? <div key={e.key}><WorkFold e={e} nowIso={nowIso} /></div>
        : e.kind === "bot" ? (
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
        ) : null)}
    </>
  );

  return frame(
    <>
      <div style={{ boxSizing: "border-box", display: "flex", flexDirection: "column", gap: 4 }}>
        <div
          data-panel-title=""
          style={{
            boxSizing: "border-box",
            color: "var(--goat2-ink, #0D0D0D)",
            fontFamily: FONT,
            fontSize: 16,
            fontVariationSettings: '"wght" 600',
            fontWeight: 600,
            lineHeight: "20px",
          }}
        >
          {card.title}
        </div>
        <div data-worker-meta="" style={{ boxSizing: "border-box", ...noteStyle }}>
          {meta}
        </div>
      </div>
      {brief ? (
        <Section label={copy.peekGoal} data-worker-goal="">
          <div style={{ ...bodyTextStyle, display: "-webkit-box", overflow: "hidden", WebkitBoxOrient: "vertical", WebkitLineClamp: 4, whiteSpace: "pre-wrap" }}>{brief.text}</div>
        </Section>
      ) : null}
      {latestStep !== null ? (
        <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
          <Section label={copy.peekLatestStep} data-worker-step="">
            <div style={{ ...bodyTextStyle, overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>{latestStep}</div>
          </Section>
          <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
            <button type="button" data-worker-stop="" onClick={requestStop} disabled={stopState?.pending === true} aria-describedby={stopNoteId} style={{ ...textButtonStyle, cursor: stopState?.pending ? "default" : "pointer" }}>
              <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true" style={{ flexShrink: 0 }}>
                <rect x="1" y="1" width="8" height="8" rx="1.5" fill="var(--goat2-ink, #0D0D0D)" />
              </svg>
              {stopState?.pending ? copy.peekStopping : copy.peekStop}
            </button>
            <div id={stopNoteId} data-worker-stop-note="" style={noteStyle}>{copy.peekStopNote}</div>
            {stopState?.error ? (
              <div data-worker-stop-error="" role="alert" style={{ ...noteStyle, color: "var(--goat2-danger, #D83A3A)" }}>
                {copy.peekStopFailed.replace("{reason}", stopState.error)}
              </div>
            ) : null}
          </div>
        </div>
      ) : null}
      {outcome ? (
        <Section label={copy.peekResult} data-worker-result="">
          <div data-worker-result-outcome="" style={{ ...bodyTextStyle, fontVariationSettings: '"wght" 600', fontWeight: 600 }}>{outcome.label}</div>
          {outcome.detail ? <div style={{ ...bodyTextStyle, display: "-webkit-box", overflow: "hidden", WebkitBoxOrient: "vertical", WebkitLineClamp: 4 }}>{outcome.detail}</div> : null}
          {outcome.next ? <div style={noteStyle}>{outcome.next}</div> : null}
        </Section>
      ) : null}
      <div style={{ backgroundColor: "var(--goat2-border, #ECECEC)", boxSizing: "border-box", flexShrink: 0, height: 1 }} />
      <div style={{ display: "flex", flexDirection: "column", gap: 8, minHeight: 0 }}>
        <div style={sectionLabelStyle}>{copy.peekActivity}</div>
        <div data-worker-panel={threadId} style={{ display: "flex", flexDirection: "column", gap: 12, minHeight: 0, overflow: "auto" }}>
          {activityBody}
        </div>
      </div>
    </>,
  );
}
