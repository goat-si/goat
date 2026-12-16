// Live voice in real Chromium with GOAT 2 tokens (Light & Dark):
// 1. Settings > Voice live transports & macOS clipboard switch
// 2. The composer's Live action starts a call in the side panel
// 3. The Live panel beside a usable workspace: one block per utterance (Korean and English, token-sized deltas),
//    inline action cards, on-screen approval with the exact text, auto-scroll that yields, thread preview
// 4. The floating pill beside a clickable thread (spoken words NEVER enter a text composer)
// 5. The state contract: reconnecting banner, ended view, coded error with details, narrow-window overlay
import "../app.css";
import "../index.css";
import "../lift-entry.css";
import { act, createElement, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { page, userEvent } from "vitest/browser";
import { loadWebLocale, setWebLocaleForTest } from "../i18n/index";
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
import { LiveVoiceWorkspaceShell } from "./LiveVoiceWorkspaceShell";
import { updateLiveVoiceAudioLevels } from "./liveVoiceAudioMeter";
import { resetLiveVoiceCapabilitiesForTest } from "./liveVoiceCapabilities";
import { DEFAULT_LIVE_VOICE_PREFERENCES, writeLiveVoicePreferences } from "./liveVoicePreferences";
import { getLiveVoiceSnapshot, setLiveVoicePresentation, startLiveVoiceSession, stopLiveVoiceSession } from "./liveVoiceSession";
import { useComposerLiveAction } from "./useComposerLiveAction";
import { FakeSocket, installFakeMicrophone } from "./voiceTestFakes";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const SHOT_DIR = "../../../../.vitest/live-voice-shots";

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
  delete (navigator as { mediaDevices?: unknown }).mediaDevices;
  document.documentElement.classList.remove("dark");
  setWebLocaleForTest("en");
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

it("the unified composer Live action starts Thread Live and streams captions in the Live panel", async () => {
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
  await expect.poll(() => host?.querySelector("[data-live-voice-context]")?.textContent ?? "").toContain("Live Voice Orb Redesign");
  // The panel is on screen while the call still connects; the session reads host events only from "listening" on
  // (its event socket is open), so a caption sent before that is dropped.
  await expect.poll(() => getLiveVoiceSnapshot().state).toBe("listening");
  const socket = FakeSocket.instances[0]!;
  act(() => {
    socket.emit({ type: "transcript_delta", sessionId: "live-shot-1", turnId: 1, role: "user", delta: "Rename the helper and update its tests" });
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

it("the production composer keeps its morph, its place and its draft while a call runs in the pill", async () => {
  await page.viewport(1080, 700);
  setWebLocaleForTest("en");
  writeLiveVoicePreferences({ ...DEFAULT_LIVE_VOICE_PREFERENCES, liveTransport: "composable_pipeline" });
  (window as { goat2Host?: unknown }).goat2Host = { wsUrl: "ws://127.0.0.1:47123/ws", token: "ui-token" };
  FakeSocket.instances = [];
  vi.stubGlobal("WebSocket", FakeSocket);
  installFakeMicrophone();
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL) => {
    const url = String(input);
    if (url.endsWith("/api/speech/live/capabilities")) return json(liveVoice);
    if (url.endsWith("/api/speech/live/sessions")) return json({ sessionId: "live-morph-1", mode: "thread_live", transport: "composable_pipeline", state: "listening", turnId: 1, voices: ["marin"], authPolicy: "local_only", consumerOauthProxyingAllowed: false }, 201);
    if (url.endsWith("/auth/ws-ticket")) return json({ ticket: "t-morph" });
    return json({ ok: true });
  }));
  const fakeHost = new FakeHost(demoWorld());
  activeFakeHost = fakeHost;
  const client = new HostClient(fakeHost, { outbox: { load: () => [], save: () => {} }, cache: null, demo: null });
  activeClient = client;
  const port = makeProvidersPort();
  host = document.createElement("div");
  host.style.width = "1080px";
  host.style.minHeight = "100vh";
  document.body.appendChild(host);
  root = createRoot(host);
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
  await waitFrames();
  const setDraft = (value: string) =>
    act(() => {
      const field = host!.querySelector<HTMLTextAreaElement>('[data-testid="visual-composer-input"]')!;
      Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")?.set?.call(field, value);
      field.dispatchEvent(new Event("input", { bubbles: true }));
    });
  const primary = () => host!.querySelector<HTMLButtonElement>("[data-composer-primary-action]")!;

  // Empty composer: two controls on the right ([Dictate] and [Live]), never three.
  expect([...(host.querySelector('[data-chat-composer-actions="right"]')?.querySelectorAll("button") ?? [])].length).toBe(2);
  expect(primary().getAttribute("data-action-state")).toBe("live");
  const emptyRect = primary().getBoundingClientRect();
  // Typed composer: the same slot morphs to Send with no horizontal shift.
  setDraft("Check the failing mobile build and summarize the diff.");
  await waitFrames();
  expect(primary().getAttribute("data-action-state")).toBe("send-ready");
  const typedRect = primary().getBoundingClientRect();
  expect(Math.abs(typedRect.left - emptyRect.left)).toBeLessThanOrEqual(0.5);
  expect(Math.abs(typedRect.width - 28)).toBeLessThanOrEqual(0.5);
  setDraft("");
  await waitFrames();

  await act(async () => {
    await startLiveVoiceSession({ scopeKey: "thr-visual", mode: "thread_live", threadId: "thr-visual", contextLabel: "Live Voice Orb Redesign" });
  });
  act(() => setLiveVoicePresentation("docked"));
  await expect.poll(() => host?.querySelector("[data-live-voice-orb-dock]") !== null).toBe(true);
  // The person types a draft, and only then speech arrives: spoken words go to the pill, never into the draft.
  setDraft("Great, send a quick note to the release checklist once CI turns green.");
  act(() => {
    FakeSocket.instances[0]?.emit({ type: "transcript_done", sessionId: "live-morph-1", turnId: 1, role: "user", text: "What is happening in the other thread right now?" });
  });
  await expect.poll(() => host?.querySelector("[data-live-voice-preview]")?.textContent ?? "").toContain("thread right now?");
  expect(host.querySelector<HTMLTextAreaElement>('[data-testid="visual-composer-input"]')?.value).toBe("Great, send a quick note to the release checklist once CI turns green.");
  expect(primary().getAttribute("data-action-state")).toBe("send-ready");
  expect(Math.abs(primary().getBoundingClientRect().left - emptyRect.left)).toBeLessThanOrEqual(0.5);
});

it("Settings lists Gemini Live only on a host whose v2 descriptor offers it", async () => {
  await page.viewport(900, 1400);
  setWebLocaleForTest("en");
  (window as { goat2Host?: unknown }).goat2Host = { wsUrl: "ws://127.0.0.1:47123/ws", token: "ui-token" };
  // The v2 wire is behind its rollout switch; this is a browser that has it on.
  localStorage.setItem("goat2:live-v2", "1");
  const liveV2 = { transports: ["gemini_pcm", "local_stt"], providers: ["gemini", "local"], canType: true, canSaveSummary: false, workScopes: ["thread"], playbackFeedback: true, observations: [] };
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL) => {
    const url = String(input);
    if (url.endsWith("/api/speech/live/v2/capabilities")) return json(liveV2);
    if (url.endsWith("/api/speech/live/capabilities")) return json(liveVoice);
    if (url.endsWith("/api/speech/status")) return json({ backendAttached: true, state: "ready", accelerator: { gpuAvailable: false, activeBackend: { kind: "cpu" }, fallbackActive: false, recentCrashCount: 0 }, activeSessions: 0, models: [], liveVoice });
    return json({});
  }));
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
  act(() => root?.render(createElement(VoiceSettingsMain)));
  // Ask the host again: the descriptor comes from the host's v2 capabilities route.
  await expect.poll(() => host?.querySelector("[data-voice-live-refresh]") !== null).toBe(true);
  act(() => host?.querySelector<HTMLButtonElement>("[data-voice-live-refresh]")?.click());
  await expect.poll(() => host?.querySelector("[data-voice-live-gemini]")?.textContent ?? "").toContain("Gemini Live (Google API key, billed)");
  // "Auto" stays the default: a paid provider is the person's explicit choice.
  expect(host.querySelector<HTMLSelectElement>("[data-voice-live-transport-select]")?.value).toBe("auto");
});

