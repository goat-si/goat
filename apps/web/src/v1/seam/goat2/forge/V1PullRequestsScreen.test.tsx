// @vitest-environment jsdom
// Screen tests for the full-screen Pull Requests route: what a person sees in the list.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import type { CommandBody, PullRequestListResult, PullRequestSummary } from "@goat2/contracts-rs";
import { installForgePort } from "./forgePort.ts";
import { DEFAULT_PULL_REQUEST_FILTERS, PULL_REQUEST_FILTERS_STORAGE_KEY } from "./pullRequestsScreen.logic.ts";
import { createTestForgePort, PR_DETAIL, PR_OPEN } from "./forgeUi.fixtures.ts";
import { V1PullRequestsScreen } from "./V1PullRequestsScreen.tsx";

type ListInput = Omit<CommandBody<"pull_request_list">, "type">;

let container: HTMLDivElement;
let root: Root;

const PROJECTS = [
  { id: "p-goat", title: "goat", workspaceRoot: "/work/goat", archivedAt: null, deletedAt: null },
];

const pr = (number: number, overrides: Partial<PullRequestSummary> = {}): PullRequestSummary => ({
  ...PR_OPEN,
  number,
  url: "https://github.com/goat-si/goat/pull/" + number,
  title: "PR " + number,
  headBranch: "feat/" + number,
  checksState: "passing",
  reviewDecision: undefined,
  ...overrides,
});

const MINE = pr(11, { title: "My own change", author: { login: "jun", name: "Jun", avatarUrl: null } });
const TO_REVIEW = pr(22, { title: "Needs my review", author: { login: "mira", name: null, avatarUrl: null } });
const OTHER = pr(33, { title: "Someone else's change", author: { login: "sam", name: null, avatarUrl: null } });

function listResult(items: ReadonlyArray<PullRequestSummary>): PullRequestListResult {
  return { scopeId: "s", host: "github.com", repository: "goat-si/goat", items: [...items], truncated: false, continues: false };
}

function installListPort(calls: ListInput[] = []) {
  installForgePort({
    ...createTestForgePort({ enabled: true }),
    listPullRequests: async (input) => {
      calls.push(input);
      if (input.involvement === "authored") return listResult([MINE]);
      if (input.involvement === "reviewing") return listResult([TO_REVIEW]);
      return listResult([OTHER, TO_REVIEW, MINE]);
    },
  });
  return calls;
}

async function flush() {
  for (let i = 0; i < 4; i += 1) {
    await act(async () => {
      await Promise.resolve();
      await new Promise((resolve) => setTimeout(resolve, 0));
    });
  }
}

async function renderScreen() {
  await act(async () => {
    root.render(<V1PullRequestsScreen projects={PROJECTS} projectsUnavailable={null} />);
  });
  await flush();
}

function groupHeadings(): string[] {
  return [...container.querySelectorAll("[data-pulls-group] h2")].map((node) => node.textContent ?? "");
}

function rowTitlesIn(groupKey: string): string[] {
  const section = container.querySelector('[data-pulls-group="' + groupKey + '"]');
  return [...(section?.querySelectorAll("[data-pulls-row]") ?? [])].map(
    (row) => row.querySelector(".truncate.text-sm")?.textContent ?? "",
  );
}

beforeEach(() => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  window.localStorage.clear();
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => {
    root.unmount();
  });
  container.remove();
  installForgePort(null);
  window.localStorage.clear();
});

