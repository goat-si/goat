import { RegistryContext, useAtomMount, useAtomValue } from "@effect/atom-react";
import { AuthOrchestrationOperateScope, type EnvironmentId } from "@goat2/contracts";
import {
  createContext,
  use,
  useCallback,
  useEffect,
  useId,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { AppState, Platform } from "react-native";
import * as Option from "effect/Option";
import { useSharedValue } from "react-native-reanimated";

import { currentLiveCall, setDictating } from "../../state/liveCall";
import { getLocalVoiceTranscriber } from "../../native/voiceTranscription";
import { mobilePreferencesAtom, updateMobilePreferencesAtom } from "../../state/preferences";
import {
  VOICE_RECORDING_LIMIT_SECONDS,
  voiceInputBlocksSubmission,
  type VoiceInputState,
} from "@goat2/client-runtime/voice-input";
import { normalizeVoiceInputDecibels, VOICE_WAVEFORM_SAMPLE_COUNT } from "./voiceInputMetering";
import type { VoiceInputTarget } from "./voiceInputSession";
import type { VoiceInputRuntime } from "./voiceInputRuntime";
import { voiceGrantAtom } from "./voiceGrant";
import { voiceRequestContextsAtom } from "./voiceEnvironment";
import { useEnvironmentScope, usePreparedConnection } from "../../state/session";

const INITIAL_STATE: VoiceInputState = { phase: "idle", error: null, errorAction: null };
const VOICE_METERING_INTERVAL_MS = 80;

type VoiceInputRuntimeModule = typeof import("./voiceInputRuntime");

// expo-audio, the recorder and the transcribers load the first time someone starts dictating.
let voiceInputRuntimeModule: VoiceInputRuntimeModule | undefined;
function loadVoiceInputRuntime(): VoiceInputRuntimeModule {
  voiceInputRuntimeModule ??= require("./voiceInputRuntime") as VoiceInputRuntimeModule;
  return voiceInputRuntimeModule;
}

// Showcase builds set EXPO_PUBLIC_SHOWCASE; other builds never load the showcase controls here.
function nativeShowcaseSceneActive(): boolean {
  if (process.env.EXPO_PUBLIC_SHOWCASE !== "1") return false;
  const showcase =
    require("../showcase/nativeShowcaseScene") as typeof import("../showcase/nativeShowcaseScene");
  return showcase.getNativeShowcaseScene() !== null;
}

export type DeferredVoiceInputSession = ReturnType<typeof createDeferredVoiceInputSession>;

/**
 * The session composers hold. The real one (with its recorder) is built on the first start; before
 * that nothing records, so cancel and retry have nothing to act on.
 */
export function createDeferredVoiceInputSession(create: () => VoiceInputRuntime) {
  let runtime: VoiceInputRuntime | null = null;
  return {
    /** The loaded session and recorder, or null before the first start. */
    get runtime(): VoiceInputRuntime | null {
      return runtime;
    },
    get ownerKey(): string | null {
      return runtime?.session.ownerKey ?? null;
    },
    get label(): string | null {
      return runtime?.session.label ?? null;
    },
    start(target: VoiceInputTarget): Promise<void> {
      if (currentLiveCall()) return Promise.resolve();
      runtime ??= create();
      return runtime.session.start(target);
    },
    cancel(ownerKey: string | null): void {
      runtime?.session.cancel(ownerKey);
    },
    retry(): Promise<void> {
      if (currentLiveCall()) return Promise.resolve();
      return runtime?.session.retry() ?? Promise.resolve();
    },
  };
}

const VoiceInputContext = createContext<ReturnType<typeof useVoiceInputRuntime> | null>(null);

export function VoiceInputProvider({ children }: { readonly children: ReactNode }) {
  const runtime = useVoiceInputRuntime();
  return <VoiceInputContext value={runtime}>{children}</VoiceInputContext>;
}

export function useGlobalVoiceInput() {
  const context = use(VoiceInputContext);
  if (!context) throw new Error("Voice input provider is missing.");
  return context;
}

function useVoiceInputRuntime() {
  const registry = use(RegistryContext);
  const remoteContexts = useAtomValue(voiceRequestContextsAtom);
  const voiceGrant = useAtomValue(voiceGrantAtom);
  const grantedScope = useEnvironmentScope(
    voiceGrant?.environmentId ?? null,
    AuthOrchestrationOperateScope,
  );
  const grantedConnection = usePreparedConnection(voiceGrant?.environmentId ?? null);
  useAtomMount(mobilePreferencesAtom);
  useAtomMount(updateMobilePreferencesAtom);
  const [{ state, ownerKey, label }, setState] = useState({
    state: INITIAL_STATE,
    ownerKey: null as string | null,
    label: null as string | null,
  });
  const [focusedOwners, setFocusedOwners] = useState<ReadonlySet<string>>(new Set());
  const setOwnerFocused = useCallback((key: string, focused: boolean) => {
    setFocusedOwners((current) => {
      const next = new Set(current);
      if (focused) next.add(key);
      else next.delete(key);
      return next;
    });
  }, []);
  const [elapsedSeconds, setElapsedSeconds] = useState(0);
  const keepAwakeId = useId();
  const keepAwakeSessionRef = useRef(0);
  const elapsedSecondsRef = useRef(0);
  const [initialLevels] = useState(() => Array<number>(VOICE_WAVEFORM_SAMPLE_COUNT).fill(0));
  const audioLevelsRef = useRef(initialLevels);
  const audioLevels = useSharedValue(initialLevels);

  const [session] = useState(() =>
    createDeferredVoiceInputSession(() =>
      loadVoiceInputRuntime().createVoiceInputRuntime({
        registry,
        onStateChange: (nextState, nextOwnerKey, nextLabel) => {
          setDictating(voiceInputBlocksSubmission(nextState));
          setState({ state: nextState, ownerKey: nextOwnerKey, label: nextLabel });
        },
      }),
    ),
  );

  useEffect(() => {
    const subscription = AppState.addEventListener("change", (nextState) => {
      // iOS permission dialogs report inactive; cancel preparation only on background. Recorder status handles capture interruptions.
      if (nextState === "background") session.runtime?.session.controller.appMovedToBackground();
    });
    return () => subscription.remove();
  }, [session]);

  useEffect(
    () => () => {
      const runtime = session.runtime;
      if (runtime === null) return;
      setDictating(false);
      runtime.session.controller.dispose();
      runtime.recorder.release();
    },
    [session],
  );

  useEffect(() => {
    if (state.phase !== "recording") return;

    // Recording means the first start already loaded the runtime.
    const { activateKeepAwakeAsync, deactivateKeepAwake } = loadVoiceInputRuntime();
    const tag = `voice-input:${keepAwakeId}:${++keepAwakeSessionRef.current}`;
    const activation = activateKeepAwakeAsync(tag);
    void activation.catch(() => {});
    return () => {
      // Release after activation settles, even if the recording ends immediately.
      void activation.then(() => deactivateKeepAwake(tag)).catch(() => {});
    };
  }, [keepAwakeId, state.phase]);

  useEffect(() => {
    if (state.phase !== "preparing" && state.phase !== "recording") return;

    if (audioLevelsRef.current.some((level) => level !== 0)) {
      audioLevelsRef.current = Array<number>(VOICE_WAVEFORM_SAMPLE_COUNT).fill(0);
      audioLevels.set(audioLevelsRef.current);
    }
    if (elapsedSecondsRef.current !== 0) {
      elapsedSecondsRef.current = 0;
      setElapsedSeconds(0);
    }
    if (state.phase !== "recording") return;

    const sampleRecording = () => {
      const runtime = session.runtime;
      if (runtime?.session.controller.currentState.phase !== "recording") return;
      const status = runtime.recorder.getStatus();
      if (!status?.isRecording) return;

      const level = normalizeVoiceInputDecibels(status.metering);
      const history = audioLevelsRef.current;
      if (level !== 0 || history.some((sample) => sample !== 0)) {
        const nextLevels = [...history.slice(1), level];
        audioLevelsRef.current = nextLevels;
        audioLevels.set(nextLevels);
      }

      const nextElapsedSeconds = Math.min(
        VOICE_RECORDING_LIMIT_SECONDS,
        Math.max(0, Math.floor(status.durationMillis / 1_000)),
      );
      if (nextElapsedSeconds !== elapsedSecondsRef.current) {
        elapsedSecondsRef.current = nextElapsedSeconds;
        setElapsedSeconds(nextElapsedSeconds);
      }
    };

    sampleRecording();
    const intervalId = setInterval(sampleRecording, VOICE_METERING_INTERVAL_MS);
    return () => clearInterval(intervalId);
  }, [audioLevels, session, state.phase]);

  const stop = useCallback(
    () => session.runtime?.session.controller.stop() ?? Promise.resolve(),
    [session],
  );
  const cancel = useCallback(() => session.runtime?.session.controller.cancel(), [session]);
  const localAvailable = getLocalVoiceTranscriber() !== null || nativeShowcaseSceneActive();
  const selectedAvailable =
    voiceGrant !== null &&
    voiceGrant !== undefined &&
    Platform.OS === "ios" &&
    grantedScope &&
    Option.isSome(grantedConnection) &&
    grantedConnection.value.target._tag !== "HubProxyConnectionTarget" &&
    remoteContexts.has(voiceGrant.environmentId);
  const grantIdentity = voiceGrant === undefined ? "loading" : (voiceGrant?.id ?? "device");
  const previousGrant = useRef({ identity: grantIdentity, available: selectedAvailable });
  // oxlint-disable-next-line goat/react-effect-budget -- Stop microphone and network work when consent or its connection changes.
  useEffect(() => {
    const previous = previousGrant.current;
    previousGrant.current = { identity: grantIdentity, available: selectedAvailable };
    if (previous.identity !== grantIdentity || (previous.available && !selectedAvailable))
      session.runtime?.session.controller.cancel();
  }, [session, grantIdentity, selectedAvailable]);
  const isAvailableForEnvironment = (environmentId: EnvironmentId | null) =>
    voiceGrant === undefined
      ? false
      : voiceGrant !== null
        ? selectedAvailable
        : localAvailable ||
          (Platform.OS === "ios" && environmentId !== null && remoteContexts.has(environmentId));

  return {
    isAvailable:
      voiceGrant === undefined
        ? false
        : voiceGrant !== null
          ? selectedAvailable
          : localAvailable || (Platform.OS === "ios" && remoteContexts.size > 0),
    isAvailableForEnvironment,
    state,
    audioLevels,
    elapsedSeconds,
    isBusy: voiceInputBlocksSubmission(state),
    ownerKey,
    label,
    focusedOwners,
    setOwnerFocused,
    session,
    stop,
    cancel,
  };
}
