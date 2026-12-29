// @vitest-environment jsdom
import { act, createElement, useSyncExternalStore, type ComponentProps } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import type { EnvironmentThreadShell } from "@goat2/client/runtime/state/models";
import { DEFAULT_CLIENT_SETTINGS } from "@goat2/contracts/settings";
import { __setClientSettingsForTests } from "../hooks/useSettings.ts";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { threadKey } from "../host/threadIdentity.ts";
import { cardShell, type Goat2SidebarCard } from "./cardShell.ts";
import { makeCard } from "./testing/projectViewFixtures.ts";
import { TopSectionList, type ShortcutActions } from "./TopSectionList.tsx";
import { ThreadRenameInput, type SidebarProviderEntry } from "../components/sidebar/SidebarThreadRow.tsx";
import { changeTopSections, readTopSections, subscribeTopSections } from "./topSections.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
const storageKey = "goat2:sidebar:top-sections:v1";
const keyOf = (thread: Pick<EnvironmentThreadShell, "environmentId" | "id">) => thread.environmentId + "::" + thread.id;
let cleanups: Array<() => void> = [];
afterEach(() => {
  for (const cleanup of cleanups) cleanup();
  cleanups = [];
  localStorage.clear();
  readTopSections();
});

function mount(node: React.ReactElement) {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => root.render(node));
  const unmount = () => { act(() => root.unmount()); host.remove(); };
  cleanups.push(() => { if (host.isConnected) unmount(); });
  return { host, rerender: (next: React.ReactElement) => act(() => root.render(next)), unmount };
}

function setup(cards: Goat2SidebarCard[], actions: Partial<ShortcutActions> = {}, extra: { onNewThread?: (section: { id: string; title: string }) => void } = {}) {
  setWebLocaleForTest("en");
  const byId = Object.fromEntries(cards.map(card => [card.id, card]));
  const threads = cards.map(card => cardShell(card, byId)!);
  const cardByKey = new Map(threads.map((thread, index) => [keyOf(thread), cards[index]!]));
  localStorage.setItem(storageKey, JSON.stringify({ sections: [{ id: "rel", title: "Release", collapsed: false, members: cards.map(card => threadKey(card.id, card.machine)) }], hideInProjects: false }));
  const full: ShortcutActions = { providers: new Map(), projectName: () => "Alpha", open: vi.fn(), menu: vi.fn(), ...actions };
  const props = { state: readTopSections(), threads, keyOf, cardByKey, actions: full, active: null, sortOrder: "updated_at" as const, ...extra };
  return { ...mount(createElement(TopSectionList, props)), props, threads, actions: full };
}

it("persists compact mode and omits the flag again when disabled", () => {
  expect(readTopSections().compact).toBe(false);
  changeTopSections({ type: "compact" });
  expect(readTopSections().compact).toBe(true);
  expect(JSON.parse(localStorage.getItem(storageKey)!).compact).toBe(true);
  changeTopSections({ type: "compact" });
  expect(readTopSections().compact).toBe(false);
  expect(JSON.parse(localStorage.getItem(storageKey)!)).not.toHaveProperty("compact");
});

it("compact rows drop the project line and keep the project for hover and assistive tech", () => {
  const { host, rerender, props } = setup([makeCard("a")]);
  const row = () => host.querySelector<HTMLElement>('[data-top-member="a"]')!;
  expect(row().querySelector("[data-top-project]")?.textContent).toBe("Alpha");
  const toggle = host.querySelector<HTMLButtonElement>("[data-top-compact]")!;
  expect(toggle.getAttribute("aria-pressed")).toBe("false");
  act(() => toggle.click());
  rerender(createElement(TopSectionList, { ...props, state: readTopSections() }));
  expect(host.querySelector("[data-top-compact]")!.getAttribute("aria-pressed")).toBe("true");
  expect(row().querySelector("[data-top-project]")).toBeNull();
  expect(row().getAttribute("aria-description")).toBe("Alpha");
});

