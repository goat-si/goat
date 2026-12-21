// Authenticated Pen HTTP client for Mobile Live Voice BYOK settings, encrypted vault key
// writes, voice catalogs, and Modular BYOK TTS synthesis.
// Plaintext API keys are NEVER persisted on the phone; they are sent write-only over Pen 2
// Noise encryption straight into the host's encrypted ManagedSecretsVault.
import type {
  LiveVoiceByokConfigSnapshot,
  LiveVoiceByokProvider,
  LiveVoiceSettings,
  LiveVoiceVoiceOption,
} from "@goat2/contracts-rs";
import type { Goat2PenConnectionTarget } from "@goat2/client-runtime/connection";
import { createAudioPlayer } from "expo-audio";
import { loadFileSystem } from "../native/lazyNativeModules";
import { penAwareFetch } from "./penHttpTunnel";

function isConfigSnapshot(value: unknown): value is LiveVoiceByokConfigSnapshot {
  if (typeof value !== "object" || value === null || Array.isArray(value)) return false;
  const r = value as Record<string, unknown>;
  return (
    r["consumerOauthProxyingAllowed"] === false &&
    Array.isArray(r["providers"]) &&
    typeof r["settings"] === "object" &&
    r["settings"] !== null
  );
}

async function readErrorMessage(response: Response, fallback: string): Promise<string> {
  try {
    const body = (await response.json()) as { message?: unknown };
    if (typeof body.message === "string" && body.message.trim().length > 0) {
      return body.message.trim();
    }
  } catch {
    // Ignore unreadable error payloads.
  }
  return fallback;
}

async function penRequest(
  target: Goat2PenConnectionTarget,
  path: string,
  init: RequestInit,
  timeoutMs = 15_000,
): Promise<Response> {
  return await penAwareFetch(
    `http://pen.invalid${path}`,
    init,
    async () => {
      throw new Error("Paired host connection required");
    },
    { target, timeoutMs },
  );
}

export async function fetchMobileLiveVoiceProviders(
  target: Goat2PenConnectionTarget,
  signal?: AbortSignal,
): Promise<LiveVoiceByokConfigSnapshot> {
  const response = await penRequest(
    target,
    "/api/speech/live/providers",
    { method: "GET", headers: { Accept: "application/json" }, signal },
    10_000,
  );
  if (!response.ok) {
    throw new Error(await readErrorMessage(response, `Request failed (${response.status})`));
  }
  const json: unknown = await response.json();
  if (!isConfigSnapshot(json)) throw new Error("Invalid Live Voice provider response");
  return json;
}

export async function saveMobileLiveVoiceProviderKey(
  target: Goat2PenConnectionTarget,
  provider: LiveVoiceByokProvider,
  apiKey: string,
): Promise<LiveVoiceByokConfigSnapshot> {
  const response = await penRequest(
    target,
    `/api/speech/live/providers/${encodeURIComponent(provider)}/key`,
    {
      method: "PUT",
      headers: { "Content-Type": "application/json", Accept: "application/json" },
      body: JSON.stringify({ apiKey }),
    },
  );
  if (!response.ok) {
    throw new Error(await readErrorMessage(response, `Could not save key (${response.status})`));
  }
  const json: unknown = await response.json();
  if (!isConfigSnapshot(json)) throw new Error("Invalid Live Voice provider response");
  return json;
}

export async function removeMobileLiveVoiceProviderKey(
  target: Goat2PenConnectionTarget,
  provider: LiveVoiceByokProvider,
): Promise<LiveVoiceByokConfigSnapshot> {
  const response = await penRequest(
    target,
    `/api/speech/live/providers/${encodeURIComponent(provider)}/key`,
    { method: "DELETE", headers: { Accept: "application/json" } },
  );
  if (!response.ok) {
    throw new Error(await readErrorMessage(response, `Could not remove key (${response.status})`));
  }
  const json: unknown = await response.json();
  if (!isConfigSnapshot(json)) throw new Error("Invalid Live Voice provider response");
  return json;
}

