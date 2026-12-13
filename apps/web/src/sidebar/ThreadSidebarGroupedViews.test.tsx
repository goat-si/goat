// @vitest-environment jsdom
import { ProjectCardPager } from "@goat2/client";
import type { ProjectCardRequest } from "@goat2/contracts-rs";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it } from "vitest";
import { blankCard } from "../host/fakeHost.ts";
import { cardShell } from "./cardShell.ts";
import { useSidebarPages } from "./sidebarPaging.tsx";
import { ThreadSidebarFlatView, ThreadSidebarStatusView } from "./ThreadSidebarGroupedViews.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

function row(index: number) {
  const id = "row-" + index;
  return blankCard(id, "user", id, new Date(Date.UTC(2026, 11, 1, 0, 0, -index)).toISOString(), {
    projectId: "alpha", parent: null, botId: null, cwd: "/work/alpha", model: "gpt-6",
  });
}

it.each(["status", "none"])("%s pages idle cards, retries the same cursor and collapses around priority and selection", async (mode) => {
  const Group = mode === "status" ? ThreadSidebarStatusView : ThreadSidebarFlatView;
  const host = document.createElement("div");
  const root = createRoot(host);
  const rows = Array.from({ length: 50 }, (_, i) => row(i));
  const pinned = { ...row(51), pinnedAt: "2026-12-01T00:00:00Z" };
  const running = { ...row(52), status: "running" as const };
  const attention = { ...row(53), status: "needs_you" as const };
  const cards = new Map([...rows.slice(0, 10), rows[49]!, pinned, running, attention].map(card => [card.id, card]));
  const requests: ProjectCardRequest[] = [];
  const page = (end: number) => ({ projectId: "alpha", totalCount: 50, remaining: 50 - end, before: end === 50 ? null : String(end) });
  const pager = new ProjectCardPager(async request => {
    requests.push(request);
    if (requests.length === 1 || request.kind !== "next") throw new Error("busy");
    const start = Number(request.before);
    return { cards: rows.slice(start, start + 20), pages: [page(start + 20)] };
  }, batch => { for (const card of batch) cards.set(card.id, card); });
  pager.replace([page(10)]);
  function View() {
    const pages = useSidebarPages(pager);
    const index = Object.fromEntries(cards);
    return <Group
      pager={pager} pages={pages} roots={[...cards.values()].map(card => cardShell(card, index)!)}
      pinnedRows={[]} snoozedOpen={false} onSnoozedOpenChange={() => {}} rankOf={new Map()}
      cardByKey={cards} activeRootKey="row-49" sidebarThreadSortOrder="updated_at" nowMs={0}
      keyOf={thread => thread.id} sectionOf={() => "settled"}
      renderRow={thread => <li key={thread.id} data-id={thread.id}>{thread.id}</li>}
    />;
  }
  const button = (label: string) => [...host.querySelectorAll("button")].find(el => el.textContent?.includes(label));
  const check = (count: number) => {
    expect(host.querySelectorAll("[data-id]")).toHaveLength(count + 3 + Number(count < 50));
    for (const id of [49, 51, 52, 53]) expect(host.querySelectorAll('[data-id="row-' + id + '"]')).toHaveLength(1);
  };
  try {
    await act(async () => root.render(<View />));
    expect(requests).toHaveLength(0);
    check(10);
    expect(button("Show 20 more")).toBeDefined();
    expect(button("Show 20 more")?.textContent).toContain("39 left");
    await act(async () => button("Show 20 more")!.click());
    check(10);
    expect(button("Retry")).toBeDefined();
    await act(async () => button("Retry")!.click());
    expect(requests).toEqual([0, 1].map(() => ({ kind: "next", projectId: "alpha", before: "10", sort: "updated_at" })));
    check(30);
    await act(async () => button("Show 19 more")!.click());
    check(50);
    expect(button("Show 20 more")).toBeUndefined();
    await act(async () => button("Show less")!.click());
    check(10);
    await act(async () => button("Show 20 more")!.click());
    check(30);
    expect(requests).toHaveLength(3);
  } finally {
    act(() => root.unmount());
  }
});
