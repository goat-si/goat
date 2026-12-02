// Worker thread detail view in the right panel: replaces Overview, ticks elapsed duration live while running,
// and lets the person jump straight to the full thread view.
import { useEffect, useState } from "react";
import * as P from "../paper/parts.tsx";
import { useHostContext, useHostSelector, useThread } from "../host/HostProvider.tsx";
import { duration } from "../lib/format.ts";
import { WorkFold } from "../threads/ThreadMode.tsx";
import { V1BotMarkdown } from "@v1/surfaces";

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

export function WorkerPanel({ threadId, onBack, onOpen }: { threadId: string; onBack: () => void; onOpen: () => void }) {
  const card = useHostSelector((s) => s.state.cards[threadId], Object.is);
  const { now } = useHostContext();
  const t = useThread(threadId);
  const isRunning = card?.status === "running";
  const [, setTick] = useState(0);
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

  return (
    <div
      style={{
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
        width: 320,
      }}
    >
      <div style={{ alignItems: "center", boxSizing: "border-box", display: "flex", justifyContent: "space-between" }}>
        <button
          type="button"
          aria-label="Back to Overview"
          title="Back to Overview"
          onClick={onBack}
          style={{ ...iconButtonStyle, height: 28, width: 28 }}
        >
          <svg width="16" height="16" viewBox="0 0 24 24" aria-hidden="true" style={{ flexShrink: 0 }}>
            <path d="m12 19-7-7 7-7" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
            <path d="M19 12H5" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
          </svg>
        </button>
        <div style={{ boxSizing: "border-box", display: "flex", gap: 2 }}>
          <button
            type="button"
            aria-label="Go to thread"
            title="Go to thread"
            onClick={onOpen}
            style={{ ...iconButtonStyle, backgroundColor: "var(--goat2-surface-muted, #F3F3F3)" }}
          >
            <svg width="16" height="16" viewBox="0 0 24 24" aria-hidden="true" style={{ flexShrink: 0 }}>
              <path d="M15 3h6v6" fill="none" stroke="var(--goat2-ink, #0D0D0D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
              <path d="m21 3-7 7" fill="none" stroke="var(--goat2-ink, #0D0D0D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
              <path d="m3 21 7-7" fill="none" stroke="var(--goat2-ink, #0D0D0D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
              <path d="M9 21H3v-6" fill="none" stroke="var(--goat2-ink, #0D0D0D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
            </svg>
          </button>
          <button
            type="button"
            aria-label="Close thread"
            title="Close thread"
            onClick={onBack}
            style={iconButtonStyle}
          >
            <svg width="16" height="16" viewBox="0 0 24 24" aria-hidden="true" style={{ flexShrink: 0 }}>
              <path d="M18 6 6 18" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
              <path d="m6 6 12 12" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
            </svg>
          </button>
        </div>
      </div>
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
          {card?.title ?? ""}
        </div>
        <div
          data-worker-meta=""
          style={{
            boxSizing: "border-box",
            color: "var(--goat2-muted, #5D5D5D)",
            fontFamily: FONT,
            fontSize: 12,
            lineHeight: "16px",
          }}
        >
          {meta}
        </div>
      </div>
      <div style={{ backgroundColor: "var(--goat2-border, #ECECEC)", boxSizing: "border-box", flexShrink: 0, height: 1 }} />
      <div data-worker-panel={threadId} style={{ display: "flex", flexDirection: "column", gap: 12, minHeight: 0, overflow: "auto" }}>
        {t.entries.map((e) => e.kind === "user" && e.source === "system" ? <P.RoutineLine key={e.key} text={e.text} />
          : e.kind === "user" ? <P.PanelUserBubble key={e.key} text={e.text} />
          : e.kind === "work" ? <div key={e.key}><WorkFold e={e} nowIso={nowIso} /></div>
          : e.kind === "bot" ? (
            <P.PanelAnswer
              key={e.key}
              text={<V1BotMarkdown text={e.text} streaming={e.streaming} streamingId={e.key.replace(/^stream-/, "")} />}
            />
          ) : null)}
      </div>
    </div>
  );
}
