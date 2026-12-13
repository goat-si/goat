// @vitest-environment jsdom
// Prompt-driven design end to end on the web side (devlog 2026-12-11-prompt-theme-layout-slots-safe-recovery.md): an
// agent's appearance.theme_set (colors + layout) reaches the root attributes, the protected review bar counts down
// the host's deadline and answers Keep / Undo with the review generation, Reset and Recent themes go through the host,
// and safe mode paints the default look.
import type { ClientAppearanceSettings, EnvironmentThemeRecord } from "@goat2/contracts-rs";
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { memoryStorage } from "../host/outbox.ts";
import { __resetAppearancePrefsForTests, connectAppearanceHost, initializeAppearance } from "../hooks/useAppearancePrefs.ts";
import { __resetThemeStoreForTests } from "../hooks/useTheme.ts";
import { getAppearancePaletteState, sendAppearanceThemeAction } from "../appearanceHostSync.ts";
import { __resetThemePaletteForTests } from "../appearanceThemeImport.ts";
import { mountAppearanceGuard, presetId } from "./AppearanceGuard.tsx";
import { resetAppearanceToDefault } from "./appearanceRecovery.ts";
import { buildAppearancePrompt, STARTER_MOODS } from "./appearancePrompt.ts";
import { startAppearanceCustomization } from "./AppearanceCustomizeRows.tsx";
import { installPalettePort } from "../palette/palettePort.ts";
import { composerDraftKeyForThread, getComposerDraft } from "../composer/composerDraftStore.ts";
import { resolveChatWidthAttribute, resolveLayout, resolveTypography, sanitizeLocalFontFamily } from "../appearanceLayout.ts";
import { missingLocalFonts } from "./AppearanceAgentFontsRow.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let guardShadow: ShadowRoot | null = null;

const WARM: EnvironmentThemeRecord = {
  id: "warm-paper",
  label: "Warm Paper",
  appearance: "light",
  colors: { canvas: "#f7f1e3", text: "#2b2620", accent: "#9a4f1c", accentForeground: "#ffffff" },
  updatedAt: "2026-12-11T00:00:00.000Z",
};
const BASE: ClientAppearanceSettings = { themeMode: "light", themeId: "ocean", customThemes: [] };
let clock = Date.parse("2026-12-11T00:00:00.000Z");

function installMatchMedia(): void {
  const mql = { matches: false, media: "", onchange: null, addEventListener: () => {}, removeEventListener: () => {},
    addListener: () => {}, removeListener: () => {}, dispatchEvent: () => true } as unknown as MediaQueryList;
  Object.defineProperty(window, "matchMedia", { configurable: true, writable: true, value: vi.fn(() => mql) });
}

const open: Array<() => void> = [];

async function connected(initial: ClientAppearanceSettings = BASE) {
  const fake = new FakeHost(demoWorld(), { connect: "open", now: () => new Date(clock).toISOString() });
  fake.setAppearance(initial);
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
  const stop = connectAppearanceHost(client);
  open.push(() => {
    stop();
    client.close();
  });
  await vi.waitFor(() => expect(getAppearancePaletteState().hostSyncStatus).toBe("synced"));
  await vi.waitFor(() => expect(getAppearancePaletteState().reviewSupported).toBe(true));
  return { fake };
}

function guard(): ShadowRoot {
  const shadow = guardShadow;
  if (!shadow) throw new Error("guard not mounted");
  return shadow;
}

const root = () => document.documentElement;

beforeEach(() => {
  localStorage.clear();
  sessionStorage.clear();
  root().removeAttribute("data-safe-appearance");
  installMatchMedia();
  __resetThemeStoreForTests();
  __resetAppearancePrefsForTests();
  __resetThemePaletteForTests();
  initializeAppearance();
  clock = Date.parse("2026-12-11T00:00:00.000Z");
});

afterEach(() => {
  for (const stop of open.splice(0)) stop();
  installPalettePort(null);
  root().removeAttribute("data-safe-appearance");
});