describe("V1PullRequestsScreen", () => {
  it("continues partition cursors after the main list ends and retains membership", async () => {
    const calls: ListInput[] = [];
    const cursor = { updatedBefore: "2026-12-03T12:00:00Z", delivered: 1, scopeHash: "authored" };
    installForgePort({
      ...createTestForgePort({ enabled: true }),
      listPullRequests: async (input) => {
        calls.push(input);
        if (input.involvement === "all") return listResult([OTHER]);
        if (input.involvement === "reviewing") return listResult([TO_REVIEW]);
        if (input.cursor) return listResult([MINE]);
        return { ...listResult([]), continues: true, truncated: true, nextCursor: cursor };
      },
    });
    await renderScreen();
    expect(calls.map((call) => call.involvement)).toEqual(["all", "authored", "reviewing"]);
    const button = [...container.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent?.includes("Load more pull requests"));
    expect(button).toBeDefined();
    await act(async () => { button?.click(); });
    await flush();
    expect(calls.at(-1)?.cursor).toEqual(cursor);
    expect(rowTitlesIn("authored")).toEqual(["My own change"]);
    expect(rowTitlesIn("reviewRequested")).toEqual(["Needs my review"]);
  });

  it("only partitions successful repositories and retries a failed partition cursor", async () => {
    const calls: ListInput[] = [];
    let failPage = true;
    const cursor = { updatedBefore: "2026-12-03T12:00:00Z", delivered: 1, scopeHash: "review" };
    installForgePort({
      ...createTestForgePort({ enabled: true }),
      listPullRequests: async (input) => {
        calls.push(input);
        if (input.cwd === "/work/missing") throw new Error("Repository unavailable");
        if (input.involvement === "all") return listResult([OTHER]);
        if (input.involvement === "authored") return listResult([MINE]);
        if (!input.cursor) return { ...listResult([]), continues: true, truncated: true, nextCursor: cursor };
        if (failPage) throw new Error("Page failed");
        return listResult([TO_REVIEW]);
      },
    });
    await act(async () => {
      root.render(<V1PullRequestsScreen projects={[...PROJECTS, { id: "missing", title: "missing", workspaceRoot: "/work/missing", archivedAt: null, deletedAt: null }]} projectsUnavailable={null} />);
    });
    await flush();
    expect(calls.filter((call) => call.cwd === "/work/missing").map((call) => call.involvement)).toEqual(["all"]);
    const loadMore = () => [...container.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent?.includes("Load more pull requests"));
    await act(async () => { loadMore()?.click(); });
    await flush();
    expect(container.textContent).toContain("Page failed");
    expect(loadMore()).toBeDefined();
    failPage = false;
    await act(async () => { loadMore()?.click(); });
    await flush();
    expect(calls.filter((call) => call.cursor).map((call) => call.cursor)).toEqual([cursor, cursor]);
    expect(rowTitlesIn("authored")).toEqual(["My own change"]);
    expect(rowTitlesIn("reviewRequested")).toEqual(["Needs my review"]);
    expect(container.textContent).not.toContain("Page failed");
  });
  it("groups the All view into Authored, Review requested and Others (v1 PullRequestsPage.tsx:344)", async () => {
    const calls = installListPort();
    await renderScreen();

    expect(groupHeadings()).toEqual(["Authored", "Review requested", "Others"]);
    expect(rowTitlesIn("authored")).toEqual(["My own change"]);
    expect(rowTitlesIn("reviewRequested")).toEqual(["Needs my review"]);
    expect(rowTitlesIn("others")).toEqual(["Someone else's change"]);
    expect(calls.map((call) => call.involvement).toSorted()).toEqual(["all", "authored", "reviewing"]);
  });

  it("shows one flat list without involvement groups once the person picks Reviewing", async () => {
    installListPort();
    await renderScreen();
    const reviewingTab = [...container.querySelectorAll<HTMLButtonElement>('[role="tab"]')].find(
      (tab) => tab.textContent === "Reviewing",
    );
    await act(async () => {
      reviewingTab?.click();
    });
    await flush();
    expect(groupHeadings()).toEqual([]);
    expect(container.querySelectorAll("[data-pulls-row]").length).toBe(1);
  });

  it("keeps the person's filters when the screen opens again (v1 pullRequestListPreferences.ts:95)", async () => {
    const calls = installListPort();
    await renderScreen();
    const mergedTab = [...container.querySelectorAll<HTMLButtonElement>('[role="tab"]')].find(
      (tab) => tab.textContent === "Merged",
    );
    await act(async () => {
      mergedTab?.click();
    });
    await flush();
    act(() => {
      root.unmount();
    });

    calls.length = 0;
    root = createRoot(container);
    await renderScreen();
    const selected = container.querySelector('[role="tab"][aria-selected="true"]');
    expect(selected?.textContent).toBe("Merged");
    expect(calls.length).toBeGreaterThan(0);
    expect(calls.every((call) => call.state === "merged")).toBe(true);
  });

  it("ignores a saved project filter whose project is gone instead of showing an empty list", async () => {
    window.localStorage.setItem(
      PULL_REQUEST_FILTERS_STORAGE_KEY,
      JSON.stringify({ ...DEFAULT_PULL_REQUEST_FILTERS, projectId: "p-removed" }),
    );
    const calls = installListPort();
    await renderScreen();
    expect(calls.length).toBeGreaterThan(0);
    expect(container.querySelectorAll("[data-pulls-row]").length).toBe(3);
  });

  it("labels a row's CI icon as checks (v1 PullRequestChecksPopover.tsx:157)", async () => {
    installListPort();
    await renderScreen();
    const trigger = container.querySelector('[data-pulls-row$="#11"] [data-pulls-row-checks]');
    expect(trigger?.getAttribute("aria-label")).toBe("Checks: All checks have passed");
  });


  it("filters the list by author (v1 PullRequestsPage.tsx:1244)", async () => {
    installListPort();
    await renderScreen();
    const filtersButton = container.querySelector<HTMLButtonElement>('[aria-label="Filter pull requests"]');
    await act(async () => {
      filtersButton?.click();
    });
    await flush();
    const authorSelect = document.body.querySelector<HTMLSelectElement>('select[aria-label="Author"]');
    expect(authorSelect).not.toBeNull();
    expect([...(authorSelect?.options ?? [])].map((option) => option.textContent)).toEqual([
      "All authors",
      "@jun",
      "@mira",
      "@sam",
    ]);
    await act(async () => {
      if (!authorSelect) return;
      authorSelect.value = "mira";
      authorSelect.dispatchEvent(new Event("change", { bubbles: true }));
    });
    await flush();
    const titles = [...container.querySelectorAll("[data-pulls-row] .truncate.text-sm")].map(
      (node) => node.textContent,
    );
    expect(titles).toEqual(["Needs my review"]);
  });

  it("opens the checks list from a row's CI icon without opening the PR (v1 PullRequestRow.tsx:162)", async () => {
    installListPort();
    await renderScreen();
    const checksTrigger = container.querySelector<HTMLElement>(
      '[data-pulls-row$="#11"] [data-pulls-row-checks]',
    );
    expect(checksTrigger).not.toBeNull();
    await act(async () => {
      checksTrigger?.click();
    });
    await flush();
    const popover = document.body.querySelector("[data-pulls-row-checks-popover]");
    // The failing check leads; the passing one folds behind "Show all", as in v1.
    expect(popover?.textContent).toContain("1 failing, 1 passing");
    expect(popover?.textContent).toContain(PR_DETAIL.checks[1]?.name ?? "missing");
    expect(popover?.textContent).toContain("Show all (2)");
    expect(container.querySelector("[data-pulls-detail-pane]")).toBeNull();
  });
});
