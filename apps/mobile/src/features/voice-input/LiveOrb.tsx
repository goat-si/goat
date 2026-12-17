import { useAtomSet, useAtomValue } from "@effect/atom-react";
import { AsyncResult } from "effect/reactivity";
import { useEffect, useRef, useState } from "react";
import { AppState, BackHandler, Keyboard, Linking } from "react-native";
import { GestureHandlerRootView } from "react-native-gesture-handler";
import { useReducedMotion, useSharedValue } from "react-native-reanimated";
import { useSafeGT } from "../../i18n/safeGT";
import {
  changeLiveCall,
  dismissEndedLiveCall,
  endLiveCall,
  openLiveCall,
  type EndedLiveCall,
  type LiveCall,
  type LiveTarget,
} from "../../state/liveCall";
import {
  dispatchLive,
  endLiveTimeline,
  liveNeedsYou,
  liveNow,
  liveRunningCount,
  resetLiveTimeline,
  useLiveTimeline,
} from "../../state/liveTimeline";
import { mobilePreferencesAtom, updateMobilePreferencesAtom } from "../../state/preferences";
import { useResumeSafeAnimationActive } from "../../state/use-resume-safe-animation";
import { LiveCallPill } from "./LiveCallPill";
import { LiveCallSheet, type LiveSheetMode } from "./LiveCallSheet";
import { liveVisualState, useLiveStatus } from "./LivePresenceOrb";
import { LiveRtcMedia } from "./LiveRtcMedia";
import {
  liveComputerName,
  liveConsentKey,
  liveGrantAtom,
  livePairingAtom,
  runLiveConversation,
  type LiveConversation,
} from "./liveConversation";
import { openLiveThread } from "./liveNavigation";
import type { RtcBridge } from "./liveRtc";

const CONSENT_LIMIT = 32;
const minimize = () => changeLiveCall({ expanded: false });
const expand = () => changeLiveCall({ expanded: true });

/**
 * The deferred entry of Live. It owns the conversation for a confirmed call and draws the sheet
 * or the pill. Mute, collapse and navigation never restart the conversation.
 */
export function LiveOrb(props: {
  readonly call: LiveCall | null;
  readonly ended: EndedLiveCall | null;
}) {
  if (props.call) return <ActiveLiveCall call={props.call} />;
  return props.ended ? <EndedLiveCallSheet ended={props.ended} /> : null;
}

function EndedLiveCallSheet({ ended }: { readonly ended: EndedLiveCall }) {
  const { items } = useLiveTimeline();
  const level = useSharedValue(0);
  const status = useLiveStatus("listening", false);
  const close = () => {
    dismissEndedLiveCall();
    resetLiveTimeline();
  };
  const noop = () => {};
  return (
    // box-none: on a tablet the ended transcript is a panel, and the rest of the window stays touchable.
    <GestureHandlerRootView pointerEvents="box-none" style={{ position: "absolute", inset: 0 }}>
      <LiveCallSheet
        mode="ended"
        target={ended.target}
        computer={liveComputerName(ended.target)}
        items={items}
        state="listening"
        status={status}
        needsYou={false}
        startedAtMs={ended.startedAtMs}
        endedAtMs={ended.endedAtMs}
        muted
        speaker={false}
        level={level}
        animate={false}
        onCollapse={close}
        onStart={() => openLiveCall(ended.target)}
        onOpenSettings={noop}
        onMute={noop}
        onSpeaker={noop}
        onStop={noop}
        onType={noop}
        onEnd={close}
        onClose={close}
        onOpenThread={(target) => {
          close();
          openLiveThread(target);
        }}
      />
    </GestureHandlerRootView>
  );
}

