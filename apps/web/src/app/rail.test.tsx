// @vitest-environment jsdom
// discipline-allow: test-bloat-ratio One suite covers rail.tsx and the window side of apps (appPages.ts, appPageRequests.ts, deferredApps.ts, appsShell.tsx, railApps.tsx, keepTypingFocus.ts). No browser can be made to deliver a press, the focus and a key in the orders that count here.
import { act, createElement, type ReactNode } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { KeyboardReport } from "../artifacts/ArtifactFrame.tsx";
import { noteAppPageDead, noteAppPageFailed, noteAppPageHeard, noteAppPageHost, noteAppPageSettles, noteAppPageVisibility, noteUnsavedInput, startAppPages, useAppPages } from "../goat-apps/appPages.ts";
import { setAppsHttpTransportForTest } from "../goat-apps/appsApi.ts";
import { followInstalledApps, preloadStartApps, useRailApps } from "../goat-apps/deferredApps.ts";
import { goatAppsStore } from "../goat-apps/GoatAppsStore.ts";
import type { LastChange } from "../goat-apps/unsavedInput.ts";
import { keepTypingFocus, tellKeyboard } from "../goat-apps/keepTypingFocus.ts";
import { rightPanelThreadRef } from "../rightPanel/rightPanelControls.ts";
import { selectThreadRightPanelState, useRightPanelStore } from "../rightPanelStore.ts";
import { DEFAULT_UI } from "../ui-state/uiState.ts";
import { clearHostedAssetBlobs, setHostedHttpSource } from "../hosted/hostedHttp.ts";
import { invalidateAccount } from "../host/hostIdentity.ts";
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

    // An agent of another thread asks for the app. It opens in that thread, and the person's thread and view stay.
    const answers: string[] = [];
    const panel = (thread: string) => selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, rightPanelThreadRef(thread));
    setAppsHttpTransportForTest({ base: "http://127.0.0.1:4567", token: "t", fetcher: (async (_url: string, init: RequestInit) => Response.json({ taken: !answers[answers.push(String(init.body)) - 1]!.includes("lost") })) as unknown as typeof fetch });
    const ask = (event: object, then: () => void) => act(async () => {
      goatAppsStore.hostEvent({ type: "goat_apps.page", request: "r", appId: "notes", open: true, show: false, ...event });
      await vi.waitFor(then);
    });
    const tabs = (thread: string) => panel(thread).surfaces.map(({ id }) => id);
    await ask({ threadId: "thr-3", request: "lost" }, () => undefined);
    await ask({ threadId: "thr-2" }, () => expect(tabs("thr-2")).toEqual(["goat-app:notes"]));
    expect(panel("thr-2").isOpen).toBe(false);
    await ask({ threadId: "thr-2", show: true }, () => expect(panel("thr-2")).toMatchObject({ isOpen: true, activeSurfaceId: "goat-app:notes" }));
    // The host ended that page, which stays on screen. What the person types into it from then on is not loaded away.
    const { id, load } = Object.values(useAppPages.getState().pages)[0]!;
    noteAppPageDead(id, load);
    noteUnsavedInput(id, load, "yes");
    await ask({ threadId: "thr-2" }, () => expect(answers.at(-1)).toContain("outdated_page"));
    expect(useAppPages.getState().pages[id]?.load).toBe(load);
    // With its document the words are gone. The thread says so, and the next request loads the page again.
    noteAppPageFailed(id, load);
    noteUnsavedInput(id, load, "yes");
    await ask({ threadId: "thr-2" }, () => expect(useAppPages.getState().pages[id]?.load).toBeGreaterThan(load));
    expect(useAppPages.getState().ended[id]?.unsaved).toBe("yes");
    await ask({}, () => expect(goatAppsStore.getSnapshot()).toMatchObject({ openTabIds: ["notes"], activeTabId: null }));
    await ask({ open: false }, () => expect(goatAppsStore.getSnapshot().openTabIds).toEqual([]));
    await ask({ threadId: "thr-2", open: false }, () => expect(tabs("thr-2")).toEqual([]));
    expect([tabs("thr-1"), tabs("thr-3")], "another window was faster for thr-3").toEqual([[], []]);
    expect(ui.set).not.toHaveBeenCalled();

    // A page that is closed finishes what it stores, out of sight and without calls, and somebody can want it again meanwhile.
    const running = () => Object.values(useAppPages.getState().pages).map((page) => page.load);
    const settles = (at: number, last: LastChange = "open") => noteAppPageSettles(id, running()[0]!, at, last);
    const stopClosing = startAppPages(null);
    const told: boolean[] = [];
    const close = async (at = Infinity, last: LastChange = "open") => {
      await ask({ threadId: "thr-2" }, () => expect(running()).toHaveLength(1));
      noteAppPageHost(id, running()[0]!, async (finishing) => { told.push(finishing); return true; });
      settles(at, last);
      await ask({ threadId: "thr-2", open: false }, () => expect(tabs("thr-2")).toEqual([]));
    };
    const passes = (ms: number) => act(() => vi.advanceTimersByTimeAsync(ms));
    const ended = () => [running(), tabs("thr-2"), useAppPages.getState().ended[id]?.unsaved];
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "Date"] });
    await passes(5_000);
    await close();
    const [first] = running();
    await ask({ threadId: "thr-2" }, () => expect(tabs("thr-2")).toEqual(["goat-app:notes"]));
    expect([running(), told], "one page, and not a second one").toEqual([[first], [true, false]]);
    await close(Date.now() + 1_000);
    expect(running()).toEqual([first]);
    await passes(1_100);
    expect(ended()).toEqual([[], [], undefined]);
    // An app that stores all the time is never quiet, and nothing of it is lost.
    await close(Date.now() + 600);
    for (let n = 0; n < 9 && running().length; n++) { settles(Date.now() + 600, "stored"); await passes(500); }
    expect(ended()).toEqual([[], [], undefined]);
    // What is not stored in time, or was refused, is told to the agent and in the thread.
    for (const [at, last, ms] of [[Infinity, "open", 4_100], [Date.now() + 60_000, "open", 4_100], [0, "refused", 100]] as const) {
      await close(at, last);
      if (last === "open") expect(running()).toHaveLength(1);
      await passes(ms);
      expect(ended()).toEqual([[], ["goat-app:notes"], "change"]);
      expect(answers.at(-1)).toContain("not_stored");
    }
    // A page that left its own document can store nothing any more.
    await ask({ threadId: "thr-2" }, () => expect(running()).toHaveLength(1));
    settles(Date.now() + 2_500);
    noteAppPageDead(id, running()[0]!);
    await ask({ threadId: "thr-2", open: false }, () => expect(running()).toEqual([]));
    expect(useAppPages.getState().ended[id]?.unsaved).toBe("change");
    // A window that goes waits for the same time, and says so once it lasts.
    await ask({ threadId: "thr-2" }, () => expect(running()).toHaveLength(1));
    let isDone = false;
    const asks = (event: string) => {
      const waits: Promise<void>[] = [];
      window.dispatchEvent(new CustomEvent(event, { detail: { waits } }));
      isDone = false;
      void Promise.all(waits).then(() => { isDone = true; });
    };
    const quits = async (at: number, ms: number) => {
      window.dispatchEvent(new Event("goat2:shown-again"));
      settles(at);
      asks("goat2:before-close");
      await passes(ms);
      return [isDone, useAppPages.getState().isSaving];
    };
    expect(await quits(0, 200)).toEqual([false, false]);
    expect(await quits(0, 400)).toEqual([true, false]);
    expect(await quits(Infinity, 500)).toEqual([false, true]);
    await passes(3_600);
    expect(useAppPages.getState().isSaving).toBe(false);
    window.dispatchEvent(new Event("goat2:shown-again"));
    // It tells its pages. They get no calls, and a moment to store what they kept until then.
    settles(0);
    const load2 = running()[0]!, sees: boolean[] = [];
    noteAppPageVisibility(id, load2, (hidden) => { sees.push(hidden); });
    asks("goat2:before-close");
    // Its session can be there only now.
    noteAppPageHost(id, load2, async (finishing) => { told.push(finishing); return true; });
    await passes(900);
    expect([isDone, sees, told.at(-1)]).toEqual([false, [true], true]);
    const answered = answers.length;
    await ask({ threadId: "thr-2" }, () => undefined);
    await passes(600);
    expect([isDone, answers.length], "no page of an older host ever says that it knows").toEqual([true, answered]);
    window.dispatchEvent(new Event("goat2:shown-again"));
    expect([running(), sees, told.at(-1)]).toEqual([[load2], [true, false], false]);
    asks("goat2:before-close");
    noteAppPageHeard(id, load2);
    await passes(200);
    expect(isDone).toBe(false);
    await passes(150);
    expect(isDone).toBe(true);
    window.dispatchEvent(new Event("goat2:shown-again"));
    // An app whose rights changed ends its page at once.
    settles(0);
    await close(0);
    const [installed] = goatAppsStore.getSnapshot().installed;
    const rights = (storage: boolean) => act(() => goatAppsStore.show({ ...installed!, permissions: { ...installed!.permissions, storage } }));
    rights(true);
    await close();
    expect(running()).toHaveLength(1);
    rights(false);
    expect(running()).toEqual([]);
    act(() => goatAppsStore.show(installed!));
    stopClosing();
    vi.useRealTimers();

    // The addresses of pictures go with the connection, and the apps and their pages stay. Another account ends both, and the
    // thread says what was not saved.
    const stopPages = startAppPages(null);
    await ask({ threadId: "thr-2" }, () => expect(Object.keys(useAppPages.getState().pages)).toEqual([id]));
    noteUnsavedInput(id, useAppPages.getState().pages[id]!.load, "yes");
    act(clearHostedAssetBlobs);
    expect([goatAppsStore.getSnapshot().installed.length, Object.keys(useAppPages.getState().pages)]).toEqual([1, [id]]);
    act(invalidateAccount);
    expect([goatAppsStore.getSnapshot().installed.length, Object.keys(useAppPages.getState().pages)]).toEqual([0, []]);
    expect(useAppPages.getState().ended[id]?.unsaved).toBe("yes");
    stopPages();

    act(stop);
    expect(host.querySelector("[data-rail-app]")).toBeNull();
    setAppsHttpTransportForTest(null);
  });
});

