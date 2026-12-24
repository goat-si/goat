// @vitest-environment jsdom
// W5 S5a bot sidebar (PRD v3 A1, A3, A4, D3/D4): bots only, a pinned grid capped at two rows with Show more, an explicit
// Pin / Unpin button on every bot, a one-click undoable pin offer after New bot, and the Connect Hub whose links keep
// the bot chat as the return target behind a banner back to it.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { HostClient } from "../host/client.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { demoWorld } from "../host/demoWorld.ts";
import { botRows, emptyState, type BotRowData, type HostState } from "../host/store.ts";
import type { BotProfile } from "../host/wire.ts";
import { DEFAULT_UI, type UiState } from "../ui-state/uiState.ts";
import { BotSidebar, PINNED_EXPANDED_MAX_HEIGHT } from "./BotSidebar.tsx";
import { click, flush, HARNESS_NOW, mountBotHome, setUpDom, tearDown, waitFor } from "./botHomeAppHarness.tsx";
import { makeBotCard } from "./botChatTestHarness.tsx";

// The whole App mounts per test; on a loaded machine that alone can take seconds.
vi.setConfig({ testTimeout: 30_000 });
beforeEach(setUpDom);
afterEach(tearDown);

const q = (root: ParentNode, sel: string) => root.querySelector<HTMLElement>(sel);
const qa = (root: ParentNode, sel: string) => [...root.querySelectorAll<HTMLElement>(sel)];

describe("bot sidebar lists bots only (D3/D4)", () => {
  it("has no Now strip, no Needs you section, no activity list and no thread rows; every row is a bot", async () => {
    const { container, store } = await mountBotHome({ pinned: ["main"] });
    const sidebar = q(container, "[data-bot-sidebar]")!;
    expect(q(container, "[data-now-strip]")).toBeNull();
    expect(sidebar.textContent).not.toContain("Bot activity");
    // The needs-you state is on the bot rows themselves, not a second list headed "Needs you".
    expect(qa(sidebar, "h2, h3").map((h) => h.textContent)).toEqual(["Bots"]);
    expect(q(sidebar, "[data-thread-row], [data-thread-id], [data-sidebar-thread]")).toBeNull();
    const rosterIds = qa(sidebar, "[data-bot-roster] [role=listitem] [data-bot-row]").map((el) => el.dataset.botRow);
    expect(rosterIds.sort()).toEqual(["browser", "ci", "release", "reviewer", "scout", "standup"]);
    expect(qa(sidebar, "[data-bot-roster] [role=listitem]")).toHaveLength(6);
    expect(store.get().pinned).toEqual(["main"]);
  });

  it("names a row's state in words: bold name, one line, Working or Needs you with a labelled blue dot", async () => {
    const { container } = await mountBotHome();
    const row = (id: string) => q(container, `[data-bot-row="${id}"]`)!;
    expect(row("ci").getAttribute("aria-label")).toBe("CI Watch, Working");
    expect(row("ci").querySelector("[data-bot-status]")?.textContent).toBe("Working");
    expect(row("reviewer").getAttribute("aria-label")).toBe("Reviewer, Needs you");
    const dot = row("reviewer").querySelector<HTMLElement>("[data-bot-needs-you-dot]")!;
    expect(dot.getAttribute("role")).toBe("img");
    expect(dot.getAttribute("aria-label")).toBe("Needs you");
    expect(row("reviewer").textContent).toContain("Needs you");
    // Only needs-you rows carry the blue dot.
    expect(row("ci").querySelector("[data-bot-needs-you-dot]")).toBeNull();
    expect(row("scout").querySelector("[data-bot-needs-you-dot]")).toBeNull();
    const name = row("scout").querySelector<HTMLElement>(".bh-row-name")!;
    expect(name.textContent).toBe("Scout");
  });
});