it("shows running, unread completion and needs-input as three distinct indicators", () => {
  const { host } = setup([
    makeCard("run", { status: "running", activeRunId: "r1" } as Partial<Goat2SidebarCard>),
    makeCard("done", { unread: true, latestRunOutcome: "completed", latestRunCompletedAt: "2026-12-01T10:00:00.000Z" }),
    makeCard("ask", { status: "needs_you", needsYou: { kind: "question", summary: "Which columns?" } }),
    makeCard("quiet"),
  ]);
  const status = (id: string) => host.querySelector('[data-top-member="' + id + '"] [data-top-status]');
  expect(status("run")?.getAttribute("data-top-status")).toBe("working");
  expect(status("run")?.querySelector("[data-sidebar-spinner]")).not.toBeNull();
  expect(status("done")?.getAttribute("data-top-status")).toBe("done");
  expect(status("ask")?.getAttribute("data-top-status")).toBe("input");
  expect(status("ask")?.textContent).toContain("Needs input");
  expect(status("quiet")).toBeNull();
});

it("lifts a delegated child's pending question onto the section row like the project row", () => {
  const { host } = setup([makeCard("owner")], { childAttention: key => key.endsWith("::owner") ? "input" : undefined });
  expect(host.querySelector('[data-top-member="owner"] [data-top-status]')?.getAttribute("data-top-status")).toBe("input");
});

it("opens the row menu from a section row with rename available and renames inline there", () => {
  const commit = vi.fn();
  const menu = vi.fn();
  const { host, rerender, props, threads } = setup([makeCard("a", { title: "Old title" })], { menu });
  const row = host.querySelector<HTMLElement>('[data-top-member="a"]')!;
  act(() => { row.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, clientX: 4, clientY: 5 })); });
  expect(menu).toHaveBeenCalledWith(keyOf(threads[0]!), { x: 4, y: 5 }, "section");
  const change = vi.fn();
  rerender(createElement(TopSectionList, { ...props, actions: { ...props.actions, renaming: { key: keyOf(threads[0]!), title: "New title" }, rename: { change, commit, cancel: vi.fn(), Input: ThreadRenameInput } } }));
  const input = host.querySelector<HTMLInputElement>('[data-top-section] input[aria-label]')!;
  expect(input.value).toBe("New title");
  act(() => { input.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true })); });
  expect(commit).toHaveBeenCalledWith(threads[0], "New title");
});

it("+ on a section header starts a new thread for that section", () => {
  const onNewThread = vi.fn();
  const { host } = setup([makeCard("a")], {}, { onNewThread });
  act(() => host.querySelector<HTMLButtonElement>('[data-top-section="rel"] [data-top-new-thread]')!.click());
  expect(onNewThread).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ id: "rel", title: "Release" }));
});

