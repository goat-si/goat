// @vitest-environment jsdom
import "./goatBotScreenTestHarness";
import type { BotProfile } from "@goat/contracts";
import { act } from "react";
import { afterEach, beforeEach, expect, it, vi } from "vite-plus/test";

vi.mock("./useGoatBotSettingsSheet", () => ({ useGoatBotSettingsSheet: () => undefined }));
vi.mock("./GoatBotHeroFace", () => ({ GoatBotHeroFace: () => null }));
vi.mock("../../state/entities", () => ({ useThreadShell: () => null }));
vi.mock("../../state/use-thread-detail", () => ({ useThreadVisibleTurnItems: () => [] }));
vi.mock("./useMobileGoatBotHomeMode", () => ({ useMobileGoatBotHomeMode: () => ({ botRef: null }) }));
vi.mock("../../i18n/I18nProvider", () => ({ useFormattingLocale: () => "en-US" }));
vi.mock("../../state/environments", () => ({
  useEnvironments: () => ({
    isReady: true,
    networkStatus: "online",
    presentationById: new Map(),
    environments: [{ environmentId: "env-studio", label: "mac-studio" }],
  }),
}));
vi.mock("../../state/presentation", async () => {
  const { Atom } = await import("effect/reactivity");
  return { environmentPresentations: { providersByEnvironmentAtom: Atom.make(new Map()) } };
});
vi.mock("./useMobileBotModelPolicy", async () => {
  const { policyThreadFacts } = await import("@goat/client-runtime/goat2/bot-model-policy");
  return {
    useMobileBotModelPolicy: () => ({
      supported: true,
      facts: policyThreadFacts([]),
      replyOverride: vi.fn(async () => ({ ok: true })),
      resend: vi.fn(async () => ({ ok: true })),
    }),
    useMobileBotBackups: () => ({
      loaded: true,
      backups: { supported: true, botSelection: null, approvedFallbacks: [] },
      save: vi.fn(),
    }),
  };
});

vi.hoisted(() => {
  (globalThis as { __goatBotRealModelPolicy?: boolean }).__goatBotRealModelPolicy = true;
});

import { bot, composer, render, screenSession, setupComposer } from "./goatBotScreenTestHarness";
import { GoatBotScreen } from "./GoatBotScreen";

const scout = {
  botId: "scout",
  name: "Scout",
  role: "member",
  color: null,
  avatar: null,
  environmentId: "env-studio",
  sessionThreadId: "t-scout",
  state: "active",
} as unknown as BotProfile;

beforeEach(() => {
  vi.useFakeTimers();
  setupComposer();
  screenSession.rows = [bot];
  screenSession.availability = "ready";
  screenSession.historyLoading = false;
  screenSession.historySyncing = false;
  screenSession.historyFailed = false;
  screenSession.homeConnected = true;
  screenSession.refusedBy = null;
  screenSession.environmentId = "env-studio";
  screenSession.threadId = "t-main";
});

afterEach(() => {
  vi.useRealTimers();
});

it("uses KeyboardAvoidingView behavior='padding' so keyboard dismissal during reconnect never leaves a stuck dark bottom void", async () => {
  const view = await render(<GoatBotScreen visible />);
  try {
    const kav = view.container.querySelector('[data-testid="goat-bot-kav"]');
    expect(kav?.getAttribute("data-behavior")).toBe("padding");
  } finally {
    await view.unmount();
  }
});

it("omits the layout-shifting top connecting banner and member connecting dock, showing a delayed zero-shift horizontal loading sweep below cached chat", async () => {
  screenSession.availability = "connecting";
  screenSession.homeConnected = false;
  composer.canSend = false;

  const view = await render(<GoatBotScreen visible />);
  try {
    // No top flow-layout alert banner pushing cached messages down.
    expect(view.container.querySelector('[role="alert"]')).toBeNull();
    expect(view.container.textContent).not.toContain("Connecting to GOAT Bot…");
    // Hysteresis: brief <250ms connect does not flash the sweep immediately.
    expect(view.container.querySelector('[data-testid="goat-bot-connection-sweep"]')).toBeNull();

    // After 250ms delay, the horizontal loading sweep fades in inside goat-bot-feed with position:absolute bottom:0.
    await act(async () => {
      vi.advanceTimersByTime(300);
    });
    const feed = view.container.querySelector('[data-testid="goat-bot-feed"]');
    const sweep = feed?.querySelector('[data-testid="goat-bot-connection-sweep"]');
    expect(sweep).not.toBeNull();
    expect(sweep?.getAttribute("role")).toBe("progressbar");
    expect(sweep?.getAttribute("aria-label")).toContain("Connecting to GOAT Bot");
    const style = JSON.parse(sweep?.getAttribute("data-style") ?? "null");
    expect(style).toMatchObject({ position: "absolute", bottom: 0 });

    // Once ready, the sweep clears after its calm minimum hold (zero flow shift).
    screenSession.availability = "ready";
    screenSession.homeConnected = true;
    composer.canSend = true;
    await view.rerender(<GoatBotScreen visible />);
    await act(async () => {
      vi.advanceTimersByTime(500);
    });
    expect(view.container.querySelector('[data-testid="goat-bot-connection-sweep"]')).toBeNull();
  } finally {
    await view.unmount();
  }
});

it("keeps member bot connecting free of both top banner and bottom checking dock, while real offline keeps the offline dock", async () => {
  screenSession.availability = "connecting";
  screenSession.homeConnected = false;
  composer.canSend = false;

  const view = await render(<GoatBotScreen visible member={scout} />);
  try {
    expect(view.container.querySelector('[role="alert"]')).toBeNull();
    expect(view.container.querySelector('[data-testid="goat-bot-model-dock"]')).toBeNull();
    await act(async () => {
      vi.advanceTimersByTime(300);
    });
    expect(view.container.querySelector('[data-testid="goat-bot-connection-sweep"]')).not.toBeNull();

    // Real offline immediately shows the member's offline model dock and hides the connecting sweep.
    screenSession.availability = "offline";
    await view.rerender(<GoatBotScreen visible member={scout} />);
    expect(view.container.querySelector('[data-testid="goat-bot-model-dock"]')?.textContent).toContain(
      "mac-studio offline",
    );
    expect(view.container.querySelector('[data-testid="goat-bot-connection-sweep"]')).toBeNull();
  } finally {
    await view.unmount();
  }
});

it("shows the zero-shift horizontal sweep while cached rows are syncing on reconnect, and never duplicates it on an empty chat", async () => {
  screenSession.availability = "ready";
  screenSession.historySyncing = true;

  const view = await render(<GoatBotScreen visible />);
  try {
    await act(async () => {
      vi.advanceTimersByTime(300);
    });
    expect(view.container.querySelector('[data-testid="goat-bot-connection-sweep"]')).not.toBeNull();

    // Empty chat relies on GoatBotEmptyChat instead of duplicating the sweep.
    screenSession.rows = [];
    screenSession.availability = "connecting";
    screenSession.historySyncing = false;
    await view.rerender(<GoatBotScreen visible />);
    await act(async () => {
      vi.advanceTimersByTime(500);
    });
    expect(view.container.querySelector('[data-testid="goat-bot-connection-sweep"]')).toBeNull();
  } finally {
    await view.unmount();
  }
});
