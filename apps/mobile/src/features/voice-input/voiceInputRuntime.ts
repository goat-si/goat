// The recording half of app-wide voice input: expo-audio, the recorder, the transcribers and the
// audio session. VoiceInputProvider.tsx requires this module the first time someone starts dictating.
import type { RegistryContext } from "@effect/atom-react";
import {
  AuthOrchestrationOperateScope,
  VOICE_TRANSCRIPTION_MAX_AUDIO_BYTES,
} from "@goat2/contracts";
import {
  AudioModule,
  IOSOutputFormat,
  RecordingPresets,
  requestRecordingPermissionsAsync,
  type RecordingStatus,
} from "expo-audio";
import { File } from "expo-file-system";
import type { ContextType } from "react";
import { Platform } from "react-native";
import { AsyncResult } from "effect/reactivity";

import {
  microphoneOrder,
  preferredMicrophoneInput,
  rememberMicrophones,
} from "../../lib/microphonePriority";
import { getVoiceTranscriber } from "../../native/voiceTranscription";
import { environmentSession, sessionHasScope } from "../../state/session";
import { mobilePreferencesAtom, updateMobilePreferencesAtom } from "../../state/preferences";
import {
  VoiceTranscriptionError,
  throwIfVoiceTranscriptionAborted,
  type VoiceInputState,
} from "@goat2/client-runtime/voice-input";
import { createLazyVoiceRecorder } from "./lazyVoiceRecorder";
import { VoiceInputSession } from "./voiceInputSession";
import { createEnvironmentWavTranscriber } from "./environmentWavTranscriber";
import { voiceGrantAtom } from "./voiceGrant";
import { voiceRequestContextsAtom } from "./voiceEnvironment";
import {
  createMobileRemoteVoiceTranscriber,
  transcribeMobileLocalModel,
} from "./mobileSpeechRequest";
import {
  acquireAudioSession,
  activateAudioSession,
  releaseAudioSession,
} from "../../lib/audioSession";

export { activateKeepAwakeAsync, deactivateKeepAwake } from "expo-keep-awake";

export async function readBoundedVoiceAudioBytes(
  uri: string,
  signal: AbortSignal,
  openFile: (fileUri: string) => {
    readonly size: number | null;
    readonly bytes: () => Promise<Uint8Array>;
  } = (fileUri) => new File(fileUri),
): Promise<Uint8Array> {
  throwIfVoiceTranscriptionAborted(signal);
  const file = openFile(uri);
  if (file.size === null || file.size > VOICE_TRANSCRIPTION_MAX_AUDIO_BYTES) {
    throw new VoiceTranscriptionError(
      "transcription-failed",
      "The voice recording is too large or unavailable.",
    );
  }
  const bytes = await file.bytes();
  throwIfVoiceTranscriptionAborted(signal);
  return bytes;
}

export async function configureVoiceRecordingAudioSession(
  audioTokenRef: { current: ReturnType<typeof acquireAudioSession> | null },
  deps: {
    readonly acquire?: typeof acquireAudioSession;
    readonly activate?: typeof activateAudioSession;
    readonly release?: typeof releaseAudioSession;
  } = {},
): Promise<void> {
  const acquire = deps.acquire ?? acquireAudioSession;
  const activate = deps.activate ?? activateAudioSession;
  const release = deps.release ?? releaseAudioSession;
  const token = acquire("recording");
  audioTokenRef.current = token;
  try {
    await activate(token);
  } catch (error) {
    if (audioTokenRef.current === token) {
      audioTokenRef.current = null;
    }
    await release(token).catch(() => {});
    throw error;
  }
}
// The native constructor expects platform-flattened options, as built by useAudioRecorder.
const VOICE_RECORDING_OPTIONS = {
  extension: RecordingPresets.HIGH_QUALITY.extension,
  sampleRate: RecordingPresets.HIGH_QUALITY.sampleRate,
  numberOfChannels: RecordingPresets.HIGH_QUALITY.numberOfChannels,
  bitRate: RecordingPresets.HIGH_QUALITY.bitRate,
  isMeteringEnabled: true,
  ...(Platform.OS === "ios"
    ? {
        extension: ".wav",
        sampleRate: 24_000,
        numberOfChannels: 1,
        outputFormat: IOSOutputFormat.LINEARPCM,
        linearPCMBitDepth: 16,
        linearPCMIsBigEndian: false,
        linearPCMIsFloat: false,
      }
    : RecordingPresets.HIGH_QUALITY.android),
};