// #6198: rows inside a section follow the sidebar's thread sort (Recent activity or Creation date) like the project rows;
// the sections keep the order the person gave them, and each row keeps its provider icon.
it("orders section rows by the sidebar thread sort while the sections keep their order and icons", () => {
  setWebLocaleForTest("en");
  const cards = [
    makeCard("old", { createdAt: "2026-11-02T10:00:00.000Z", updatedAt: "2026-12-01T09:00:00.000Z" }),
    makeCard("mid", { createdAt: "2026-11-03T10:00:00.000Z", updatedAt: "2026-12-01T10:00:00.000Z",
      engine: { providerInstanceId: "claude", modelSelection: { instanceId: "claude", model: "opus" }, runtimeMode: "full-access", cwd: "/work/alpha" } }),
    makeCard("new", { createdAt: "2026-11-01T10:00:00.000Z", updatedAt: "2026-12-01T11:00:00.000Z" }),
    makeCard("hot", { createdAt: "2026-11-04T10:00:00.000Z", updatedAt: "2026-12-01T12:00:00.000Z" }),
  ];
  const shells = (list: Goat2SidebarCard[]) => {
    const byId = Object.fromEntries(list.map(card => [card.id, card]));
    const threads = list.map(card => cardShell(card, byId)!);
    return { threads, cardByKey: new Map(threads.map((thread, index) => [keyOf(thread), list[index]!])) };
  };
  localStorage.setItem(storageKey, JSON.stringify({ hideInProjects: false, sections: [
    { id: "rel", title: "Release", collapsed: false, members: ["old", "mid", "new"] },
    { id: "ops", title: "Ops", collapsed: false, members: ["hot"] },
  ] }));
  const codex = { instanceId: "codex", driverKind: "codex", enabled: true, displayName: "Codex" } as SidebarProviderEntry;
  const claude = { instanceId: "claude", driverKind: "claudeAgent", enabled: true, displayName: "Claude" } as SidebarProviderEntry;
  const actions: ShortcutActions = { providers: new Map([["codex", codex], ["claude", claude]]), projectName: () => "Alpha", open: vi.fn(), menu: vi.fn() };
  const props = { state: readTopSections(), ...shells(cards), keyOf, actions, active: null, sortOrder: "updated_at" as const };
  const { host, rerender } = mount(createElement(TopSectionList, props));
  const order = () => [...host.querySelectorAll("[data-top-section]")].map(section =>
    section.getAttribute("data-top-section") + ":" + [...section.querySelectorAll("[data-top-member]")].map(row => row.getAttribute("data-top-member")).join(","));
  // Each row keeps its own thread's provider icon wherever the sort puts it.
  const icons = () => [...host.querySelectorAll("[data-top-member]")].map(row =>
    row.getAttribute("data-top-member") + "=" + row.querySelector('[role="img"]')?.getAttribute("aria-label"));
  const expectedIcons = (ids: string) => ids.split(",").map(id => id + "=" + (id === "mid" ? "Claude" : "Codex"));
  expect(order()).toEqual(["rel:new,mid,old", "ops:hot"]);
  expect(icons()).toEqual(expectedIcons("new,mid,old,hot"));

  // A message in the bottom thread makes it the most recent: it moves to the top of its own section only.
  const sent = cards.map(card => card.id === "old" ? { ...card, updatedAt: "2026-12-01T12:30:00.000Z" } : card);
  rerender(createElement(TopSectionList, { ...props, ...shells(sent) }));
  expect(order()).toEqual(["rel:old,new,mid", "ops:hot"]);
  expect(icons()).toEqual(expectedIcons("old,new,mid,hot"));

  rerender(createElement(TopSectionList, { ...props, ...shells(sent), sortOrder: "created_at" }));
  expect(order()).toEqual(["rel:mid,old,new", "ops:hot"]);
  expect(icons()).toEqual(expectedIcons("mid,old,new,hot"));
  expect(readTopSections().sections.map(section => section.members)).toEqual([["old", "mid", "new"], ["hot"]]);
});

it("renders fallback provider icon for remote numbered accounts (antigravity-3) missing from local catalog", () => {
  const remoteCard = makeCard("remote-ag", {
    machine: { nodeId: "lidge", name: "lidge" },
    engine: {
      providerInstanceId: "antigravity-3",
      modelSelection: { instanceId: "antigravity-3", model: "gemini-4-neon" },
      runtimeMode: "full-access",
      cwd: "/work/alpha",
    },
  });
  const memberKey = threadKey(remoteCard.id, remoteCard.machine);
  const { host } = setup([remoteCard]);
  const row = [...host.querySelectorAll<HTMLElement>("[data-top-member]")].find(
    (el) => el.getAttribute("data-top-member") === memberKey,
  );
  expect(row).not.toBeUndefined();
  const img = row?.querySelector('[role="img"]');
  expect(img).not.toBeNull();
  expect(img?.getAttribute("aria-label")).toBe("Antigravity 3");
  expect(img?.querySelector("svg")).not.toBeNull();
});