function ActiveLiveCall({ call }: { readonly call: LiveCall }) {
  const gt = useSafeGT();
  const reduced = useReducedMotion();
  const active = useResumeSafeAnimationActive();
  const { expanded, muted, confirmed, target, speaker, staged, opening } = call;
  const [rtc, setRtc] = useState<RtcBridge | null>(null);
  const conversation = useRef<LiveConversation | null>(null);
  const followed = useRef<LiveTarget | null>(null);
  const level = useSharedValue(0);
  const { items } = useLiveTimeline();
  const preferences = useAtomValue(mobilePreferencesAtom);
  const updatePreferences = useAtomSet(updateMobilePreferencesAtom);
  // The pairing can arrive after the sheet: keep the header line and the consent key current.
  useAtomValue(livePairingAtom);
  useAtomValue(liveGrantAtom);
  const consentKey = liveConsentKey(target);
  const loaded = !AsyncResult.isInitial(preferences);
  const consented =
    consentKey !== null &&
    AsyncResult.isSuccess(preferences) &&
    (preferences.value.liveVoiceConsent ?? []).includes(consentKey);

  // A new call starts with an empty transcript; ending it closes the timeline for good.
  useEffect(() => {
    if (staged) return;
    resetLiveTimeline();
    return endLiveTimeline;
  }, [staged]);
  // A computer that already showed the disclosure opens straight into connecting, once.
  useEffect(() => {
    if (!opening || !loaded) return;
    changeLiveCall(
      consented
        ? { opening: false, confirmed: true, phase: "connecting", startedAtMs: Date.now() }
        : { opening: false },
    );
  }, [consented, loaded, opening]);
  // Native resources belong to a confirmed destination. Mute is not a dependency: it is a flag
  // the running conversation reads, so muting keeps the session, the WebView and the words.
  useEffect(() => {
    if (!confirmed || staged) return;
    if (followed.current && followed.current !== target)
      dispatchLive({
        kind: "marker",
        marker: {
          kind: "marker",
          id: "target-" + liveNow(),
          marker: "target_changed",
          atMs: liveNow(),
          label: target.title.slice(0, 80),
        },
      });
    followed.current = target;
    const running = runLiveConversation(
      target,
      {
        phase: (next) => changeLiveCall({ phase: next }),
        transcript: dispatchLive,
        level: (rms) => level.set(Math.min(1, Math.sqrt(rms * 6))),
        failed: (cause) =>
          changeLiveCall({ phase: "error", errorCause: cause, confirmed: false, expanded: true }),
      },
      setRtc,
    );
    conversation.current = running;
    return () => {
      conversation.current = null;
      running.dispose();
    };
  }, [confirmed, staged, target, level]);
  // Backgrounding gives up capture until the person unmutes by hand; the call itself stays.
  useEffect(() => {
    const background = AppState.addEventListener("change", (state) => {
      if (state === "background") changeLiveCall({ muted: true });
    });
    const back = BackHandler.addEventListener("hardwareBackPress", () => {
      if (!expanded) return false;
      minimize();
      return true;
    });
    if (expanded) Keyboard.dismiss();
    return () => {
      background.remove();
      back.remove();
    };
  }, [expanded]);

  const needsYou = liveNeedsYou(items);
  const state = liveVisualState(call, liveRunningCount(items));
  const status = useLiveStatus(state, needsYou);
  const animate = active && !reduced;
  const mode: LiveSheetMode = state === "error" ? "error" : state === "consent" ? "consent" : "call";
  const start = () => {
    // Only the disclosure, or a computer that already showed it under this pairing and voice
    // grant, may start a call. A retry after either changed goes back to the disclosure.
    if (mode !== "consent" && !consented)
      return changeLiveCall({
        confirmed: false,
        opening: false,
        phase: undefined,
        errorCause: undefined,
      });
    if (!consented && consentKey !== null && mode === "consent")
      updatePreferences({
        transform: (current) => ({
          liveVoiceConsent: [
            ...new Set([...(current.liveVoiceConsent ?? []), consentKey]),
          ].slice(-CONSENT_LIMIT),
        }),
      });
    changeLiveCall({
      confirmed: true,
      muted: false,
      opening: false,
      phase: "connecting",
      errorCause: undefined,
      startedAtMs: call.startedAtMs ?? Date.now(),
    });
  };
  const decide = (requestId: string, approve: boolean) => {
    if (!staged) return conversation.current?.decide(requestId, approve);
    // The fixture has no host: its card settles locally so the capture can show the outcome.
    const card = items.find((item) => item.kind === "activity" && item.requestId === requestId);
    if (card?.kind === "activity")
      dispatchLive({
        kind: "activity",
        activity: {
          ...card,
          state: approve ? "done" : "declined",
          revision: card.revision + 1,
          endedAtMs: liveNow(),
        },
      });
  };
  const toggleMute = () => changeLiveCall({ muted: !muted });
  return (
    <GestureHandlerRootView pointerEvents="box-none" style={{ position: "absolute", inset: 0 }}>
      {rtc && confirmed ? <LiveRtcMedia peer={rtc} /> : null}
      {expanded ? (
        <LiveCallSheet
          mode={mode}
          target={target}
          computer={liveComputerName(target)}
          items={items}
          state={state}
          status={status}
          needsYou={needsYou}
          errorCause={call.errorCause}
          startedAtMs={call.startedAtMs}
          muted={muted}
          speaker={speaker}
          level={level}
          animate={animate}
          onCollapse={minimize}
          onStart={start}
          onOpenSettings={() => void Linking.openSettings()}
          onMute={toggleMute}
          onSpeaker={() => changeLiveCall({ speaker: !speaker })}
          onStop={() => conversation.current?.stopSpeaking()}
          // Typed input goes through the existing composer. A bot call is already on its chat.
          onType={() => (target.botId ? minimize() : openLiveThread(target))}
          onEnd={() => endLiveCall(true)}
          onClose={() => endLiveCall()}
          onOpenThread={openLiveThread}
          onDecide={decide}
        />
      ) : (
        <LiveCallPill
          title={target.title}
          state={state}
          label={state === "muted" ? gt("Muted. Tap to talk again.") : status.label}
          needsYou={needsYou}
          muted={muted}
          canMute={mode === "call"}
          level={level}
          animate={animate}
          onExpand={expand}
          onMute={toggleMute}
          onEnd={() => endLiveCall()}
        />
      )}
    </GestureHandlerRootView>
  );
}