export type VoiceInputRuntime = ReturnType<typeof createVoiceInputRuntime>;

/** The session and recorder behind the app-wide voice input; built once, on the first start. */
export function createVoiceInputRuntime(input: {
  readonly registry: ContextType<typeof RegistryContext>;
  readonly onStateChange: (
    state: VoiceInputState,
    ownerKey: string | null,
    label: string | null,
  ) => void;
}) {
  const { registry } = input;
  const audioToken: { current: ReturnType<typeof acquireAudioSession> | null } = {
    current: null,
  };
  let session: VoiceInputSession | null = null;
  const recorder = createLazyVoiceRecorder({
    create: () => new AudioModule.AudioRecorder(VOICE_RECORDING_OPTIONS),
    onStatus: (status: RecordingStatus) => {
      session?.controller.handleRecorderStatus({
        isFinished: status.isFinished,
        hasError: status.hasError || status.mediaServicesDidReset === true,
        error: status.error,
        url: status.url,
      });
    },
    // Read when recording starts so preference changes do not re-render every composer.
    selectInput: (inputs) => {
      const preferences = registry.get(mobilePreferencesAtom);
      if (!AsyncResult.isSuccess(preferences)) return null;
      const known = microphoneOrder(preferences.value.microphones);
      const order = rememberMicrophones(known, inputs);
      if (order !== known) {
        registry.set(updateMobilePreferencesAtom, {
          transform: (current) => ({
            microphones: rememberMicrophones(microphoneOrder(current.microphones), inputs),
          }),
        });
      }
      return preferredMicrophoneInput(inputs, order);
    },
  });
  session = new VoiceInputSession({
    recorder,
    getTranscriber: () => {
      const grant = registry.get(voiceGrantAtom);
      if (grant === undefined) return null;
      if (grant !== null) {
        if (Platform.OS !== "ios") return null;
        const canSend = () => {
          const current = registry.get(voiceGrantAtom);
          const context = registry.get(voiceRequestContextsAtom).get(grant.environmentId);
          return (
            current?.id === grant.id &&
            current.environmentId === grant.environmentId &&
            context !== undefined &&
            context.prepared.target._tag !== "HubProxyConnectionTarget" &&
            sessionHasScope(
              registry.get(environmentSession.sessionStateAtom(grant.environmentId)),
              AuthOrchestrationOperateScope,
            )
          );
        };
        return createEnvironmentWavTranscriber({
          environmentId: grant.environmentId,
          locale: Intl.DateTimeFormat().resolvedOptions().locale,
          canSend,
          resolveContext: () =>
            registry.get(voiceRequestContextsAtom).get(grant.environmentId) ?? null,
          readAudio: (uri, signal) => readBoundedVoiceAudioBytes(uri, signal),
          upload: async (context, audio, signal, canSendAudio) =>
            (await transcribeMobileLocalModel(context, audio, signal, canSendAudio)).text,
        });
      }
      const target = session?.currentTarget;
      const environmentId = target?.environmentId;
      const remote =
        Platform.OS === "ios" && environmentId
          ? createMobileRemoteVoiceTranscriber({
              locale: Intl.DateTimeFormat().resolvedOptions().locale,
              providerInstanceId: target.providerInstanceId,
              cwd: target.cwd,
              threadId: target.threadId,
              resolveContext: () =>
                registry.get(voiceRequestContextsAtom).get(environmentId) ?? null,
              readAudioBytes: (uri, signal) => readBoundedVoiceAudioBytes(uri, signal),
            })
          : null;
      return getVoiceTranscriber(remote);
    },
    requestPermission: async () => {
      const permission = await requestRecordingPermissionsAsync();
      return { granted: permission.granted, canAskAgain: permission.canAskAgain };
    },
    configureRecording: () => configureVoiceRecordingAudioSession(audioToken),
    releaseRecording: async () => {
      if (audioToken.current) await releaseAudioSession(audioToken.current);
      audioToken.current = null;
    },
    deleteRecording: (uri) => new File(uri).delete(),
    onStateChange: (nextState) =>
      input.onStateChange(nextState, session?.ownerKey ?? null, session?.label ?? null),
  });
  return { session, recorder };
}
