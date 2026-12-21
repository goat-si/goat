// The Live panel's context header: who is on the call and what it looks at, a menu to change that, a quick
// voice and settings menu, and collapse. Transport names never appear in chrome; the connection is one read-only
// line in the menu.
import { useWebT, type WebTranslationKey } from "../i18n/index.ts";
import {
  Menu,
  MenuGroup,
  MenuGroupLabel,
  MenuItem,
  MenuPopup,
  MenuRadioGroup,
  MenuRadioItem,
  MenuSeparator,
  MenuSub,
  MenuSubPopup,
  MenuSubTrigger,
  MenuTrigger,
} from "../components/ui/menu.tsx";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { recentLiveVoiceTargets } from "./liveVoicePanelData.ts";
import { LiveTip } from "./LiveDock.tsx";
import { LiveIcon } from "./liveVoiceIcons.tsx";
import { LiveVoiceOrbCanvas } from "./LiveVoiceOrbCanvas.tsx";
import { LIVE_VOICE_CHOICES, readLiveVoicePreferences, useLiveVoicePreferences, writeLiveVoicePreferences } from "./liveVoicePreferences.ts";
import {
  reconnectLiveVoiceSession,
  setLiveVoicePresentation,
  switchLiveVoiceTarget,
  toggleLiveVoiceSpeakerMute,
  type LiveVoiceUiSnapshot,
} from "./liveVoiceSession.ts";
import { LIVE_VOICE_SHORTCUTS, type LiveVoiceOrbVisualState } from "./liveVoiceStateMachine.ts";
import { readLiveVoiceShellContext } from "./liveVoiceStore.ts";
import { liveBotSwitchTarget } from "./liveVoiceHeaderTarget.ts";

function connectionKey(snap: LiveVoiceUiSnapshot): WebTranslationKey {
  // The negotiated provider, never a neighbour's name: Gemini bills its own key and is not "this computer".
  if (snap.v2Transport === "gemini_pcm") return "liveVoiceOrb.connectionGemini";
  if (snap.v2Transport === "xai_pcm") return "liveVoiceOrb.connectionGrok";
  if (snap.transport === "codex_webrtc_v3_byos") return "liveVoiceOrb.connectionSignIn";
  if (snap.transport === "byok_realtime") return "liveVoiceOrb.connectionApiKey";
  return "liveVoiceOrb.connectionLocal";
}

export interface LiveHeaderProps {
  readonly snap: LiveVoiceUiSnapshot;
  readonly visualState: LiveVoiceOrbVisualState;
  /** Whether the call still runs: a failed or ended call keeps the header and loses the menus. */
  readonly active: boolean;
  readonly onOpenVoiceSettings: (() => void) | undefined;
}

