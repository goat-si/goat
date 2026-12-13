import type { VoiceInputState } from "@goat2/client-runtime/voice-input";
import { fallbackTranslate, type SafeGTFn } from "../../i18n/safeGT";

/** Names the device that receives the audio: on-device speech or the connected environment. */
export function voiceTranscriptionDestination(
  state: VoiceInputState,
  gt: SafeGTFn = fallbackTranslate,
): string | null {
  if (!state.location) return null;
  return state.location.kind === "this-device"
    ? gt("on this device")
    : gt("on {label}", { label: state.location.label });
}

function transcribedOn(state: VoiceInputState, gt: SafeGTFn): string {
  const destination = voiceTranscriptionDestination(state, gt);
  return destination ? ` · ${destination}` : "";
}

export type VoiceComposerPresentation = {
  readonly leadingAction: "cancel" | null;
  readonly trailingAction: "mic" | "confirm";
  readonly showsSend: boolean;
  readonly statusKind: "active" | "error" | null;
  readonly statusLabel: string | null;
  readonly confirmationEnabled: boolean;
  /** Where the recording is transcribed, while recording or transcribing. */
  readonly destination: string | null;
};

export function resolveVoiceComposerPresentation(
  state: VoiceInputState,
  elapsedSeconds: number,
  gt: SafeGTFn = fallbackTranslate,
): VoiceComposerPresentation {
  return {
    ...resolvePhasePresentation(state, elapsedSeconds, gt),
    destination: voiceTranscriptionDestination(state, gt),
  };
}

function resolvePhasePresentation(
  state: VoiceInputState,
  elapsedSeconds: number,
  gt: SafeGTFn,
): Omit<VoiceComposerPresentation, "destination"> {
  switch (state.phase) {
    case "idle":
      return {
        leadingAction: null,
        trailingAction: "mic",
        showsSend: true,
        statusKind: null,
        statusLabel: null,
        confirmationEnabled: false,
      };
    case "error":
      return {
        leadingAction: null,
        trailingAction: "mic",
        showsSend: true,
        statusKind: "error",
        statusLabel: state.error,
        confirmationEnabled: false,
      };
    case "preparing":
      return {
        leadingAction: "cancel",
        trailingAction: "confirm",
        showsSend: false,
        statusKind: "active",
        statusLabel: gt("Preparing"),
        confirmationEnabled: false,
      };
    case "recording": {
      const seconds = Math.max(0, Math.floor(elapsedSeconds));
      const time = `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, "0")}`;
      return {
        leadingAction: "cancel",
        trailingAction: "confirm",
        showsSend: false,
        statusKind: "active",
        statusLabel: `${gt("Recording {time}", { time })}${transcribedOn(state, gt)}`,
        confirmationEnabled: true,
      };
    }
    case "transcribing":
      return {
        leadingAction: "cancel",
        trailingAction: "confirm",
        showsSend: false,
        statusKind: "active",
        statusLabel: `${gt("Transcribing")}${transcribedOn(state, gt)}`,
        confirmationEnabled: false,
      };
  }
}