describe("explicit Pin / Unpin", () => {
  it("pins from the row's Pin button and unpins from the tile's Unpin button, both real buttons in the tab order", async () => {
    const { container, store } = await mountBotHome();
    const pinButton = q(container, '[data-pin="scout"]')!;
    expect(pinButton.tagName).toBe("BUTTON");
    expect(pinButton.getAttribute("aria-label")).toBe("Pin Scout");
    expect(pinButton.tabIndex).toBe(0);
    await click(pinButton, "Pin Scout");
    expect(store.get().pinned).toEqual(["scout"]);
    expect(q(container, '[data-tile="scout"]')).not.toBeNull();
    expect(q(container, '[data-bot-row="scout"]')).toBeNull();

    const unpinButton = q(container, '[data-unpin="scout"]')!;
    expect(unpinButton.tagName).toBe("BUTTON");
    expect(unpinButton.getAttribute("aria-label")).toBe("Unpin Scout");
    await click(unpinButton, "Unpin Scout");
    expect(store.get().pinned).toEqual([]);
    expect(q(container, '[data-tile="scout"]')).toBeNull();
    expect(q(container, '[data-bot-row="scout"]')).not.toBeNull();
  });

  it("selects a pinned bot from its tile with the keyboard and marks it selected with aria-current", async () => {
    const { container, store } = await mountBotHome({ pinned: ["scout", "ci"] });
    const tile = q(container, '[data-tile="scout"]')!;
    expect(tile.getAttribute("role")).toBe("button");
    await act(async () => { tile.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true })); });
    expect(store.get().botId).toBe("scout");
    expect(q(container, '[data-tile="scout"]')!.getAttribute("aria-current")).toBe("true");
    expect(q(container, '[data-tile="scout"]')!.dataset.selected).toBe("true");
    expect(q(container, '[data-tile="ci"]')!.hasAttribute("aria-current")).toBe(false);
  });
});

function syntheticRows(count: number): BotRowData[] {
  return Array.from({ length: count }, (_, i) => ({
    botId: "b" + i, threadId: null, name: "Bot " + i, purpose: "", face: null, role: i === 0 ? "main" as const : "member" as const,
    state: "idle" as const, line: "line " + i, updatedAt: null, card: null,
  }));
}

function renderSidebar(rows: BotRowData[], ui: UiState, callbacks?: { onNewBot?: () => void; onOpenPalette?: () => void }) {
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
      <BotSidebar rows={rows} ui={state} setUi={setUi} connection="open" onNewBot={callbacks?.onNewBot ?? (() => {})} onOpenPalette={callbacks?.onOpenPalette ?? (() => {})} connectHub={null} />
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

describe("pinned grid (A3)", () => {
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
      const view = renderSidebar(botRows(next), { ...DEFAULT_UI, pinned: ["goat"] });
      try { return qa(view.container, "[data-bot-roster] .bh-row-name").map((el) => el.textContent); } finally { view.close(); }
    };
    expect(names(state)).toEqual(["아이린", "셔플", "New bot", "New bot 2"]);
    const replied = { ...state, cards: { ...state.cards, "s-b": chat("b", "2026-12-24T13:40:00Z") } };
    expect(names(replied)).toEqual(["New bot 2", "아이린", "셔플", "New bot"]);
  });

  it("shows at most two rows of four faces, then Show more reveals the rest and Show less folds them again", () => {
    const rows = syntheticRows(11);
    const view = renderSidebar(rows, { ...DEFAULT_UI, pinned: rows.map((r) => r.botId) });
    try {
      const grid = q(view.container, "[data-pinned-grid]")!;
      expect(grid.getAttribute("role")).toBe("list");
      expect(grid.getAttribute("aria-label")).toBe("Pinned bots");
      expect(grid.style.display).toBe("flex");
      expect(grid.style.flexWrap).toBe("wrap");
      expect(grid.style.justifyContent).toBe("center");
      expect(qa(grid, "[data-tile]")).toHaveLength(8);
      expect(grid.style.maxHeight).toBe("");
      const toggle = q(view.container, "[data-pinned-toggle]")!;
      expect(toggle.textContent).toBe("Show 3 more");
      expect(toggle.getAttribute("aria-expanded")).toBe("false");
      act(() => toggle.click());
      expect(qa(view.container, "[data-pinned-grid] [data-tile]")).toHaveLength(11);
      expect(q(view.container, "[data-pinned-toggle]")!.textContent).toBe("Show less");
      // Expanded tiles scroll in a bounded area so Show less, the roster and the Connect Hub stay on screen.
      expect(q(view.container, "[data-pinned-grid]")!.style.maxHeight).toBe(PINNED_EXPANDED_MAX_HEIGHT + "px");
      expect(q(view.container, "[data-pinned-grid]")!.style.overflowY).toBe("auto");
      act(() => q(view.container, "[data-pinned-toggle]")!.click());
      expect(qa(view.container, "[data-pinned-grid] [data-tile]")).toHaveLength(8);
    } finally {
      view.close();
    }
  });

  it("needs no Show more while every pinned bot fits in two rows", () => {
    const rows = syntheticRows(8);
    const view = renderSidebar(rows, { ...DEFAULT_UI, pinned: rows.map((r) => r.botId) });
    try {
      expect(qa(view.container, "[data-pinned-grid] [data-tile]")).toHaveLength(8);
      expect(q(view.container, "[data-pinned-toggle]")).toBeNull();
    } finally {
      view.close();
    }
  });

  it("horizontally centers partial rows of 1 to 3 pinned bots", () => {
    const rows = syntheticRows(3);
    const view = renderSidebar(rows, { ...DEFAULT_UI, pinned: rows.map((r) => r.botId) });
    try {
      const grid = q(view.container, "[data-pinned-grid]")!;
      expect(grid.style.display).toBe("flex");
      expect(grid.style.flexWrap).toBe("wrap");
      expect(grid.style.justifyContent).toBe("center");
      expect(qa(grid, "[data-tile]")).toHaveLength(3);
    } finally {
      view.close();
    }
  });
});

