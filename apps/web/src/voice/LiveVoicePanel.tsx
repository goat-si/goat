// The Live panel: a 400px non-modal side panel. No scrim and no backdrop, so the workspace behind it stays fully
// usable while the person talks. Three zones: a context header, the transcript with the agent's work as inline
// cards, and a calm dock. At 1280px and wider the panel reserves room beside the main well; narrower it overlays
// and the pill is one click away.
import "./liveVoicePanel.css";
import { useRef, useState } from "react";
import { useWebT } from "../i18n/index.ts";
import { LiveDock } from "./LiveDock.tsx";
import { LiveHeader } from "./LiveHeader.tsx";
import { isLiveVoiceSessionActive, setLiveVoicePresentation, type LiveVoiceUiSnapshot } from "./liveVoiceSession.ts";
import type { LiveVoiceOrbVisualState } from "./liveVoiceStateMachine.ts";
import { liveStateLabelKey, LiveTerminalView } from "./LiveStateViews.tsx";
import { LiveThreadPreview, type LiveThreadPreviewTarget } from "./LiveThreadPreview.tsx";
import type { LiveTimelineSummary } from "./liveVoiceTimeline.ts";
import { LiveTranscript } from "./LiveTranscript.tsx";

const RESERVE_MIN_WIDTH = 1_280;
const ANNOUNCE_INTERVAL_MS = 1_500;

export interface LiveVoicePanelProps {
  readonly snap: LiveVoiceUiSnapshot;
  readonly visualState: LiveVoiceOrbVisualState;
  readonly summary: LiveTimelineSummary;
  readonly onOpenVoiceSettings: (() => void) | undefined;
  readonly onOpenThread: ((threadId: string) => void) | undefined;
}

export function LiveVoicePanel({ snap, visualState, summary, onOpenVoiceSettings, onOpenThread }: LiveVoicePanelProps) {
  const t = useWebT();
  const active = isLiveVoiceSessionActive(snap);
  const [preview, setPreview] = useState<LiveThreadPreviewTarget | null>(null);

  // Mount-once ref callback: while the panel is open the page knows, so the main well can make room (panel css).
  const [attachPanel] = useState(() => (node: HTMLElement | null) => {
    if (!node) return;
    document.documentElement.setAttribute("data-live-panel", "open");
    return () => document.documentElement.removeAttribute("data-live-panel");
  });

  // State changes are announced at most once per 1.5 s; the transcript itself is never read aloud over the audio.
  const stateLabel = t(liveStateLabelKey(visualState));
  const announcer = useRef<{ node: HTMLElement | null; last: string; at: number; timer: ReturnType<typeof setTimeout> | null }>({ node: null, last: "", at: 0, timer: null });
  const announce = (node: HTMLSpanElement | null) => {
    const state = announcer.current;
    if (!node) {
      if (state.timer !== null) clearTimeout(state.timer);
      state.timer = null;
      state.node = null;
      return;
    }
    state.node = node;
    if (stateLabel === state.last) return;
    state.last = stateLabel;
    if (state.timer !== null) clearTimeout(state.timer);
    const write = () => {
      state.timer = null;
      state.at = Date.now();
      if (state.node) state.node.textContent = state.last;
    };
    const wait = ANNOUNCE_INTERVAL_MS - (Date.now() - state.at);
    if (wait <= 0) write();
    else state.timer = setTimeout(write, wait);
  };

  const openThread = onOpenThread
    ? (threadId: string) => {
        onOpenThread(threadId);
        // Narrow windows cannot hold the thread and the panel side by side: the call continues in the pill.
        if (active && window.innerWidth < RESERVE_MIN_WIDTH) setLiveVoicePresentation("docked");
      }
    : undefined;
  const writeInThread = () => {
    setLiveVoicePresentation("docked");
    document.querySelector<HTMLElement>("[data-chat-composer-form] [data-goat2-composer-editor], [data-chat-composer-form] textarea")?.focus();
  };
  const target = snap.contextLabel || snap.botName || t("liveVoiceOrb.speakerAssistant");

  return (
    <>
    <aside
      ref={attachPanel}
      className="goat2-live-panel"
      aria-label={t("liveVoiceOrb.panelAria", { target })}
      data-live-voice-panel=""
      data-live-voice-orb-stage=""
      data-live-voice-active={active ? "" : undefined}
      data-live-voice-mode={snap.mode ?? "thread_live"}
      data-live-voice-turn-id={snap.turnId}
      data-orb-state={visualState}
    >
      <LiveHeader snap={snap} visualState={visualState} active={active} onOpenVoiceSettings={onOpenVoiceSettings} />
      <LiveTranscript
        visualState={visualState}
        muted={snap.muted}
        assistantName={snap.botName}
        canType={snap.canType}
        protocol={snap.protocol}
        active={active}
        summary={summary}
        onPreviewThread={(threadId, anchor) => setPreview({ threadId, top: anchor.getBoundingClientRect().top })}
      />
      {active ? (
        <LiveDock snap={snap} visualState={visualState} summary={summary} onWriteInThread={writeInThread} />
      ) : (
        <LiveTerminalView snap={snap} onOpenVoiceSettings={onOpenVoiceSettings} />
      )}
      <span ref={announce} className="goat2-live-sr" role="status" aria-live="polite" data-live-voice-announcer="" />
      <span className="goat2-live-sr" role="alert" data-live-voice-approval-announcer="">
        {summary.approvalCount > 0 ? t("liveVoiceOrb.stateNeedsOk") : ""}
      </span>
    </aside>
    {/* Outside the panel: the preview sits beside it, at the start side. */}
    {preview ? <LiveThreadPreview target={preview} onClose={() => setPreview(null)} onOpenThread={openThread} /> : null}
    </>
  );
}