// ---------------------------------------------------------------------------
// Live panel, cards, approval, pill and the state contract, in a workspace-like frame
// ---------------------------------------------------------------------------

const KO_QUESTION = "지금 실행 중인 스레드 뭐 있어? 그리고 번들 점검 결과를 PR 설명에 붙여줄 수 있는지도 알려줘.";
const KO_REPLY = [
  "지금 세 개가 돌고 있어요.",
  " 모바일 라이브 수정은 GOAT Dev iPhone에서 Release Hermes 빌드로 테스트 중이고, 번들 점검은 방금 끝났어요.",
  " 엔트리 번들은 예산 안에 들어왔고 첫 화면 경로도 여유가 남았어요.",
  " 나머지 하나는 goat2 브랜치에 병합하기 전에 확인이 필요해요.",
  " 자막 조립은 이제 한 번 말한 내용을 끝까지 한 덩어리로 보여 주고, 한국어는 어절 단위로만 줄이 바뀌어요.",
  " 조사도 앞말에 그대로 붙어 있어서 PR을, main에, 3개처럼 읽혀요.",
  " 위로 스크롤하면 화면이 따라 내려오지 않고, 다시 말을 시작하면 최근 대화로 돌아와요.",
  " 번들 점검 결과는 PR 설명에 붙일 수 있어요.",
  " 다만 스레드에 메시지를 보내는 일은 화면에서 한 번 확인해 주셔야 해요.",
];
const EN_QUESTION = "Great. Also tell me what the release checklist still needs before the cut.";
const EN_REPLY = [
  "The release checklist has three open items.",
  " The mobile Live fix needs its Release Hermes simulator proof on the final head, the web entry bundle check has to pass with margin, and the independent review must come back with no blocking findings.",
  " Nothing else is waiting on you right now.",
];

interface FakePeerHandle {
  readonly fire: (payload: Record<string, unknown>) => void;
  readonly sent: string[];
}