describe("new bot pin offer (A3)", () => {
  it("offers to pin a bot made with New bot instead of pinning it, and Undo takes the pin back", async () => {
    const { container, store } = await mountBotHome();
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
    expect(store.get().pinned).not.toContain(botId);
    expect(offer.textContent).toContain("Pin Helper?");

    await click(q(offer, "[data-pin-suggestion-accept]"), "Pin");
    expect(store.get().pinned).toContain(botId);
    expect(store.get().pinSuggestion).toBeNull();
    const done = q(container, '[data-pin-suggestion="pinned"]')!;
    expect(done.getAttribute("role")).toBe("status");
    expect(done.textContent).toContain("Helper is pinned.");

    await click([...done.querySelectorAll("button")].find((b) => b.textContent === "Undo") ?? null, "Undo");
    expect(store.get().pinned).not.toContain(botId);
    expect(q(container, "[data-pin-suggestion]")).toBeNull();
  });

  it("Not now dismisses the offer and leaves the bot unpinned", async () => {
    const { container, store } = await mountBotHome({ pinSuggestion: "scout" });
    const offer = q(container, '[data-pin-suggestion="offer"]')!;
    await click([...offer.querySelectorAll("button")].find((b) => b.textContent === "Not now") ?? null, "Not now");
    expect(store.get().pinSuggestion).toBeNull();
    expect(store.get().pinned).toEqual([]);
    expect(q(container, "[data-pin-suggestion]")).toBeNull();
  });
});