// #7001: one button folds or opens every section, as the Projects row's button does for projects.
it("collapses every section while any is open and expands them once all are folded", () => {
  const { host, rerender, props } = setup([makeCard("a")]);
  const show = (...folds: boolean[]) => {
    localStorage.setItem(storageKey, JSON.stringify({ hideInProjects: false, sections: folds.map((collapsed, index) =>
      ({ id: "s" + index, title: "Section " + index, collapsed, members: index === 0 ? ["a"] : [] })) }));
    rerender(createElement(TopSectionList, { ...props, state: readTopSections() }));
  };
  const refresh = () => rerender(createElement(TopSectionList, { ...props, state: readTopSections() }));
  const button = () => host.querySelector<HTMLButtonElement>("[data-top-toggle-all]");
  const expanded = () => [...host.querySelectorAll("[data-top-toggle]")].map(row => row.getAttribute("aria-expanded"));
  expect(button(), "one section has its own toggle").toBeNull();

  show(true, false, true);
  expect(button()!.getAttribute("aria-label")).toBe("Collapse all sections");
  expect(button()!.getAttribute("data-top-toggle-all")).toBe("collapse");
  expect([...button()!.parentElement!.querySelectorAll("button")].indexOf(button()!), "existing controls keep their place at the edge").toBe(0);
  button()!.focus();
  act(() => button()!.click());
  refresh();
  expect(expanded()).toEqual(["false", "false", "false"]);
  expect(button()!.getAttribute("aria-label")).toBe("Expand all sections");
  expect(document.activeElement, "the same button stays focused, so a second press undoes the first").toBe(button());
  act(() => button()!.click());
  refresh();
  expect(expanded()).toEqual(["true", "true", "true"]);
  expect(host.querySelector('[data-top-member="a"]')).not.toBeNull();

  // The shortcut presses the button while a section row has focus: the fold hands focus to that section's header.
  host.querySelector<HTMLElement>('[data-top-member="a"]')!.focus();
  act(() => button()!.click());
  refresh();
  expect(document.activeElement).toBe(host.querySelector('[data-top-section="s0"] [data-top-toggle]'));
});
// #7555: Threads per section lists the first N rows of each open section, in the order the sidebar sorts them.
function mountLimited(limit: number | null, active: string | null = null, { waiting = "", running = "", childWaiting = "" } = {}) {
  setWebLocaleForTest("en");
  const at = (minute: number) => "2026-12-01T10:" + String(minute).padStart(2, "0") + ":00.000Z";
  // a1 ran last and was created first, so the two sorts are each other's reverse.
  const cards = [...[1, 2, 3, 4, 5, 6, 7, 8, 9].map(n => makeCard("a" + n, { updatedAt: at(50 - n), createdAt: at(n) })),
    ...[1, 2, 3, 4, 5, 6, 7].map(n => makeCard("b" + n, { updatedAt: at(50 - n), createdAt: at(n) }))];
  for (const card of cards) {
    if (card.id === waiting) Object.assign(card, { status: "needs_you", needsYou: { kind: "question", summary: "Which columns?" } });
    if (card.id === running) Object.assign(card, { status: "running", activeRunId: "r1" });
  }
  const byId = Object.fromEntries(cards.map(card => [card.id, card]));
  const threads = cards.map(card => cardShell(card, byId)!);
  const cardByKey = new Map(threads.map((thread, index) => [keyOf(thread), cards[index]!]));
  const members = (prefix: string) => cards.map(card => card.id).filter(id => id.startsWith(prefix)).toReversed();
  localStorage.setItem(storageKey, JSON.stringify({ hideInProjects: false, sections: [
    { id: "a", title: "Alpha", collapsed: false, members: members("a") },
    { id: "b", title: "Beta", collapsed: false, members: members("b") },
  ] }));
  const settings = (sidebarSectionThreadPreviewCount: number | null) =>
    __setClientSettingsForTests({ ...DEFAULT_CLIENT_SETTINGS, sidebarSectionThreadPreviewCount });
  const restore = settings(limit);
  cleanups.push(() => restore[Symbol.dispose]());
  const actions: ShortcutActions = { providers: new Map(), projectName: () => "Alpha", open: vi.fn(), menu: vi.fn(),
    childAttention: key => key.endsWith("::" + childWaiting) ? "approval" : undefined };
  const Live = (props: Pick<ComponentProps<typeof TopSectionList>, "sortOrder" | "active">) => createElement(TopSectionList, {
    state: useSyncExternalStore(subscribeTopSections, readTopSections), threads, keyOf, cardByKey, actions, ...props });
  const view = mount(createElement(Live, { sortOrder: "updated_at", active }));
  const section = (id: string) => view.host.querySelector('[data-top-section="' + id + '"]')!;
  return {
    rows: (id: string) => [...section(id).querySelectorAll("[data-top-member]")].map(row => row.getAttribute("data-top-member")!.slice(1)).join(""),
    more: (id: string) => section(id).querySelector<HTMLButtonElement>("[data-top-show-more]"),
    fold: (id: string) => act(() => section(id).querySelector<HTMLButtonElement>("[data-top-toggle]")!.click()),
    setLimit: (next: number | null) => act(() => { settings(next); }),
    rerender: (sortOrder: "updated_at" | "created_at", open = active) => view.rerender(createElement(Live, { sortOrder, active: open })),
  };
}

