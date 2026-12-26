// @vitest-environment jsdom
// Bot Home's left side: the main and pinned bots on a shelf of three with Show more, every conversation in one list, an
// explicit Pin / Unpin button kept on the host, an undoable pin offer after New bot, search over what is already here,
// one App Connections launcher, and the computer button whose settings page leads back to the bot chat.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { HostClient } from "../host/client.ts";
import { blankCard, FakeHost } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { demoWorld } from "../host/demoWorld.ts";
import { botRows, emptyState, type BotRowData, type HostState } from "../host/store.ts";
import type { BotProfile } from "../host/wire.ts";
import { pinnedBotIds } from "./botHomeModel.ts";
import { DEFAULT_UI, type UiState } from "../ui-state/uiState.ts";
import { BotSidebar } from "./BotSidebar.tsx";
import { click, flush, HARNESS_NOW, mountBotHome, setUpDom, tearDown, waitFor } from "./botHomeAppHarness.tsx";
import { makeBotCard } from "./botChatTestHarness.tsx";

// The whole App mounts per test; on a loaded machine that alone can take seconds.
vi.setConfig({ testTimeout: 30_000 });
beforeEach(setUpDom);
afterEach(tearDown);

const q = (root: ParentNode, sel: string) => root.querySelector<HTMLElement>(sel);
const qa = (root: ParentNode, sel: string) => [...root.querySelectorAll<HTMLElement>(sel)];

const hostPins = (client: HostClient) => pinnedBotIds(botRows(client.getSnapshot().state));

describe("Bot Home lists conversations with bots", () => {
  it("has no Now strip, no Needs you section, no activity list and no thread rows; what several bots share is one row", async () => {
    const { container } = await mountBotHome();
    const sidebar = q(container, "[data-bot-sidebar]")!;
    expect(q(container, "[data-now-strip]")).toBeNull();
    expect(sidebar.textContent).not.toContain("Bot activity");
    // The needs-you state is on the bot rows themselves, not a second list headed "Needs you".
    expect(qa(sidebar, "h2, h3").map((h) => h.textContent)).toEqual(["Chats"]);
    expect(q(sidebar, "[data-thread-row], [data-thread-id], [data-sidebar-thread]")).toBeNull();
    const rosterIds = qa(sidebar, "[data-bot-roster] [role=listitem] [data-bot-row]").map((el) => el.dataset.botRow);
    expect(rosterIds.sort()).toEqual(["browser", "ci", "release", "reviewer", "scout", "standup"]);
    // The main bot leads the shelf and is not repeated in the list.
    expect(qa(sidebar, "[data-tile]").map((el) => el.dataset.tile)).toEqual(["main"]);
    expect(q(sidebar, "[data-bot-main-mark]")).not.toBeNull();
    const shared = await waitFor(() => q(sidebar, "[data-room-row]"), "the shared conversation");
    expect(qa(shared, ".bh-face-pair > span")).toHaveLength(2);
  });

  it("names a row's state in words: the name, one line, and Working or Needs you", async () => {
    const { container } = await mountBotHome();
    const row = (id: string) => q(container, `[data-bot-row="${id}"]`)!;
    expect(row("ci").getAttribute("aria-label")).toBe("CI Watch, Working");
    expect(row("ci").querySelector("[data-bot-status]")?.textContent).toBe("Working");
    expect(row("reviewer").getAttribute("aria-label")).toBe("Reviewer, Needs you");
    expect(row("reviewer").querySelector("[data-bot-status]")?.textContent).toBe("Needs you");
    expect(row("scout").querySelector("[data-bot-status]")).toBeNull();
    const name = row("scout").querySelector<HTMLElement>(".bh-row-name")!;
    expect(name.textContent).toBe("Scout");
  });
});

