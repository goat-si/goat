// Live voice & morphing composer in real Chromium with GOAT 2 tokens (Light & Dark):
// 1. Settings > Voice live transports & macOS clipboard switch
// 2. Empty composer clean 2-control morph ([Dictate] + [Live], NO 3-button clutter)
// 3. Typed composer morph to [Send] with 0.0px horizontal shift
// 4. Expanded Live Voice Orb Stage with live captions & controls
// 5. Docked Draggable Live Voice Orb + concurrent typed chat (proving spoken live text NEVER enters composer)
import "../app.css";
import "../index.css";
import "../lift-entry.css";
import { act, createElement, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import { setWebLocaleForTest } from "../i18n/index";
import { V1I18n } from "../i18n.tsx";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { demoProviderEntries } from "../host/fakeProviders.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { ProvidersProvider } from "../providers/context.tsx";
import type { HostProviderPort } from "../providers/hostProviderPort.ts";
import { ModelChip } from "../providers/ModelChip.tsx";
import { ContextUsageRing } from "../threads/ContextUsageRing.tsx";
import { ComposerPrimaryActionButton } from "../composer/ComposerPrimaryActionButton.tsx";
import { V1ThreadComposer } from "../composer/V1ThreadComposer.tsx";
import { VoiceSettingsMain } from "../settings/VoiceSettingsPage";
import { LiveVoiceOrbHost } from "./LiveVoiceOrbHost";
import { updateLiveVoiceAudioLevels } from "./liveVoiceAudioMeter";
import { DEFAULT_LIVE_VOICE_PREFERENCES, writeLiveVoicePreferences } from "./liveVoicePreferences";
import {
  resetLiveVoiceCapabilitiesForTest,
  setLiveVoicePresentation,
  startLiveVoiceSession,
  stopLiveVoiceSession,
} from "./liveVoiceSession";
import { useComposerLiveAction } from "./useComposerLiveAction";
import { FakeSocket, installFakeMicrophone } from "./voiceTestFakes";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const SHOT_DIR = "../../../../.vitest/live-voice-orb-shots";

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

function makeProvidersPort(): HostProviderPort {
  const entries = demoProviderEntries("2026-12-03T11:55:00.000Z");
  return {
    subscribe: (listener: (list: ReadonlyArray<unknown>) => void) => {
      listener(entries);
      return () => {};
    },
    onRefused: () => () => {},
    watchState: () => () => {},
    call: vi.fn().mockResolvedValue(undefined) as unknown as HostProviderPort["call"],
  } as unknown as HostProviderPort;
}

async function waitFrames(): Promise<void> {
  await new Promise<void>((resolve) => requestAnimationFrame(() => requestAnimationFrame(() => resolve())));
}

async function settleAnimations(): Promise<void> {
  await waitFrames();
  for (const anim of document.getAnimations()) {
    try {
      anim.finish();
    } catch {
      // Ignore infinite animations (e.g. connecting pulse)
    }
  }
  await waitFrames();
}

let root: Root | null = null;
let host: HTMLElement | null = null;
let activeClient: HostClient | null = null;
let activeFakeHost: FakeHost | null = null;

afterEach(async () => {
  await stopLiveVoiceSession();
  updateLiveVoiceAudioLevels(0, 0);
  if (root) act(() => root?.unmount());
  host?.remove();
  activeClient?.close();
  activeFakeHost?.close();
  activeClient = null;
  activeFakeHost = null;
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

it("the unified composer Live action starts Thread Live and streams captions in the Orb", async () => {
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
  const world = demoWorld();
  const fakeHost = new FakeHost(world);
  activeFakeHost = fakeHost;
  activeClient = new HostClient(fakeHost, { outbox: { load: () => [], save: () => {} }, cache: null, demo: null });
  const port = makeProvidersPort();
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
  const client = activeClient;
  act(() =>
    root?.render(
      <V1I18n>
        <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
          <ProvidersProvider port={port}>
            <DemoThreadHarness initialDraft="" />
          </ProvidersProvider>
        </HostProvider>
      </V1I18n>,
    ),
  );
  const button = host.querySelector<HTMLButtonElement>("[data-composer-primary-action]");
  expect(button?.getAttribute("data-action-state")).toBe("live");
  expect(button?.getAttribute("aria-label")).toBe("Start Thread Live voice session");
  expect(button?.disabled).toBe(false);

  act(() => button?.click());
  await expect.poll(() => host?.querySelector("[data-live-voice-orb-stage]")?.textContent ?? "").toContain("Thread Live");
  act(() => {
    FakeSocket.instances[0]?.emit({ type: "transcript_delta", sessionId: "live-shot-1", turnId: 1, role: "user", delta: "Rename the helper and update its tests" });
  });
  await expect.poll(() => host?.querySelector("[data-live-voice-captions]")?.textContent ?? "").toContain("Rename the helper");
});

function DemoThreadHarness({
  initialDraft,
  onDraftChange,
  variant = "thread",
}: {
  readonly initialDraft: string;
  readonly onDraftChange?: (val: string) => void;
  readonly variant?: "thread" | "bot";
}) {
  const [draft, setDraft] = useState(initialDraft);
  const hasDraft = draft.trim().length > 0;
  const liveAction = useComposerLiveAction({
    scopeKey: variant === "bot" ? "bot:main" : "thr-visual",
    mode: variant === "bot" ? "bot_live" : "thread_live",
    threadId: "thr-visual",
    botId: variant === "bot" ? "main" : undefined,
    botName: variant === "bot" ? "GOAT" : undefined,
    contextLabel: variant === "bot" ? "GOAT" : "Live Voice Orb Redesign",
    hasAnyDraftOrAttachment: hasDraft,
    showStop: false,
  });

  return (
    <div
      style={{
        display: "flex",
        flexDirection: "column",
        justifyContent: "space-between",
        minHeight: "100vh",
        padding: "56px 28px 28px",
        backgroundColor: "var(--surface-well)",
        color: "var(--fg-primary)",
        boxSizing: "border-box",
      }}
    >
      <div style={{ maxWidth: 740, width: "100%", margin: "0 auto", display: "flex", flexDirection: "column", gap: 14 }}>
        <div
          style={{
            alignSelf: "flex-end",
            maxWidth: "74%",
            padding: "10px 14px",
            borderRadius: 14,
            backgroundColor: "var(--surface-user-bubble)",
            border: "1px solid var(--border-subtle)",
            fontSize: 14,
            lineHeight: "22px",
          }}
        >
          Let us refine the Live Voice Orb and make sure spoken audio never touches the text composer.
        </div>
        <div style={{ fontSize: 14, lineHeight: "22px", color: "var(--fg-primary)" }}>
          Live Voice transcripts now stream inside the floating Orb stage and docked capsule, while the composer stays dedicated to typed messages and smoothly morphs between Live and Send.
        </div>
      </div>

      <div style={{ maxWidth: 760, width: "100%", margin: "0 auto" }}>
        <V1ThreadComposer
          variant={variant}
          runtimeMode="full-access"
          onRuntimeModeChange={() => {}}
          input={
            <textarea
              data-testid="visual-composer-input"
              aria-label="Message"
              placeholder={variant === "bot" ? "Message GOAT" : "Ask for follow-up changes"}
              value={draft}
              onChange={(e) => {
                setDraft(e.target.value);
                onDraftChange?.(e.target.value);
              }}
              rows={1}
              style={{
                width: "100%",
                resize: "none",
                border: 0,
                outline: "none",
                background: "transparent",
                color: "var(--fg-primary)",
                fontSize: 14,
                lineHeight: "22px",
                minHeight: 22,
                fontFamily: "var(--font-sans)",
              }}
            />
          }
          picker={
            <div style={{ display: "flex", alignItems: "center", gap: 2, minWidth: 0, flexShrink: 1 }}>
              <ContextUsageRing usage={{ usedTokens: 42_000, maxTokens: 200_000 }} modelName="Gemini 4 Neon" />
              <ModelChip
                variant="composer"
                label="Live Voice Orb"
                selection={{
                  instanceId: "codex",
                  model: "gpt-5.4",
                  options: { reasoningEffort: "high" } as unknown as { id: string; value: string | boolean }[],
                }}
                onChange={() => {}}
              />
            </div>
          }
          voice={{
            scopeKey: variant === "bot" ? "bot:main" : "thr-visual",
            onTranscript: (text) => setDraft((prev) => (prev ? `${prev} ${text}` : text)),
          }}
          send={
            <ComposerPrimaryActionButton
              mode={liveAction.mode}
              canSend={hasDraft}
              sendAriaLabel="Send"
              sendTitle="Send"
              onSend={() => setDraft("")}
              liveMode={liveAction.liveMode}
              liveAriaLabel={liveAction.liveAriaLabel}
              liveTitle={liveAction.liveTitle}
              onLivePrepare={liveAction.onLivePrepare}
              onLiveAction={liveAction.onLiveAction}
            />
          }
        />
      </div>
      <LiveVoiceOrbHost onOpenVoiceSettings={() => {}} />
    </div>
  );
}

for (const theme of ["light", "dark"] as const) {
  it(theme + ": captures all 4 mandatory Live Voice Orb & morphing composer states", async () => {
    await page.viewport(1080, 700);
    document.documentElement.classList.toggle("dark", theme === "dark");
    document.documentElement.style.colorScheme = theme;
    setWebLocaleForTest("en");
    writeLiveVoicePreferences({ ...DEFAULT_LIVE_VOICE_PREFERENCES, liveTransport: "composable_pipeline" });
    (window as { goat2Host?: unknown }).goat2Host = { wsUrl: "ws://127.0.0.1:47123/ws", token: "ui-token" };
    FakeSocket.instances = [];
    vi.stubGlobal("WebSocket", FakeSocket);
    installFakeMicrophone();
    vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input);
      if (url.endsWith("/api/speech/live/capabilities")) return json(liveVoice);
      if (url.endsWith("/api/speech/live/status") || url.endsWith("/api/speech/status")) {
        return json({ backendAttached: true, state: "ready", models: [], liveVoice });
      }
      if (url.endsWith("/api/speech/live/sessions")) {
        return json(
          {
            sessionId: `live-vis-${theme}`,
            mode: "thread_live",
            transport: "composable_pipeline",
            state: "listening",
            turnId: 1,
            voices: ["marin"],
            authPolicy: "local_only",
            consumerOauthProxyingAllowed: false,
          },
          201,
        );
      }
      if (url.endsWith("/auth/ws-ticket")) return json({ ticket: "t-vis" });
      return json({ ok: true });
    }));

    const world = demoWorld();
    const fakeHost = new FakeHost(world);
    activeFakeHost = fakeHost;
    activeClient = new HostClient(fakeHost, { outbox: { load: () => [], save: () => {} }, cache: null, demo: null });
    const port = makeProvidersPort();

    host = document.createElement("div");
    host.style.width = "1080px";
    host.style.minHeight = "100vh";
    document.body.appendChild(host);
    root = createRoot(host);

    const mountWith = (initialDraft: string) => {
      const client = activeClient;
      if (!client) return;
      act(() => {
        root?.render(
          <V1I18n>
            <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
              <ProvidersProvider port={port}>
                <DemoThreadHarness initialDraft={initialDraft} />
              </ProvidersProvider>
            </HostProvider>
          </V1I18n>,
        );
      });
    };

    // 1. Empty composer -> clean 2-control morph ([Dictate] + [Live], NO 3-button clutter)
    mountWith("");
    await waitFrames();
    const rightActions = host.querySelector('[data-chat-composer-actions="right"]');
    const rightButtons = [...(rightActions?.querySelectorAll("button") ?? [])];
    expect(rightButtons.length).toBe(2);
    const primaryEmpty = host.querySelector<HTMLButtonElement>("[data-composer-primary-action]");
    expect(primaryEmpty?.getAttribute("data-action-state")).toBe("live");
    const emptyPrimaryRect = primaryEmpty!.getBoundingClientRect();
    await page.screenshot({ path: `${SHOT_DIR}/01-empty-composer-${theme}.png` });

    // 2. Typed composer -> smooth morph in-place to [Send] with 0.0px shift
    const input = host.querySelector<HTMLTextAreaElement>('[data-testid="visual-composer-input"]')!;
    act(() => {
      const setter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")?.set;
      setter?.call(input, "Check the failing mobile build and summarize the diff.");
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await waitFrames();
    const primaryTyped = host.querySelector<HTMLButtonElement>("[data-composer-primary-action]");
    expect(primaryTyped?.getAttribute("data-action-state")).toBe("send-ready");
    const typedPrimaryRect = primaryTyped!.getBoundingClientRect();
    expect(Math.abs(typedPrimaryRect.left - emptyPrimaryRect.left)).toBeLessThanOrEqual(0.5);
    expect(Math.abs(typedPrimaryRect.width - 28)).toBeLessThanOrEqual(0.5);
    await page.screenshot({ path: `${SHOT_DIR}/02-typed-composer-${theme}.png` });

    // Clear draft back to empty so Live Voice starts cleanly
    act(() => {
      const setter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")?.set;
      setter?.call(input, "");
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await waitFrames();

    // 3. Expanded Live Voice Orb Stage with live captions & fluid reactive orb
    await act(async () => {
      await startLiveVoiceSession({
        scopeKey: "thr-visual",
        mode: "thread_live",
        threadId: "thr-visual",
        contextLabel: "Live Voice Orb Redesign",
      });
    });
    updateLiveVoiceAudioLevels(0.32, 0.58);
    act(() => {
      FakeSocket.instances[0]?.emit({
        type: "transcript_done",
        sessionId: `live-vis-${theme}`,
        turnId: 1,
        role: "user",
        text: "What is happening in the other thread right now?",
      });
      FakeSocket.instances[0]?.emit({
        type: "transcript_done",
        sessionId: `live-vis-${theme}`,
        turnId: 1,
        role: "assistant",
        text: "The Mobile parity thread is wiring the Reanimated orb against the paired-phone Live route.",
      });
      FakeSocket.instances[0]?.emit({
        type: "state_changed",
        sessionId: `live-vis-${theme}`,
        turnId: 1,
        state: "speaking",
      });
    });
    await settleAnimations();
    expect(host.querySelector("[data-live-voice-orb-stage]")).not.toBeNull();
    // Spoken transcripts MUST NEVER enter the composer textarea!
    expect(input.value).toBe("");
    await page.screenshot({ path: `${SHOT_DIR}/03-orb-expanded-${theme}.png` });

    // 4. Docked Draggable Orb + Concurrent Typed Chat in Composer
    act(() => setLiveVoicePresentation("docked"));
    act(() => {
      const setter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")?.set;
      setter?.call(input, "Great, send a quick note to the release checklist once CI turns green.");
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await settleAnimations();
    const dock = host.querySelector<HTMLElement>("[data-live-voice-orb-dock]");
    expect(dock).not.toBeNull();
    const initialTransform = dock!.style.transform;
    const handle = host.querySelector<HTMLElement>("[data-live-voice-drag-handle]")!;
    const handleRect = handle.getBoundingClientRect();
    act(() => {
      handle.dispatchEvent(
        new PointerEvent("pointerdown", {
          pointerId: 1,
          clientX: handleRect.left + 20,
          clientY: handleRect.top + 14,
          bubbles: true,
        }),
      );
      handle.dispatchEvent(
        new PointerEvent("pointermove", {
          pointerId: 1,
          clientX: handleRect.left - 80,
          clientY: handleRect.top + 56,
          bubbles: true,
        }),
      );
      handle.dispatchEvent(
        new PointerEvent("pointerup", {
          pointerId: 1,
          clientX: handleRect.left - 80,
          clientY: handleRect.top + 56,
          bubbles: true,
        }),
      );
    });
    await waitFrames();
    expect(dock!.style.transform).not.toBe(initialTransform);
    expect(input.value).toBe("Great, send a quick note to the release checklist once CI turns green.");
    expect(host.querySelector("[data-composer-primary-action]")?.getAttribute("data-action-state")).toBe("send-ready");
    await page.screenshot({ path: `${SHOT_DIR}/04-orb-docked-concurrent-chat-${theme}.png` });
  });
}