describe("agent theme with layout slots", () => {
  it("applies the layout as root attributes, keeps protected controls out of reach, and lets the person's width win", async () => {
    const { fake } = await connected();
    act(() => {
      fake.agentAppearanceWrite({
        theme: WARM,
        layout: { composerStyle: "docked", toolbarDensity: "compact", cornerRadius: "soft", sidebarStyle: "compact",
          chatWidth: "narrow", toolbarVisibility: { voice: false, attach: true } },
      });
    });
    await vi.waitFor(() => expect(root().getAttribute("data-composer-style")).toBe("docked"));
    expect(root().getAttribute("data-toolbar-density")).toBe("compact");
    expect(root().getAttribute("data-corner-radius")).toBe("soft");
    expect(root().getAttribute("data-sidebar-style")).toBe("compact");
    expect(root().getAttribute("data-toolbar-hidden")).toBe("voice");
    expect(root().getAttribute("data-chat-width")).toBe("narrow");
    expect(root().getAttribute("data-theme-palette")).toBe("warm-paper");
    // Only allowlisted accessories ever reach the attribute, whatever a host sends.
    expect(resolveLayout({ toolbarVisibility: { send: false, stop: false, voice: false } }).hidden).toEqual(["voice"]);
    expect(resolveChatWidthAttribute("full", "narrow")).toBe("full");
    expect(resolveChatWidthAttribute("comfortable", "standard")).toBeNull();
  });

  it("applies composer layout and typography (local fonts quoted before the default stack), and reset clears them", async () => {
    const { fake } = await connected();
    const sizeBefore = parseFloat(root().style.fontSize);
    let review!: ReturnType<FakeHost["agentAppearanceWrite"]>;
    act(() => {
      review = fake.agentAppearanceWrite({
        theme: WARM,
        layout: {
          composerLayout: "compact-bar",
          sidebarRowLayout: "slim",
          typography: { uiFont: "serif", uiFontFamily: "Paperlogy", monoFontFamily: "D2Coding", fontScale: 1.1 },
        },
      });
    });
    await vi.waitFor(() => expect(root().getAttribute("data-composer-layout")).toBe("compact-bar"));
    const sans = root().style.getPropertyValue("--font-sans");
    expect(sans.startsWith('"Paperlogy", ui-serif')).toBe(true);
    expect(sans).toContain("system-ui");
    const mono = root().style.getPropertyValue("--font-mono");
    expect(mono.startsWith('"D2Coding", ')).toBe(true);
    expect(mono).toContain("monospace");
    expect(parseFloat(root().style.fontSize)).toBeCloseTo(sizeBefore * 1.1, 0);
    await act(async () => {
      await sendAppearanceThemeAction({ kind: "keep", generation: review.generation });
    });
    await act(async () => {
      expect(await resetAppearanceToDefault()).toBe("host");
    });
    await vi.waitFor(() => expect(root().hasAttribute("data-composer-layout")).toBe(false));
    expect(root().style.getPropertyValue("--font-sans")).toBe("");
    expect(root().style.getPropertyValue("--font-mono")).toBe("");
    expect(parseFloat(root().style.fontSize)).toBe(sizeBefore);
  });

  it("never renders an unsafe local font name a host sends", () => {
    for (const name of ['Evil"; } body { display: none', "x/*y", "url(https://example.invalid/f.woff2)", "@import x", "a\nb", "x;y", "a".repeat(65)]) {
      expect(sanitizeLocalFontFamily(name)).toBeNull();
      expect(resolveTypography({ uiFontFamily: name }).ui).toBeNull();
    }
    for (const name of ["D2Coding", "Maple Mono", "나눔스퀘어", "源ノ角ゴシック", "JetBrains Mono NL 2.304"]) {
      expect(sanitizeLocalFontFamily(`  ${name} `)).toBe(name);
    }
    expect(resolveTypography({ fontScale: 3 }).scale).toBe(1.15);
    expect(resolveTypography({ fontScale: Number.NaN }).scale).toBe(1);
    expect(resolveTypography({ monoFont: "https://example.invalid" }).mono).toBeNull();
    expect(missingLocalFonts(["Here", "Gone"], (name) => name === "Here")).toEqual(["Gone"]);
  });
});