describe("Pin and Unpin, kept on the host", () => {
  it("pins and unpins from the shared More menu using host-synced commands", async () => {
    const { container, client } = await mountBotHome();
    const pinButton = q(container, '[data-pin="scout"]')!;
    expect(pinButton.tagName).toBe("BUTTON");
    expect(pinButton.getAttribute("aria-label")).toBe("More actions for Scout");
    expect(pinButton.tabIndex).toBe(0);
    await click(pinButton, "More actions for Scout");
    const pinMenu = await waitFor(() => q(document.body, '[role="menu"]'), "Scout management menu");
    await flush(25);
    await click([...pinMenu.querySelectorAll<HTMLButtonElement>("button")].find((button) => button.textContent?.trim() === "Pin") ?? null, "Pin");
    await waitFor(() => q(container, '[data-tile="scout"]'), "Scout on the shelf");
    expect(hostPins(client)).toEqual(["scout"]);
    expect(q(container, '[data-bot-row="scout"]')).toBeNull();

    const unpinButton = q(container, '[data-unpin="scout"]')!;
    expect(unpinButton.tagName).toBe("BUTTON");
    expect(unpinButton.getAttribute("aria-label")).toBe("More actions for Scout");
    await click(unpinButton, "More actions for Scout");
    const unpinMenu = await waitFor(() => q(document.body, '[role="menu"]'), "Scout pinned management menu");
    await flush(25);
    await click([...unpinMenu.querySelectorAll<HTMLButtonElement>("button")].find((button) => button.textContent?.trim() === "Unpin") ?? null, "Unpin");
    await waitFor(() => q(container, '[data-bot-row="scout"]'), "Scout back in the list");
    expect(hostPins(client)).toEqual([]);
    // The main bot always leads: there is nothing to unpin.
    expect(q(container, '[data-bot-more="main"]')).not.toBeNull();
  });

  it("moves this window's old pins to the host once and then keeps none here", async () => {
    const { client, store } = await mountBotHome({ pinned: ["main", "scout", "ci"] });
    await waitFor(() => store.get().pinned.length === 0, "the pins to move");
    expect(hostPins(client)).toEqual(["scout", "ci"]);
  });

  it("selects a pinned bot from its tile with the keyboard and marks it selected with aria-current", async () => {
    const { container, store } = await mountBotHome({ pinned: ["scout", "ci"] });
    const tile = await waitFor(() => q(container, '[data-tile="scout"]'), "Scout on the shelf");
    expect(tile.getAttribute("role")).toBe("button");
    await act(async () => { tile.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true })); });
    expect(store.get().botId).toBe("scout");
    expect(q(container, '[data-tile="scout"]')!.getAttribute("aria-current")).toBe("true");
    expect(q(container, '[data-tile="scout"]')!.dataset.selected).toBe("true");
    expect(q(container, '[data-tile="ci"]')!.hasAttribute("aria-current")).toBe(false);
  });
});

/** The main bot, then pinned ones. */
function syntheticRows(count: number): BotRowData[] {
  return Array.from({ length: count }, (_, i) => ({
    botId: "b" + i, threadId: null, name: "Bot " + i, purpose: "", face: null, role: i === 0 ? "main" as const : "member" as const,
    state: "idle" as const, line: "line " + i, updatedAt: null,
    card: { ...blankCard("t-b" + i, "bot", "Bot " + i, "2026-12-01T00:00:00Z", { botId: "b" + i, parent: null, model: "m", cwd: "~" }), pinnedAt: "2026-12-01T00:00:00Z", pinOrderKey: "a" + i },
  }));
}

function renderSidebar(rows: BotRowData[], ui: UiState, callbacks?: { connection?: string; onNewBot?: () => void; onOpenPalette?: () => void; onOpenRoom?: (threadId: string) => void }) {
  const host = new FakeHost(demoWorld());
  const client = new HostClient(host, { outbox: { load: () => [], save: () => {} }, cache: null, demo: null });
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  let state = ui;
  const setUi = (patch: Partial<UiState> | ((s: UiState) => Partial<UiState>)) => {
    state = { ...state, ...(typeof patch === "function" ? patch(state) : patch) };
    draw();
  };
  const draw = () => act(() => root.render(
    <HostProvider value={{ client, desktop: false, build: null, now: () => HARNESS_NOW }}>
      <BotSidebar rows={rows} ui={state} setUi={setUi} connection={callbacks?.connection ?? "open"} onNewBot={callbacks?.onNewBot ?? (() => {})} onOpenPalette={callbacks?.onOpenPalette ?? (() => {})} owner={null} onOpenRoom={callbacks?.onOpenRoom ?? (() => {})} />
    </HostProvider>,
  ));
  draw();
  return { container, get: () => state, close: () => { act(() => root.unmount()); client.close(); host.close(); container.remove(); } };
}

