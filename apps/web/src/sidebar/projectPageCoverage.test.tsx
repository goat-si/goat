// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it } from "vitest";
import { ProjectCardPager } from "@goat2/client";
import type { Project, ProjectCardRequest } from "@goat2/contracts-rs";
import { DEFAULT_CLIENT_SETTINGS } from "@goat2/contracts/settings";
import { __setClientSettingsForTests } from "../hooks/useSettings.ts";
import { blankCard } from "../host/fakeHost.ts";
import { cardShell } from "./cardShell.ts";
import { environmentProjectsOf, sidebarProjectGroupsOf, scopedProjectKeysOf } from "./sidebarProjects.ts";
import { ThreadSidebarProjectsView } from "./ThreadSidebarProjectsView.tsx";
import { useSidebarPages } from "./sidebarPaging.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const at = "2026-12-01T10:00:00Z";
const repositoryIdentity = {
  canonicalKey: "github.com/example/atlas",
  locator: { source: "git-remote" as const, remoteName: "origin", remoteUrl: "https://github.com/example/atlas.git" },
};
const projects: Project[] = ["a", "b", "other"].map((id) => ({
  id, title: id, workspaceRoot: "/work/" + id, createdAt: at, updatedAt: at, deletedAt: null,
  defaultModelSelection: null, scripts: [], repositoryIdentity: id === "other" ? null : repositoryIdentity,
}));
const groups = sidebarProjectGroupsOf(environmentProjectsOf(projects), {
  grouping: { sidebarProjectGroupingMode: "repository", sidebarProjectGroupingOverrides: {} },
  sortOrder: "manual",
});
const group = groups.find((item) => item.memberProjectRefs.length === 2)!;
function rows(projectId: string, start: number, end: number) {
  return Array.from({ length: end - start }, (_, n) => {
    const id = projectId + (start + n);
    const time = Date.parse(at) - (start + n + (projectId === "b" ? 100 : 0)) * 60000;
    return blankCard(id, "user", id, new Date(time).toISOString(), {
      projectId, parent: null, botId: null, cwd: "/work/" + projectId, model: "gpt-6",
    });
  });
}

it("fills both filtered members to the preference even when the union is large enough, and resets cursors on sort", async () => {
  const restore = __setClientSettingsForTests({ ...DEFAULT_CLIENT_SETTINGS, sidebarThreadPreviewCount: 15 });
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  const requests: ProjectCardRequest[] = [];
  const initial = ["a", "b", "other"].map((projectId) => ({ projectId, before: "10", totalCount: 100, remaining: 90 }));
  const cards = new Map([...rows("a", 0, 10), ...rows("b", 0, 10)].map((card) => [card.id, card]));
  const pager = new ProjectCardPager(async (request) => {
    requests.push(request);
    if (request.kind !== "next" || !request.projectId) throw new Error("unexpected page");
    const start = Number(request.before);
    const end = start + 20;
    return {
      cards: rows(request.projectId, start, end),
      pages: [{ projectId: request.projectId, before: String(end), totalCount: 100, remaining: 100 - end }],
    };
  }, (received) => { for (const card of received) cards.set(card.id, card); });
  pager.replace(initial);
  function View({ sort }: { sort: "created_at" | "updated_at" }) {
    const pages = useSidebarPages(pager);
    const index = Object.fromEntries(cards);
    return <ThreadSidebarProjectsView
      roots={[...cards.values()].map((card) => cardShell(card, index)!)} pinnedRows={[]}
      projectGroups={groups} scopedKeys={scopedProjectKeysOf(groups, [group.projectKey])}
      pager={pager} pages={pages} cardByKey={cards} activeRootKey={null} sidebarThreadSortOrder={sort}
      keyOf={(thread) => thread.id} sectionOf={() => "settled"}
      renderRow={(thread) => <li key={thread.id} data-id={thread.id}>{thread.title}</li>}
    />;
  }
  try {
    await act(async () => root.render(<View sort="updated_at" />));
    expect(requests).toEqual(["a", "b"].map((projectId) => ({ kind: "next", projectId, before: "10", sort: "updated_at" })));
    expect([...host.querySelectorAll("[data-id]")].map((el) => el.textContent)).toEqual(rows("a", 0, 15).map((card) => card.id));
    expect(host.querySelector("[data-project-show-more]")?.textContent).toContain("185 left");
    await act(async () => root.render(<View sort="created_at" />));
    expect(requests.slice(2)).toEqual(["a", "b"].map((projectId) => ({ kind: "next", projectId, before: null, sort: "created_at" })));
    await act(async () => host.querySelector<HTMLButtonElement>("[data-project-show-more]")!.click());
    expect(requests.slice(4)).toEqual(["a", "b"].map((projectId) => ({ kind: "next", projectId, before: "20", sort: "created_at" })));
    expect(host.querySelectorAll("[data-id]")).toHaveLength(35);
  } finally {
    act(() => root.unmount());
    host.remove();
    restore[Symbol.dispose]();
  }
});