describe("protected review bar", () => {
  it("counts down the host deadline and keeps the theme with the review generation", async () => {
    const { fake } = await connected();
    const unmount = mountAppearanceGuard({ onMount: (shadow) => { guardShadow = shadow; } });
    open.push(unmount);
    vi.useFakeTimers({ toFake: ["setInterval", "Date"], now: clock });
    try {
      let review!: ReturnType<FakeHost["agentAppearanceWrite"]>;
      act(() => {
        review = fake.agentAppearanceWrite({ theme: WARM });
      });
      await vi.waitFor(() => expect(guard().querySelector('[data-guard="review"]')).not.toBeNull());
      expect(guard().querySelector("[data-guard-countdown]")?.getAttribute("data-guard-countdown")).toBe("15");
      // The countdown interval starts in a passive effect after the review bar renders: wait for it before moving time.
      await vi.waitFor(() => expect(vi.getTimerCount()).toBe(1));
      act(() => {
        vi.advanceTimersByTime(6_000);
      });
      expect(guard().querySelector("[data-guard-countdown]")?.getAttribute("data-guard-countdown")).toBe("9");
      expect(guard().textContent).toContain("Warm Paper");
      const keep = guard().querySelector<HTMLButtonElement>('[data-guard-action="keep"]')!;
      await act(async () => {
        keep.click();
      });
      await vi.waitFor(() => expect(getAppearancePaletteState().themeReview).toBeNull());
      const sent = fake.received.filter((frame) => (frame as { type?: string }).type === "update_appearance");
      expect(sent.at(-1)).toMatchObject({ themeAction: { kind: "keep", generation: review.generation } });
      expect(getAppearancePaletteState().activePaletteId).toBe("warm-paper");
      expect(guard().querySelector('[data-guard="review"]')).toBeNull();
    } finally {
      vi.useRealTimers();
    }
  });

  it("Undo restores the person's look, and Save preset keeps a copy in the same write", async () => {
    const { fake } = await connected();
    open.push(mountAppearanceGuard({ onMount: (shadow) => { guardShadow = shadow; } }));
    act(() => {
      fake.agentAppearanceWrite({ theme: WARM, layout: { composerStyle: "minimal" } });
    });
    await vi.waitFor(() => expect(guard().querySelector('[data-guard-action="undo"]')).not.toBeNull());
    await act(async () => {
      guard().querySelector<HTMLButtonElement>('[data-guard-action="undo"]')!.click();
    });
    await vi.waitFor(() => expect(getAppearancePaletteState().activePaletteId).toBe("ocean"));
    expect(root().hasAttribute("data-composer-style")).toBe(false);

    act(() => {
      fake.agentAppearanceWrite({ theme: WARM });
    });
    await vi.waitFor(() => expect(guard().querySelector('[data-guard-action="save"]')).not.toBeNull());
    await act(async () => {
      guard().querySelector<HTMLButtonElement>('[data-guard-action="save"]')!.click();
    });
    await vi.waitFor(() => expect(getAppearancePaletteState().themeReview).toBeNull());
    expect(fake.getAppearance().customThemes?.map((theme) => theme.id)).toContain(presetId("warm-paper"));
  });

  it("a late answer for an older review changes nothing", async () => {
    const { fake } = await connected();
    let first!: ReturnType<FakeHost["agentAppearanceWrite"]>;
    act(() => {
      first = fake.agentAppearanceWrite({ theme: WARM });
    });
    await act(async () => {
      await sendAppearanceThemeAction({ kind: "keep", generation: first.generation });
    });
    act(() => {
      fake.agentAppearanceWrite({ layout: { chatWidth: "wide" } });
    });
    await act(async () => {
      await sendAppearanceThemeAction({ kind: "revert", generation: first.generation });
    });
    expect(fake.getAppearance().themeReview).toBeDefined();
    expect(fake.getAppearance().layout).toEqual({ chatWidth: "wide" });
  });
});