function setSearchValue(input: HTMLInputElement, value: string) {
  const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
  setter?.call(input, value);
  input.dispatchEvent(new Event("input", { bubbles: true }));
}

describe("the list", () => {
  it("lists the bots newest first and moves the lowest one to the top when it replies", () => {
    const profile = (botId: string, name: string, role: "main" | "member" = "member") =>
      ({ botId, name, role, purpose: "", sessionThreadId: "s-" + botId, face: { shape: "circle", color: "zinc", goat: false } }) as unknown as BotProfile;
    const chat = (botId: string, lastActivityAt: string) => makeBotCard("s-" + botId, { botId, lastActivityAt, updatedAt: "2026-12-24T12:00:00Z" });
    const state: HostState = {
      ...emptyState(), cardsCaughtUp: true,
      bots: { a: profile("a", "New bot"), b: profile("b", "New bot 2"), c: profile("c", "셔플"), d: profile("d", "아이린"), goat: profile("goat", "GOAT", "main") },
      cards: Object.fromEntries([
        chat("a", "2026-12-16T09:00:00Z"), chat("b", "2026-12-14T09:00:00Z"), chat("c", "2026-12-23T09:00:00Z"), chat("d", "2026-12-24T13:34:00Z"), chat("goat", "2026-12-01T09:00:00Z"),
      ].map((card) => [card.id, card])),
    };
    const names = (next: HostState) => {
      const view = renderSidebar(botRows(next), DEFAULT_UI);
      try { return qa(view.container, "[data-bot-roster] .bh-row-name").map((el) => el.textContent); } finally { view.close(); }
    };
    expect(names(state)).toEqual(["아이린", "셔플", "New bot", "New bot 2"]);
    const replied = { ...state, cards: { ...state.cards, "s-b": chat("b", "2026-12-24T13:40:00Z") } };
    expect(names(replied)).toEqual(["New bot 2", "아이린", "셔플", "New bot"]);
  });
});

describe("the shelf", () => {
  it("shows three bots, then the rest behind Show more", () => {
    const view = renderSidebar(syntheticRows(5), DEFAULT_UI);
    try {
      const tiles = () => qa(view.container, "[data-pinned-grid] [data-tile]").map((el) => el.dataset.tile);
      expect(tiles()).toEqual(["b0", "b1", "b2"]);
      const toggle = q(view.container, "[data-pinned-toggle]")!;
      expect(toggle.textContent).toBe("Show 2 more");
      expect(toggle.getAttribute("aria-expanded")).toBe("false");
      act(() => toggle.click());
      expect(tiles()).toEqual(["b0", "b1", "b2", "b3", "b4"]);
      expect(q(view.container, "[data-pinned-toggle]")!.textContent).toBe("Show less");
    } finally {
      view.close();
    }
  });

  it("says on Show more that a hidden bot needs the person", () => {
    const rows = syntheticRows(5).map((row) => (row.botId === "b4" ? { ...row, state: "needs-you" as const } : row));
    const view = renderSidebar(rows, DEFAULT_UI);
    try {
      expect(q(view.container, "[data-pinned-toggle] [data-behind]")?.getAttribute("aria-label")).toBe("Needs you");
      act(() => q(view.container, "[data-pinned-toggle]")!.click());
      expect(q(view.container, "[data-behind]")).toBeNull();
    } finally {
      view.close();
    }
  });

  it("needs no Show more for three, and no shelf for a home with one bot", () => {
    const three = renderSidebar(syntheticRows(3), DEFAULT_UI);
    expect(q(three.container, "[data-pinned-toggle]")).toBeNull();
    three.close();
    const one = renderSidebar(syntheticRows(1), DEFAULT_UI);
    expect(q(one.container, "[data-tile]")).toBeNull();
    expect(q(one.container, '[data-bot-row="b0"]')).not.toBeNull();
    one.close();
  });
});

