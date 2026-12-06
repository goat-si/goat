import { VOICE_TRANSCRIPTION_MAX_AUDIO_BYTES } from "@goat/contracts";
import { describe, expect, it, vi } from "vite-plus/test";

vi.mock("@effect/atom-react", () => ({
  RegistryContext: {},
  useAtomMount: () => {},
  useAtomValue: () => null,
}));
vi.mock("expo-audio", () => ({
  AudioModule: { AudioRecorder: vi.fn() },
  IOSOutputFormat: { LINEARPCM: 0 },
  RecordingPresets: {
    HIGH_QUALITY: {
      extension: ".m4a",
      sampleRate: 44100,
      numberOfChannels: 1,
      bitRate: 128000,
      android: {},
    },
  },
  requestRecordingPermissionsAsync: vi.fn(),
}));
vi.mock("expo-file-system", () => ({
  File: vi.fn(),
}));
vi.mock("expo-keep-awake", () => ({
  activateKeepAwakeAsync: vi.fn(),
  deactivateKeepAwake: vi.fn(),
}));
vi.mock("react-native", () => ({
  AppState: { addEventListener: vi.fn(() => ({ remove: () => {} })) },
  Platform: { OS: "ios" },
}));
vi.mock("react-native-reanimated", () => ({
  useSharedValue: (v: unknown) => ({ value: v, set: () => {} }),
}));
vi.mock("../../lib/microphonePriority", () => ({
  microphoneOrder: () => [],
  preferredMicrophoneInput: () => null,
  rememberMicrophones: () => [],
}));
vi.mock("../../native/voiceTranscription", () => ({
  getLocalVoiceTranscriber: () => null,
  getVoiceTranscriber: () => null,
}));
vi.mock("../../state/session", () => ({
  environmentSession: { sessionStateAtom: () => ({}) },
  sessionHasScope: () => false,
  useEnvironmentScope: () => false,
  usePreparedConnection: () => ({ _tag: "None" }),
}));
vi.mock("../../state/preferences", () => ({
  mobilePreferencesAtom: {},
  updateMobilePreferencesAtom: {},
}));
vi.mock("../showcase/nativeShowcaseScene", () => ({
  getNativeShowcaseScene: () => null,
}));
vi.mock("./voiceGrant", () => ({ voiceGrantAtom: {} }));
vi.mock("./voiceEnvironment", () => ({ voiceRequestContextsAtom: {} }));
vi.mock("./mobileSpeechRequest", () => ({
  createMobileRemoteVoiceTranscriber: vi.fn(),
  transcribeMobileLocalModel: vi.fn(),
}));

import { VoiceTranscriptionError } from "@goat/client-runtime/voice-input";
import {
  configureVoiceRecordingAudioSession,
  readBoundedVoiceAudioBytes,
} from "./VoiceInputProvider";

describe("VoiceInputProvider P2-4 guards", () => {
  it("rejects oversized or unavailable audio files before reading bytes into memory", async () => {
    const controller = new AbortController();
    const bytesSpy = vi.fn(async () => new Uint8Array([1, 2, 3]));

    await expect(
      readBoundedVoiceAudioBytes("file:///too-big.wav", controller.signal, () => ({
        size: VOICE_TRANSCRIPTION_MAX_AUDIO_BYTES + 1,
        bytes: bytesSpy,
      })),
    ).rejects.toBeInstanceOf(VoiceTranscriptionError);
    expect(bytesSpy).not.toHaveBeenCalled();

    await expect(
      readBoundedVoiceAudioBytes("file:///missing.wav", controller.signal, () => ({
        size: null,
        bytes: bytesSpy,
      })),
    ).rejects.toBeInstanceOf(VoiceTranscriptionError);
    expect(bytesSpy).not.toHaveBeenCalled();

    const expected = new Uint8Array([10, 20, 30]);
    const okBytes = vi.fn(async () => expected);
    await expect(
      readBoundedVoiceAudioBytes("file:///ok.wav", controller.signal, () => ({
        size: expected.byteLength,
        bytes: okBytes,
      })),
    ).resolves.toBe(expected);
    expect(okBytes).toHaveBeenCalledOnce();
  });

  it("clears audioTokenRef.current and releases the token when activateAudioSession fails", async () => {
    const fakeToken = { id: 42, purpose: "recording" } as never;
    const ref: { current: typeof fakeToken | null } = { current: null };
    const acquire = vi.fn(() => fakeToken);
    const activate = vi.fn(async () => {
      throw new Error("AVAudioSession activation failed");
    });
    const release = vi.fn(async () => {});

    await expect(
      configureVoiceRecordingAudioSession(ref as never, {
        acquire: acquire as never,
        activate: activate as never,
        release: release as never,
      }),
    ).rejects.toThrow("AVAudioSession activation failed");

    expect(ref.current).toBeNull();
    expect(release).toHaveBeenCalledWith(fakeToken);
  });
});