export async function updateMobileLiveVoiceSettings(
  target: Goat2PenConnectionTarget,
  settings: LiveVoiceSettings,
): Promise<LiveVoiceByokConfigSnapshot> {
  const response = await penRequest(target, "/api/speech/live/settings", {
    method: "PUT",
    headers: { "Content-Type": "application/json", Accept: "application/json" },
    body: JSON.stringify(settings),
  });
  if (!response.ok) {
    throw new Error(
      await readErrorMessage(response, `Could not save Live Voice settings (${response.status})`),
    );
  }
  const json: unknown = await response.json();
  if (!isConfigSnapshot(json)) throw new Error("Invalid Live Voice provider response");
  return json;
}

export async function fetchMobileLiveVoiceProviderVoices(
  target: Goat2PenConnectionTarget,
  provider: LiveVoiceByokProvider,
): Promise<readonly LiveVoiceVoiceOption[]> {
  const response = await penRequest(
    target,
    `/api/speech/live/providers/${encodeURIComponent(provider)}/voices`,
    { method: "GET", headers: { Accept: "application/json" } },
    10_000,
  );
  if (!response.ok) return [];
  const json: unknown = await response.json();
  if (!Array.isArray(json)) return [];
  return json.filter(
    (item): item is LiveVoiceVoiceOption =>
      typeof item === "object" &&
      item !== null &&
      typeof (item as Record<string, unknown>)["id"] === "string" &&
      typeof (item as Record<string, unknown>)["name"] === "string",
  );
}

/**
 * Synthesizes and plays a Modular Live Voice reply via the host's configured BYOK TTS provider
 * (`POST /api/speech/live/tts`). Returns `true` if played, `false` if unavailable so the caller
 * falls back cleanly to on-device speech synthesis.
 */
export async function speakMobileByokTts(
  target: Goat2PenConnectionTarget,
  text: string,
  signal: AbortSignal,
): Promise<boolean> {
  const trimmed = text.trim();
  if (!trimmed || signal.aborted) return false;
  let response: Response;
  try {
    response = await penRequest(
      target,
      "/api/speech/live/tts",
      {
        method: "POST",
        headers: {
          "Content-Type": "application/json",
          Accept: "audio/mpeg, audio/wav",
        },
        body: JSON.stringify({ text: trimmed }),
        signal,
      },
      25_000,
    );
  } catch {
    return false;
  }
  if (signal.aborted || !response.ok) return false;
  let bytes: Uint8Array;
  try {
    bytes = new Uint8Array(await response.arrayBuffer());
  } catch {
    return false;
  }
  if (signal.aborted || bytes.byteLength === 0) return false;

  const contentType = response.headers.get("content-type") ?? "";
  const ext = contentType.includes("wav") ? "wav" : "mp3";
  let File: typeof import("expo-file-system").File;
  let Paths: typeof import("expo-file-system").Paths;
  try {
    ({ File, Paths } = await loadFileSystem());
  } catch {
    return false;
  }
  if (signal.aborted) return false;
  const tempFile = new File(Paths.cache, `goat-live-tts-${Date.now()}.${ext}`);
  try {
    tempFile.write(bytes);
    const player = createAudioPlayer({ uri: tempFile.uri });
    return await new Promise<boolean>((resolve) => {
      let done = false;
      const safetyTimer = setTimeout(() => finish(false), 60_000);
      const finish = (played: boolean) => {
        if (done) return;
        done = true;
        clearTimeout(safetyTimer);
        signal.removeEventListener("abort", onAbort);
        subscription.remove();
        try {
          player.pause();
          player.remove();
        } catch {
          // Ignore already-released player errors.
        }
        try {
          if (tempFile.exists) tempFile.delete();
        } catch {
          // Ignore cache cleanup errors.
        }
        resolve(played);
      };
      const onAbort = () => finish(false);
      const subscription = player.addListener("playbackStatusUpdate", (status) => {
        if (status.didJustFinish) {
          finish(true);
        } else if (
          typeof (status as { readonly error?: unknown }).error === "string" &&
          (status as { readonly error?: string }).error
        ) {
          finish(false);
        }
      });
      signal.addEventListener("abort", onAbort, { once: true });
      player.play();
    });
  } catch {
    try {
      if (tempFile.exists) tempFile.delete();
    } catch {
      // Ignore cleanup failure.
    }
    return false;
  }
}