describe("new bot pin offer (A3)", () => {
  it("offers to pin a bot made with New bot instead of pinning it, and Undo takes the pin back", async () => {
    const { container, store, client } = await mountBotHome();
    await click(q(container, "[data-new-bot-button]"), "New bot");
    const name = await waitFor(() => q(document.body, 'input[aria-label="Name"]') as HTMLInputElement | null, "the New bot dialog");
    await act(async () => {
      const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
      setter?.call(name, "Helper");
      name.dispatchEvent(new Event("input", { bubbles: true }));
    });
    // Part 10 O5: with no saved default the catalog's first model is not a choice, so the person picks one.
    await waitFor(() => !q(document.body, "[data-new-bot-more]")?.textContent?.includes("No model available"), "the providers");
    const more = q(document.body, "button[data-new-bot-more]") as HTMLButtonElement;
    if (more.getAttribute("aria-expanded") !== "true") await click(more, "More options");
    await click(await waitFor(() => q(document.body, '[data-new-bot] button[aria-haspopup="dialog"]'), "the model picker"), "the model picker");
    await click(await waitFor(() => q(document.body, "button[data-model-row]"), "a model row"), "a model row");
    await click(q(document.body, '[aria-label="Create bot"]'), "Create bot");
    const offer = await waitFor(() => q(container, '[data-pin-suggestion="offer"]'), "the pin offer (dialog says: " + (q(document.body, "[data-new-bot] [role=alert]")?.textContent ?? "nothing") + ")");
    const botId = store.get().botId;
    expect(store.get().mode).toBe("bots");
    expect(store.get().pinSuggestion).toBe(botId);
    // Not pinned silently.
    expect(hostPins(client)).not.toContain(botId);
    expect(offer.textContent).toContain("Pin Helper?");
    expect(qa(offer, '[data-v1] [data-slot="button"]')).toHaveLength(2);

    await click(q(offer, "[data-pin-suggestion-accept]"), "Pin");
    const done = await waitFor(() => q(container, '[data-pin-suggestion="pinned"]'), "the pin");
    expect(hostPins(client)).toContain(botId);
    expect(store.get().pinSuggestion).toBeNull();
    expect(done.getAttribute("role")).toBe("status");
    expect(done.textContent).toContain("Helper is pinned.");
    expect(q(done, '[data-v1] [data-slot="button"]')?.textContent).toBe("Undo");

    await click([...done.querySelectorAll("button")].find((b) => b.textContent === "Undo") ?? null, "Undo");
    await waitFor(() => !hostPins(client).includes(botId ?? ""), "the pin to go");
    expect(q(container, "[data-pin-suggestion]")).toBeNull();
  });

  it("Not now dismisses the offer and leaves the bot unpinned", async () => {
    const { container, store, client } = await mountBotHome({ pinSuggestion: "scout" });
    const offer = q(container, '[data-pin-suggestion="offer"]')!;
    await click([...offer.querySelectorAll("button")].find((b) => b.textContent === "Not now") ?? null, "Not now");
    expect(store.get().pinSuggestion).toBeNull();
    expect(hostPins(client)).toEqual([]);
    expect(q(container, "[data-pin-suggestion]")).toBeNull();
  });
});

