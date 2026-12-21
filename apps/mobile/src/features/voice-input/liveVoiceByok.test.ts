import { describe, expect, it } from "vite-plus/test";
import { hasAnyAvailableTransport, pickRtcTransport } from "./liveRtc";

describe("mobile Live Voice BYOK transport selection (#6614)", () => {
  it("picks OpenAI BYOK WebRTC when ChatGPT BYOS is unavailable", () => {
    const snapshot = {
      consumerOauthProxyingAllowed: false,
      transports: [
        {
          transport: "codex_webrtc_v3_byos",
          authPolicy: "official_app_server_only",
          available: false,
          byokProviders: [],
        },
        {
          transport: "byok_realtime",
          authPolicy: "explicit_api_key_only",
          available: true,
          byokProviders: ["openai"],
        },
        {
          transport: "composable_pipeline",
          authPolicy: "local_only",
          available: false,
          byokProviders: [],
        },
      ],
    };
    expect(pickRtcTransport(snapshot)).toBe("byok_realtime");
    expect(hasAnyAvailableTransport(snapshot)).toBe(true);
  });

  it("reports available modular transport when ElevenLabs BYOK hearing is ready", () => {
    const snapshot = {
      consumerOauthProxyingAllowed: false,
      transports: [
        {
          transport: "codex_webrtc_v3_byos",
          authPolicy: "official_app_server_only",
          available: false,
          byokProviders: [],
        },
        {
          transport: "byok_realtime",
          authPolicy: "explicit_api_key_only",
          available: false,
          byokProviders: [],
        },
        {
          transport: "composable_pipeline",
          authPolicy: "explicit_api_key_only",
          available: true,
          byokProviders: ["elevenlabs"],
        },
      ],
    };
    expect(pickRtcTransport(snapshot)).toBeNull();
    expect(hasAnyAvailableTransport(snapshot)).toBe(true);
  });

  it("reports no available transport when neither BYOS, BYOK, nor local model is configured", () => {
    const snapshot = {
      consumerOauthProxyingAllowed: false,
      transports: [
        {
          transport: "codex_webrtc_v3_byos",
          authPolicy: "official_app_server_only",
          available: false,
          byokProviders: [],
        },
        {
          transport: "byok_realtime",
          authPolicy: "explicit_api_key_only",
          available: false,
          byokProviders: [],
        },
        {
          transport: "composable_pipeline",
          authPolicy: "local_only",
          available: false,
          byokProviders: [],
        },
      ],
    };
    expect(pickRtcTransport(snapshot)).toBeNull();
    expect(hasAnyAvailableTransport(snapshot)).toBe(false);
  });
});