function installFakeOpenAiPeer(): FakePeerHandle {
  const sent: string[] = [];
  let onMessage: ((ev: MessageEvent) => void) | null = null;
  vi.stubGlobal(
    "RTCPeerConnection",
    class {
      ontrack: unknown = null;
      createDataChannel() {
        return {
          readyState: "open",
          close: () => {},
          send: (data: string) => sent.push(data),
          set onopen(fn: (() => void) | null) {
            if (fn) fn();
          },
          set onmessage(fn: ((ev: MessageEvent) => void) | null) {
            onMessage = fn;
          },
        };
      }
      addTrack() {}
      async createOffer() {
        return { type: "offer", sdp: "v=0\r\na=offer\r\n" };
      }
      async setLocalDescription() {}
      async setRemoteDescription() {}
      close() {}
    },
  );
  Object.defineProperty(navigator, "mediaDevices", {
    configurable: true,
    value: { getUserMedia: async () => ({ getAudioTracks: () => [{ stop: () => {}, enabled: true }], getTracks: () => [{ stop: () => {} }] }) },
  });
  return { fire: (payload) => onMessage?.({ data: JSON.stringify(payload) } as MessageEvent), sent };
}

const byokCaps = {
  ...liveVoice,
  transports: liveVoice.transports.map((entry) => (entry.transport === "byok_realtime" ? { ...entry, available: true, reason: undefined, byokProviders: ["openai"] } : entry)),
};

/** A workspace-like frame: a sidebar of clickable threads, the main well with a thread and its composer, and the Live shell at the root. */
function WorkspaceHarness({ client, threads, onOpened }: { readonly client: HostClient; readonly threads: ReadonlyArray<{ id: string; title: string }>; readonly onOpened: (id: string) => void }) {
  const [activeId, setActiveId] = useState(threads[0]?.id ?? null);
  const open = (id: string) => {
    setActiveId(id);
    onOpened(id);
  };
  const active = threads.find((thread) => thread.id === activeId) ?? null;
  return (
    <div style={{ position: "fixed", inset: 0, display: "flex", backgroundColor: "var(--surface-sidebar)", color: "var(--fg-primary)", fontFamily: "var(--font-sans)" }}>
      <nav aria-label="Threads" style={{ width: 264, flex: "none", padding: "52px 8px 8px", display: "flex", flexDirection: "column", gap: 2 }}>
        {threads.map((thread) => (
          <button
            key={thread.id}
            type="button"
            data-harness-thread={thread.id}
            aria-current={thread.id === activeId ? "true" : undefined}
            onClick={() => open(thread.id)}
            style={{
              height: 32,
              padding: "0 10px",
              border: 0,
              borderRadius: 8,
              textAlign: "start",
              font: "inherit",
              fontSize: 13,
              color: "var(--fg-primary)",
              backgroundColor: thread.id === activeId ? "var(--surface-row-selected)" : "transparent",
              overflow: "hidden",
              textOverflow: "ellipsis",
              whiteSpace: "nowrap",
              cursor: "pointer",
            }}
          >
            {thread.title}
          </button>
        ))}
      </nav>
      <div style={{ position: "relative", flex: 1, minWidth: 0 }}>
        <div
          data-main-well=""
          style={{ position: "absolute", top: 40, right: 0, bottom: 0, left: 0, display: "flex", flexDirection: "column", backgroundColor: "var(--surface-well)", borderTop: "1px solid var(--well-rim)", borderLeft: "1px solid var(--well-rim)", borderTopLeftRadius: 14, borderBottomLeftRadius: 14, overflow: "clip" }}
        >
          <div data-harness-active-title="" style={{ padding: "14px 24px 0", fontSize: 13, fontWeight: 500 }}>
            {active?.title}
          </div>
          <div style={{ flex: 1, minHeight: 0, padding: "16px 24px", display: "flex", flexDirection: "column", gap: 14, maxWidth: 760, width: "100%", margin: "0 auto", boxSizing: "border-box" }}>
            <div style={{ alignSelf: "flex-end", maxWidth: "74%", padding: "10px 14px", borderRadius: 14, backgroundColor: "var(--surface-user-bubble)", border: "1px solid var(--border-subtle)", fontSize: 14, lineHeight: "22px" }}>
              Keep working on this thread while I talk to GOAT about the release.
            </div>
            <div style={{ fontSize: 14, lineHeight: "22px" }}>
              The Live panel sits beside the thread. Nothing covers the workspace, so threads, the composer and the sidebar stay usable during the call.
            </div>
          </div>
          <div style={{ maxWidth: 760, width: "100%", margin: "0 auto", padding: "0 24px 20px", boxSizing: "border-box" }}>
            <textarea aria-label="Message" data-testid="workspace-composer" placeholder="Ask for follow-up changes" rows={2} style={{ width: "100%", boxSizing: "border-box", resize: "none", borderRadius: 14, border: "1px solid var(--border-bevel-inner)", background: "var(--surface-bevel-inner)", color: "var(--fg-primary)", padding: "10px 14px", fontSize: 14, lineHeight: "22px", fontFamily: "inherit" }} />
          </div>
        </div>
      </div>
      <LiveVoiceWorkspaceShell client={client} activeThreadId={activeId} activeBotId={null} activeBotName={null} workspaceBlocked={false} onOpenVoiceSettings={() => {}} onOpenThread={open} />
    </div>
  );
}