describe("the owner line, App Connections and the way back", () => {
  it("says how many computers answer and returns to the same bot chat in one click", async () => {
    const { container, store } = await mountBotHome();
    const owner = await waitFor(() => {
      const line = q(container, "[data-bot-home-owner]");
      return line?.getAttribute("aria-label")?.includes("1 of 1 online") ? line : null;
    }, "the computer count");
    expect(owner.getAttribute("aria-label")).toBe("This computer, 1 of 1 online. Open Machines settings");

    await click(owner, "the owner line");
    expect(store.get()).toMatchObject({ mode: "settings", settingsPath: "/settings/machines", returnTo: { botId: "reviewer" } });
    const banner = await waitFor(() => q(document.body, '[data-return-banner="reviewer"]'), "the return banner");
    expect(banner.getAttribute("role")).toBe("navigation");
    expect(banner.textContent).toContain("Back to Reviewer");
    await waitFor(() => q(container, "[data-bot-home-computers]")?.textContent?.includes("1 of 1 online"), "the Machines summary");
    expect(q(container, "[data-bot-home-computers]")?.textContent).toContain("This computer");
    // Moving between settings pages keeps the trip.
    act(() => store.set({ settingsPath: "/settings/general" }));
    expect(store.get().returnTo).toEqual({ botId: "reviewer" });
    await waitFor(() => !q(container, "[data-bot-home-computers]"), "no Machines summary in General");

    await click(q(document.body, "[data-return-banner-back]"), "Back to Reviewer");
    expect(store.get()).toMatchObject({ mode: "bots", botId: "reviewer", returnTo: null });
    await flush(0);
    expect(q(document.body, "[data-return-banner]")).toBeNull();
  });

  it("drops the way back once the person goes somewhere else or dismisses it", async () => {
    const { container, store } = await mountBotHome({ botId: "ci" });
    await click(q(container, "[data-bot-home-owner]"), "the owner line");
    await waitFor(() => q(document.body, '[data-return-banner="ci"]'), "the return banner");
    act(() => store.set({ mode: "threads", threadId: null }));
    expect(store.get().returnTo).toBeNull();
    act(() => store.set({ mode: "bots" }));
    await click(await waitFor(() => q(container, "[data-bot-home-owner]"), "the owner line"), "the owner line");
    const banner = await waitFor(() => q(document.body, "[data-return-banner]"), "the return banner");
    await click(q(banner, "[data-return-banner-dismiss]"), "Dismiss");
    expect(store.get()).toMatchObject({ mode: "settings", settingsPath: "/settings/machines", returnTo: null });
    expect(q(document.body, "[data-return-banner]")).toBeNull();
  });

  it("starts with the roster and has a single dock with the four controls in keyboard order", async () => {
    const { container } = await mountBotHome();
    const sidebar = q(container, "[data-bot-sidebar]")!;
    expect(sidebar.firstElementChild?.hasAttribute("data-bot-roster")).toBe(true);
    expect(q(sidebar, "header, [data-bot-sidebar-header]")).toBeNull();
    expect(qa(sidebar, "[data-bot-home-dock]")).toHaveLength(1);
    const dock = sidebar.lastElementChild!;
    expect(dock.matches("footer[data-bot-home-dock]")).toBe(true);
    expect(qa(container, "[data-app-connections-open]")).toHaveLength(1);
    expect(qa(dock, "input, button").map((el) => el.getAttribute("aria-label"))).toEqual([
      expect.stringContaining("Open Machines settings"), "Search bots and chats", "App connections", "New bot",
    ]);
    expect(qa(dock, '[data-app-connections-open="dock"] svg rect')).toHaveLength(4);
    expect(q(dock, "[data-app-needs-login]")).toBeNull();
  });

  it("shows just one offline notice for an empty roster and none while initially connecting", () => {
    for (const connection of ["connecting", "closed"]) {
      const view = renderSidebar([], DEFAULT_UI, { connection });
      try {
        const sidebar = q(view.container, "[data-bot-sidebar]")!;
        expect(qa(sidebar, '[role="status"]')).toHaveLength(1);
        expect(qa(sidebar, "[data-bot-sidebar-offline]")).toHaveLength(connection === "closed" ? 1 : 0);
      } finally {
        view.close();
      }
    }
  });

  it("announces a lost connection just above the dock until the host returns", async () => {
    const { container, host } = await mountBotHome();
    const dock = q(container, "[data-bot-home-dock]")!;
    expect(q(container, "[data-bot-sidebar-offline]")).toBeNull();
    act(() => host.drop());
    const notice = await waitFor(() => q(container, "[data-bot-sidebar-offline]"), "the offline notice");
    expect(notice.nextElementSibling).toBe(dock);
    expect(notice.getAttribute("role")).toBe("status");
    expect(notice.textContent).toBe("Host offline");
    expect(q(dock, "[data-bot-home-owner]")?.getAttribute("aria-label")).toContain("Host offline");
    act(() => host.reconnect());
    await waitFor(() => !q(container, "[data-bot-sidebar-offline]"), "the notice to clear");
  });

  it("opens what several bots share as its thread, with the board beside it", async () => {
    const { container, store } = await mountBotHome();
    await click(await waitFor(() => q(container, "[data-room-row]"), "the shared conversation"), "the shared conversation");
    expect(store.get()).toMatchObject({ mode: "threads", threadId: "t-copy" });
  });
});

