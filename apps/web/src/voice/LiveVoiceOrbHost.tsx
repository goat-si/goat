// Persistent, Draggable Live Voice Orb UI (Expanded Stage <-> Docked Floating Pill).
// Lazy-loaded by LiveVoiceWorkspaceHost only while a Live Voice session is active or in error.
import "./liveVoiceOrb.css";
import "../i18n/groups/liveVoiceOrb.ts";
import { useRef, useState, useSyncExternalStore, type KeyboardEvent, type PointerEvent } from "react";
import type { LiveVoiceTransportKind } from "@goat2/contracts-rs";
import { useWebT } from "../i18n/index.ts";
import { Face } from "../bot-home/Face.tsx";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { botRows } from "../host/store.ts";
import {
  approvePendingLiveVoiceTool,
  declinePendingLiveVoiceTool,
  dismissLiveVoiceError,
  setLiveVoicePresentation,
  startLiveVoiceSession,
  stopLiveVoiceSession,
  toggleLiveVoiceMute,
  triggerLiveVoiceBargeIn,
  useLiveVoiceSnapshot,
} from "./liveVoiceSession.ts";
import {
  deriveLiveVoiceOrbState,
  formatLiveVoiceElapsed,
  type LiveVoiceOrbVisualState,
} from "./liveVoiceStateMachine.ts";
import { sampleLiveVoiceAudioLevels } from "./liveVoiceAudioMeter.ts";
import {
  clampOrbPosition,
  defaultDockedOrbPosition,
  nudgeOrbPosition,
  readPersistedOrbPosition,
  readWorkspaceTopbarHeight,
  writePersistedOrbPosition,
  type OrbPoint,
} from "./orbPosition.ts";
import { LiveVoiceOrbCanvas } from "./LiveVoiceOrbCanvas.tsx";

export interface LiveVoiceOrbHostProps {
  readonly onOpenVoiceSettings?: (() => void) | undefined;
}

const DOCK_DEFAULT_SIZE = { width: 312, height: 54 } as const;

function MicIcon({ muted }: { readonly muted: boolean }) {
  return (
    <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      {muted ? (
        <>
          <line x1="2" y1="2" x2="22" y2="22" />
          <path d="M18.89 13.23A7.12 7.12 0 0 0 19 12v-2" />
          <path d="M5 10v2a7 7 0 0 0 12 5" />
          <path d="M15 9.34V5a3 3 0 0 0-5.68-1.33" />
          <path d="M9 9v3a3 3 0 0 0 5.12 2.12" />
          <line x1="12" y1="19" x2="12" y2="22" />
        </>
      ) : (
        <>
          <rect x="9" y="2" width="6" height="11" rx="3" />
          <path d="M19 10v2a7 7 0 0 1-14 0v-2" />
          <line x1="12" y1="19" x2="12" y2="22" />
        </>
      )}
    </svg>
  );
}

function CollapseIcon() {
  return (
    <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      <polyline points="4 14 10 14 10 20" />
      <polyline points="20 10 14 10 14 4" />
      <line x1="14" y1="10" x2="21" y2="3" />
      <line x1="3" y1="21" x2="10" y2="14" />
    </svg>
  );
}

function ExpandIcon() {
  return (
    <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      <polyline points="15 3 21 3 21 9" />
      <polyline points="9 21 3 21 3 15" />
      <line x1="21" y1="3" x2="14" y2="10" />
      <line x1="3" y1="21" x2="10" y2="14" />
    </svg>
  );
}

function SettingsIcon() {
  return (
    <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      <circle cx="12" cy="12" r="3" />
      <path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 0 1-4 0v-.09A1.65 1.65 0 0 0 9 19.4a1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 0 1 0-4h.09A1.65 1.65 0 0 0 4.6 9a1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06a1.65 1.65 0 0 0 1.82.33H9a1.65 1.65 0 0 0 1-1.51V3a2 2 0 0 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82V9c.26.604.852.997 1.51 1H21a2 2 0 0 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1Z" />
    </svg>
  );
}

