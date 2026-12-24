// @vitest-environment jsdom
// The launched threads a host holds back (launch_pages/3) read in the sidebar as if their cards were here.
import { expect, it, vi } from "vitest";
import { renderToStaticMarkup } from "react-dom/server";
import type { ProjectPageState } from "@goat2/client";
import type { ThreadCard } from "@goat2/contracts-rs";
import { scopeThreadRef, scopedThreadKey } from "@goat2/client/scoped-refs";
import type { EnvironmentThreadShell } from "@goat2/client/runtime/state/models";
import { resolveThreadPriorityRank } from "@goat2/client/runtime/state/threadListPriority";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { blankCard } from "../host/fakeHost.ts";
import type { Goat2SidebarCard } from "./cardShell.ts";
import { launchDotLegend, useLaunchControls } from "./Goat2SidebarLaunchGroup.tsx";
import { heldUnreadOf, heldUnreadUnder, readHeldUnread } from "./heldLaunches.ts";
import { deriveSidebarPartition, deriveSidebarShells, type SidebarPartitionResult } from "./sidebarPartitionCache.ts";
import { runPriorityRead } from "./runPriorityRead.ts";
import { buildSidebarVirtualItems } from "./ThreadSidebarVirtualList.tsx";
import { useLaunchRows } from "./useProjectLaunchFold.ts";

const at = "2026-12-11T12:00:00.000Z";
const key = (id: string) => scopedThreadKey(scopeThreadRef(GOAT2_ENVIRONMENT_ID, id));
const keyOf = (row: Pick<EnvironmentThreadShell, "id" | "environmentId">) => scopedThreadKey(scopeThreadRef(row.environmentId, row.id));
const by = (threadId: string) => ({ kind: "launch", via: "thread_launch", threadId });
const card = (id: string, patch: Partial<Goat2SidebarCard> = {}): Goat2SidebarCard => ({
  ...blankCard(id, "user", id, at, { botId: null, parent: null, model: "gpt-6", cwd: "/work", projectId: "project" }),
  createdAt: at, latestAnswerExcerpt: "done", ...patch,
});
const held = (parentThreadId: string, remaining: number, unreadCount?: number): ProjectPageState => ({
  projectId: null, parentThreadId, before: "c", totalCount: remaining, remaining, ...(unreadCount ? { unreadCount } : {}),
  loading: false, failed: false, sort: "updated_at",
});
const shells = (cards: readonly Goat2SidebarCard[]) => deriveSidebarShells(Object.fromEntries(cards.map((c) => [c.id, c])), keyOf);
const partition = (shellsData: ReturnType<typeof shells>, pages: readonly ProjectPageState[], previous: SidebarPartitionResult | null = null) =>
  deriveSidebarPartition({
    previous, shellsData, keyOf, scopedKeys: null, projectScopeKey: null, sidebarThreadSortOrder: "updated_at", releaseVersion: 0,
    heldUnread: heldUnreadOf(pages),
    holds: { current: new Map() }, releasedKeys: { current: new Set() }, releasingKeys: { current: new Map() },
    ownRank: (thread) => resolveThreadPriorityRank({ thread, wokeAt: null, hasChildAttention: false }),
  });

it("moves a launcher to Priority when only its page changes, as a loaded unread thread would", () => {
  const data = shells([card("root"), card("read", { launchedBy: by("root") })]);
  const before = partition(data, [held("root", 4)]);
  expect(before.priorityRows).toEqual([]);
  const after = partition(data, [held("root", 4, 1)], before);
  expect(after.priorityRows.map((row) => row.id)).toEqual(["root"]);
  expect(partition(data, [held("root", 4, 1)], after)).toBe(after);
  const loaded = partition(shells([card("root"), card("read", { launchedBy: by("root") }), card("new", { launchedBy: by("root"), unread: true })]), []);
  expect(loaded.priorityRows.map((row) => row.id)).toEqual(["root"]);
  expect(partition(data, [held("root", 4)], after).priorityRows).toEqual([]);
});

it("keeps a launcher with held unread work out of a snoozed launcher's group", () => {
  const data = shells([card("root", { snoozedUntil: "2999-01-01T00:00:00.000Z" }), card("middle", { launchedBy: by("root") })]);
  expect(partition(data, [held("middle", 2)]).fold.parentKeyByKey.get(key("middle"))).toBe(key("root"));
  const woken = partition(data, [held("middle", 2, 1)]);
  expect(woken.fold.parentKeyByKey.has(key("middle"))).toBe(false);
  expect(heldUnreadUnder(woken.fold, heldUnreadOf([held("middle", 2, 1)]), key("middle"), keyOf)).toEqual([key("middle")]);
});

