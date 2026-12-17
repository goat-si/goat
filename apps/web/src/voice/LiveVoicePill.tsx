// The floating Live pill: the docked presentation of a running call. One capsule, draggable and keyboard
// nudgeable, with the orb, one line (what needs the person, what is running, or the last words) and two
// controls. An approval never renders here: the pill shows the signal and one click opens the panel.
import { useRef, useState, type KeyboardEvent, type PointerEvent } from "react";
import { tailForPill } from "@goat2/client/live-transcript";
import { collapseRepeats, isSilencePhantom } from "@goat2/client/live-transcript/phantom";
import { useWebT } from "../i18n/index.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { liveActivityTitle } from "./LiveActivityCard.tsx";
import { LiveIcon } from "./liveVoiceIcons.tsx";
import { LiveVoiceOrbCanvas } from "./LiveVoiceOrbCanvas.tsx";
import { endLiveVoiceCall, setLiveVoicePresentation, toggleLiveVoiceMute, type LiveVoiceUiSnapshot } from "./liveVoiceSession.ts";
import type { LiveVoiceOrbVisualState } from "./liveVoiceStateMachine.ts";
import { liveStateLabelKey } from "./LiveStateViews.tsx";
import type { LiveTimelineSummary } from "./liveVoiceTimeline.ts";
import {
  clampOrbPosition,
  defaultDockedOrbPosition,
  LIVE_PILL_SIZE,
  nudgeOrbPosition,
  readPersistedOrbPosition,
  readWorkspaceTopbarHeight,
  writePersistedOrbPosition,
  type OrbPoint,
} from "./orbPosition.ts";

function viewportBounds() {
  return {
    viewportWidth: typeof window !== "undefined" ? window.innerWidth : 1280,
    viewportHeight: typeof window !== "undefined" ? window.innerHeight : 800,
    topbarHeight: readWorkspaceTopbarHeight(),
  };
}

export interface LiveVoicePillProps {
  readonly snap: LiveVoiceUiSnapshot;
  readonly visualState: LiveVoiceOrbVisualState;
  readonly summary: LiveTimelineSummary;
}

