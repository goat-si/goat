// @vitest-environment jsdom
// discipline-allow: test-bloat-ratio One suite covers rail.tsx, deferredApps.ts, appsShell.tsx and railApps.tsx, whose loading and pins only show together.
import { act, createElement, type ReactNode } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, describe, expect, it, vi } from "vitest";
import { setAppsHttpTransportForTest } from "../goat-apps/appsApi.ts";
import { followInstalledApps, preloadStartApps, useRailApps } from "../goat-apps/deferredApps.ts";
import { goatAppsStore } from "../goat-apps/GoatAppsStore.ts";
import { rightPanelThreadRef } from "../rightPanel/rightPanelControls.ts";
import { selectThreadRightPanelState, useRightPanelStore } from "../rightPanelStore.ts";
import { DEFAULT_UI } from "../ui-state/uiState.ts";
import { setHostedHttpSource } from "../hosted/hostedHttp.ts";
import { RailMoreApps } from "../sidebar/RailMoreApps.tsx";
import { resolveGoat2RailDestinations } from "../sidebar/railPrefs.ts";
import { createTestDom } from "../test/virtualListLayout.ts";
import { useRailDestinationMeta } from "./rail.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
const { cleanup, render } = createTestDom();
afterEach(() => { cleanup(); localStorage.clear(); });

const railMeta = (ui: unknown, setUi = vi.fn()) =>
  useRailDestinationMeta({
    artifactsAvailable: false,
    inbox: { count: 0 } as never,
    locale: "en" as never,
    setUi,
    ui: ui as never,
  } as Parameters<typeof useRailDestinationMeta>[0]);

describe("rail Pull Requests destination", () => {
  // Pull requests are built (forge): a host without its forge service shows the Pulls screen's own unavailable state
  // ("Forge integration is not enabled on this host."), never a Planned shell that says the feature is not built.
  it("opens the Pulls screen from the rail and the More popover on a host without forge, with no Planned shell", () => {
    const setUi = vi.fn();
    const meta = railMeta({ mode: "threads" }, setUi);
    expect(meta.pullRequests.live).toBe(true);
    meta.pullRequests.onOpen();
    expect(setUi).toHaveBeenCalledWith({ mode: "pulls" });
    const html = renderToStaticMarkup(createElement("div", null, meta.pullRequests.renderRailItem({})));
    expect(html).not.toContain("data-planned");
    expect(html).not.toContain("aria-disabled");
    expect(html).toContain('aria-label="Pull requests"');
  });

  // The bots' Activity feed is not built (Part 10): the rail and the More popover offer no Activity destination.
  it("offers no Activity destination", () => {
    const meta = railMeta({ mode: "threads" });
    expect(Object.keys(meta)).not.toContain("activity");
  });

  it("marks Memory and Terminals rail items as active current page when selected", () => {
    const memMeta = railMeta({ mode: "settings", settingsPath: "/settings/memory" });
    const memHtml = renderToStaticMarkup(createElement("div", null, memMeta.memory.renderRailItem({})));
    expect(memHtml).toContain('data-active="true"');
    expect(memHtml).toContain('aria-current="page"');

    const termMeta = railMeta({ mode: "terminals" });
    const termHtml = renderToStaticMarkup(createElement("div", null, termMeta.terminals.renderRailItem({})));
    expect(termHtml).toContain('data-active="true"');
    expect(termHtml).toContain('aria-current="page"');
  });

  it("opens the Apps hub from its rail item and marks it as the current page", () => {
    const setUi = vi.fn();
    const host = render(createElement("div", null, railMeta({ mode: "apps" }, setUi).apps.renderRailItem({})));
    const item = host.querySelector<HTMLElement>("[data-rail-apps]")!;
    expect(item.getAttribute("aria-current")).toBe("page");
    act(() => item.click());
    expect(setUi).toHaveBeenCalledWith({ mode: "apps" });
  });
});

