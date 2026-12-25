// The calm bottom dock of the Live panel: one status line (the single place the state is written) and four
// labelled controls. Mic, Stop speaking and Type sit at the start side; End is the one filled control, in ink,
// with a phone-down glyph and the word, because ending a call loses nothing and needs no danger hue.
import { useState, useSyncExternalStore, type ReactElement } from "react";
import { visibleInterval } from "../lib/visibleInterval.ts";
import { useWebT } from "../i18n/index.ts";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../components/ui/tooltip.tsx";
import { useImeSafeFormProps } from "../ui-state/imeForm.ts";
import { LiveIcon } from "./liveVoiceIcons.tsx";
import { liveLimitWarningSeconds } from "./liveVoiceRecovery.ts";
import {
  endLiveVoiceCall,
  sendLiveVoiceTypedInput,
  setLiveVoiceTyping,
  toggleLiveVoiceMute,
  triggerLiveVoiceBargeIn,
  type LiveVoiceUiSnapshot,
} from "./liveVoiceSession.ts";
import { canStopLiveVoiceSpeaking, formatLiveVoiceElapsed, LIVE_VOICE_SHORTCUTS, type LiveVoiceOrbVisualState } from "./liveVoiceStateMachine.ts";
import { LiveCallNotices, liveStateIcon, liveStateLabelKey } from "./LiveStateViews.tsx";
import type { LiveTimelineSummary } from "./liveVoiceTimeline.ts";
import { liveActivityTitle } from "./LiveActivityCard.tsx";

// Shared 1 Hz clock: an interval runs only while a dock is mounted (the pill shows no time and runs no clock).
let clockNowMs = Date.now();
const clockListeners = new Set<() => void>();
let stopClock: (() => void) | null = null;

function subscribeClock(listener: () => void): () => void {
  clockNowMs = Date.now();
  clockListeners.add(listener);
  stopClock ??= visibleInterval(() => {
    clockNowMs = Date.now();
    for (const fn of clockListeners) fn();
  }, 1_000);
  return () => {
    clockListeners.delete(listener);
    if (clockListeners.size === 0) {
      stopClock?.();
      stopClock = null;
    }
  };
}

const readClock = () => clockNowMs;

export function useLiveVoiceClock(): number {
  return useSyncExternalStore(subscribeClock, readClock, readClock);
}

/** A control with its name and shortcut as a tooltip (the app's tooltip, never a native title). */
export function LiveTip({ label, children }: { readonly label: string; readonly children: ReactElement }) {
  return (
    <Tooltip>
      <TooltipTrigger render={children} />
      <TooltipPopup side="top">{label}</TooltipPopup>
    </Tooltip>
  );
}

function TypeField() {
  const t = useWebT();
  const [text, setText] = useState("");
  const [focus] = useState(() => (node: HTMLInputElement | null) => node?.focus());
  // An Enter that only confirms an IME composition (Korean, Japanese, Chinese) must not send the text.
  const imeForm = useImeSafeFormProps();
  return (
    <form
      {...imeForm}
      className="goat2-live-type"
      data-live-voice-type-form=""
      onSubmit={(event) => {
        event.preventDefault();
        if (sendLiveVoiceTypedInput(text)) setText("");
      }}
    >
      <input
        ref={focus}
        type="text"
        value={text}
        maxLength={4_000}
        aria-label={t("liveVoiceOrb.typePlaceholder")}
        placeholder={t("liveVoiceOrb.typePlaceholder")}
        data-live-voice-type-input=""
        onChange={(event) => setText(event.target.value)}
      />
      <button type="submit" className="goat2-live-btn goat2-live-btn-primary" disabled={text.trim().length === 0}>
        {t("liveVoiceOrb.approveSend")}
      </button>
      <button type="button" className="goat2-live-btn" onClick={() => setLiveVoiceTyping(false)}>
        {t("liveVoiceOrb.close")}
      </button>
    </form>
  );
}