it("lists the first threads of a section, reveals the rest of that section only and goes back", () => {
  const { rows, more, fold } = mountLimited(5);
  expect([rows("a"), rows("b")]).toEqual(["12345", "12345"]);
  expect([more("a")!.textContent, more("b")!.textContent]).toEqual(["Show 4 more", "Show 2 more"]);
  expect(more("a")!.getAttribute("aria-expanded")).toBe("false");
  more("a")!.focus();
  act(() => more("a")!.click());
  expect([rows("a"), rows("b")]).toEqual(["123456789", "12345"]);
  expect([more("a")!.textContent, more("b")!.textContent]).toEqual(["Show less", "Show 2 more"]);
  expect(more("a")!.getAttribute("aria-expanded")).toBe("true");
  expect(document.activeElement, "a second press undoes the first").toBe(more("a"));
  act(() => more("a")!.click());
  expect(rows("a")).toBe("12345");
  expect(more("a")!.textContent).toBe("Show 4 more");

  act(() => more("a")!.click());
  fold("a");
  expect(more("a")).toBeNull();
  fold("a");
  expect(rows("a"), "folding a section puts it back on its short list").toBe("12345");
});

it("takes the first threads of the current sort", () => {
  const { rows, more, rerender } = mountLimited(3);
  expect(rows("a")).toBe("123");
  rerender("created_at");
  expect(rows("a")).toBe("987");
  expect(more("a")!.textContent).toBe("Show 6 more");
  act(() => more("a")!.click());
  expect(rows("a")).toBe("987654321");
});

it("lists every thread without a button for Show all and for a section within the limit", () => {
  const { rows, more, setLimit } = mountLimited(null);
  expect([rows("a"), rows("b")]).toEqual(["123456789", "1234567"]);
  expect([more("a"), more("b")]).toEqual([null, null]);
  setLimit(7);
  expect([rows("a"), rows("b")]).toEqual(["1234567", "1234567"]);
  expect([more("a")!.textContent, more("b")]).toEqual(["Show 2 more", null]);
});

it("keeps the open thread listed at its place in the sort, as a project does", () => {
  const { rows, more, rerender } = mountLimited(5, "a8");
  expect(rows("a")).toBe("123458");
  expect(more("a")!.textContent).toBe("Show 3 more");
  rerender("updated_at", "b6");
  expect([rows("a"), rows("b")]).toEqual(["12345", "123456"]);
  expect(more("b")!.textContent).toBe("Show 1 more");
});

it("keeps threads waiting on the person listed past the limit, while a running one counts toward it", () => {
  const { rows, more } = mountLimited(5, null, { waiting: "a9", running: "a7", childWaiting: "b6" });
  expect([rows("a"), rows("b")]).toEqual(["123459", "123456"]);
  expect([more("a")!.textContent, more("b")!.textContent]).toEqual(["Show 3 more", "Show 1 more"]);
});