function InterruptIcon() {
  return (
    <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      <path d="M18 11V6a2 2 0 0 0-4 0v4" />
      <path d="M14 10V4a2 2 0 0 0-4 0v6" />
      <path d="M10 10.5V6a2 2 0 0 0-4 0v8" />
      <path d="M18 8a2 2 0 1 1 4 0v6a8 8 0 0 1-8 8h-2c-2.8 0-4.5-.86-5.99-2.34l-3.6-3.6a2 2 0 0 1 2.83-2.82L7 15" />
    </svg>
  );
}

function EndCallIcon() {
  return (
    <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      <path d="M18 6 6 18M6 6l12 12" />
    </svg>
  );
}

function transportLabelKey(
  transport: LiveVoiceTransportKind | null,
): "liveVoiceOrb.transportByos" | "liveVoiceOrb.transportByok" | "liveVoiceOrb.transportComposable" {
  if (transport === "codex_webrtc_v3_byos") return "liveVoiceOrb.transportByos";
  if (transport === "byok_realtime") return "liveVoiceOrb.transportByok";
  return "liveVoiceOrb.transportComposable";
}

function orbStateLabelKey(
  state: LiveVoiceOrbVisualState,
):
  | "liveVoiceOrb.stateConnecting"
  | "liveVoiceOrb.stateListening"
  | "liveVoiceOrb.stateUserSpeaking"
  | "liveVoiceOrb.stateThinking"
  | "liveVoiceOrb.stateAssistantSpeaking"
  | "liveVoiceOrb.stateMuted"
  | "liveVoiceOrb.stateError" {
  switch (state) {
    case "connecting":
      return "liveVoiceOrb.stateConnecting";
    case "user_speaking":
      return "liveVoiceOrb.stateUserSpeaking";
    case "thinking":
      return "liveVoiceOrb.stateThinking";
    case "assistant_speaking":
      return "liveVoiceOrb.stateAssistantSpeaking";
    case "muted":
      return "liveVoiceOrb.stateMuted";
    case "error":
      return "liveVoiceOrb.stateError";
    case "listening":
    default:
      return "liveVoiceOrb.stateListening";
  }
}

function viewportBounds() {
  return {
    viewportWidth: typeof window !== "undefined" ? window.innerWidth : 1280,
    viewportHeight: typeof window !== "undefined" ? window.innerHeight : 800,
    topbarHeight: readWorkspaceTopbarHeight(),
  };
}

// Shared 1Hz external clock store: runs an interval only while an active call is subscribed.
let clockNowMs = Date.now();
const clockListeners = new Set<() => void>();
let clockTimer: number | null = null;

function subscribeOrbClock(listener: () => void): () => void {
  clockNowMs = Date.now();
  clockListeners.add(listener);
  if (clockTimer === null && typeof window !== "undefined") {
    clockTimer = window.setInterval(() => {
      clockNowMs = Date.now();
      for (const fn of clockListeners) fn();
    }, 1_000);
  }
  return () => {
    clockListeners.delete(listener);
    if (clockListeners.size === 0 && clockTimer !== null && typeof window !== "undefined") {
      window.clearInterval(clockTimer);
      clockTimer = null;
    }
  };
}

function subscribeNoop(): () => void {
  return () => {};
}

function getOrbClockNow(): number {
  return clockNowMs;
}

function useLiveVoiceClock(active: boolean): number {
  return useSyncExternalStore(
    active ? subscribeOrbClock : subscribeNoop,
    getOrbClockNow,
    getOrbClockNow,
  );
}

