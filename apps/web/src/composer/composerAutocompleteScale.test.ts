// @vitest-environment jsdom
// What one keystroke in the "@", "$" and "/" menus may cost with 2,500 threads, counted in work and never in time
// (scripts/composer-autocomplete-bench.mjs measures the time).
import { readRenderCounts, resetRenderCounts } from "../test/reactRenderCounter.ts";
import { act, createElement, StrictMode, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { ThreadCard } from "@goat2/contracts-rs";
import { corpusCards, corpusCommands, corpusPaths, corpusProviders, corpusSkills, CORPUS_NOW } from "../test/composerAutocompleteCorpus.ts";
import golden from "../test/composerAutocompleteGolden.json" with { type: "json" };
import type { HostClient } from "../host/client.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { ComposerTriggerMenu } from "./ComposerTriggerMenu.tsx";
import { buildSkillTriggerItems, buildSlashMenuItems } from "./composerSkillSlashSources.ts";
import { buildUnifiedAtMentionItems } from "./composerUnifiedMentions.ts";
import type { WorkspacePathSearchPort, WorkspacePathSearchResult } from "./composerPathSearchPort.ts";
import { __resetComposerTriggerCachesForTests, useComposerTriggerSources, type ComposerTriggerItem } from "./useComposerTriggerSources.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const THREADS = 2500;
const SKILLS = corpusSkills(300);
const BASE = {
  globalSkills: [], disabledGlobalSkills: [], disabledBuiltInSkills: [], providerDriver: "codex", catalogSkills: SKILLS, now: CORPUS_NOW,
} as const;

let host: HTMLDivElement;
let root: Root;
beforeEach(() => {
  __resetComposerTriggerCachesForTests();
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
});
afterEach(() => {
  act(() => root.unmount());
  host.remove();
  document.querySelectorAll("body > [data-v1-portal]").forEach((el) => el.remove());
  vi.useRealTimers();
  vi.restoreAllMocks();
});

/** The corpus with every read of a card's title counted. */
function countedCards(): { readonly cards: Record<string, ThreadCard>; readonly count: (card: ThreadCard) => ThreadCard; readonly take: () => number } {
  let reads = 0;
  const count = (card: ThreadCard) => {
    const { title } = card;
    return Object.defineProperty({ ...card }, "title", { enumerable: true, get: () => { reads += 1; return title; } });
  };
  const cards = Object.fromEntries(Object.entries(corpusCards(THREADS)).map(([key, card]) => [key, count(card)]));
  return { cards, count, take: () => { const taken = reads; reads = 0; return taken; } };
}

function atItems(cards: Readonly<Record<string, ThreadCard>>, rawQuery: string, threadId: string | null = null, cwd: string | null = null) {
  return buildUnifiedAtMentionItems({
    ...BASE, locale: "en", rawQuery, cwd, threadId, pathEntries: corpusPaths(50), browserTabs: null, cards, providers: null, computerUseTargets: null,
  });
}
const threadTitles = (items: ReturnType<typeof atItems>) => items.flatMap((item) => (item.kind === "thread" ? [item.title] : []));

it("reads no thread card on a keystroke, and only the changed card after a publication", () => {
  const { cards, count, take } = countedCards();
  atItems(cards, "");
  expect(take()).toBeLessThanOrEqual(THREADS);
  for (const query of ["c", "co", "com", "comp", "자", "자동", "thread:rev"]) atItems(cards, query);
  expect(take()).toBe(0);

  const key = Object.keys(cards)[42] as string;
  const card = cards[key] as ThreadCard;
  const changed = { ...cards, [key]: count({ ...card, title: "Zebra crossing" } as ThreadCard) };
  take();
  expect(threadTitles(atItems(changed, "zebra"))).toEqual(["Zebra crossing"]);
  expect(take()).toBe(1);
  // The map before the publication still answers for itself.
  expect(threadTitles(atItems(cards, "zebra"))).toEqual([]);
});

it("normalizes no thread, skill or command text again once the menu has been typed in", () => {
  const { cards } = countedCards();
  const commands = corpusCommands(100);
  const build = (query: string) => {
    atItems(cards, query);
    buildSkillTriggerItems({ ...BASE, query });
    buildSlashMenuItems({ ...BASE, locale: "en", query, sideChatAvailable: true, canFork: true, showSkillsInSlashMenu: true, providerSlashCommands: commands });
  };
  build("rev");
  const normalize = vi.spyOn(String.prototype, "normalize");
  build("revi");
  build("release 자동");
  expect(normalize).not.toHaveBeenCalled();
});

// The rows of the code before the menus kept anything between keystrokes (0c1534da02), for the same corpus.
it.each(Object.entries(golden))("lists the same rows in the same order as before for %j", (query, ids) => {
  const cards = corpusCards(THREADS);
  const items = buildUnifiedAtMentionItems({
    ...BASE, locale: "en", rawQuery: query, cwd: "/home/dev/goat", threadId: Object.keys(cards)[0] ?? null, pathEntries: corpusPaths(50), browserTabs: null, cards,
    providers: corpusProviders(), computerUseTargets: null,
  });
  expect(items.map((item) => item.id)).toEqual(ids);
});

it("breaks a tie between threads by id, whatever their title length, and by project first", () => {
  const card = (id: string, title: string, projectId: string) =>
    ({ id, kind: "user", title, projectId, updatedAt: "2026-12-01T00:00:00Z", engine: { cwd: "/repo/" + projectId } }) as unknown as ThreadCard;
  const cards = {
    z: card("z", "to fix", "one"), a: card("a", "please go and fix", "one"), b: card("b", "someone must fix", "one"), c: card("c", "nobody could fix", "one"),
    y: card("y", "later fix", "two"), here: card("here", "open", "one"), there: card("there", "open", "two"),
  };
  const ids = (active: string) => atItems(cards, "fix", active).flatMap((item) => (item.kind === "thread" ? [item.threadId] : []));
  expect(ids("here")).toEqual(["a", "b", "c"]);
  // The same cards seen from a thread of the other project: the kept candidates do not keep the first project's bonus.
  expect(ids("there")).toEqual(["y", "a", "b"]);
});

const skillRows = (count: number): ReadonlyArray<ComposerTriggerItem> => buildSkillTriggerItems({ ...BASE, providerDriver: null, catalogSkills: SKILLS.slice(0, count).map((skill) => ({ ...skill, source: "goat" as const })), query: "" });
const options = () => [...document.querySelectorAll('[role="option"]')];

function MenuHarness({ items, highlighted }: { readonly items: ReadonlyArray<ComposerTriggerItem>; readonly highlighted: number }) {
  return createElement(ComposerTriggerMenu, {
    open: true, triggerKind: "skill", items, highlightedIndex: highlighted, isLoading: false, emptyMessage: "", onHighlightIndex: () => {}, onSelect: () => {}, onDismiss: () => {},
  });
}

it("draws a long list in steps and keeps every row reachable by keyboard and by scrolling", () => {
  const items = skillRows(300);
  expect(items).toHaveLength(300);
  act(() => root.render(createElement(MenuHarness, { items, highlighted: 0 })));
  expect(options()).toHaveLength(30);
  expect(options()[0]?.getAttribute("aria-setsize")).toBe("300");
  expect(options()[29]?.getAttribute("aria-posinset")).toBe("30");

  // Scrolled to the end of what is drawn (jsdom reports every size as 1 here): the next step follows.
  const list = document.querySelector('[role="listbox"]') as HTMLElement;
  Object.defineProperty(list, "clientHeight", { configurable: true, value: 1 });
  act(() => { list.dispatchEvent(new Event("scroll", { bubbles: true })); });
  expect(options()).toHaveLength(60);

  // ArrowUp from the first row wraps to the last one: it is drawn in the same commit that highlights it.
  act(() => root.render(createElement(MenuHarness, { items, highlighted: 299 })));
  expect(options()).toHaveLength(300);
  expect(document.querySelector('[data-highlighted="true"]')?.getAttribute("data-trigger-option-index")).toBe("299");
});

it("renders only the two rows a highlight move leaves and enters", () => {
  const items = skillRows(50);
  act(() => root.render(createElement(MenuHarness, { items, highlighted: 3 })));
  resetRenderCounts();
  act(() => root.render(createElement(MenuHarness, { items, highlighted: 4 })));
  expect(readRenderCounts().byName.get("TriggerMenuRow")).toBe(2);
});

it("drops a late file answer for a query that has moved on, and keeps the rows an equal answer rebuilds", async () => {
  vi.useFakeTimers();
  const asked: Array<{ readonly query: string; readonly signal: AbortSignal | undefined; readonly answer: (result: WorkspacePathSearchResult) => void }> = [];
  const pathSearchPort: WorkspacePathSearchPort = {
    search: ({ query, signal }) => new Promise((answer) => asked.push({ query, signal, answer })),
  };
  let setQuery: (query: string) => void = () => {};
  let setCards: (cards: Record<string, ThreadCard>) => void = () => {};
  const seen: Array<ReadonlyArray<ComposerTriggerItem>> = [];
  const initial = corpusCards(200);
  function Harness() {
    const [query, changeQuery] = useState("com");
    const [cards, changeCards] = useState(initial);
    setQuery = changeQuery;
    setCards = changeCards;
    seen.push(useComposerTriggerSources({
      trigger: { kind: "path", query, rangeStart: 0, rangeEnd: query.length + 1 }, cwd: "/repo", threadId: null, sideChatAvailable: false, canFork: false,
      pathSearchPort, cardsOverride: cards, composerSkillsOverride: SKILLS, computerUseTargetsOverride: null,
    }).items);
    return null;
  }
  const paths = () => (seen.at(-1) ?? []).flatMap((item) => (item.kind === "path" ? [item.path] : []));
  act(() => root.render(createElement(Harness)));
  await act(async () => vi.advanceTimersByTimeAsync(100));
  act(() => setQuery("comp"));
  // Two quick characters ask once: the first one's timer is cleared before it fires.
  act(() => setQuery("compo"));
  await act(async () => vi.advanceTimersByTimeAsync(100));
  expect(asked.map((request) => request.query)).toEqual(["com", "compo"]);
  expect(asked[0]?.signal?.aborted).toBe(true);

  await act(async () => asked[1]?.answer({ entries: [{ path: "src/composer.ts", kind: "file" }], truncated: false }));
  await act(async () => asked[0]?.answer({ entries: [{ path: "src/common.ts", kind: "file" }], truncated: false }));
  expect(paths()).toEqual(["src/composer.ts"]);

  // A card published for a thread that is not in the list changes nothing the menu gets.
  const before = seen.at(-1);
  const [key, card] = Object.entries(initial).find(([, value]) => !value.title.includes("composer")) as [string, ThreadCard];
  act(() => setCards({ ...initial, [key]: { ...card, updatedAt: "2026-12-24T01:00:00Z" } }));
  expect(seen.at(-1)).toBe(before);
});

it("shows a renamed thread in the open menu within a quarter second, and the current cards at once when it opens again", async () => {
  vi.useFakeTimers();
  const card = (title: string) => ({ t: { id: "t", kind: "user", title, updatedAt: "2026-12-01T00:00:00Z", engine: { cwd: "/repo" } } as unknown as ThreadCard });
  const listeners = new Set<() => void>();
  let snapshot = { connection: "open", state: { cards: card("zebra one"), bots: {} } };
  const publish = (title: string) => {
    snapshot = { ...snapshot, state: { ...snapshot.state, cards: card(title) } };
    for (const listener of [...listeners]) listener();
  };
  const client = {
    subscribe: (listener: () => void) => { listeners.add(listener); return () => { listeners.delete(listener); }; },
    getSnapshot: () => snapshot,
    watchSettings: () => () => {},
    rescanGlobalSkills: async () => ({ ok: true, value: {} }),
    setDocumentHidden: () => {},
  } as unknown as HostClient;
  // One port for every render: a new one restarts the file search.
  const pathSearchPort: WorkspacePathSearchPort = { search: async () => ({ entries: [], truncated: false }) };
  let setOpen: (open: boolean) => void = () => {};
  let items: ReadonlyArray<ComposerTriggerItem> = [];
  function Harness() {
    const [open, changeOpen] = useState(true);
    setOpen = changeOpen;
    ({ items } = useComposerTriggerSources({
      trigger: open ? { kind: "path", query: "zebra", rangeStart: 0, rangeEnd: 6 } : null, cwd: "/repo", threadId: null, sideChatAvailable: false, canFork: false,
      pathSearchPort, composerSkillsOverride: SKILLS, computerUseTargetsOverride: null,
    }));
    return null;
  }
  const titles = () => items.flatMap((item) => (item.kind === "thread" ? [item.title] : []));
  const value = { client, now: () => new Date(CORPUS_NOW), desktop: false, build: null } as unknown as Parameters<typeof HostProvider>[0]["value"];
  await act(async () => root.render(createElement(StrictMode, null, createElement(HostProvider, { value, children: createElement(Harness) }))));
  expect(titles()).toEqual(["zebra one"]);

  act(() => publish("zebra two"));
  act(() => publish("zebra three"));
  await act(async () => vi.advanceTimersByTimeAsync(250));
  expect(titles()).toEqual(["zebra three"]);

  act(() => setOpen(false));
  act(() => publish("zebra four"));
  act(() => setOpen(true));
  expect(titles()).toEqual(["zebra four"]);
});
