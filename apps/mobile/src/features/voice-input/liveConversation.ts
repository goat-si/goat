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
import {
  currentLiveCall,
  endLiveCall,
  subscribeLiveCall,
  type LiveErrorCause,
  type LiveTarget,
} from "../../state/liveCall";
import {
  beginLiveEpoch,
  liveNow,
  liveTimelineState,
  subscribeLiveTimeline,
} from "../../state/liveTimeline";
import {
  hasAnyAvailableTransport,
  hasComposableTransport,
  pickRtcTransport,
  runRtc,
  type RtcBridge,
} from "./liveRtc";
import { speakMobileByokTts } from "../../connection/liveVoiceByokApi";
import { liveThread, recentContext, sendUtterance } from "./liveReply";
import {
  LiveFailure,
  listenOnce,
  refusalCause,
  type CallPhase,
  type LiveAudio,
  type LiveFeedback,
  type SpeechIO,
} from "./liveSpeech";
import {
  LIVE_V2_CAPABILITIES,
  liveV2Enabled,
  liveV2Usable,
  readLiveV2,
  runLiveV2,
  type LiveV2Session,
} from "./liveV2";
import { voiceRequestContextsAtom } from "./voiceEnvironment";
import { voiceGrantAtom } from "./voiceGrant";

export type LiveCallFeedback = LiveFeedback & {
  /** The call stopped for a reason the person can act on. Nothing is retried after this. */
  failed(cause: LiveErrorCause): void;
};
export interface LiveConversation {
  dispose(): void;
  /** Stops the reply that is being spoken; the call keeps listening. */
  stopSpeaking(): void;
  decide(requestId: string, approve: boolean): void;
  cancelJob(jobId: string): void;
}

const RECONNECT_MS = 8_000;

/**
 * The paired computer a disclosure was accepted for: the environment and its Pen node. A
 * re-paired or replaced computer has another node and shows the disclosure again.
 */
export function liveConsentKey(target: LiveTarget): string | null {
  const paired = registry.get(voiceRequestContextsAtom).get(target.environmentId)?.prepared.target;
  const grant = registry.get(voiceGrantAtom);
  // An unread voice grant is unknown: no key, so the disclosure is shown. A changed or revoked
  // grant changes the key, so an earlier acceptance does not carry over.
  if (grant === undefined || !paired || !isPenTarget(paired)) return null;
  return target.environmentId + "|" + paired.nodeId + "|" + (grant?.id ?? "-");
}
/** Subscribing to this re-reads the consent key and the computer name when pairing changes. */
export const livePairingAtom = voiceRequestContextsAtom;
export const liveGrantAtom = voiceGrantAtom;
/** The paired computer's own name, for the line under the call title. */
export function liveComputerName(target: LiveTarget): string | null {
  const paired = registry.get(voiceRequestContextsAtom).get(target.environmentId)?.prepared.target;
  return paired && isPenTarget(paired) && paired.label ? paired.label : null;
}