it("does not open every large project on first visit or request pages from untouched groups", async () => {
  const restore = __setClientSettingsForTests({ ...DEFAULT_CLIENT_SETTINGS, sidebarThreadPreviewCount: 15 });
  const host = document.createElement("div");
  const root = createRoot(host);
  const ids = ["one", "two", "three", "four", "five"];
  const all = sidebarProjectGroupsOf(environmentProjectsOf(ids.map(id => ({
    ...projects[2]!, id, title: id, workspaceRoot: "/work/" + id,
  }))), { grouping: { sidebarProjectGroupingMode: "repository", sidebarProjectGroupingOverrides: {} }, sortOrder: "manual" });
  const cards = new Map(ids.flatMap(id => rows(id, 0, 10)).map(card => [card.id, card]));
  const requests: ProjectCardRequest[] = [];
  const pager = new ProjectCardPager(async request => {
    requests.push(request);
    if (request.kind !== "next") throw new Error("unexpected request");
    return { cards: [], pages: [{ projectId: request.projectId, before: "30", remaining: 970, totalCount: 1000 }] };
  }, () => {});
  pager.replace(ids.map(projectId => ({ projectId, before: "10", remaining: 990, totalCount: 1000 })));
  function View() {
    const pages = useSidebarPages(pager);
    const index = Object.fromEntries(cards);
    return <ThreadSidebarProjectsView roots={[...cards.values()].map(card => cardShell(card, index)!)}
      pinnedRows={[]} projectGroups={all} scopedKeys={null} pager={pager} pages={pages} cardByKey={cards}
      activeRootKey="five9" sidebarThreadSortOrder="updated_at" keyOf={thread => thread.id}
      sectionOf={() => "settled"} renderRow={thread => <li key={thread.id} data-id={thread.id}>{thread.title}</li>} />;
  }
  try {
    await act(async () => root.render(<View />));
    const openCount = () => host.querySelectorAll('[data-project-group-toggle][aria-expanded="true"]').length;
    expect(openCount()).toBe(3);
    expect(host.querySelector('[data-id="five9"]')).toBeTruthy();
    expect(requests).toHaveLength(3);
    await act(async () => host.querySelector<HTMLButtonElement>('[data-project-group-toggle][aria-expanded="false"]')!.click());
    expect(openCount()).toBe(4);
    expect(requests).toHaveLength(4);
  } finally {
    act(() => root.unmount());
    localStorage.removeItem("goat2:sidebar:collapsed-projects");
    restore[Symbol.dispose]();
  }
});

it("keeps unread history bounded while a pending request stays outside the preview", () => {
  const restore = __setClientSettingsForTests({ ...DEFAULT_CLIENT_SETTINGS, sidebarThreadPreviewCount: 10 });
  const host = document.createElement("div");
  const root = createRoot(host);
  const cards = rows("a", 0, 31).map((card, index) => ({
    ...card, unread: true, status: index === 30 ? "needs_you" as const : "idle" as const,
  }));
  const index = Object.fromEntries(cards.map(card => [card.id, card]));
  try {
    act(() => root.render(<ThreadSidebarProjectsView roots={cards.map(card => cardShell(card, index)!)}
      pinnedRows={[]} projectGroups={groups} scopedKeys={null} cardByKey={new Map(Object.entries(index))}
      activeRootKey={null} sidebarThreadSortOrder="updated_at" keyOf={thread => thread.id}
      sectionOf={() => "priority"} renderRow={thread => <li key={thread.id} data-id={thread.id}>{thread.title}</li>} />));
    expect(host.querySelectorAll("[data-id]")).toHaveLength(11);
    expect(host.querySelector('[data-id="a30"]')).toBeTruthy();
    act(() => host.querySelector<HTMLButtonElement>("[data-project-show-more]")!.click());
    expect(host.querySelectorAll("[data-id]")).toHaveLength(31);
    act(() => host.querySelector<HTMLButtonElement>("[data-project-show-less]")!.click());
    expect(host.querySelectorAll("[data-id]")).toHaveLength(11);
  } finally {
    act(() => root.unmount());
    restore[Symbol.dispose]();
  }
});
