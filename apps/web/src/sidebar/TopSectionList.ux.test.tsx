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
import { type SidebarProviderEntry } from "../components/sidebar/SidebarThreadRow.tsx";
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

it("lifts a delegated child's pending question onto the section row like the project row", () => {
  const { host } = setup([makeCard("owner")], { childAttention: key => key.endsWith("::owner") ? "input" : undefined });
  expect(host.querySelector('[data-top-member="owner"] [data-top-status]')?.getAttribute("data-top-status")).toBe("input");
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

it("keeps threads waiting on the person listed past the limit, while a running one counts toward it", () => {
  const { rows, more } = mountLimited(5, null, { waiting: "a9", running: "a7", childWaiting: "b6" });
  expect([rows("a"), rows("b")]).toEqual(["123459", "123456"]);
  expect([more("a")!.textContent, more("b")!.textContent]).toEqual(["Show 3 more", "Show 1 more"]);
});