export function runLiveConversation(
  target: LiveTarget,
  feedback: LiveCallFeedback,
  mount: (peer: RtcBridge | null) => void,
): LiveConversation {
  const { environmentId, threadId } = target;
  const controller = new AbortController();
  const { signal } = controller;
  const connection = () =>
    registry.get(voiceRequestContextsAtom).get(environmentId)?.prepared.target;
  const paired = connection();
  const grant = registry.get(voiceGrantAtom);
  const locale = Intl.DateTimeFormat().resolvedOptions().locale;
  const owns = () => {
    const call = currentLiveCall();
    return call?.confirmed === true && call.target === target;
  };
  // The call: ownership, pairing, grant and scope. Mute is not part of it.
  const live = () =>
    Boolean(
      owns() &&
      !signal.aborted &&
      paired &&
      isPenTarget(paired) &&
      connection() === paired &&
      !threadId.startsWith("goat2-remote:") &&
      registry.get(voiceGrantAtom)?.id === grant?.id &&
      readEnvironmentScope(environmentId, AuthOrchestrationOperateScope),
    );
  // The microphone: only an unmuted call in the foreground may capture or send speech.
  const capturing = () =>
    live() && currentLiveCall()?.muted === false && AppState.currentState === "active";
  const lost = (): LiveErrorCause =>
    !paired || connection() !== paired ? "host_offline" : "not_allowed";
  let rtc: RtcBridge | null = null;
  let v2: LiveV2Session | null = null;
  let playback: string | undefined;
  let ttsAbort: AbortController | undefined;
  let audio: LiveAudio | undefined;
  let active = true;
  // One capture generation per listening attempt. Mute aborts it; the call goes on.
  let capture: AbortController | undefined;
  let wake: (() => void) | undefined;
  let muted = currentLiveCall()?.muted !== false;
  let speaker = currentLiveCall()?.speaker === true;
  let reconnect: ReturnType<typeof setTimeout> | undefined;
  let retried = false;
  const stop = () => {
    if (!active) return;
    active = false;
    clearTimeout(reconnect);
    controller.abort();
    capture?.abort();
    wake?.();
    for (const release of releases) release();
    if (playback)
      void audio?.stop(playback).catch(() => console.warn("Could not stop voice playback"));
  };
  const fail = (cause: LiveErrorCause) => {
    if (!active) return;
    stop();
    feedback.failed(cause);
  };
  // A call that is no longer this one ends quietly. A live call that lost access says why.
  const verify = () => {
    if (!active || live()) return;
    if (owns() && !signal.aborted) fail(lost());
    else stop();
  };
  const failure = (error: unknown) =>
    error instanceof LiveFailure ? error : new LiveFailure("start_failed");
  // A reconnect that does not come back is the same drop, not a new kind of failure.
  const report = (reason: LiveFailure) =>
    fail(
      reconnect !== undefined &&
        (reason.code === "start_failed" || reason.code === "host_offline")
        ? "disconnected"
        : reason.code,
    );
  const phase = (next: CallPhase) => {
    if (!active) return;
    if (reconnect !== undefined && next === "listening") {
      clearTimeout(reconnect);
      reconnect = undefined;
      retried = false;
      feedback.transcript({
        kind: "marker",
        marker: { kind: "marker", id: "reconnected-" + liveNow(), marker: "reconnected", atMs: liveNow() },
      });
    } else if (next === "listening") retried = false;
    feedback.phase(next);
  };
  // One reconnect on the same route after an established session dropped, and only while the
  // call is still allowed. Nothing the person said is sent again.
  const mayReconnect = (error: LiveFailure) => {
    if (!error.transient || retried || !live()) return false;
    retried = true;
    feedback.phase("reconnecting");
    reconnect = setTimeout(() => fail("disconnected"), RECONNECT_MS);
    return true;
  };
  // The person paused capture (mute, or the app left the foreground). The current attempt ends
  // now, and a pending reconnect is no longer a drop: its deadline is cancelled with it.
  const pause = () => {
    capture?.abort();
    clearTimeout(reconnect);
    reconnect = undefined;
    retried = false;
  };
  const releases = [
    registry.mount(liveThread(target)),
    registry.subscribe(voiceRequestContextsAtom, verify),
    registry.subscribe(environmentSession.sessionStateAtom(environmentId), verify),
    registry.subscribe(voiceGrantAtom, verify),
    subscribeLiveCall(() => {
      if (!owns()) return stop();
      const call = currentLiveCall();
      if (!call) return;
      if (call.muted !== muted) {
        muted = call.muted;
        // Synchronous: no frame or final of the old generation is accepted after this line.
        if (muted) pause();
        else wake?.();
        rtc?.send({ mute: muted || AppState.currentState !== "active" });
        if (muted) feedback.level(0);
      }
      if (call.speaker !== speaker) {
        speaker = call.speaker;
        if (rtc) rtc.send({ speaker });
        else if (!speaker) {
          ttsAbort?.abort();
          if (playback)
            void audio?.stop(playback).catch(() => console.warn("Could not stop voice playback"));
        }
      }
    }),
  ];
  // Leaving the foreground ends the current capture at once, before any mute flag arrives.
  // Coming back resumes an unmuted call; a muted one waits for the person.
  const foreground = AppState.addEventListener("change", (state) => {
    if (state === "active") wake?.();
    else if (!rtc) pause();
    // A realtime session keeps its peer, but its microphone is live only in the foreground.
    rtc?.send({ mute: muted || state !== "active" });
  });
  releases.push(() => foreground.remove());
  const controls = () => ({ speaker, muted: muted || AppState.currentState !== "active" });
  const mountPeer = (bridge: RtcBridge | null) => {
    rtc = bridge;
    mount(bridge);
  };
  async function start() {
    if (!paired || !isPenTarget(paired)) return fail("host_offline");
    if (!live()) return fail(lost());
    feedback.phase("connecting");
    const permission = await requestRecordingPermissionsAsync();
    if (!active) return;
    if (!permission.granted) return fail("mic_denied");
    if (!live()) return verify();
    const device = requireNativeModule<LiveAudio>("GoatLiveAudio");
    audio = device;
    const base = {
      phase,
      transcript: feedback.transcript,
      level: feedback.level,
      audio: device,
      target,
      locale,
      context: () => recentContext(target),
      post: (path: string, body: object) =>
        uploadPenBody({
          target: paired,
          path,
          bodyText: JSON.stringify(body),
          headers: { "Content-Type": "application/json" },
          timeoutMs: 15_000,
        }),
    };
    const session: SpeechIO = {
      ...base,
      signal,
      valid: live,
      open: (path) => openPenSpeech(paired, path, signal),
    };
    const ask = (path: string) =>
      penAwareFetch(
        "http://pen.invalid" + path,
        { signal },
        async () => {
          throw new Error("Paired connection required");
        },
        { target: paired, timeoutMs: 10_000 },
      );
    // Media sessions own the microphone for their whole life; mute is a message to them.
    const realtime = async (run: () => Promise<"unsupported" | "ended">) => {
      for (;;) {
        if (!live()) return verify();
        const owner = acquireAudioSession("recording", () => fail("mic_busy"));
        try {
          if (!(await activateAudioSession(owner))) return fail("mic_busy");
          return await run();
        } catch (error) {
          if (!active) return;
          if (!live()) return verify();
          const reason = failure(error);
          if (!mayReconnect(reason)) return report(reason);
        } finally {
          rtc = null;
          v2 = null;
          await releaseAudioSession(owner);
        }
      }
    };
    // A phone without WebRTC said so before any offer: only then is the next route tried.
    let noWebRtc = false;
    if (liveV2Enabled()) {
      // The host answers v2 on its own route. Only a 200 that reads as a usable descriptor
      // selects v2. Anything else (no such route on an older host, a refusal for this pairing,
      // an unreadable body) keeps the v1 routes, whose own request below is checked by the host
      // and reports its own refusal. Nothing was offered or started, so this is not a reroute.
      let offered = null;
      let reply;
      try {
        reply = await ask(LIVE_V2_CAPABILITIES);
      } catch {
        return active ? fail("host_offline") : undefined;
      }
      if (!active) return;
      if (reply.status === 200) {
        try {
          offered = readLiveV2(await reply.json());
        } catch {
          offered = null;
        }
        if (!active) return;
      }
      if (!live()) return verify();
      if (liveV2Usable(offered)) {
        // The host consumes every utterance of a v2 session. The thread turn below is skipped.
        let attempts = 0;
        const result = await realtime(() => {
          attempts++;
          return runLiveV2(session, {
            mount: mountPeer,
            controls,
            begin: beginLiveEpoch,
            timeline: liveTimelineState,
            watch: subscribeLiveTimeline,
            session: (next) => {
              v2 = next;
            },
          });
        });
        if (result === "ended" && active && !signal.aborted) endLiveCall(true);
        if (result !== "unsupported") return;
        // A session that was already established is never continued on another route.
        if (attempts > 1) return fail("disconnected");
        if (!active) return;
        noWebRtc = true;
      }
    }
    let capabilities;
    try {
      capabilities = await ask("/api/speech/live/capabilities");
    } catch {
      return active ? fail("host_offline") : undefined;
    }
    if (!active) return;
    if (!capabilities.ok && capabilities.status !== 404)
      return fail(refusalCause(capabilities.status));
    const snapshot: unknown = capabilities.ok ? await capabilities.json() : null;
    if (snapshot !== null) {
      const rtcTransport = noWebRtc ? null : pickRtcTransport(snapshot);
      if (rtcTransport !== null) {
        const result = await realtime(() => runRtc(session, mountPeer, controls, rtcTransport));
        if (result !== "unsupported") return;
        if (!hasComposableTransport(snapshot)) return fail("setup_needed");
      } else if (!hasAnyAvailableTransport(snapshot)) {
        return fail("setup_needed");
      }
    }
    let legacy = false;
    while (active) {
      if (!live()) return verify();
      if (!capturing()) {
        // Muted or in the background: the call, its transcript and its listeners stay.
        feedback.level(0);
        await new Promise<void>((resolve) => {
          wake = resolve;
        });
        wake = undefined;
        continue;
      }
      const generation = new AbortController();
      capture = generation;
      const io: SpeechIO = {
        ...base,
        signal: generation.signal,
        valid: () => capture === generation && capturing(),
        open: (path) => openPenSpeech(paired, path, generation.signal),
      };
      const token = acquireAudioSession("recording", () => fail("mic_busy"));
      const release = () => {
        void releaseAudioSession(token).catch(() => fail("mic_busy"));
      };
      generation.signal.addEventListener("abort", release, { once: true });
      let utterance;
      try {
        // A pause releases the token, and activating a released token answers false. That is
        // this side's own cancellation, not a busy microphone.
        if (!(await activateAudioSession(token)))
          throw new LiveFailure("mic_busy", false, generation.signal.aborted);
        utterance = await listenOnce(io, uuidv4(), legacy);
      } catch (error) {
        if (!active) return;
        if (!live()) return verify();
        const paused = generation.signal.aborted || !capturing();
        // An error without a cause of its own that arrives with a pause is that pause.
        const reason =
          error instanceof LiveFailure ? error : new LiveFailure("start_failed", false, paused);
        // What the computer said explicitly (a refusal, a revocation, a shutdown) is final even
        // when mute or leaving the foreground lands with it. A microphone the system takes away
        // at that same moment is part of the pause.
        if (!reason.cancelled && !reason.transient && !(paused && reason.code === "mic_busy"))
          return report(reason);
        // Mute or leaving the foreground cancelled this attempt. That is not a failure of the call.
        if (paused) continue;
        if (mayReconnect(reason)) continue;
        return report(reason);
      } finally {
        generation.signal.removeEventListener("abort", release);
        if (!token.released) await releaseAudioSession(token);
        if (capture === generation) capture = undefined;
      }
      legacy = utterance.legacy;
      if (!utterance.text) continue;
      // The final arrived, but mute or leaving the foreground may have landed while the
      // session was closing. Such an utterance is neither shown nor sent.
      if (!live() || generation.signal.aborted || !capturing()) {
        utterance.drop();
        if (!live()) return verify();
        continue;
      }
      utterance.show();
      phase("thinking");
      // The single consumer of this utterance on the composable route: one thread turn.
      let answer;
      try {
        answer = await sendUtterance(session, utterance.text, paired.nodeId);
      } catch (error) {
        if (!active) return;
        if (!live()) return verify();
        return fail(failure(error).code);
      }
      if (!active) return;
      if (!live()) return verify();
      if (answer && speaker) {
        phase("speaking");
        const id = uuidv4();
        playback = id;
        const replyAbort = new AbortController();
        ttsAbort = replyAbort;
        const onCallAbort = () => replyAbort.abort();
        signal.addEventListener("abort", onCallAbort, { once: true });
        try {
          const playedByok = await speakMobileByokTts(
            paired,
            answer.slice(0, 3500),
            replyAbort.signal,
          );
          if (!playedByok && active && speaker && !signal.aborted && !replyAbort.signal.aborted) {
            await device.speak(id, answer.slice(0, 3500), locale);
          }
        } catch {
          // The answer is on screen. A speech synthesis error does not end the call.
          console.warn("Could not speak the voice reply");
        } finally {
          signal.removeEventListener("abort", onCallAbort);
          if (ttsAbort === replyAbort) ttsAbort = undefined;
          playback = undefined;
        }
      }
    }
  }
  void start().catch((error: unknown) => {
    if (!active) return;
    if (!live()) verify();
    else fail(failure(error).code);
  });
  return {
    dispose: stop,
    stopSpeaking() {
      if (!active) return;
      if (rtc) rtc.interrupt();
      else if (playback || ttsAbort) {
        ttsAbort?.abort();
        if (playback)
          void audio?.stop(playback).catch(() => console.warn("Could not stop voice playback"));
        phase("interrupted");
      }
    },
    decide(requestId, approve) {
      v2?.decide(requestId, approve);
    },
    cancelJob(jobId) {
      v2?.cancelJob(jobId);
    },
  };
}