export function LiveVoiceOrbHost({ onOpenVoiceSettings }: LiveVoiceOrbHostProps) {
  const t = useWebT();
  const snap = useLiveVoiceSnapshot();
  const hostClient = useOptionalHostClient();
  const botRow =
    hostClient && snap.activeBotId
      ? (botRows(hostClient.getSnapshot().state).find((r) => r.botId === snap.activeBotId) ?? null)
      : null;
  const levels = sampleLiveVoiceAudioLevels(snap.muted);
  const visualState = deriveLiveVoiceOrbState({
    sessionState: snap.state,
    muted: snap.muted,
    vadActive: snap.vadActive,
    inputLevel: levels.inputLevel,
    outputLevel: levels.outputLevel,
  });

  const dockRef = useRef<HTMLDivElement | null>(null);
  const [dockPos, setDockPos] = useState<OrbPoint>(() => {
    const bounds = viewportBounds();
    const saved = readPersistedOrbPosition();
    return saved
      ? clampOrbPosition(saved, DOCK_DEFAULT_SIZE, bounds)
      : defaultDockedOrbPosition(DOCK_DEFAULT_SIZE, bounds);
  });
  const [dragging, setDragging] = useState(false);
  const dragStateRef = useRef<{
    pointerId: number;
    startX: number;
    startY: number;
    originX: number;
    originY: number;
    latestX: number;
    latestY: number;
    moved: boolean;
  } | null>(null);

  const isRunning = visualState !== null && visualState !== "error";
  const nowMs = useLiveVoiceClock(isRunning && snap.startedAtMs !== null);

  const [attachDockNode] = useState(() => (node: HTMLDivElement | null) => {
    dockRef.current = node;
    if (!node || typeof window === "undefined") return;
    const onResize = () => {
      const rect = node.getBoundingClientRect();
      const size = rect.width > 0 ? { width: rect.width, height: rect.height } : DOCK_DEFAULT_SIZE;
      setDockPos((prev) => clampOrbPosition(prev, size, viewportBounds()));
    };
    window.addEventListener("resize", onResize);
    return () => {
      window.removeEventListener("resize", onResize);
      if (dockRef.current === node) dockRef.current = null;
    };
  });

  const lastCap = snap.captions.at(-1);
  const captionTailKey = lastCap ? `${lastCap.id}:${lastCap.text.length}` : "";
  const lastScrolledTailRef = useRef("");
  const scrollCaptionsToEnd = (node: HTMLDivElement | null) => {
    if (!node || !captionTailKey || lastScrolledTailRef.current === captionTailKey) return;
    lastScrolledTailRef.current = captionTailKey;
    node.scrollTop = node.scrollHeight;
  };

  const pendingConfirmCallId = snap.pendingToolConfirmation?.callId ?? "";
  const clampDockForConfirm = (node: HTMLDivElement | null) => {
    void pendingConfirmCallId;
    if (!node || !pendingConfirmCallId) return;
    const rect = dockRef.current?.getBoundingClientRect();
    if (!rect || rect.width <= 0) return;
    const clamped = clampOrbPosition(dockPos, { width: rect.width, height: rect.height }, viewportBounds());
    if (clamped.x !== dockPos.x || clamped.y !== dockPos.y) {
      setDockPos(clamped);
    }
  };

  if (visualState === null) return null;

  const modeLabel = snap.mode === "bot_live" ? t("voice.live.modeBot") : t("voice.live.modeThread");
  const stateLabel = t(orbStateLabelKey(visualState));
  const elapsed = formatLiveVoiceElapsed(snap.startedAtMs, nowMs);
  const contextDisplay = snap.contextLabel || snap.botName || modeLabel;
  const botFaceNode =
    snap.mode === "bot_live" && botRow ? (
      <Face bot={botRow} size={20} place="list" />
    ) : null;

  const pendingConfirm = snap.pendingToolConfirmation;
  const confirmationCard = pendingConfirm ? (
    <div className="goat2-live-orb-confirm" data-live-voice-confirm="">
      <div className="goat2-live-orb-confirm-title">
        {t("liveVoiceOrb.confirmSendTitle", {
          target: pendingConfirm.machineName
            ? `${pendingConfirm.threadTitle} (${pendingConfirm.machineName})`
            : pendingConfirm.threadTitle,
        })}
      </div>
      <div className="goat2-live-orb-confirm-text">{pendingConfirm.text}</div>
      <div className="goat2-live-orb-confirm-actions">
        <button
          type="button"
          className="goat2-live-orb-btn-neutral"
          data-live-voice-confirm-decline=""
          onClick={() => declinePendingLiveVoiceTool()}
        >
          {t("liveVoiceOrb.confirmDecline")}
        </button>
        <button
          type="button"
          className="goat2-live-orb-btn-primary"
          data-live-voice-confirm-approve=""
          onClick={() => void approvePendingLiveVoiceTool()}
        >
          {t("liveVoiceOrb.confirmApprove")}
        </button>
      </div>
    </div>
  ) : null;

  const retryFromError = () => {
    if (!snap.scopeKey || !snap.mode) {
      dismissLiveVoiceError();
      return;
    }
    void startLiveVoiceSession({
      scopeKey: snap.scopeKey,
      mode: snap.mode,
      threadId: snap.activeThreadId ?? undefined,
      botId: snap.activeBotId ?? undefined,
      botName: snap.botName ?? undefined,
      contextLabel: snap.contextLabel ?? undefined,
      initialPresentation: snap.presentation,
    });
  };

  if (snap.presentation === "docked" && visualState !== "error") {
    const onPointerDown = (event: PointerEvent<HTMLDivElement>) => {
      if (event.button !== 0) return;
      event.currentTarget.setPointerCapture(event.pointerId);
      dragStateRef.current = {
        pointerId: event.pointerId,
        startX: event.clientX,
        startY: event.clientY,
        originX: dockPos.x,
        originY: dockPos.y,
        latestX: dockPos.x,
        latestY: dockPos.y,
        moved: false,
      };
      setDragging(true);
    };

    const onPointerMove = (event: PointerEvent<HTMLDivElement>) => {
      const drag = dragStateRef.current;
      if (!drag || drag.pointerId !== event.pointerId) return;
      const dx = event.clientX - drag.startX;
      const dy = event.clientY - drag.startY;
      if (!drag.moved && Math.hypot(dx, dy) >= 4) {
        drag.moved = true;
      }
      const rect = dockRef.current?.getBoundingClientRect();
      const size = rect && rect.width > 0 ? { width: rect.width, height: rect.height } : DOCK_DEFAULT_SIZE;
      const clamped = clampOrbPosition(
        { x: drag.originX + dx, y: drag.originY + dy },
        size,
        viewportBounds(),
      );
      drag.latestX = clamped.x;
      drag.latestY = clamped.y;
      if (dockRef.current) {
        dockRef.current.style.transform = `translate3d(${clamped.x}px, ${clamped.y}px, 0)`;
      }
    };

    const finishDrag = (event: PointerEvent<HTMLDivElement>) => {
      const drag = dragStateRef.current;
      if (!drag || drag.pointerId !== event.pointerId) return;
      dragStateRef.current = null;
      setDragging(false);
      if (event.currentTarget.hasPointerCapture(event.pointerId)) {
        event.currentTarget.releasePointerCapture(event.pointerId);
      }
      if (!drag.moved) {
        setLiveVoicePresentation("expanded");
        return;
      }
      const next = { x: drag.latestX, y: drag.latestY };
      setDockPos(next);
      writePersistedOrbPosition(next);
    };

    const onHandleKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
      if (isImeComposingEvent(event.nativeEvent)) return;
      if (event.key === "Enter" || event.key === " ") {
        event.preventDefault();
        setLiveVoicePresentation("expanded");
        return;
      }
      const rect = dockRef.current?.getBoundingClientRect();
      const size = rect && rect.width > 0 ? { width: rect.width, height: rect.height } : DOCK_DEFAULT_SIZE;
      const nudged = nudgeOrbPosition(dockPos, event.key, event.shiftKey, size, viewportBounds());
      if (nudged) {
        event.preventDefault();
        setDockPos(nudged);
        writePersistedOrbPosition(nudged);
      }
    };

    return (
      <div
        ref={attachDockNode}
        role="region"
        aria-label={modeLabel}
        data-live-voice-orb-dock=""
        data-live-voice-active=""
        data-live-voice-mode={snap.mode ?? "thread_live"}
        data-live-voice-turn-id={snap.turnId}
        data-orb-state={visualState}
        data-has-confirm={pendingConfirm ? "true" : undefined}
        className="goat2-live-orb-dock"
        style={{ transform: `translate3d(${dockPos.x}px, ${dockPos.y}px, 0)` }}
      >
        <div className="goat2-live-orb-dock-bar">
          <div
            role="button"
            tabIndex={0}
            data-live-voice-drag-handle=""
            data-dragging={dragging ? "true" : undefined}
            aria-label={t("liveVoiceOrb.dragDockAria")}
            className="goat2-live-orb-drag-handle"
            onPointerDown={onPointerDown}
            onPointerMove={onPointerMove}
            onPointerUp={finishDrag}
            onPointerCancel={finishDrag}
            onKeyDown={onHandleKeyDown}
          >
            <span className="goat2-live-orb-dock-orb-wrap">
              <LiveVoiceOrbCanvas visualState={visualState} muted={snap.muted} size={36} active />
            </span>
            <span className="goat2-live-orb-dock-copy">
              <span className="goat2-live-orb-dock-title">
                <span className="goat2-live-orb-status-dot" data-orb-state={visualState} />
                <span className="min-w-0 truncate">{stateLabel}</span>
                <span className="goat2-live-orb-dock-timer">{elapsed}</span>
              </span>
              <span className="goat2-live-orb-dock-caption" data-live-voice-preview="" aria-live="polite">
                {snap.preview || contextDisplay}
              </span>
            </span>
          </div>
          <div className="goat2-live-orb-dock-actions">
            <button
              type="button"
              data-live-voice-mute=""
              aria-label={snap.muted ? t("liveVoiceOrb.unmuteAria") : t("liveVoiceOrb.muteAria")}
              aria-pressed={snap.muted}
              className="goat2-live-orb-icon-btn"
              onClick={() => toggleLiveVoiceMute()}
            >
              <MicIcon muted={snap.muted} />
            </button>
            <button
              type="button"
              data-live-voice-expand=""
              aria-label={t("liveVoiceOrb.expandOrbAria")}
              className="goat2-live-orb-icon-btn"
              onClick={() => setLiveVoicePresentation("expanded")}
            >
              <ExpandIcon />
            </button>
            <button
              type="button"
              data-live-voice-stop=""
              aria-label={t("liveVoiceOrb.stopAria")}
              className="goat2-live-orb-dock-end"
              onClick={() => void stopLiveVoiceSession()}
            >
              <EndCallIcon />
            </button>
          </div>
        </div>
        {confirmationCard ? <div ref={clampDockForConfirm}>{confirmationCard}</div> : null}
      </div>
    );
  }

  return (
    <div
      className="goat2-live-orb-stage-wrap"
      onMouseDown={(event) => {
        if (event.target === event.currentTarget && isRunning) {
          setLiveVoicePresentation("docked");
        }
      }}
    >
      <div
        role="region"
        aria-label={modeLabel}
        data-live-voice-orb-stage=""
        data-live-voice-active={visualState === "error" ? undefined : ""}
        data-live-voice-mode={snap.mode ?? "thread_live"}
        data-live-voice-turn-id={snap.turnId}
        data-orb-state={visualState}
        className="goat2-live-orb-stage"
      >
        <div className="goat2-live-orb-header">
          <div className="goat2-live-orb-identity">
            <span className="goat2-live-orb-mode-badge">
              {botFaceNode}
              <span className="min-w-0 truncate">{modeLabel}</span>
            </span>
            {snap.transport ? (
              <span className="goat2-live-orb-meta-pill">
                <span>{t(transportLabelKey(snap.transport))}</span>
                {isRunning ? (
                  <>
                    <span aria-hidden="true">·</span>
                    <span>{elapsed}</span>
                  </>
                ) : null}
              </span>
            ) : null}
          </div>
          <div className="goat2-live-orb-header-actions">
            {onOpenVoiceSettings ? (
              <button
                type="button"
                data-live-voice-settings=""
                aria-label={t("liveVoiceOrb.settingsAria")}
                className="goat2-live-orb-icon-btn"
                onClick={() => {
                  if (isRunning) setLiveVoicePresentation("docked");
                  onOpenVoiceSettings();
                }}
              >
                <SettingsIcon />
              </button>
            ) : null}
            {isRunning ? (
              <button
                type="button"
                data-live-voice-dock=""
                aria-label={t("liveVoiceOrb.dockOrbAria")}
                className="goat2-live-orb-icon-btn"
                onClick={() => setLiveVoicePresentation("docked")}
              >
                <CollapseIcon />
              </button>
            ) : null}
          </div>
        </div>

        <div className="goat2-live-orb-hero">
          <div className="goat2-live-orb-visual-wrap">
            <LiveVoiceOrbCanvas visualState={visualState} muted={snap.muted} size={132} active={isRunning} />
            {botFaceNode ? <span className="goat2-live-orb-bot-badge">{botFaceNode}</span> : null}
          </div>
          <div className="goat2-live-orb-status-row" role="status" aria-live="polite">
            <span className="goat2-live-orb-status-dot" data-orb-state={visualState} />
            <span>{stateLabel}</span>
          </div>
          {contextDisplay ? (
            <div className="goat2-live-orb-context-chip" data-live-voice-context="">
              <span className="min-w-0 truncate">{t("liveVoiceOrb.contextBadge", { target: contextDisplay })}</span>
            </div>
          ) : null}
        </div>

        {visualState === "error" ? (
          <div role="alert" data-live-voice-error="" className="goat2-live-orb-error-box">
            {snap.error || t("liveVoiceOrb.errorFallback")}
          </div>
        ) : (
          <div
            ref={scrollCaptionsToEnd}
            className="goat2-live-orb-captions"
            data-live-voice-captions=""
            data-live-voice-preview=""
            aria-live="polite"
          >
            {snap.captions.length === 0 ? (
              <div className="goat2-live-orb-caption-empty">{t("liveVoiceOrb.captionEmpty")}</div>
            ) : (
              snap.captions.map((cap) => (
                <div key={cap.id} className="goat2-live-orb-caption-item" data-role={cap.role}>
                  {cap.role !== "system" ? (
                    <span className="goat2-live-orb-caption-role">
                      {cap.role === "user" ? t("liveVoiceOrb.speakerYou") : snap.botName || t("liveVoiceOrb.speakerAssistant")}
                    </span>
                  ) : null}
                  <span>{cap.text}</span>
                </div>
              ))
            )}
          </div>
        )}

        {confirmationCard ? <div ref={clampDockForConfirm}>{confirmationCard}</div> : null}

        <div className="goat2-live-orb-controls">
          {visualState === "error" ? (
            <>
              <button
                type="button"
                className="goat2-live-orb-btn-neutral"
                data-live-voice-stop=""
                onClick={() => dismissLiveVoiceError()}
              >
                {t("liveVoiceOrb.closeError")}
              </button>
              <button
                type="button"
                className="goat2-live-orb-btn-primary"
                data-live-voice-retry=""
                onClick={retryFromError}
              >
                {t("liveVoiceOrb.retry")}
              </button>
            </>
          ) : (
            <>
              <button
                type="button"
                data-live-voice-mute=""
                aria-label={snap.muted ? t("liveVoiceOrb.unmuteAria") : t("liveVoiceOrb.muteAria")}
                aria-pressed={snap.muted}
                className="goat2-live-orb-control-circle"
                onClick={() => toggleLiveVoiceMute()}
              >
                <MicIcon muted={snap.muted} />
              </button>
              <button
                type="button"
                data-live-voice-barge-in=""
                aria-label={t("liveVoiceOrb.bargeInAria")}
                className="goat2-live-orb-control-circle"
                onClick={() => void triggerLiveVoiceBargeIn("user_button")}
              >
                <InterruptIcon />
              </button>
              <button
                type="button"
                data-live-voice-dock-action=""
                aria-label={t("liveVoiceOrb.dockOrbAria")}
                className="goat2-live-orb-control-circle"
                onClick={() => setLiveVoicePresentation("docked")}
              >
                <CollapseIcon />
              </button>
              <button
                type="button"
                data-live-voice-stop=""
                aria-label={t("liveVoiceOrb.stopAria")}
                className="goat2-live-orb-control-end"
                onClick={() => void stopLiveVoiceSession()}
              >
                <EndCallIcon />
              </button>
            </>
          )}
        </div>
      </div>
    </div>
  );
}

export default LiveVoiceOrbHost;
