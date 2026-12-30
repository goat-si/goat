// Modular BYOK Speaking (TTS) playback helper for web/desktop Live Voice.
// Calls `POST /api/speech/live/tts` on the connected host so API keys stay strictly on the host.
import type { LiveVoiceByokProvider } from "@goat2/contracts-rs";
import { hostAuthToken, hostHttpBase } from "../host/hostHttpBase.ts";
import { getLiveVoiceSnapshotOrNull } from "./liveVoiceStore.ts";

let activeAudio: HTMLAudioElement | null = null;
let activeUrl: string | null = null;
let activeAbort: AbortController | null = null;

export function stopModularLiveTts(): void {
  if (activeAbort !== null) {
    activeAbort.abort();
    activeAbort = null;
  }
  if (activeAudio !== null) {
    try {
      activeAudio.pause();
      activeAudio.src = "";
    } catch {
      // Ignore cleanup errors on already-disposed elements.
    }
    activeAudio = null;
  }
  if (activeUrl !== null) {
    URL.revokeObjectURL(activeUrl);
    activeUrl = null;
  }
}

export interface SpeakModularTtsOptions {
  readonly provider?: LiveVoiceByokProvider | undefined;
  readonly voice?: string | undefined;
  readonly model?: string | undefined;
  readonly ignoreCallMute?: boolean | undefined;
  readonly onVoiceUnavailable?: (message: string) => void;
  /** The call and turn this speech belongs to. The host stops making it when the person speaks. */
  readonly call?: { readonly sessionId: string; readonly turnId: number | undefined } | undefined;
  readonly fetchImpl?: typeof fetch | undefined;
}

/**
 * Requests synthesized speech from the host (`POST /api/speech/live/tts`) and plays it.
 * Honors live call speaker mute unless `ignoreCallMute` is set (Settings preview).
 */
export async function speakModularLiveTts(
  text: string,
  options: SpeakModularTtsOptions = {},
): Promise<boolean> {
  const trimmed = text.trim();
  if (!trimmed) return false;
  if (!options.ignoreCallMute && getLiveVoiceSnapshotOrNull()?.speakerMuted) return false;
  const base = hostHttpBase();
  if (!base) return false;

  stopModularLiveTts();
  const controller = new AbortController();
  activeAbort = controller;

  const headers: Record<string, string> = {
    "Content-Type": "application/json",
    Accept: "audio/mpeg, audio/wav",
  };
  const token = hostAuthToken();
  if (token) headers["Authorization"] = `Bearer ${token}`;

  let response: Response;
  try {
    response = await (options.fetchImpl ?? fetch)(`${base}/api/speech/live/tts`, {
      method: "POST",
      headers,
      signal: controller.signal,
      body: JSON.stringify({
        text: trimmed,
        ...(options.provider ? { provider: options.provider } : {}),
        ...(options.voice ? { voice: options.voice } : {}),
        ...(options.model ? { model: options.model } : {}),
        ...(options.call ? { sessionId: options.call.sessionId, turnId: options.call.turnId } : {}),
      }),
    });
  } catch {
    return false;
  }
  if (controller.signal.aborted) return false;
  if (!response.ok) {
    if (options.onVoiceUnavailable && response.status === 503) {
      const error = await response.json().catch(() => null);
      if (error?.code === "tts_voice_unavailable" && typeof error.message === "string") {
        options.onVoiceUnavailable(error.message);
      }
    }
    return false;
  }
  const contentType = response.headers.get("content-type") ?? "";
  if (!contentType.toLowerCase().startsWith("audio/")) {
    return false;
  }
  let blob: Blob;
  try {
    blob = await response.blob();
  } catch {
    return false;
  }
  if (controller.signal.aborted || blob.size === 0 || typeof document === "undefined") {
    return false;
  }

  const url = URL.createObjectURL(blob);
  const audio = document.createElement("audio");
  audio.src = url;
  activeUrl = url;
  activeAudio = audio;

  return await new Promise<boolean>((resolve) => {
    const finish = (played: boolean) => {
      if (activeAudio === audio) activeAudio = null;
      if (activeUrl === url) {
        URL.revokeObjectURL(url);
        activeUrl = null;
      }
      if (activeAbort === controller) activeAbort = null;
      resolve(played);
    };
    audio.addEventListener("ended", () => finish(true), { once: true });
    audio.addEventListener("error", () => finish(false), { once: true });
    controller.signal.addEventListener("abort", () => finish(false), { once: true });
    try {
      const playResult = audio.play() as Promise<void> | undefined;
      if (playResult && typeof playResult.catch === "function") {
        void playResult.catch(() => finish(false));
      } else {
        finish(false);
      }
    } catch {
      finish(false);
    }
  });
}