export function LiveHeader({ snap, visualState, active, onOpenVoiceSettings }: LiveHeaderProps) {
  const t = useWebT();
  const client = useOptionalHostClient();
  const prefs = useLiveVoicePreferences();
  const name = snap.botName || t("liveVoiceOrb.speakerAssistant");
  const label = snap.contextLabel && snap.contextLabel !== name ? name + " · " + snap.contextLabel : name;
  const shell = readLiveVoiceShellContext();
  const recent = client ? recentLiveVoiceTargets(client) : [];
  const openThreadId = shell?.activeThreadId ?? null;
  const openThreadTitle = openThreadId && client ? (client.getSnapshot().state.cards[openThreadId]?.title ?? null) : null;
  const botId = shell?.activeBotId ?? snap.activeBotId;
  const botName = shell?.activeBotName ?? snap.botName;
  const botTarget = liveBotSwitchTarget(shell, { botId: snap.activeBotId, botName: snap.botName });
  const targetValue = snap.mode === "bot_live" ? "bot" : snap.targetMode === "follow" ? "follow" : "thread:" + (snap.activeThreadId ?? "");

  const pickTarget = (value: string) => {
    if (value === targetValue) return;
    if (value === "follow" && openThreadId) {
      void switchLiveVoiceTarget({ scopeKey: openThreadId, mode: "thread_live", threadId: openThreadId, contextLabel: openThreadTitle ?? undefined, targetMode: "follow" });
    } else if (value === "bot" && botTarget) {
      void switchLiveVoiceTarget(botTarget);
    } else if (value.startsWith("thread:")) {
      const threadId = value.slice("thread:".length);
      const title = recent.find((entry) => entry.threadId === threadId)?.title;
      if (threadId) void switchLiveVoiceTarget({ scopeKey: threadId, mode: "thread_live", threadId, contextLabel: title, targetMode: "pinned" });
    }
  };

  return (
    <div className="goat2-live-header">
      <LiveVoiceOrbCanvas visualState={visualState} muted={snap.muted} size={24} />
      {active ? (
        <Menu>
          <MenuTrigger className="goat2-live-context" data-live-voice-context="" aria-label={t("liveVoiceOrb.targetMenuAria", { target: label })}>
            <span className="goat2-live-context-label">{label}</span>
            <LiveIcon name="chevronDown" size={14} />
          </MenuTrigger>
          <MenuPopup align="start" className="goat2-live-menu">
            <MenuRadioGroup value={targetValue} onValueChange={(value) => pickTarget(String(value))}>
              <MenuRadioItem value="follow" disabled={!openThreadId} data-live-target="follow">
                {t("liveVoiceOrb.targetFollow")}
              </MenuRadioItem>
              {botId ? (
                <MenuRadioItem value="bot" data-live-target="bot">
                  {t("liveVoiceOrb.targetBot", { bot: botName || t("liveVoiceOrb.speakerAssistant") })}
                </MenuRadioItem>
              ) : null}
              {recent.length > 0 ? <MenuSeparator /> : null}
              {recent.map((entry) => (
                <MenuRadioItem key={entry.threadId} value={"thread:" + entry.threadId} data-live-target={entry.threadId}>
                  <span className="block truncate">{entry.title}</span>
                </MenuRadioItem>
              ))}
            </MenuRadioGroup>
          </MenuPopup>
        </Menu>
      ) : (
        <span className="goat2-live-context" data-live-voice-context="" data-static="">
          <span className="goat2-live-context-label">{label}</span>
        </span>
      )}
      <span className="goat2-live-header-spacer" />
      {active ? (
        <Menu>
          <MenuTrigger className="goat2-live-icon-btn" data-live-voice-menu="" aria-label={t("liveVoiceOrb.moreAria")}>
            <LiveIcon name="more" />
          </MenuTrigger>
          <MenuPopup align="end" className="goat2-live-menu">
            <MenuSub>
              <MenuSubTrigger>{t("liveVoiceOrb.menuVoice")}</MenuSubTrigger>
              <MenuSubPopup>
                <MenuRadioGroup
                  value={prefs.liveVoice}
                  onValueChange={(value) => {
                    const voice = String(value);
                    if (voice === prefs.liveVoice) return;
                    writeLiveVoicePreferences({ ...readLiveVoicePreferences(), liveVoice: voice });
                    // A voice belongs to a session: the call reconnects with the new voice and keeps the transcript.
                    void reconnectLiveVoiceSession();
                  }}
                >
                  {LIVE_VOICE_CHOICES.map((voice) => (
                    <MenuRadioItem key={voice} value={voice}>
                      {voice}
                    </MenuRadioItem>
                  ))}
                </MenuRadioGroup>
              </MenuSubPopup>
            </MenuSub>
            <MenuItem data-live-voice-speaker="" onClick={() => toggleLiveVoiceSpeakerMute()}>
              {snap.speakerMuted ? t("liveVoiceOrb.speakerOn") : t("liveVoiceOrb.speakerOff")}
            </MenuItem>
            {onOpenVoiceSettings ? (
              <MenuItem
                data-live-voice-settings=""
                onClick={() => {
                  setLiveVoicePresentation("docked");
                  onOpenVoiceSettings();
                }}
              >
                {t("liveVoiceOrb.menuSettings")}
              </MenuItem>
            ) : null}
            <MenuSeparator />
            <MenuGroup>
              <MenuGroupLabel className="px-2 py-1 text-xs font-normal text-muted-foreground" data-live-voice-connection="">
                {t(connectionKey(snap))}
              </MenuGroupLabel>
            </MenuGroup>
          </MenuPopup>
        </Menu>
      ) : null}
      {active ? (
        <LiveTip label={t("liveVoiceOrb.withShortcut", { label: t("liveVoiceOrb.collapse"), keys: LIVE_VOICE_SHORTCUTS.collapse })}>
          <button type="button" className="goat2-live-icon-btn" data-live-voice-dock="" aria-label={t("liveVoiceOrb.collapse")} onClick={() => setLiveVoicePresentation("docked")}>
            <LiveIcon name="collapse" />
          </button>
        </LiveTip>
      ) : null}
    </div>
  );
}
