// The state contract of a Live call in words: every state has a glyph, a label and a way forward, and no state
// is a dead end. A failed or ended call keeps its transcript and says what the person can do next; a call that
// is still running reports trouble in a banner above the controls and never vanishes by itself.
import { useWebT, type WebTranslationKey } from "../i18n/index.ts";
import { LiveIcon, type LiveIconName } from "./liveVoiceIcons.tsx";
import { liveVoiceRecoveryActions, type LiveVoiceErrorCause, type LiveVoiceRecoveryAction } from "./liveVoiceRecovery.ts";
import {
  dismissLiveVoiceError,
  dismissLiveVoiceNotice,
  reconnectLiveVoiceSession,
  restartLiveVoiceCall,
  type LiveVoiceUiSnapshot,
} from "./liveVoiceSession.ts";
import { formatLiveVoiceElapsed, type LiveVoiceOrbVisualState } from "./liveVoiceStateMachine.ts";

const STATE_LABEL: Readonly<Record<LiveVoiceOrbVisualState, WebTranslationKey>> = {
  setup_needed: "liveVoiceOrb.setupTitle",
  connecting: "liveVoiceOrb.stateConnecting",
  listening: "liveVoiceOrb.stateListening",
  user_speaking: "liveVoiceOrb.stateUserSpeaking",
  thinking: "liveVoiceOrb.stateThinking",
  working: "liveVoiceOrb.stateWorking",
  assistant_speaking: "liveVoiceOrb.stateAssistantSpeaking",
  interrupted: "liveVoiceOrb.stateInterrupted",
  muted: "liveVoiceOrb.stateMuted",
  reconnecting: "liveVoiceOrb.stateReconnecting",
  switching: "liveVoiceOrb.stateSwitching",
  ended: "liveVoiceOrb.stateEndedShort",
  error: "liveVoiceOrb.stateError",
};

const STATE_ICON: Readonly<Record<LiveVoiceOrbVisualState, LiveIconName>> = {
  setup_needed: "alert",
  connecting: "ring",
  listening: "ear",
  user_speaking: "mic",
  thinking: "ring",
  working: "ring",
  assistant_speaking: "volume",
  interrupted: "stop",
  muted: "micOff",
  reconnecting: "refresh",
  switching: "refresh",
  ended: "phoneDown",
  error: "alert",
};

export function liveStateLabelKey(state: LiveVoiceOrbVisualState): WebTranslationKey {
  return STATE_LABEL[state];
}

export function liveStateIcon(state: LiveVoiceOrbVisualState): LiveIconName {
  return STATE_ICON[state];
}

const ERROR_COPY: Readonly<Record<LiveVoiceErrorCause, WebTranslationKey>> = {
  setup_needed: "liveVoiceOrb.setupBody",
  mic_denied: "liveVoiceOrb.errorMicDenied",
  mic_busy: "liveVoiceOrb.errorMicBusy",
  host_offline: "liveVoiceOrb.errorHostOffline",
  disconnected: "liveVoiceOrb.errorDisconnected",
  limit: "liveVoiceOrb.errorLimit",
  start_failed: "liveVoiceOrb.errorStartFailed",
  transport_unavailable: "liveVoiceOrb.errorTransportUnavailable",
  revoked: "liveVoiceOrb.errorRevoked",
  not_allowed: "liveVoiceOrb.errorNotAllowed",
  host_outdated: "liveVoiceOrb.errorHostOutdated",
  provider_error: "liveVoiceOrb.errorProvider",
  overloaded: "liveVoiceOrb.errorOverloaded",
  scope_changed: "liveVoiceOrb.errorScopeChanged",
  remote_machine: "liveVoiceOrb.errorRemoteMachine",
};

const ACTION_LABEL: Readonly<Record<LiveVoiceRecoveryAction, WebTranslationKey>> = {
  retry: "liveVoiceOrb.retry",
  reconnect: "liveVoiceOrb.reconnect",
  call_again: "liveVoiceOrb.callAgain",
  open_settings: "liveVoiceOrb.setupAction",
  close: "liveVoiceOrb.close",
};

