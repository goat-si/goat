import {
  VOICE_PREWARM_PATH,
  VOICE_TRANSCRIBE_PATH,
  VOICE_TRANSCRIPTION_SAMPLE_RATE_HZ,
  type VoiceTranscriptionInput,
  type VoiceTranscriptionResult,
} from "@goat/contracts";
import { layerRemoteHttpClient } from "@goat/client-runtime/rpc";
import {
  VoiceTranscriptionError,
  createRemoteVoiceTranscriber,
  transcribeLocalModelEffect,
  throwIfVoiceTranscriptionAborted,
  uint8ArrayToBase64,
  validateCanonicalVoiceWav,
  type EnvironmentVoiceRequestContext,
  type PreparedVoiceTranscription,
  type RemoteVoiceTranscriberOptions,
  type VoiceTranscriber,
  type VoiceTranscriptionOptions,
} from "@goat/client-runtime/voice-input";
import { fetch as expoFetch } from "expo/fetch";
import * as Effect from "effect/Effect";
import type * as HttpClient from "effect/http/HttpClient";

import {
  isPenHttpUrl,
  isPenTarget,
  penAwareFetch,
  uploadPenBody,
} from "../../connection/penHttpTunnel";

const VOICE_PEN_PREWARM_TIMEOUT_MS = 10_000;
const VOICE_PEN_TRANSCRIBE_TIMEOUT_MS = 120_000;
const VOICE_ENVIRONMENT_TRANSCRIBE_PATH = "/api/voice/environment/transcribe";

const http = layerRemoteHttpClient((url, init) =>
  penAwareFetch(
    url,
    { ...init, redirect: "error" },
    (targetUrl, targetInit) =>
      expoFetch(targetUrl, targetInit as Parameters<typeof expoFetch>[1]),
  ),
);

export function runMobileSpeechRequest<A, E>(
  effect: Effect.Effect<A, E, HttpClient.HttpClient>,
  signal: AbortSignal,
) {
  return Effect.runPromise(effect.pipe(Effect.provide(http)), { signal });
}

/**
 * Transcribes canonical WAV audio using an environment's local speech model, routing Pen targets
 * over `Pen.upload` (bypassing `environmentHttpAuth`'s non-Pen guard and `http://pen.invalid`).
 */
export async function transcribeMobileLocalModel(
  context: EnvironmentVoiceRequestContext,
  audio: VoiceTranscriptionInput,
  signal: AbortSignal,
  canSend: () => boolean,
): Promise<VoiceTranscriptionResult> {
  if (isPenTarget(context.prepared.target) || isPenHttpUrl(context.prepared.httpBaseUrl)) {
    throwIfVoiceTranscriptionAborted(signal);
    if (!canSend()) {
      throw new VoiceTranscriptionError("cancelled", "Your transcription choice changed.");
    }
    if (!isPenTarget(context.prepared.target)) {
      throw new VoiceTranscriptionError(
        "unavailable",
        "Connect to the selected voice environment.",
      );
    }
    const response = await uploadPenBody({
      target: context.prepared.target,
      path: VOICE_ENVIRONMENT_TRANSCRIBE_PATH,
      method: "POST",
      headers: { "Content-Type": "application/json" },
      bodyText: JSON.stringify(audio),
      timeoutMs: VOICE_PEN_TRANSCRIBE_TIMEOUT_MS,
      signal,
    });
    throwIfVoiceTranscriptionAborted(signal);
    if (!canSend()) {
      throw new VoiceTranscriptionError("cancelled", "Your transcription choice changed.");
    }
    return { text: parseVoiceTranscriptResponse(response.body, response.status) };
  }
  return runMobileSpeechRequest(transcribeLocalModelEffect(context, audio, canSend), signal);
}

function parseVoiceTranscriptResponse(body: string, status: number): string {
  if (status < 200 || status >= 300) {
    let detail = `Voice transcription failed (${status}).`;
    try {
      const parsed: unknown = JSON.parse(body);
      if (
        typeof parsed === "object" &&
        parsed !== null &&
        "message" in parsed &&
        typeof parsed.message === "string" &&
        parsed.message.trim().length > 0
      ) {
        detail = parsed.message.trim();
      }
    } catch {
      // Keep status message.
    }
    throw new VoiceTranscriptionError("transcription-failed", detail);
  }
  let parsed: unknown;
  try {
    parsed = JSON.parse(body);
  } catch (cause) {
    throw new VoiceTranscriptionError(
      "transcription-failed",
      "Voice transcription returned an invalid response.",
      { cause },
    );
  }
  if (typeof parsed !== "object" || parsed === null || !("text" in parsed) || typeof parsed.text !== "string") {
    throw new VoiceTranscriptionError(
      "transcription-failed",
      "Voice transcription response did not include text.",
    );
  }
  return parsed.text.trim();
}