export function LiveVoicePill({ snap, visualState, summary }: LiveVoicePillProps) {
  const t = useWebT();
  const pillRef = useRef<HTMLDivElement | null>(null);
  const [pos, setPos] = useState<OrbPoint>(() => {
    const bounds = viewportBounds();
    const saved = readPersistedOrbPosition();
    return saved ? clampOrbPosition(saved, LIVE_PILL_SIZE, bounds) : defaultDockedOrbPosition(LIVE_PILL_SIZE, bounds);
  });
  const [dragging, setDragging] = useState(false);
  const dragRef = useRef<{ pointerId: number; startX: number; startY: number; originX: number; originY: number; x: number; y: number; moved: boolean } | null>(null);

  // Mount-once ref callback: keeps the pill inside the viewport when the window shrinks.
  const [attachPill] = useState(() => (node: HTMLDivElement | null) => {
    pillRef.current = node;
    if (!node) return;
    const onResize = () => setPos((current) => clampOrbPosition(current, LIVE_PILL_SIZE, viewportBounds()));
    window.addEventListener("resize", onResize);
    return () => window.removeEventListener("resize", onResize);
  });

  const onPointerDown = (event: PointerEvent<HTMLDivElement>) => {
    if (event.button !== 0) return;
    event.currentTarget.setPointerCapture?.(event.pointerId);
    dragRef.current = { pointerId: event.pointerId, startX: event.clientX, startY: event.clientY, originX: pos.x, originY: pos.y, x: pos.x, y: pos.y, moved: false };
    setDragging(true);
  };
  const onPointerMove = (event: PointerEvent<HTMLDivElement>) => {
    const drag = dragRef.current;
    if (!drag || drag.pointerId !== event.pointerId) return;
    const dx = event.clientX - drag.startX;
    const dy = event.clientY - drag.startY;
    if (!drag.moved && Math.hypot(dx, dy) >= 4) drag.moved = true;
    const clamped = clampOrbPosition({ x: drag.originX + dx, y: drag.originY + dy }, LIVE_PILL_SIZE, viewportBounds());
    drag.x = clamped.x;
    drag.y = clamped.y;
    if (pillRef.current) pillRef.current.style.transform = "translate3d(" + clamped.x + "px, " + clamped.y + "px, 0)";
  };
  const finishDrag = (event: PointerEvent<HTMLDivElement>) => {
    const drag = dragRef.current;
    if (!drag || drag.pointerId !== event.pointerId) return;
    dragRef.current = null;
    setDragging(false);
    if (event.currentTarget.hasPointerCapture?.(event.pointerId)) event.currentTarget.releasePointerCapture(event.pointerId);
    if (!drag.moved) {
      setLiveVoicePresentation("expanded");
      return;
    }
    const next = { x: drag.x, y: drag.y };
    setPos(next);
    writePersistedOrbPosition(next);
  };
  const onKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (isImeComposingEvent(event.nativeEvent)) return;
    if (event.key === "Enter" || event.key === " ") {
      event.preventDefault();
      setLiveVoicePresentation("expanded");
      return;
    }
    const nudged = nudgeOrbPosition(pos, event.key, event.shiftKey, LIVE_PILL_SIZE, viewportBounds());
    if (!nudged) return;
    event.preventDefault();
    setPos(nudged);
    writePersistedOrbPosition(nudged);
  };

  const needsOk = summary.approvalCount > 0;
  // The newest words, cut at a word boundary to what one line holds (Hangul and CJK glyphs are about twice as wide).
  const wide = /[\u1100-\u11ff\u3040-\u30ff\u3400-\u9fff\uac00-\ud7af]/u.test(summary.tail);
  // The newest words, without a speech model's loops or a silence phantom the transcript does not show either.
  const latest = summary.tail && !isSilencePhantom(summary.tail) ? collapseRepeats(summary.tail) : "";
  const tail = latest ? tailForPill(latest, wide ? 16 : 30) : "";
  const line = needsOk
    ? t("liveVoiceOrb.jumpNeedsOk")
    : summary.running
      ? liveActivityTitle(summary.running, t)
      : tail
        ? (tail.length < summary.tail.length ? "…" : "") + tail
        : t(liveStateLabelKey(visualState));
  return (
    <div
      ref={attachPill}
      role="region"
      aria-label={t("liveVoiceOrb.pillAria")}
      className="goat2-live-pill"
      data-live-voice-orb-dock=""
      data-live-voice-active=""
      data-live-voice-mode={snap.mode ?? "thread_live"}
      data-live-voice-turn-id={snap.turnId}
      data-orb-state={visualState}
      data-needs-ok={needsOk ? "" : undefined}
      style={{ transform: "translate3d(" + pos.x + "px, " + pos.y + "px, 0)" }}
    >
      <div
        role="button"
        tabIndex={0}
        className="goat2-live-pill-main"
        data-live-voice-drag-handle=""
        data-dragging={dragging ? "true" : undefined}
        aria-label={t("liveVoiceOrb.expand") + ". " + t("liveVoiceOrb.movePill")}
        onPointerDown={onPointerDown}
        onPointerMove={onPointerMove}
        onPointerUp={finishDrag}
        onPointerCancel={finishDrag}
        onKeyDown={onKeyDown}
      >
        <LiveVoiceOrbCanvas visualState={visualState} muted={snap.muted} size={28} />
        {needsOk ? <span className="goat2-live-needs-dot" aria-hidden="true" /> : null}
        <span className="goat2-live-pill-line" data-live-voice-preview="" aria-hidden="true">
          {line}
        </span>
      </div>
      <button
        type="button"
        className="goat2-live-icon-btn"
        data-live-voice-mute=""
        aria-pressed={snap.muted}
        aria-label={snap.muted ? t("liveVoiceOrb.unmuteAria") : t("liveVoiceOrb.muteAria")}
        onClick={() => toggleLiveVoiceMute()}
      >
        <LiveIcon name={snap.muted ? "micOff" : "mic"} />
      </button>
      <button type="button" className="goat2-live-pill-end" data-live-voice-stop="" aria-label={t("liveVoiceOrb.endCall")} onClick={() => void endLiveVoiceCall()}>
        <LiveIcon name="phoneDown" />
      </button>
    </div>
  );
}