export interface LiveDockProps {
  readonly snap: LiveVoiceUiSnapshot;
  readonly visualState: LiveVoiceOrbVisualState;
  readonly summary: LiveTimelineSummary;
  /** Where typed input is not possible in the call, Type leads to the thread composer instead. */
  readonly onWriteInThread: () => void;
}

export function LiveDock({ snap, visualState, summary, onWriteInThread }: LiveDockProps) {
  const t = useWebT();
  const now = useLiveVoiceClock();
  const needsOk = summary.approvalCount > 0;
  const label = needsOk
    ? t("liveVoiceOrb.stateNeedsOk")
    : visualState === "working" && summary.running
      ? liveActivityTitle(summary.running, t)
      : t(liveStateLabelKey(visualState));
  const canStop = canStopLiveVoiceSpeaking(visualState);
  const muteLabel = snap.muted ? t("liveVoiceOrb.unmuteAria") : t("liveVoiceOrb.muteAria");
  return (
    <div className="goat2-live-dock" data-live-voice-dock-zone="">
      <LiveCallNotices snap={snap} limitSeconds={liveLimitWarningSeconds(snap.limitAtMs, now)} />
      <div className="goat2-live-status" data-live-voice-status={visualState}>
        {needsOk ? <span className="goat2-live-needs-dot" aria-hidden="true" /> : <LiveIcon name={liveStateIcon(visualState)} size={14} />}
        <span className="goat2-live-status-label">{label}</span>
        <span className="goat2-live-status-time">{formatLiveVoiceElapsed(snap.startedAtMs, now)}</span>
      </div>
      {snap.typing && snap.canType ? (
        <TypeField />
      ) : (
        <div className="goat2-live-controls">
          <LiveTip label={t("liveVoiceOrb.withShortcut", { label: muteLabel, keys: LIVE_VOICE_SHORTCUTS.mute })}>
            <button type="button" className="goat2-live-control" data-live-voice-mute="" aria-pressed={snap.muted} onClick={() => toggleLiveVoiceMute()}>
              <span className="goat2-live-control-face">
                <LiveIcon name={snap.muted ? "micOff" : "mic"} size={18} />
              </span>
              <span className="goat2-live-control-label">{muteLabel}</span>
            </button>
          </LiveTip>
          <LiveTip label={t("liveVoiceOrb.withShortcut", { label: t("liveVoiceOrb.stopSpeaking"), keys: LIVE_VOICE_SHORTCUTS.stopSpeaking })}>
            <button
              type="button"
              className="goat2-live-control"
              data-live-voice-barge-in=""
              aria-disabled={!canStop}
              onClick={() => {
                if (canStop) void triggerLiveVoiceBargeIn("user_button");
              }}
            >
              <span className="goat2-live-control-face">
                <LiveIcon name="stop" size={18} />
              </span>
              <span className="goat2-live-control-label">{t("liveVoiceOrb.stopSpeaking")}</span>
            </button>
          </LiveTip>
          <LiveTip label={snap.canType ? t("liveVoiceOrb.withShortcut", { label: t("liveVoiceOrb.typeToLive"), keys: LIVE_VOICE_SHORTCUTS.type }) : t("liveVoiceOrb.typeInThread")}>
            <button type="button" className="goat2-live-control" data-live-voice-type="" onClick={() => (snap.canType ? setLiveVoiceTyping(true) : onWriteInThread())}>
              <span className="goat2-live-control-face">
                <LiveIcon name="keyboard" size={18} />
              </span>
              <span className="goat2-live-control-label">{snap.canType ? t("liveVoiceOrb.typeToLive") : t("liveVoiceOrb.typeInThread")}</span>
            </button>
          </LiveTip>
          <button type="button" className="goat2-live-end" data-live-voice-stop="" onClick={() => void endLiveVoiceCall()}>
            <LiveIcon name="phoneDown" size={18} />
            <span>{t("liveVoiceOrb.endCall")}</span>
          </button>
        </div>
      )}
    </div>
  );
}