describe("the keyboard beside an app", () => {
  const rows: ReadonlyArray<readonly [string, "app" | "message", (step: {
    type: () => void; press: () => void; take: () => void; menu: () => void; says: (said: KeyboardReport) => void; wait: (ms: number) => void;
  }) => void]> = [
    ["a press that the window hears of after the focus", "app", ({ type, take, wait, says }) => { type(); take(); wait(20); says(25); says("focus"); }],
    ["a page that took it without a press", "message", ({ type, take, says }) => { type(); take(); says("focus"); }],
    ["a page that says nothing", "message", ({ type, take, wait }) => { type(); take(); wait(100); }],
    ["a page that said nothing the last time", "message", ({ type, take, wait }) => { type(); take(); wait(100); take(); wait(1); }],
    ["a press that the page tells late, after words that were meant for it", "app", ({ type, wait, says, take }) => { type(); wait(300); type(); says(200); take(); says("focus"); }],
    ["a press that the page tells after the person went back to the message", "message", ({ type, wait, press, says, take }) => { type(); wait(300); press(); type(); says(200); take(); says("focus"); }],
    ["a press on a menu that gives the focus back", "app", ({ says, take, wait, press, menu }) => { says(0); take(); wait(300); press(); menu(); take(); says("focus"); }],
    ["a press beside the message after one in the app", "message", ({ says, wait, press, take }) => { says(0); wait(300); press(); take(); says("focus"); }],
    ["a page of an older host", "app", ({ says, type, take }) => { says(null); type(); take(); }],
  ];
  it.each(rows)("%s: the %s has it", (_, owner, run) => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "performance"] });
    const root = document.body.appendChild(document.createElement("div")), message = document.body.appendChild(document.createElement("input"));
    const page = root.appendChild(document.createElement("iframe"));
    const stop = keepTypingFocus(root);
    const now = (target: Node, event: Event) => target.dispatchEvent(Object.defineProperty(event, "timeStamp", { value: performance.now() }));
    message.focus();
    run({
      type: () => { now(message, new KeyboardEvent("keydown", { key: "a", bubbles: true })); vi.advanceTimersByTime(10); },
      press: () => now(document.body, new MouseEvent("pointerdown", { bubbles: true })),
      take: () => page.focus(),
      menu: () => { const item = document.body.appendChild(document.createElement("button")); item.focus(); item.remove(); },
      says: (said) => tellKeyboard(page, said),
      wait: (ms) => vi.advanceTimersByTime(ms),
    });
    vi.advanceTimersByTime(200);
    expect(document.activeElement).toBe(owner === "app" ? page : message);
    stop();
    root.remove();
    message.remove();
    vi.useRealTimers();
  });
});
