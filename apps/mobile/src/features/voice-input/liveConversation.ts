import { AuthOrchestrationOperateScope } from "@goat2/contracts";
import { requireNativeModule } from "expo";
import { requestRecordingPermissionsAsync } from "expo-audio";
import { AppState } from "react-native";
import {
  isPenTarget,
  openPenSpeech,
  penAwareFetch,
  uploadPenBody,
} from "../../connection/penHttpTunnel";
import {
  acquireAudioSession,
  activateAudioSession,
  releaseAudioSession,
} from "../../lib/audioSession";
import { uuidv4 } from "../../lib/uuid";
import { appAtomRegistry as registry } from "../../state/atom-registry";
import { environmentSession, readEnvironmentScope } from "../../state/session";
import { currentLiveCall, subscribeLiveCall, type LiveTarget } from "../../state/liveCall";
import { advertisesRtc, runRtc, type RtcBridge } from "./liveRtc";
import { liveThread, recentContext, sendUtterance } from "./liveReply";
import {
  checkCall,
  listenOnce,
  type LiveAudio,
  type LiveFeedback,
  type SpeechIO,
} from "./liveSpeech";
import { voiceRequestContextsAtom } from "./voiceEnvironment";
import { voiceGrantAtom } from "./voiceGrant";

export function runLiveConversation(
  target: LiveTarget,
  feedback: LiveFeedback,
  mount: (peer: RtcBridge | null) => void,
) {
  const { environmentId, threadId } = target;
  const controller = new AbortController();
  const { signal } = controller;
  const connection = () =>
    registry.get(voiceRequestContextsAtom).get(environmentId)?.prepared.target;
  const paired = connection();
  const grant = registry.get(voiceGrantAtom);
  const locale = Intl.DateTimeFormat().resolvedOptions().locale;
  const ownsCall = () => {
    const call = currentLiveCall();
    return call?.confirmed && call.target === target && !call.muted;
  };
  const valid = () =>
    Boolean(
      ownsCall() &&
      !signal.aborted &&
      AppState.currentState === "active" &&
      paired &&
      isPenTarget(paired) &&
      connection() === paired &&
      !threadId.startsWith("goat2-remote:") &&
      registry.get(voiceGrantAtom)?.id === grant?.id &&
      readEnvironmentScope(environmentId, AuthOrchestrationOperateScope),
    );
  let rtc: RtcBridge | null = null;
  let playback: string | undefined;
  let audio: LiveAudio | undefined;
  let active = true;
  const stop = () => {
    if (!active) return;
    active = false;
    controller.abort();
    for (const release of releases) release();
    if (playback)
      void audio?.stop(playback).catch(() => console.warn("Could not stop voice playback"));
  };
  const fail = () => {
    if (!active) return;
    stop();
    feedback.phase("error");
  };
  const verify = () => {
    if (!valid()) fail();
  };
  const releases = [
    registry.mount(liveThread(target)),
    registry.subscribe(voiceRequestContextsAtom, verify),
    registry.subscribe(environmentSession.sessionStateAtom(environmentId), verify),
    registry.subscribe(voiceGrantAtom, verify),
    subscribeLiveCall(() => {
      if (!ownsCall()) stop();
      else if (rtc) rtc.send(JSON.stringify({ speaker: currentLiveCall()?.speaker }));
      else if (playback && !currentLiveCall()?.speaker) void audio?.stop(playback).catch(fail);
    }),
  ];
  async function start() {
    if (!paired || !isPenTarget(paired) || !valid()) return fail();
    feedback.phase("connecting");
    if (!(await requestRecordingPermissionsAsync()).granted || !valid()) return fail();
    audio = requireNativeModule<LiveAudio>("GoatLiveAudio");
    const io: SpeechIO = {
      ...feedback,
      audio,
      signal,
      target,
      locale,
      valid,
      context: () => recentContext(target),
      post: (path, body) =>
        uploadPenBody({
          target: paired,
          path,
          bodyText: JSON.stringify(body),
          headers: { "Content-Type": "application/json" },
          timeoutMs: 15_000,
        }),
      open: (path) => openPenSpeech(paired, path, signal),
    };
    const capabilities = await penAwareFetch(
      "http://pen.invalid/api/speech/live/capabilities",
      { signal },
      async () => {
        throw new Error("Paired connection required");
      },
      { target: paired, timeoutMs: 10_000 },
    );
    if (!capabilities.ok && capabilities.status !== 404) return fail();
    if (capabilities.ok && advertisesRtc(await capabilities.json())) {
      checkCall(io);
      const owner = acquireAudioSession("recording", fail);
      try {
        if (!(await activateAudioSession(owner))) return fail();
        const result = await runRtc(
          io,
          (bridge) => {
            rtc = bridge;
            mount(bridge);
          },
          () => currentLiveCall()?.speaker === true,
        );
        if (result !== "unsupported") return;
      } finally {
        await releaseAudioSession(owner);
      }
    }
    let legacy = false;
    while (active) {
      checkCall(io);
      feedback.phase("connecting");
      const token = acquireAudioSession("recording", fail);
      const release = () => {
        void releaseAudioSession(token).catch(fail);
      };
      signal.addEventListener("abort", release, { once: true });
      let utterance;
      try {
        if (!(await activateAudioSession(token))) throw new Error("Microphone unavailable");
        utterance = await listenOnce(io, uuidv4(), legacy);
      } finally {
        signal.removeEventListener("abort", release);
        if (!token.released) await releaseAudioSession(token);
      }
      checkCall(io);
      legacy = utterance.legacy;
      if (!utterance.text) continue;
      feedback.caption(utterance.text.slice(-500));
      feedback.phase("thinking");
      const answer = await sendUtterance(io, utterance.text, paired.nodeId);
      checkCall(io);
      if (currentLiveCall()?.speaker) {
        feedback.phase("speaking");
        playback = uuidv4();
        await audio.speak(playback, answer.slice(0, 3500), locale);
        playback = undefined;
      }
    }
  }
  void start().catch(fail);
  return stop;
}