/** Banners of a running call, above the controls: reconnecting, a paused reply, the time limit, a host notice. */
export function LiveCallNotices({ snap, limitSeconds }: { readonly snap: LiveVoiceUiSnapshot; readonly limitSeconds: number | null }) {
  const t = useWebT();
  const reconnecting = snap.reconnecting;
  if (!reconnecting && !snap.replyPaused && limitSeconds === null && snap.noticeCause === null) return null;
  return (
    <div className="goat2-live-notices" role="status" data-live-voice-notices="">
      {reconnecting ? (
        <div className="goat2-live-notice" data-live-voice-reconnecting="">
          <LiveIcon name="refresh" size={14} />
          <span>{t("liveVoiceOrb.reconnectingBanner")}</span>
        </div>
      ) : null}
      {snap.replyPaused && !reconnecting ? (
        <div className="goat2-live-notice" data-live-voice-reply-paused="">
          <span>{t("liveVoiceOrb.replyPaused")}</span>
          <button type="button" className="goat2-live-btn" onClick={() => void reconnectLiveVoiceSession()}>
            {t("liveVoiceOrb.reconnect")}
          </button>
        </div>
      ) : null}
      {limitSeconds !== null ? (
        <div className="goat2-live-notice" data-live-voice-limit-warning="">
          <span>{t("liveVoiceOrb.limitWarning", { n: limitSeconds })}</span>
        </div>
      ) : null}
      {snap.noticeCause !== null ? (
        <div className="goat2-live-notice" data-live-voice-notice={snap.noticeCause}>
          <span>{t("liveVoiceOrb.noticeContinues", { problem: t(ERROR_COPY[snap.noticeCause]) })}</span>
          <button type="button" className="goat2-live-btn" onClick={() => dismissLiveVoiceNotice()}>
            {t("liveVoiceOrb.close")}
          </button>
        </div>
      ) : null}
    </div>
  );
}

/** The footer of a call that is over: what happened, whether the person can fix it, and the next step. */
export function LiveTerminalView({
  snap,
  onOpenVoiceSettings,
}: {
  readonly snap: LiveVoiceUiSnapshot;
  readonly onOpenVoiceSettings: (() => void) | undefined;
}) {
  const t = useWebT();
  const ended = snap.state === "closed";
  const cause = snap.errorCause ?? "start_failed";
  const actions: readonly LiveVoiceRecoveryAction[] = ended ? ["call_again", "close"] : liveVoiceRecoveryActions(cause);
  const run = (action: LiveVoiceRecoveryAction) => {
    if (action === "close") dismissLiveVoiceError();
    else if (action === "reconnect") void reconnectLiveVoiceSession();
    else if (action === "open_settings") onOpenVoiceSettings?.();
    else void restartLiveVoiceCall();
  };
  return (
    <div className="goat2-live-terminal" data-live-voice-terminal={ended ? "ended" : cause}>
      {ended ? (
        <div className="goat2-live-terminal-line" role="status">
          <LiveIcon name="phoneDown" />
          <span>{t("liveVoiceOrb.stateEnded", { elapsed: formatLiveVoiceElapsed(snap.startedAtMs, snap.endedAtMs ?? undefined) })}</span>
        </div>
      ) : (
        <div className="goat2-live-terminal-line" role="alert" data-live-voice-error="" data-failed="">
          <LiveIcon name="alert" />
          <span>
            {cause === "setup_needed" ? <strong>{t("liveVoiceOrb.setupTitle")} </strong> : null}
            {t(ERROR_COPY[cause])}
          </span>
        </div>
      )}
      {!ended && snap.error ? (
        <details className="goat2-live-terminal-details">
          <summary>{t("liveVoiceOrb.errorDetails")}</summary>
          <div data-live-voice-error-detail="">{snap.error}</div>
        </details>
      ) : null}
      <div className="goat2-live-actions">
        {actions
          .filter((action) => action !== "open_settings" || onOpenVoiceSettings !== undefined)
          .toReversed()
          .map((action, index, list) => (
            <button
              key={action}
              type="button"
              className={index === list.length - 1 ? "goat2-live-btn goat2-live-btn-primary" : "goat2-live-btn"}
              data-live-voice-recovery={action}
              // The host asked to wait before another attempt; closing and settings stay available.
              disabled={snap.retryAtMs !== null && action !== "close" && action !== "open_settings"}
              onClick={() => run(action)}
            >
              {t(ACTION_LABEL[action])}
            </button>
          ))}
      </div>
    </div>
  );
}