it("shows nothing of apps on the hosted web, also when some were pinned", async () => {
  setHostedHttpSource(() => null);
  try {
    const asked = vi.fn(async () => Response.json({ apps: [] }));
    setAppsHttpTransportForTest({ base: "http://127.0.0.1:4567", token: "t", fetcher: asked as unknown as typeof fetch });
    expect(resolveGoat2RailDestinations({ order: ["apps"], shown: ["apps"], hidden: [] }).map((item) => item.id)).not.toContain("apps");
    followInstalledApps(undefined, { get: () => DEFAULT_UI, set: vi.fn() })();
    await preloadStartApps({ railApps: ["notes"] });
    const seen: unknown[] = [];
    function Look() { seen.push(useRailApps({ railApps: ["notes"], threadId: null }, vi.fn())); return null; }
    render(createElement(Look));
    expect(seen).toEqual([{ pinnedIds: [], pinnedIconIds: [], popoverProps: {}, addRailIcons: expect.any(Function) }]);
    const entry = { appId: "notes", name: "Notes", description: "", level: 1, defaultSlot: "tab", active: false, icon: null } as const;
    expect(render(createElement(RailMoreApps, { apps: [entry], onClose: vi.fn() })).childElementCount).toBe(0);
    expect(asked).toHaveBeenCalledTimes(0);
  } finally {
    setHostedHttpSource(null);
    setAppsHttpTransportForTest(null);
  }
});

describe("pinned apps on the rail", () => {
  const app = {
    manifest: { id: "notes", name: "Notes", description: "", level: 1, ui: { defaultSlot: "tab", icon: "apps" }, runtime: {}, permissions: {}, mcp: { tools: [] } },
    permissions: {}, source: { commitSha: "a".repeat(40) }, railPinned: true,
  };
  function Pins() {
    const icons = new Map<string, ReactNode>();
    const apps = useRailApps({ railApps: [], threadId: null }, vi.fn());
    apps.addRailIcons(icons, (_id, name) => ({ index: 0, name, shortcut: null }));
    return createElement("div", { "data-ids": apps.pinnedIds.join() }, ...icons.values());
  }

  it("follows the host only while the workspace is there, then shows its pins and remembers them for the next start", async () => {
    const asked = vi.fn(async (_url: string) => new Response(JSON.stringify({ apps: [app] }), { status: 200 }));
    setAppsHttpTransportForTest({ base: "http://127.0.0.1:4567", token: "t", fetcher: asked as unknown as typeof fetch });
    expect(preloadStartApps({ railApps: [] })).toBeNull();

    const ui = { get: () => ({ ...DEFAULT_UI, threadId: "thr-1" }), set: vi.fn() };
    // Left before the chunk arrived: nothing may start following afterwards.
    followInstalledApps(undefined, ui)();
    await preloadStartApps({ railApps: ["notes"] });
    await act(async () => { await Promise.resolve(); });
    expect(asked).toHaveBeenCalledTimes(0);

    const host = render(createElement(Pins));
    expect(host.querySelector("[data-rail-app]")).toBeNull();
    let stop = () => {};
    act(() => { stop = followInstalledApps(undefined, ui); });
    await vi.waitFor(() => expect(host.querySelector('[data-rail-app="notes"]')?.getAttribute("aria-label")).toBe("Notes"));
    expect(host.querySelector("[data-ids]")?.getAttribute("data-ids")).toBe("notes");
    expect(preloadStartApps({ railApps: [] })).not.toBeNull();

    // An agent asks for the app, in the panel of the open thread, then in its own default place, and closes it.
    const panel = () => selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, rightPanelThreadRef("thr-1"));
    const ask = (event: object) => act(() => goatAppsStore.hostEvent({ type: "goat_apps.window", appId: "notes", ...event }));
    ask({ open: true, slot: "right_dock" });
    expect(panel()).toMatchObject({ isOpen: true, activeSurfaceId: "goat-app:notes" });
    expect(ui.set).toHaveBeenLastCalledWith({ mode: "threads" });
    ask({ open: true });
    expect(goatAppsStore.getSnapshot().activeTabId).toBe("notes");
    expect(ui.set).toHaveBeenLastCalledWith({ mode: "apps" });
    ask({ open: false });
    expect(goatAppsStore.getSnapshot().openTabIds).toEqual([]);
    expect(panel().surfaces).toEqual([]);

    act(stop);
    expect(host.querySelector("[data-rail-app]")).toBeNull();
    setAppsHttpTransportForTest(null);
  });
});