describe("Connect Hub and the way back (A1, A4)", () => {
  it("shows Computers and Channels status in text and returns to the same bot chat in one click", async () => {
    const { container, store } = await mountBotHome();
    const hub = q(container, "[data-bot-sidebar] [data-connect-hub]")!;
    const computers = await waitFor(() => {
      const line = q(hub, '[data-connect-hub-line="computers"]');
      return line && line.textContent?.includes("1 of 1 online") ? line : null;
    }, "the fleet count");
    expect(computers.getAttribute("aria-label")).toBe("Computers, 1 of 1 online. Open Machines settings");
    const channels = await waitFor(() => {
      const line = q(hub, '[data-connect-hub-line="channels"]');
      return line && line.textContent?.includes("Not on this host") ? line : null;
    }, "the Slack status (the demo host has no Slack)");
    expect(channels.textContent).toContain("Channels");
    for (const lineEl of [computers, channels]) {
      const label = q(lineEl, "[data-connect-hub-label]")!;
      expect(label.style.whiteSpace).toBe("nowrap");
      expect(label.style.flexShrink).toBe("0");
      const statusChip = q(lineEl, "[data-connect-hub-status]")!;
      expect(statusChip.style.flexShrink).toBe("1");
      expect(statusChip.style.minWidth).toBe("0px");
    }

    await click(computers, "Computers");
    expect(store.get().mode).toBe("settings");
    expect(store.get().settingsPath).toBe("/settings/machines");
    expect(store.get().returnTo).toEqual({ botId: "reviewer" });
    const banner = await waitFor(() => q(document.body, '[data-return-banner="reviewer"]'), "the return banner");
    expect(banner.getAttribute("role")).toBe("navigation");
    expect(banner.textContent).toContain("Back to Reviewer");

    await click(q(banner, "[data-return-banner-back]"), "Back to Reviewer");
    expect(store.get().mode).toBe("bots");
    expect(store.get().botId).toBe("reviewer");
    expect(store.get().returnTo).toBeNull();
    await flush(0);
    expect(q(document.body, "[data-return-banner]")).toBeNull();
  });

  it("opens Settings > Channels from the hub and drops the way back once the person goes somewhere else", async () => {
    const { container, store } = await mountBotHome({ botId: "ci" });
    await click(q(container, '[data-connect-hub-line="channels"]'), "Channels");
    expect(store.get()).toMatchObject({ mode: "settings", settingsPath: "/settings/channels", returnTo: { botId: "ci" } });
    await waitFor(() => q(document.body, '[data-return-banner="ci"]'), "the return banner");
    // Moving between settings pages keeps the trip; going to Threads ends it.
    act(() => store.set({ settingsPath: "/settings/general" }));
    expect(store.get().returnTo).toEqual({ botId: "ci" });
    act(() => store.set({ mode: "threads", threadId: null }));
    expect(store.get().returnTo).toBeNull();
    await flush(0);
    expect(q(document.body, "[data-return-banner]")).toBeNull();
  });

  it("Dismiss hides the banner and keeps the person on the redirected destination", async () => {
    const { container, store } = await mountBotHome();
    await click(q(container, '[data-connect-hub-line="computers"]'), "Computers");
    const banner = await waitFor(() => q(document.body, "[data-return-banner]"), "the return banner");
    await click(q(banner, "[data-return-banner-dismiss]"), "Dismiss");
    expect(store.get().mode).toBe("settings");
    expect(store.get().settingsPath).toBe("/settings/machines");
    expect(store.get().returnTo).toBeNull();
    expect(q(document.body, "[data-return-banner]")).toBeNull();
  });
});

describe("unified inline search and icon-only New bot header", () => {
  const sampleRows: BotRowData[] = [
    { botId: "main", threadId: null, name: "GOAT", purpose: "", face: null, role: "main", state: "idle", line: "Chief of staff", updatedAt: null, card: null },
    { botId: "scout", threadId: null, name: "Scout", purpose: "", face: null, role: "member", state: "idle", line: "Finds docs quickly", updatedAt: null, card: null },
    { botId: "ci", threadId: null, name: "CI Watch", purpose: "", face: null, role: "member", state: "working", line: "Checking build logs", updatedAt: null, card: null },
  ];

  it("renders a flat inline search input without a kbd chip and an icon-only New bot button", () => {
    const onNewBot = vi.fn();
    const view = renderSidebar(sampleRows, { ...DEFAULT_UI, pinned: ["main"] }, { onNewBot });
    try {
      const header = q(view.container, "[data-bot-sidebar-header]")!;
      const search = q(header, 'input[type="search"][data-bot-sidebar-search]') as HTMLInputElement;
      expect(search).not.toBeNull();
      expect(search.placeholder).toBe("Search");
      expect(search.getAttribute("aria-label")).toBe("Search and commands");
      expect(q(header, "kbd")).toBeNull();
      expect(q(header, ".bh-search")).toBeNull();
      expect(q(header, "[data-bot-sidebar-search-clear]")).toBeNull();

      const newBotBtn = q(header, "button[data-new-bot-button]")!;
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
    const view = renderSidebar(sampleRows, { ...DEFAULT_UI, pinned: ["main"] }, { onOpenPalette });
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

      // Filter by pinned bot name
      act(() => setSearchValue(search, "goat"));
      expect(q(view.container, '[data-tile="main"]')).not.toBeNull();
      expect(qa(view.container, "[data-bot-row]")).toHaveLength(0);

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
