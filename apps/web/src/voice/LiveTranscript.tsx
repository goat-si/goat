// The Live canvas: the conversation and the work, in the order they happened. role="log" with aria-live off,
// because the audio already speaks it. The scroller follows the end only while the person is at the end.
import { useRef, useState } from "react";
import type { LiveMarker } from "@goat2/client/live-transcript";
import { useWebT } from "../i18n/index.ts";
import { LiveIcon } from "./liveVoiceIcons.tsx";
import { LiveActivityCard, LiveActivityGroup } from "./LiveActivityCard.tsx";
import { LiveUtteranceBlock } from "./LiveUtteranceBlock.tsx";
import { LiveVoiceOrbCanvas } from "./LiveVoiceOrbCanvas.tsx";
import { correctableFrom } from "./liveVoiceCorrection.ts";
import type { LiveVoiceOrbVisualState } from "./liveVoiceStateMachine.ts";
import { sendLiveVoiceTypedInput } from "./liveVoiceSession.ts";
import { liveTimelineNow, useLiveTimelineItem, useLiveTimelineRows, type LiveTimelineSummary } from "./liveVoiceTimeline.ts";
import { createStickToBottom, type StickToBottom } from "./stickToBottom.ts";

function MarkerRow({ marker }: { readonly marker: LiveMarker }) {
  const t = useWebT();
  const text =
    marker.marker === "reconnected"
      ? t("liveVoiceOrb.markerReconnected")
      : marker.marker === "target_changed"
        ? marker.label
          ? t("liveVoiceOrb.markerTargetChanged", { thread: marker.label })
          : t("liveVoiceOrb.markerTargetChangedPlain")
        : null;
  return text ? (
    <div className="goat2-live-marker" data-live-marker={marker.marker}>
      {text}
    </div>
  ) : null;
}

function ItemRow({
  id,
  assistantName,
  spin,
  canCorrect,
  correctAfterMs,
  onPreviewThread,
}: {
  readonly id: string;
  readonly assistantName: string | null;
  readonly spin: boolean;
  readonly canCorrect: boolean;
  /** A line offers a fix only if it started at or after this time (the last scope change). */
  readonly correctAfterMs: number;
  readonly onPreviewThread: (threadId: string, anchor: HTMLElement) => void;
}) {
  const item = useLiveTimelineItem(id);
  if (!item) return null;
  if (item.kind === "utterance") return <LiveUtteranceBlock item={item} assistantName={assistantName} canCorrect={canCorrect && item.startedAtMs >= correctAfterMs} />;
  if (item.kind === "marker") return <MarkerRow marker={item} />;
  return <LiveActivityCard id={id} spin={spin} onPreviewThread={onPreviewThread} />;
}

export interface LiveTranscriptProps {
  readonly visualState: LiveVoiceOrbVisualState;
  readonly muted: boolean;
  readonly assistantName: string | null;
  readonly canType: boolean;
  /** The call's wire. On v2 the host owns the transcript and replays it on a scope change, so this page cannot tell
   * which lines belong to the current target: no inline correction there. */
  readonly protocol?: 1 | 2 | undefined;
  /** Whether the call still runs (the empty state invites speech only then). */
  readonly active: boolean;
  readonly summary: LiveTimelineSummary;
  readonly onPreviewThread: (threadId: string, anchor: HTMLElement) => void;
}

export function LiveTranscript({ visualState, muted, assistantName, canType, protocol, active, summary, onPreviewThread }: LiveTranscriptProps) {
  const t = useWebT();
  const rows = useLiveTimelineRows();
  const correctFrom = correctableFrom(rows);
  const boundary = useLiveTimelineItem(correctFrom.markerId ?? "");
  const correctAfterMs = boundary?.kind === "marker" ? boundary.atMs : Number.NEGATIVE_INFINITY;
  const canCorrect = canType && active && protocol !== 2;
  const stickRef = useRef<StickToBottom | null>(null);
  const [scroll, setScroll] = useState({ following: true, missed: false });
  // Mount-once ref callback: one ResizeObserver, one passive scroll listener, no effect.
  const [attachScroller] = useState(() => (node: HTMLDivElement | null) => {
    const content = node?.firstElementChild;
    if (!node || !(content instanceof HTMLElement)) return;
    const stick = createStickToBottom(node, content, setScroll);
    stickRef.current = stick;
    return () => {
      stick.destroy();
      stickRef.current = null;
    };
  });
  // Speaking means the person is back in the present: follow again, unless they just touched the scroller.
  const speechStartedAt = summary.userSpeechStartedAtMs;
  const lastSpeechRef = useRef<number | null>(null);
  const syncSpeech = (node: HTMLSpanElement | null) => {
    if (!node || speechStartedAt === lastSpeechRef.current) return;
    lastSpeechRef.current = speechStartedAt;
    if (speechStartedAt !== null) stickRef.current?.notifySpeechStart(liveTimelineNow());
  };
  const reduced = typeof window !== "undefined" && typeof window.matchMedia === "function" && window.matchMedia("(prefers-reduced-motion: reduce)").matches;
  const examples = ["liveVoiceOrb.emptyExample1", "liveVoiceOrb.emptyExample2", "liveVoiceOrb.emptyExample3"] as const;
  const runningId = summary.running?.id ?? null;
  return (
    <div className="goat2-live-canvas">
      <div
        ref={attachScroller}
        className="goat2-live-scroller"
        role="log"
        aria-live="off"
        aria-label={t("liveVoiceOrb.transcriptAria")}
        tabIndex={0}
        data-live-voice-captions=""
        data-following={scroll.following ? "true" : "false"}
      >
        <div className="goat2-live-timeline">
          <span ref={syncSpeech} hidden />
          {rows.length === 0 && active ? (
            <div className="goat2-live-empty" data-live-voice-empty="">
              <LiveVoiceOrbCanvas visualState={visualState} muted={muted} size={72} />
              <div className="goat2-live-empty-title">{t("liveVoiceOrb.emptyTitle")}</div>
              <ul className="goat2-live-empty-examples">
                {examples.map((key) => (
                  <li key={key}>
                    {canType ? (
                      <button type="button" className="goat2-live-empty-example" onClick={() => sendLiveVoiceTypedInput(t(key))}>
                        {t(key)}
                      </button>
                    ) : (
                      <span className="goat2-live-empty-example">{t(key)}</span>
                    )}
                  </li>
                ))}
              </ul>
            </div>
          ) : null}
          {rows.map((row, index) =>
            row.kind === "group" ? (
              <LiveActivityGroup key={row.id} memberIds={row.memberIds} onPreviewThread={onPreviewThread} />
            ) : (
              <ItemRow key={row.id} id={row.id} assistantName={assistantName} spin={row.id === runningId} canCorrect={canCorrect && index >= correctFrom.index} correctAfterMs={correctAfterMs} onPreviewThread={onPreviewThread} />
            ),
          )}
        </div>
      </div>
      {!scroll.following && (scroll.missed || summary.approvalCount > 0) ? (
        <button
          type="button"
          className="goat2-live-jump"
          data-live-voice-jump=""
          onClick={() => stickRef.current?.jumpToLatest(!reduced)}
        >
          {summary.approvalCount > 0 ? <span className="goat2-live-needs-dot" aria-hidden="true" /> : <LiveIcon name="arrowDown" size={14} />}
          <span>{summary.approvalCount > 0 ? t("liveVoiceOrb.jumpNeedsOk") : t("liveVoiceOrb.jumpToLatest")}</span>
        </button>
      ) : null}
    </div>
  );
}
