// Shared hook wiring the unified morphing Composer Primary Action Button (Live <-> Live Active <-> Send <-> Stop).
// Zero React `useEffect` hooks; eliminates the awkward 3-button right cluster across Threads, Bots, and AgentDetail.
import type { LiveVoiceMode } from "@goat2/contracts-rs";
import { useWebT } from "../i18n/index.ts";
import {
  setLiveVoicePresentation,
  useLiveVoiceActive,
  useLiveVoiceNoTransportAvailable,
} from "./liveVoiceStore.ts";

export interface ComposerLiveActionInput {
  readonly scopeKey: string;
  readonly mode: LiveVoiceMode;
  readonly threadId?: string | undefined;
  readonly botId?: string | undefined;
  readonly botName?: string | undefined;
  readonly contextLabel?: string | undefined;
  readonly disabled?: boolean | undefined;
  /** True whenever draft text, attachments, uploads, editing, or dock input makes the composer non-empty. */
  readonly hasAnyDraftOrAttachment: boolean;
  /** True when the turn is running and the primary slot should display Stop. */
  readonly showStop: boolean;
}

export interface ComposerLiveActionBinding {
  readonly mode: "live" | "live-active" | "send" | "stop";
  readonly liveMode: LiveVoiceMode;
  readonly liveAriaLabel: string;
  readonly liveTitle: string;
  readonly onLivePrepare: () => void;
  readonly onLiveAction: () => void;
}

function isVoiceToolbarHidden(): boolean {
  if (typeof document === "undefined") return false;
  const raw = document.documentElement.getAttribute("data-toolbar-hidden") ?? "";
  return raw.split(/\s+/).includes("voice");
}

function prepareLiveVoiceCapabilities(): void {
  void import("./liveVoiceCapabilities.ts").then((m) => {
    if (m.getLiveVoiceCapabilitiesSnapshot().phase === "idle") {
      void m.refreshLiveVoiceCapabilities();
    }
  });
}

function launchLiveVoiceSession(input: ComposerLiveActionInput): void {
  void import("./liveVoiceSession.ts").then((m) =>
    m.startLiveVoiceSession({
      scopeKey: input.scopeKey,
      mode: input.mode,
      threadId: input.threadId,
      botId: input.botId,
      botName: input.botName,
      contextLabel: input.contextLabel,
      initialPresentation: "expanded",
    }),
  );
}

export function useComposerLiveAction(input: ComposerLiveActionInput): ComposerLiveActionBinding {
  const t = useWebT();
  const liveActive = useLiveVoiceActive();
  const noTransport = useLiveVoiceNoTransportAvailable();
  const voiceHidden = isVoiceToolbarHidden();

  const mode: ComposerLiveActionBinding["mode"] = input.showStop
    ? "stop"
    : input.hasAnyDraftOrAttachment
      ? "send"
      : liveActive && !voiceHidden
        ? "live-active"
        : !input.disabled && !noTransport && !voiceHidden
          ? "live"
          : "send";

  const liveAriaLabel = liveActive
    ? t("voice.live.focusOrbAria")
    : input.mode === "bot_live"
      ? t("voice.live.startBotAria")
      : t("voice.live.startThreadAria");

  const liveTitle = liveActive
    ? t("voice.live.focusOrbTooltip")
    : input.mode === "bot_live"
      ? t("voice.live.modeBot")
      : t("voice.live.modeThread");

  const onLivePrepare = () => {
    prepareLiveVoiceCapabilities();
  };

  const onLiveAction = () => {
    if (liveActive) {
      setLiveVoicePresentation("expanded");
      return;
    }
    launchLiveVoiceSession(input);
  };

  return {
    mode,
    liveMode: input.mode,
    liveAriaLabel,
    liveTitle,
    onLivePrepare,
    onLiveAction,
  };
}
