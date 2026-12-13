// Live voice in real Chromium with the app's tokens: Settings > Voice (transport list, clipboard switch in the
// macOS desktop app, with light and dark screenshots) and the composer's Live control idle and during a session.
import "../app.css";
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import { setWebLocaleForTest } from "../i18n/index";
import { VoiceSettingsMain } from "../settings/VoiceSettingsPage";
import { ComposerLiveVoiceControl } from "./ComposerLiveVoiceControl";
import { DEFAULT_LIVE_VOICE_PREFERENCES, writeLiveVoicePreferences } from "./liveVoicePreferences";
import { resetLiveVoiceCapabilitiesForTest, stopLiveVoiceSession } from "./liveVoiceSession";
import { FakeSocket, installFakeMicrophone } from "./voiceTestFakes";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const json = (body: unknown, status = 200) =>
  new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } });
const liveVoice = {
  consumerOauthProxyingAllowed: false,
  modes: ["thread_live", "bot_live"],
  transports: [
    { transport: "codex_webrtc_v3_byos", available: false, authPolicy: "official_app_server_only", reason: "Codex CLI is not installed on this host PATH.", byokProviders: [], voices: ["marin", "cedar"] },
    { transport: "byok_realtime", available: false, authPolicy: "explicit_api_key_only", reason: "Set OPENAI_API_KEY on this host.", byokProviders: [], voices: ["marin"] },
    { transport: "composable_pipeline", available: true, authPolicy: "local_only", byokProviders: [], voices: ["marin", "cedar"] },
  ],
  activeSessionCount: 0,
  maxConcurrentSessions: 4,
};

let root: Root | null = null;
let host: HTMLElement | null = null;

afterEach(async () => {
  await stopLiveVoiceSession();
  if (root) act(() => root?.unmount());
  host?.remove();
  root = null;
  host = null;
  resetLiveVoiceCapabilitiesForTest();
  vi.unstubAllGlobals();
  delete (window as { goat2Host?: unknown }).goat2Host;
  delete (window as { goat2Desktop?: unknown }).goat2Desktop;
  localStorage.clear();
});

for (const theme of ["light", "dark"] as const) {
  it(theme + ": Settings > Voice shows the live transports and the macOS clipboard switch", async () => {
    await page.viewport(900, 1400);
    document.documentElement.classList.toggle("dark", theme === "dark");
    document.documentElement.style.colorScheme = theme;
    setWebLocaleForTest("en");
    (window as { goat2Host?: unknown }).goat2Host = { wsUrl: "ws://127.0.0.1:47123/ws", token: "ui-token" };
    (window as { goat2Desktop?: unknown }).goat2Desktop = { platform: "darwin", voiceStealthClipboardWrite: vi.fn() };
    vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input);
      if (url.endsWith("/api/speech/live/capabilities")) return json(liveVoice);
      if (url.endsWith("/api/speech/status")) {
        return json({
          backendAttached: true,
          state: "ready",
          accelerator: { gpuAvailable: false, activeBackend: { kind: "cpu" }, fallbackActive: false, recentCrashCount: 0 },
          activeSessions: 0,
          models: [],
          liveVoice,
        });
      }
      return json({});
    }));
    host = document.createElement("div");
    
    document.body.appendChild(host);
    root = createRoot(host);
    act(() => root?.render(createElement(VoiceSettingsMain)));

    const card = host.querySelector<HTMLElement>("[data-voice-live-card]");
    await expect.poll(() => host?.querySelector("[data-voice-live-transport-select]") !== null).toBe(true);
    const options = [...(host.querySelectorAll<HTMLOptionElement>("[data-voice-live-transport-select] option"))];
    expect(options.map((o) => [o.value, o.disabled])).toEqual([
      ["auto", false],
      ["codex_webrtc_v3_byos", true],
      ["byok_realtime", true],
      ["composable_pipeline", false],
    ]);
    expect(card?.textContent).toContain("Composable (local hands-free transcription)");
    expect(host.querySelector('[data-voice-toggle="stealth-paste-handoff"]')?.getAttribute("aria-checked")).toBe("false");
    expect(host.querySelector("[data-voice-live-byok-select]")).toBeNull();
    if (card) await page.screenshot({ element: card, path: "../../../../.vitest/live-voice-settings-" + theme + ".png" });
  });
}

it("the composer Live control idle and during a Thread Live session", async () => {
  setWebLocaleForTest("en");
  writeLiveVoicePreferences({ ...DEFAULT_LIVE_VOICE_PREFERENCES, liveTransport: "composable_pipeline" });
  (window as { goat2Host?: unknown }).goat2Host = { wsUrl: "ws://127.0.0.1:47123/ws", token: "ui-token" };
  FakeSocket.instances = [];
  vi.stubGlobal("WebSocket", FakeSocket);
  installFakeMicrophone();
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL) => {
    const url = String(input);
    if (url.endsWith("/api/speech/live/capabilities")) return json(liveVoice);
    if (url.endsWith("/api/speech/live/sessions")) {
      return json({ sessionId: "live-shot-1", mode: "thread_live", transport: "composable_pipeline", state: "listening", turnId: 1, voices: ["marin"], authPolicy: "local_only", consumerOauthProxyingAllowed: false }, 201);
    }
    if (url.endsWith("/auth/ws-ticket")) return json({ ticket: "t" });
    return json({ ok: true });
  }));
  host = document.createElement("div");
  
  document.body.appendChild(host);
  root = createRoot(host);
  act(() =>
    root?.render(createElement(ComposerLiveVoiceControl, { scopeKey: "thr-shot", mode: "thread_live", threadId: "thr-shot", onTranscript: vi.fn() })),
  );
  const button = host.querySelector<HTMLButtonElement>("[data-composer-live-voice-button]");
  expect(button?.getAttribute("aria-label")).toBe("Start Thread Live voice session");
  expect(button?.disabled).toBe(false);

  act(() => button?.click());
  await expect.poll(() => host?.querySelector("[data-live-voice-active]")?.textContent ?? "").toContain("Thread Live");
  FakeSocket.instances[0]?.emit({ type: "transcript_delta", sessionId: "live-shot-1", turnId: 1, role: "user", delta: "Rename the helper and update its tests" });
  await expect.poll(() => host?.querySelector("[data-live-voice-preview]")?.textContent ?? "").toContain("Rename the helper");
});