describe("reset and recent themes", () => {
  it("Reset to default goes through the host, and the old look can be restored", async () => {
    const { fake } = await connected();
    let review!: ReturnType<FakeHost["agentAppearanceWrite"]>;
    act(() => {
      review = fake.agentAppearanceWrite({ theme: WARM, layout: { cornerRadius: "sharp" } });
    });
    await act(async () => {
      await sendAppearanceThemeAction({ kind: "keep", generation: review.generation });
    });
    await act(async () => {
      expect(await resetAppearanceToDefault()).toBe("host");
    });
    await vi.waitFor(() => expect(getAppearancePaletteState().activePaletteId).toBe("default"));
    expect(root().hasAttribute("data-corner-radius")).toBe(false);
    const kept = getAppearancePaletteState().themeHistory.find((entry) => entry.themeId === "warm-paper");
    expect(kept).toBeDefined();
    await act(async () => {
      await sendAppearanceThemeAction({ kind: "restore", snapshotId: kept!.id });
    });
    await vi.waitFor(() => expect(root().getAttribute("data-corner-radius")).toBe("sharp"));
  });

  it("an older host without appearanceReview still resets locally", async () => {
    const fake = new FakeHost(demoWorld(), { connect: "open" });
    fake.setAppearance({ ...BASE, themeId: "ocean" });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
    const stop = connectAppearanceHost(client);
    open.push(() => {
      stop();
      client.close();
    });
    await vi.waitFor(() => expect(getAppearancePaletteState().activePaletteId).toBe("ocean"));
    // Simulate an older host: it never advertised appearanceReview.
    (getAppearancePaletteState() as { reviewSupported: boolean }).reviewSupported = false;
    await act(async () => {
      expect(await resetAppearanceToDefault()).toBe("local");
    });
    expect(getAppearancePaletteState().activePaletteId).toBe("default");
    expect(fake.received.some((frame) => "themeAction" in (frame as object))).toBe(false);
  });
});

describe("safe mode", () => {
  it("paints the default look and offers reset and exit in the protected bar", async () => {
    root().setAttribute("data-safe-appearance", "crash-loop");
    const { fake } = await connected();
    open.push(mountAppearanceGuard({ onMount: (shadow) => { guardShadow = shadow; } }));
    act(() => {
      fake.agentAppearanceWrite({ theme: WARM, layout: { composerStyle: "docked" } });
    });
    await vi.waitFor(() => expect(getAppearancePaletteState().activePaletteId).toBe("warm-paper"));
    expect(root().hasAttribute("data-theme-palette")).toBe(false);
    expect(root().hasAttribute("data-composer-style")).toBe(false);
    await vi.waitFor(() => expect(guard().querySelector('[data-guard="safe-mode"]')).not.toBeNull());
    expect(guard().querySelector('[data-guard-action="reset"]')).not.toBeNull();
    expect(guard().querySelector('[data-guard-action="exit"]')).not.toBeNull();
  });
});

describe("customize with a prompt", () => {
  it("opens a new chat with the request in the composer", () => {
    const openNewThread = vi.fn();
    installPalettePort({ openNewThread } as unknown as Parameters<typeof installPalettePort>[0]);
    expect(startAppearanceCustomization("  warm paper, hide the voice button  ")).toBe(true);
    expect(openNewThread).toHaveBeenCalledTimes(1);
    const draft = getComposerDraft(composerDraftKeyForThread(null)).text;
    expect(draft).toContain("warm paper, hide the voice button");
    expect(draft).toContain("appearance.theme_set");
    expect(buildAppearancePrompt(STARTER_MOODS[1]!.brief)).toContain("Compact Console");
    expect(startAppearanceCustomization("   ")).toBe(false);
  });
});

describe("first sync during an agent review", () => {
  it("never uploads a cached palette over a host with an open layout-only review", async () => {
    localStorage.setItem("goat2:theme-palette", "ocean");
    __resetThemePaletteForTests();
    __resetAppearancePrefsForTests();
    initializeAppearance();
    const fake = new FakeHost(demoWorld(), { connect: "open", now: () => new Date(clock).toISOString() });
    fake.setAppearance({
      themeMode: "system",
      customThemes: [],
      layout: { composerStyle: "minimal" },
      themeHistory: [{ id: "base", savedAt: "2026-12-11T00:00:00.000Z" }],
      themeReview: { generation: 1, snapshotId: "base", expiresAt: "2026-12-11T00:00:15.000Z", applied: { layout: { composerStyle: "minimal" } } },
      themeReviewGeneration: 1,
    });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
    const stop = connectAppearanceHost(client);
    open.push(() => {
      stop();
      client.close();
    });
    await vi.waitFor(() => expect(getAppearancePaletteState().hostSyncStatus).toBe("synced"));
    await vi.waitFor(() => expect(getAppearancePaletteState().themeReview).not.toBeNull());
    expect(fake.received.some((frame) => (frame as { type?: string }).type === "update_appearance")).toBe(false);
    expect(fake.getAppearance().themeReview).toBeDefined();
  });
});