/**
 * Remote voice transcriber that routes Pen environments through `Pen.upload` instead of letting
 * standard `fetch` attempt `http://pen.invalid`.
 */
export function createMobileRemoteVoiceTranscriber(
  options: RemoteVoiceTranscriberOptions,
): VoiceTranscriber {
  const standard = createRemoteVoiceTranscriber(options);
  const pinnedProviderInstanceId = options.providerInstanceId ?? undefined;
  const pinnedCwd = options.cwd ?? undefined;
  const pinnedThreadId = options.threadId ?? undefined;
  const locale = options.locale;

  return {
    prepare: async (prepareOptions: VoiceTranscriptionOptions): Promise<PreparedVoiceTranscription> => {
      throwIfVoiceTranscriptionAborted(prepareOptions.signal);
      const initialContext = options.resolveContext();
      if (
        !initialContext ||
        (!isPenTarget(initialContext.prepared.target) && !isPenHttpUrl(initialContext.prepared.httpBaseUrl))
      ) {
        return standard.prepare(prepareOptions);
      }
      if (!isPenTarget(initialContext.prepared.target)) {
        throw new VoiceTranscriptionError(
          "unavailable",
          "Connect to an environment before using remote voice transcription.",
        );
      }
      const prewarmPayload = {
        ...(pinnedProviderInstanceId ? { providerInstanceId: pinnedProviderInstanceId } : {}),
        ...(pinnedCwd ? { cwd: pinnedCwd } : {}),
        ...(pinnedThreadId ? { threadId: pinnedThreadId } : {}),
      };
      void uploadPenBody({
        target: initialContext.prepared.target,
        path: VOICE_PREWARM_PATH,
        method: "POST",
        headers: { "Content-Type": "application/json" },
        bodyText: JSON.stringify(prewarmPayload),
        timeoutMs: VOICE_PEN_PREWARM_TIMEOUT_MS,
        signal: prepareOptions.signal,
      }).catch(() => undefined);
      throwIfVoiceTranscriptionAborted(prepareOptions.signal);

      return {
        locale,
        location: {
          kind: "environment",
          environmentId: initialContext.prepared.environmentId,
          label: initialContext.prepared.label,
        },
        transcribe: async (uri, transcribeOptions) => {
          throwIfVoiceTranscriptionAborted(transcribeOptions.signal);
          const currentContext = options.resolveContext();
          if (!currentContext || !isPenTarget(currentContext.prepared.target)) {
            throw new VoiceTranscriptionError(
              "unavailable",
              "Voice transcription lost its connection to the environment.",
            );
          }
          try {
            const bytes = await options.readAudioBytes(uri, transcribeOptions.signal);
            throwIfVoiceTranscriptionAborted(transcribeOptions.signal);
            const validated = validateCanonicalVoiceWav(bytes);
            if (!validated.ok) {
              throw new VoiceTranscriptionError("transcription-failed", validated.reason);
            }
            const payload = {
              audioBase64: uint8ArrayToBase64(validated.value.bytes),
              mimeType: "audio/wav" as const,
              sampleRateHz: VOICE_TRANSCRIPTION_SAMPLE_RATE_HZ,
              durationMs: validated.value.sampleDurationMs,
              locale,
              ...(pinnedProviderInstanceId
                ? { providerInstanceId: pinnedProviderInstanceId }
                : {}),
              ...(pinnedCwd ? { cwd: pinnedCwd } : {}),
              ...(pinnedThreadId ? { threadId: pinnedThreadId } : {}),
            };
            const response = await uploadPenBody({
              target: currentContext.prepared.target,
              path: VOICE_TRANSCRIBE_PATH,
              method: "POST",
              headers: { "Content-Type": "application/json" },
              bodyText: JSON.stringify(payload),
              timeoutMs: VOICE_PEN_TRANSCRIBE_TIMEOUT_MS,
              signal: transcribeOptions.signal,
            });
            throwIfVoiceTranscriptionAborted(transcribeOptions.signal);
            return parseVoiceTranscriptResponse(response.body, response.status);
          } catch (error) {
            throwIfVoiceTranscriptionAborted(transcribeOptions.signal);
            if (error instanceof VoiceTranscriptionError) throw error;
            throw new VoiceTranscriptionError(
              "transcription-failed",
              error instanceof Error ? error.message : "Voice transcription failed.",
              { cause: error },
            );
          }
        },
      };
    },
  };
}