const blocks = () => [...document.querySelectorAll<HTMLElement>("[data-live-utterance]")];
const scroller = () => document.querySelector<HTMLElement>("[data-live-voice-captions]")!;

for (const theme of ["light", "dark"] as const) {
  it(theme + ": the Live panel keeps the workspace usable, renders one block per utterance, shows work as cards and collapses to a pill", async () => {
    await page.viewport(1440, 900);
    document.documentElement.classList.toggle("dark", theme === "dark");
    document.documentElement.style.colorScheme = theme;
    setWebLocaleForTest("en");
    writeLiveVoicePreferences({ ...DEFAULT_LIVE_VOICE_PREFERENCES, liveTransport: "byok_realtime" });
    (window as { goat2Host?: unknown }).goat2Host = { wsUrl: "ws://127.0.0.1:47123/ws", token: "ui-token" };
    FakeSocket.instances = [];
    vi.stubGlobal("WebSocket", FakeSocket);
    const peer = installFakeOpenAiPeer();
    let holdNextStart: Promise<void> | null = null;
    let starts = 0;
    vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input);
      if (url.endsWith("/api/speech/live/capabilities")) return json(byokCaps);
      if (url.endsWith("/api/speech/live/sessions")) {
        starts += 1;
        if (holdNextStart) await holdNextStart;
        return json({ sessionId: "live-panel-" + theme + "-" + starts, mode: "thread_live", transport: "byok_realtime", state: "listening", turnId: 1, sdpAnswer: "v=0\r\na=answer\r\n", voices: ["marin"], authPolicy: "explicit_api_key_only", consumerOauthProxyingAllowed: false }, 201);
      }
      if (url.endsWith("/auth/ws-ticket")) return json({ ticket: "t-panel" });
      return json({ ok: true });
    }));

    const fakeHost = new FakeHost(demoWorld());
    activeFakeHost = fakeHost;
    const client = new HostClient(fakeHost, { outbox: { load: () => [], save: () => {} }, cache: null, demo: null });
    activeClient = client;
    await expect.poll(() => Object.keys(client.getSnapshot().state.cards).length).toBeGreaterThan(2);
    const threads = Object.values(client.getSnapshot().state.cards)
      .filter((card) => !card.archivedAt)
      .slice(0, 6)
      .map((card) => ({ id: card.id, title: card.title || card.id }));
    const [first, second, third] = threads as [typeof threads[number], typeof threads[number], typeof threads[number]];
    const commandSpy = vi.spyOn(client, "command").mockResolvedValue({ ok: true } as never);
    const opened: string[] = [];

    host = document.createElement("div");
    document.body.appendChild(host);
    root = createRoot(host);
    act(() =>
      root?.render(
        <V1I18n>
          <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
            <WorkspaceHarness client={client} threads={threads} onOpened={(id) => opened.push(id)} />
          </HostProvider>
        </V1I18n>,
      ),
    );

    await act(async () => {
      await startLiveVoiceSession({ scopeKey: first.id, mode: "thread_live", threadId: first.id, contextLabel: first.title });
    });
    await expect.poll(() => document.querySelector("[data-live-voice-panel]") !== null).toBe(true);
    const panel = document.querySelector<HTMLElement>("[data-live-voice-panel]")!;

    // A side panel, not a modal: 400px at the right, no scrim, and at 1440px the main well makes room for it.
    await settleAnimations();
    const panelRect = panel.getBoundingClientRect();
    expect(Math.round(panelRect.width)).toBe(400);
    expect(Math.round(window.innerWidth - panelRect.right)).toBe(8);
    expect(panel.tagName).toBe("ASIDE");
    expect(document.querySelector("[aria-modal='true'], .goat2-live-orb-stage-wrap")).toBeNull();
    const well = document.querySelector<HTMLElement>("[data-main-well]")!;
    expect(getComputedStyle(well).marginRight).toBe("408px");
    expect(well.getBoundingClientRect().right).toBeLessThanOrEqual(panelRect.left);
    // Empty state: invites speech and offers typed examples on a route that can take typed input.
    expect(panel.querySelector("[data-live-voice-empty]")?.textContent).toContain("Say something");
    await settleAnimations();
    await page.screenshot({ path: SHOT_DIR + "/10-panel-empty-" + theme + ".png" });

    // The quick menu: voice, speaker, settings and the connection as one read-only line (no transport badge in chrome).
    await userEvent.click(panel.querySelector<HTMLElement>("[data-live-voice-menu]")!);
    await expect.poll(() => document.querySelector("[data-live-voice-connection]")?.textContent ?? "").toContain("Connection: API key");
    expect(document.querySelector("[data-live-voice-speaker]")?.textContent).toBe("Mute speaker");
    expect(panel.textContent).not.toMatch(/BYOK|WebRTC|Composable/);
    await settleAnimations();
    await page.screenshot({ path: SHOT_DIR + "/10a-panel-quick-menu-" + theme + ".png" });
    // Escape closes the menu first; the panel stays open and the call keeps running.
    await userEvent.keyboard("{Escape}");
    await expect.poll(() => document.querySelector("[data-live-voice-connection]")).toBeNull();
    expect(document.querySelector("[data-live-voice-panel]")).not.toBeNull();
    expect(getLiveVoiceSnapshot().presentation).toBe("expanded");
    // The target menu offers following the open thread and the recent threads.
    await userEvent.click(panel.querySelector<HTMLElement>("[data-live-voice-context]")!);
    await expect.poll(() => document.querySelector('[data-live-target="follow"]')?.textContent ?? "").toContain("Follow the thread I open");
    expect(document.querySelector('[data-live-target="' + second.id + '"]')?.textContent).toContain(second.title);
    await userEvent.keyboard("{Escape}");
    await expect.poll(() => document.querySelector('[data-live-target="follow"]')).toBeNull();

    // Typing goes into the live conversation as the person's own words (this route can take typed input).
    act(() => panel.querySelector<HTMLElement>("[data-live-voice-type]")?.click());
    const typeInput = await vi.waitFor(() => {
      const node = panel.querySelector<HTMLInputElement>("[data-live-voice-type-input]");
      if (!node) throw new Error("the typed-input field did not open");
      return node;
    });
    expect(document.activeElement).toBe(typeInput);
    await userEvent.fill(typeInput, "안녕, 들려?");
    await userEvent.keyboard("{Enter}");
    await expect.poll(() => blocks().map((block) => block.textContent)).toEqual(["You안녕, 들려?"]);
    // Escape leaves typing; a second Escape would collapse, never end the call.
    await userEvent.keyboard("{Escape}");
    await expect.poll(() => panel.querySelector("[data-live-voice-type-input]")).toBeNull();
    expect(document.querySelector("[data-live-voice-panel]")).not.toBeNull();

    // The workspace behind the panel is fully usable: a thread opens with one click while the call runs.
    const secondRow = document.querySelector<HTMLElement>('[data-harness-thread="' + second.id + '"]')!;
    const rowRect = secondRow.getBoundingClientRect();
    expect(document.elementFromPoint(rowRect.left + 20, rowRect.top + 10)).toBe(secondRow);
    act(() => secondRow.click());
    expect(opened).toEqual([second.id]);
    expect(getLiveVoiceSnapshot().sessionId).not.toBeNull();
    // Follow mode: the call now looks at the thread the person opened, and says so in the transcript.
    await expect.poll(() => document.querySelector("[data-live-marker='target_changed']")?.textContent ?? "").toContain(second.title);
    expect(getLiveVoiceSnapshot().activeThreadId).toBe(second.id);

    // A 30 second mixed Korean and English exchange. The person's late transcription arrives inside the reply.
    const fire = (payload: Record<string, unknown>) => act(() => peer.fire(payload));
    fire({ type: "input_audio_buffer.speech_started", item_id: "u1" });
    fire({ type: "response.created", response: { id: "r1" } });
    fire({ type: "response.output_audio_transcript.delta", response_id: "r1", item_id: "a1", content_index: 0, delta: KO_REPLY[0] });
    fire({ type: "conversation.item.input_audio_transcription.completed", item_id: "u1", transcript: KO_QUESTION });
    fire({ type: "response.function_call_arguments.done", call_id: "call-list", name: "list_active_threads", arguments: "{}" });
    for (const sentence of KO_REPLY.slice(1)) {
      // Token-sized deltas: every eojeol arrives on its own, as a realtime transport sends it.
      for (const token of sentence.match(/\s*\S+/g) ?? []) {
        fire({ type: "response.output_audio_transcript.delta", response_id: "r1", item_id: "a1", content_index: 0, delta: token });
      }
    }
    fire({ type: "response.output_audio_transcript.done", response_id: "r1", item_id: "a1", content_index: 0, transcript: KO_REPLY.join("") });
    fire({ type: "response.done", response: { id: "r1", status: "completed" } });
    fire({ type: "input_audio_buffer.speech_started", item_id: "u2" });
    fire({ type: "conversation.item.input_audio_transcription.completed", item_id: "u2", transcript: EN_QUESTION });
    fire({ type: "response.created", response: { id: "r2" } });
    for (const sentence of EN_REPLY) {
      for (const token of sentence.match(/\s*\S+/g) ?? []) {
        fire({ type: "response.output_audio_transcript.delta", response_id: "r2", item_id: "a2", content_index: 0, delta: token });
      }
    }
    fire({ type: "response.function_call_arguments.done", call_id: "call-send", name: "steer_current_thread", arguments: JSON.stringify({ text: "번들 점검 결과를 PR 설명에 붙여줘" }) });
    await expect.poll(() => blocks().length).toBe(5);
    await expect.poll(() => blocks()[4]?.textContent ?? "").toContain("Nothing else is waiting on you right now.");

    // One utterance is one block, in the order it was said, however many deltas carried it.
    const [, koUser, koReply, enUser, enReply] = blocks() as [HTMLElement, HTMLElement, HTMLElement, HTMLElement, HTMLElement];
    expect([koUser, koReply, enUser, enReply].map((block) => block.getAttribute("data-role"))).toEqual(["user", "assistant", "user", "assistant"]);
    expect(koUser.textContent).toContain(KO_QUESTION);
    expect(koReply.textContent).toContain("조사도 앞말에 그대로 붙어 있어서 PR을, main에, 3개처럼 읽혀요.");
    // A long reply breaks into paragraphs at sentence ends, inside the same block.
    expect(koReply.querySelectorAll(".goat2-live-utterance-paragraph").length).toBeGreaterThanOrEqual(2);
    // Korean wraps by eojeol (keep-all scoped to ko); English keeps normal wrapping.
    expect(koReply.getAttribute("lang")).toBe("ko");
    expect(getComputedStyle(koReply).wordBreak).toBe("keep-all");
    expect(enReply.getAttribute("lang")).toBe("en");
    expect(getComputedStyle(enReply).wordBreak).toBe("normal");
    expect(getComputedStyle(koReply).textAlign).toBe("start");
    // The person's bubble sits at the end side; GOAT's prose spans the column.
    expect(koUser.getBoundingClientRect().right).toBeGreaterThan(koReply.getBoundingClientRect().left + 300);
    // The transcript is a log the screen reader does not read over the audio.
    expect(scroller().getAttribute("role")).toBe("log");
    expect(scroller().getAttribute("aria-live")).toBe("off");

    // Work is visible: the thread check is one card; the send waits on screen with the exact text.
    const searchCard = document.querySelector<HTMLElement>('[data-live-activity="thread_search"]')!;
    expect(searchCard.getAttribute("data-live-activity-state")).toBe("done");
    const approval = document.querySelector<HTMLElement>("[data-live-voice-confirm-card]")!;
    expect(approval.textContent).toContain(second.title);
    expect(approval.querySelector("[data-live-voice-confirm-text]")?.textContent).toBe("번들 점검 결과를 PR 설명에 붙여줘");
    expect(commandSpy).not.toHaveBeenCalled();
    expect(document.querySelector("[data-live-voice-status]")?.textContent).toContain("Waiting for your OK");

    // Auto-scroll yields: scrolling up keeps the viewport still while words keep arriving, and one click returns.
    const log = scroller();
    await expect.poll(() => log.scrollHeight - log.clientHeight - log.scrollTop).toBeLessThanOrEqual(24);
    act(() => {
      // A person's scroll arrives with input (wheel, key, pointer). A bare scrollTop write in the frame after an
      // automatic pin reads as that pin's own scroll (stickToBottom.ts) and would be ignored on a slow frame.
      log.dispatchEvent(new WheelEvent("wheel", { deltaY: -400, bubbles: true }));
      log.scrollTop = 0;
      log.dispatchEvent(new Event("scroll"));
    });
    fire({ type: "response.output_audio_transcript.delta", response_id: "r2", item_id: "a2", content_index: 0, delta: " One more thing: the pill keeps the call one click away." });
    await expect.poll(() => document.querySelector("[data-live-voice-jump]") !== null).toBe(true);
    expect(log.scrollTop).toBe(0);
    expect(document.querySelector("[data-live-voice-jump]")?.textContent).toContain("Needs your OK");
    await settleAnimations();
    await page.screenshot({ path: SHOT_DIR + "/11a-panel-scrolled-up-jump-" + theme + ".png" });
    act(() => document.querySelector<HTMLElement>("[data-live-voice-jump]")?.click());
    await expect.poll(() => log.scrollHeight - log.clientHeight - log.scrollTop).toBeLessThanOrEqual(24);
    await expect.poll(() => document.querySelector("[data-live-voice-jump]")).toBeNull();

    updateLiveVoiceAudioLevels(0.1, 0.6);
    await settleAnimations();
    await page.screenshot({ path: SHOT_DIR + "/11-panel-transcript-cards-approval-" + theme + ".png" });

    // Approving sends exactly the shown text to the thread the card names, once, and the same card records it.
    act(() => document.querySelector<HTMLElement>("[data-live-voice-confirm-approve]")?.click());
    await expect.poll(() => commandSpy.mock.calls.length).toBe(1);
    expect(commandSpy).toHaveBeenCalledWith(expect.objectContaining({ type: "send_input", threadId: second.id, text: "번들 점검 결과를 PR 설명에 붙여줘" }));
    await expect.poll(() => document.querySelector('[data-live-activity="thread_send"]')?.getAttribute("data-live-activity-state")).toBe("done");
    await expect.poll(() => document.querySelector('[data-live-activity="thread_send"]')?.textContent ?? "").toContain("Sent to " + second.title);

    // The search card opens to its rows; a row previews the thread, and opening it keeps the call running.
    act(() => searchCard.querySelector<HTMLElement>("button")?.click());
    const threadRow = searchCard.querySelector<HTMLElement>("[data-live-thread-row]")!;
    act(() => threadRow.click());
    const preview = document.querySelector<HTMLElement>("[data-live-thread-preview]")!;
    expect(preview.getBoundingClientRect().right).toBeLessThanOrEqual(panel.getBoundingClientRect().left);
    await settleAnimations();
    await page.screenshot({ path: SHOT_DIR + "/12-panel-thread-preview-" + theme + ".png" });
    act(() => preview.querySelector<HTMLElement>("[data-live-preview-open]")?.click());
    expect(opened.length).toBe(2);
    expect(getLiveVoiceSnapshot().sessionId).not.toBeNull();
    expect(document.querySelector("[data-live-voice-panel]")).not.toBeNull();

    // Escape collapses to the pill and never ends the call; the thread list is still one click away.
    act(() => document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true })));
    await expect.poll(() => document.querySelector("[data-live-voice-orb-dock]") !== null).toBe(true);
    expect(document.querySelector("[data-live-voice-panel]")).toBeNull();
    expect(getLiveVoiceSnapshot().sessionId).not.toBeNull();
    expect(getComputedStyle(well).marginRight).toBe("0px");
    const pill = document.querySelector<HTMLElement>("[data-live-voice-orb-dock]")!;
    const pillRect = pill.getBoundingClientRect();
    expect(Math.round(pillRect.height)).toBe(44);
    expect(pillRect.width).toBeGreaterThanOrEqual(240);
    expect(pillRect.width).toBeLessThanOrEqual(340);
    expect(pillRect.right).toBeLessThanOrEqual(window.innerWidth - 8);
    // The pill's one line keeps the newest words.
    expect(pill.querySelector("[data-live-voice-preview]")?.textContent).toContain("one click away.");
    const thirdRow = document.querySelector<HTMLElement>('[data-harness-thread="' + third.id + '"]')!;
    act(() => thirdRow.click());
    expect(opened.at(-1)).toBe(third.id);
    expect(document.querySelector("[data-harness-active-title]")?.textContent).toBe(third.title);
    const composer = document.querySelector<HTMLTextAreaElement>('[data-testid="workspace-composer"]')!;
    act(() => {
      Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")?.set?.call(composer, "Send the checklist once CI is green.");
      composer.dispatchEvent(new Event("input", { bubbles: true }));
    });
    // Spoken words never enter a text composer.
    expect(composer.value).toBe("Send the checklist once CI is green.");
    await settleAnimations();
    await page.screenshot({ path: SHOT_DIR + "/13-pill-docked-with-thread-" + theme + ".png" });

    // The pill drags, and a click (no drag) opens the panel again.
    const handle = pill.querySelector<HTMLElement>("[data-live-voice-drag-handle]")!;
    const handleRect = handle.getBoundingClientRect();
    const before = pill.style.transform;
    act(() => {
      handle.dispatchEvent(new PointerEvent("pointerdown", { pointerId: 1, clientX: handleRect.left + 20, clientY: handleRect.top + 14, bubbles: true }));
      handle.dispatchEvent(new PointerEvent("pointermove", { pointerId: 1, clientX: handleRect.left - 120, clientY: handleRect.top + 80, bubbles: true }));
      handle.dispatchEvent(new PointerEvent("pointerup", { pointerId: 1, clientX: handleRect.left - 120, clientY: handleRect.top + 80, bubbles: true }));
    });
    expect(pill.style.transform).not.toBe(before);
    act(() => setLiveVoicePresentation("expanded"));
    await expect.poll(() => document.querySelector("[data-live-voice-panel]") !== null).toBe(true);

    // A dropped socket never removes the UI: a banner says the call is reconnecting and the conversation stays.
    let release: () => void = () => {};
    holdNextStart = new Promise<void>((resolve) => (release = resolve));
    act(() => FakeSocket.instances.at(-1)?.onclose?.());
    await expect.poll(() => document.querySelector("[data-live-voice-reconnecting]")?.textContent ?? "").toContain("Reconnecting");
    expect(blocks().length).toBeGreaterThanOrEqual(4);
    await settleAnimations();
    await page.screenshot({ path: SHOT_DIR + "/14-panel-reconnecting-" + theme + ".png" });
    holdNextStart = null;
    act(() => release());
    await expect.poll(() => document.querySelector("[data-live-marker='reconnected']") !== null).toBe(true);
    expect(document.querySelector("[data-live-voice-reconnecting]")).toBeNull();

    // End from the panel keeps the transcript (through the workspace shell); closing removes the call.
    act(() => document.querySelector<HTMLElement>("[data-live-voice-panel] [data-live-voice-stop]")?.click());
    await expect.poll(() => document.querySelector("[data-live-voice-terminal='ended']")?.textContent ?? "").toContain("Call ended");
    expect(blocks().length).toBeGreaterThanOrEqual(4);
    expect(getLiveVoiceSnapshot().sessionId).toBeNull();
    await settleAnimations();
    await page.screenshot({ path: SHOT_DIR + "/15-panel-ended-" + theme + ".png" });
    act(() => document.querySelector<HTMLElement>('[data-live-voice-recovery="close"]')?.click());
    await expect.poll(() => document.querySelector("[data-live-voice-panel]")).toBeNull();
    expect(document.documentElement.hasAttribute("data-live-panel")).toBe(false);
  });
}