function Row({ cards, pages, open }: { readonly cards: readonly Goat2SidebarCard[]; readonly pages: readonly ProjectPageState[]; readonly open: boolean }) {
  const data = shells(cards);
  const { fold, launchSummaryByParentKey, remaining } = useLaunchRows(partition(data, pages), false, data.cardByKey, keyOf, undefined, pages);
  const { control } = useLaunchControls(launchSummaryByParentKey, {
    shownChildren: (parent) => (open ? fold.childrenByParentKey.get(parent) ?? [] : []), isExpanded: () => open, toggle: () => {}, showAll: () => {},
  }, remaining);
  return <>{control(key("root"), 0, (child) => <li key={child.id}>{child.id}</li>)}</>;
}

it("draws the same group line, dots and legend for held threads as for loaded ones", () => {
  const children = Array.from({ length: 12 }, (_, i) => card("c" + i, { launchedBy: by("root"), ...(i === 0 ? { status: "running", activeRunId: "run" } : {}) }));
  const all = renderToStaticMarkup(<Row cards={[card("root"), ...children]} pages={[]} open={false} />);
  expect(all).toContain("12 threads · 1 running");
  expect(renderToStaticMarkup(<Row cards={[card("root"), ...children.slice(0, 3)]} pages={[held("root", 9)]} open={false} />)).toBe(all);
  expect(launchDotLegend(["failed"], undefined, 4)).toContain("4 done");
});

it("draws a group whose threads are all held, with a control that loads the first ones", () => {
  const html = renderToStaticMarkup(<Row cards={[card("root")]} pages={[held("root", 30)]} open />);
  expect(html).toContain("30 threads");
  expect(html).toContain("data-launch-more");
  const data = shells([card("root")]);
  const items = (open: boolean) => buildSidebarVirtualItems({
    priorityRows: [], pinnedRows: [], activeRows: data.shells, snoozedRows: [], visibleSnoozed: [], snoozedOpen: false,
    settledRows: [], settledCount: 0, foldOpen: false, keyOf, isUnread: () => false,
    launch: { layout: "cards" as never, childrenByParentKey: new Map([[key("root"), []]]), shownChildren: () => [], sectionOf: () => "active", remaining: () => 30, isExpanded: () => open },
  }).items.filter((item) => item.kind === "launch-more");
  expect(items(false)).toEqual([]);
  expect(items(true)).toEqual([expect.objectContaining({ parentKey: key("root"), hidden: 30 })]);
});

it("marks every held unread thread in one update, and names the rows that still have one", async () => {
  const markThreadsRead = vi.fn(async (_keys: readonly string[]): Promise<ReadonlySet<string>> => new Set(["b1"]));
  const cards: Record<string, object[] | null> = { a: [{ id: "a1", unread: true }, { id: "a2" }], b: [{ id: "b1", unread: true }], gone: null };
  const loadUnread = vi.fn(async (id: string) => cards[id] as unknown as ThreadCard[] | null);
  const row = (id: string) => ({ key: id, launchers: [{ id }] });
  await expect(readHeldUnread([row("a"), row("b"), row("gone")], { loadUnread }, markThreadsRead)).resolves.toEqual(["gone", "b"]);
  expect(markThreadsRead.mock.calls).toEqual([[["a1", "b1"]]]);
});

it("brings a released row back when a thread held under it stays unread", async () => {
  const releasedKeys = new Set<string>();
  const releasingKeys = new Map<string, number>();
  runPriorityRead({ markRead: [], releaseKeys: ["a", "b"] }, {
    releasingKeys, releasedKeys, ranks: () => undefined, keyOf, storeKeyOf: (thread) => thread.id,
    takePendingCards: () => {}, redraw: () => {}, markThreadsRead: async () => new Set(),
  }, Promise.resolve(["b"]));
  expect([...releasedKeys]).toEqual(["a", "b"]);
  await vi.waitFor(() => expect(releasingKeys.size).toBe(0));
  expect([...releasedKeys]).toEqual(["a"]);
});