describe("New bot and search", () => {
  const sampleRows: BotRowData[] = [
    { botId: "main", threadId: null, name: "GOAT", purpose: "", face: null, role: "main", state: "idle", line: "Chief of staff", updatedAt: null, card: null },
    { botId: "scout", threadId: null, name: "Scout", purpose: "", face: null, role: "member", state: "idle", line: "Finds docs quickly", updatedAt: null, card: null },
    { botId: "ci", threadId: null, name: "CI Watch", purpose: "", face: null, role: "member", state: "working", line: "Checking build logs", updatedAt: null, card: null },
  ];

  it("keeps New bot icon-only alongside search in the dock", () => {
    const onNewBot = vi.fn();
    const view = renderSidebar(sampleRows, DEFAULT_UI, { onNewBot });
    try {
      const dock = q(view.container, "[data-bot-home-dock]")!;
      const search = q(view.container, '[data-bot-home-dock] input[type="search"][data-bot-sidebar-search]') as HTMLInputElement;
      expect(search).not.toBeNull();
      expect(search.placeholder).toBe("Search");
      expect(search.getAttribute("aria-label")).toBe("Search bots and chats");
      expect(q(view.container, "[data-bot-sidebar-search-clear]")).toBeNull();

      const newBotBtn = q(dock, "button[data-new-bot-button]")!;
      expect(newBotBtn.getAttribute("aria-label")).toBe("New bot");
      expect(newBotBtn.hasAttribute("title")).toBe(false);
      expect(newBotBtn.textContent).toBe("");
      expect(newBotBtn.querySelector("svg")).not.toBeNull();
      act(() => newBotBtn.click());
      expect(onNewBot).toHaveBeenCalledTimes(1);
    } finally {
      view.close();
    }
  });

  it("filters bots live by name or line, clears on clear button or Escape, and opens palette on Cmd/Ctrl+K", () => {
    const onOpenPalette = vi.fn();
    const view = renderSidebar(sampleRows, DEFAULT_UI, { onOpenPalette });
    try {
      const search = q(view.container, 'input[type="search"][data-bot-sidebar-search]') as HTMLInputElement;

      // Filter by roster bot name (case-insensitive)
      act(() => setSearchValue(search, "SCOUT"));
      expect(q(view.container, '[data-tile="main"]')).toBeNull();
      expect(qa(view.container, "[data-bot-row]").map((el) => el.dataset.botRow)).toEqual(["scout"]);
      expect(q(view.container, "[data-bot-sidebar-search-clear]")).not.toBeNull();

      // Filter by status line (case-insensitive)
      act(() => setSearchValue(search, "build LOGS"));
      expect(qa(view.container, "[data-bot-row]").map((el) => el.dataset.botRow)).toEqual(["ci"]);

      // A bot of the shelf is found in the list
      act(() => setSearchValue(search, "goat"));
      expect(q(view.container, "[data-tile]")).toBeNull();
      expect(qa(view.container, "[data-bot-row]").map((el) => el.dataset.botRow)).toEqual(["main"]);

      // Nothing found offers a way back to everything.
      act(() => setSearchValue(search, "zzz"));
      act(() => q(view.container, "[data-bot-search-empty-clear]")!.click());
      expect(search.value).toBe("");

      // Enter opens the first match.
      act(() => setSearchValue(search, "scout"));
      act(() => { search.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true })); });
      expect(view.get()).toMatchObject({ mode: "bots", botId: "scout" });

      // Clear via clear button restores all bots
      act(() => q(view.container, "[data-bot-sidebar-search-clear]")!.click());
      expect(search.value).toBe("");
      expect(q(view.container, "[data-bot-sidebar-search-clear]")).toBeNull();
      expect(q(view.container, '[data-tile="main"]')).not.toBeNull();
      expect(qa(view.container, "[data-bot-row]").map((el) => el.dataset.botRow)).toEqual(["ci", "scout"]);

      // Clear via Escape key
      act(() => setSearchValue(search, "scout"));
      expect(qa(view.container, "[data-bot-row]")).toHaveLength(1);
      act(() => { search.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true })); });
      expect(search.value).toBe("");
      expect(qa(view.container, "[data-bot-row]")).toHaveLength(2);

      // Cmd+K / Ctrl+K opens command palette
      act(() => { search.dispatchEvent(new KeyboardEvent("keydown", { key: "k", metaKey: true, bubbles: true, cancelable: true })); });
      act(() => { search.dispatchEvent(new KeyboardEvent("keydown", { key: "K", ctrlKey: true, bubbles: true, cancelable: true })); });
      expect(onOpenPalette).toHaveBeenCalledTimes(2);
    } finally {
      view.close();
    }
  });
});