it("a failed call says why and what to do, in Korean, and a narrow window overlays the panel", async () => {
  await page.viewport(1024, 760);
  document.documentElement.classList.remove("dark");
  document.documentElement.style.colorScheme = "light";
  // Korean loads on first use and the panel shows English until it arrives (src/i18n/index.ts): wait for the catalog.
  await loadWebLocale("ko");
  setWebLocaleForTest("ko");
  writeLiveVoicePreferences({ ...DEFAULT_LIVE_VOICE_PREFERENCES, liveTransport: "composable_pipeline" });
  (window as { goat2Host?: unknown }).goat2Host = { wsUrl: "ws://127.0.0.1:47123/ws", token: "ui-token" };
  FakeSocket.instances = [];
  vi.stubGlobal("WebSocket", FakeSocket);
  installFakeMicrophone();
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL) => {
    const url = String(input);
    if (url.endsWith("/api/speech/live/capabilities")) return json(liveVoice);
    if (url.endsWith("/api/speech/live/sessions")) return json({ sessionId: "live-ko-1", mode: "thread_live", transport: "composable_pipeline", state: "listening", turnId: 1, voices: ["marin"], authPolicy: "local_only", consumerOauthProxyingAllowed: false }, 201);
    if (url.endsWith("/auth/ws-ticket")) return json({ ticket: "t-ko" });
    return json({ ok: true });
  }));
  const fakeHost = new FakeHost(demoWorld());
  activeFakeHost = fakeHost;
  const client = new HostClient(fakeHost, { outbox: { load: () => [], save: () => {} }, cache: null, demo: null });
  activeClient = client;
  await expect.poll(() => Object.keys(client.getSnapshot().state.cards).length).toBeGreaterThan(1);
  const threads = Object.values(client.getSnapshot().state.cards).slice(0, 4).map((card) => ({ id: card.id, title: card.title || card.id }));
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
  act(() =>
    root?.render(
      <V1I18n>
        <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
          <WorkspaceHarness client={client} threads={threads} onOpened={() => {}} />
        </HostProvider>
      </V1I18n>,
    ),
  );
  await act(async () => {
    await startLiveVoiceSession({ scopeKey: threads[0]!.id, mode: "thread_live", threadId: threads[0]!.id, contextLabel: threads[0]!.title });
  });
  await expect.poll(() => document.querySelector("[data-live-voice-panel]") !== null).toBe(true);
  // Below 1280px the panel overlays: the well keeps its width, and the on-device route offers "write in thread".
  expect(getComputedStyle(document.querySelector<HTMLElement>("[data-main-well]")!).marginRight).toBe("0px");
  expect(document.querySelector("[data-live-voice-type]")?.textContent).toContain("스레드에 쓰기");
  expect(document.querySelector("[data-live-voice-stop]")?.textContent).toContain("종료");
  const socket = FakeSocket.instances[0]!;
  act(() => {
    socket.emit({ type: "transcript_delta", sessionId: "live-ko-1", turnId: 1, role: "user", delta: "오늘" });
    socket.emit({ type: "transcript_delta", sessionId: "live-ko-1", turnId: 1, role: "user", delta: "오늘 배포 전에" });
    socket.emit({ type: "transcript_done", sessionId: "live-ko-1", turnId: 1, role: "user", text: "오늘 배포 전에 테스트 돌려줘" });
  });
  await expect.poll(() => blocks().map((block) => block.textContent)).toEqual(["나오늘 배포 전에 테스트 돌려줘"]);
  // An interrupted reply keeps what was shown and says where it was cut.
  act(() => {
    socket.emit({ type: "transcript_delta", sessionId: "live-ko-1", turnId: 1, role: "assistant", delta: "지금 세 개의 스레드가 실행 중이고 " });
    socket.emit({ type: "barge_in_ack", sessionId: "live-ko-1", cancelledTurnId: 1, activeTurnId: 2, reason: "user_interrupt" });
  });
  await expect.poll(() => document.querySelector("[data-live-cut]")?.textContent ?? "").toBe("여기서 끊김");
  expect(blocks()[1]?.getAttribute("data-state")).toBe("interrupted");
  expect(document.querySelector("[data-live-voice-status]")?.textContent).toContain("멈췄어요. 말해보세요.");
  await settleAnimations();
  await page.screenshot({ path: SHOT_DIR + "/16a-panel-interrupted-ko-narrow.png" });
  act(() => socket.emit({ type: "error", sessionId: "live-ko-1", code: "transcription_failed", message: "whisper worker exited (signal 9)" }));
  await expect.poll(() => document.querySelector("[data-live-voice-error]")?.textContent ?? "").toContain("음성 서비스에 문제가 생겼어요.");
  // The raw host message is detail, never the headline; the conversation is still on screen.
  expect(document.querySelector("[data-live-voice-error]")?.textContent).not.toContain("whisper");
  expect(document.querySelector("[data-live-voice-error-detail]")?.textContent).toBe("whisper worker exited (signal 9)");
  expect(blocks().length).toBe(2);
  expect(document.querySelector('[data-live-voice-recovery="retry"]')?.textContent).toBe("다시 시도");
  await settleAnimations();
  await page.screenshot({ path: SHOT_DIR + "/16-panel-error-ko-narrow.png" });
});
