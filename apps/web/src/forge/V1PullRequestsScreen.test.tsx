// @vitest-environment jsdom
// Screen tests for the full-screen Pull Requests route: what a person sees in the list.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { PullRequestDetail, PullRequestListResult, PullRequestSummary } from "@goat2/contracts-rs";
import type { CommandBody } from "../host/wire.ts";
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
} as unknown as PullRequestSummary);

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

/** Where to look, density and sort live in the toolbar's view menu. */
async function openViewMenu() {
  await act(async () => { container.querySelector<HTMLButtonElement>('[aria-label="View options"]')?.click(); });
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
  it("updates a row in place on a pull_request_changed push and keeps loaded-more pages; a capability change reloads", async () => {
    const calls: ListInput[] = [];
    const cursor = { updatedBefore: "2026-12-03T12:00:00Z", delivered: 1, scopeHash: "all" };
    const listeners = new Set<() => void>();
    const pushListeners = new Set<(detail: PullRequestDetail) => void>();
    let version = 1;
    let listVersion = 1;
    installForgePort({
      ...createTestForgePort({ enabled: true }),
      getVersion: () => version,
      getListVersion: () => listVersion,
      subscribe: (listener) => (listeners.add(listener), () => listeners.delete(listener)),
      subscribePullRequestChanges: (listener) => (pushListeners.add(listener), () => pushListeners.delete(listener)),
      listPullRequests: async (input) => {
        calls.push(input);
        if (input.involvement !== "all") return listResult([]);
        if (input.cursor) return listResult([MINE]);
        return { ...listResult([OTHER]), continues: true, truncated: true, nextCursor: cursor };
      },
    });
    const rowTitles = () => [...container.querySelectorAll("[data-pulls-row]")].map((row) => row.querySelector(".truncate.text-sm")?.textContent ?? "").sort();
    await renderScreen();
    const loadMore = [...container.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent?.includes("Load more pull requests"));
    await act(async () => { loadMore?.click(); });
    await flush();
    expect(rowTitles()).toEqual(["My own change", "Someone else's change"]);
    const callsBeforePush = calls.length;

    // The host pushes a newer state for one listed PR: the port bumps its version, not its list version.
    await act(async () => {
      version += 1;
      const detail: PullRequestDetail = { summary: { ...MINE, title: "My own change (CI green)", updatedAt: "2026-12-04T00:00:00Z", syncedAt: "2026-12-04T00:00:00Z" } };
      for (const listener of pushListeners) listener(detail);
      for (const listener of listeners) listener();
    });
    await flush();
    expect(calls.length).toBe(callsBeforePush);
    expect(rowTitles()).toEqual(["My own change (CI green)", "Someone else's change"]);
    expect([...container.querySelectorAll("button")].some((b) => b.textContent?.includes("Load more pull requests"))).toBe(false);

    // A capability change moves the list version and reloads the lists from page 1.
    await act(async () => {
      version += 1;
      listVersion += 1;
      for (const listener of listeners) listener();
    });
    await flush();
    expect(calls.length).toBeGreaterThan(callsBeforePush);
    expect(calls.at(-1)?.cursor).toBeUndefined();
  });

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
    const selected = container.querySelector('[aria-label="Filter by state"] [role="tab"][aria-selected="true"]');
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
    // Zero raw native <select> dropdowns in Pull Requests toolbar/filters.
    expect(document.body.querySelectorAll("select").length).toBe(0);
    const authorTrigger = document.body.querySelector<HTMLElement>(
      '[data-slot="select-trigger"][aria-label="Author"]',
    );
    expect(authorTrigger).not.toBeNull();
    await act(async () => {
      authorTrigger?.click();
    });
    await flush();
    const options = [...document.body.querySelectorAll<HTMLElement>('[role="option"]')];
    expect(options.map((option) => option.textContent?.trim())).toEqual([
      "All authors",
      "@jun",
      "@mira",
      "@sam",
    ]);
    const miraOption = options.find((option) => option.textContent?.trim() === "@mira");
    expect(miraOption).toBeDefined();
    await act(async () => {
      miraOption?.click();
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
    expect(popover?.textContent).toContain(PR_DETAIL.checks![1]?.name ?? "missing");
    expect(popover?.textContent).toContain("Show all (2)");
    expect(container.querySelector("[data-pulls-detail-pane]")).toBeNull();
  });

  it("renders author avatars, description excerpts, label chips, and persists Detailed/Compact density", async () => {
    installForgePort({
      ...createTestForgePort({ enabled: true }),
      listPullRequests: async (input) => {
        if (input.involvement === "authored") return listResult([MINE]);
        if (input.involvement === "reviewing") return listResult([TO_REVIEW]);
        return listResult([MINE, TO_REVIEW]);
      },
      getPullRequest: async ({ pullRequest }) => ({
        summary: pullRequest.number === 11 ? MINE : TO_REVIEW,
        detail: {
          ...PR_DETAIL,
          summary: pullRequest.number === 11 ? MINE : TO_REVIEW,
          body: "## Summary\nIsolates **per-account** model caches so accounts never overwrite one another.",
        },
      }),
      getPrLabelCandidates: async () => ({
        candidates: [
          { name: "providers", color: "0E8A16", description: null, isApplied: true },
          { name: "ux", color: "1D76DB", description: null, isApplied: true },
          { name: "priority", color: "D93F0B", description: null, isApplied: true },
          { name: "extra", color: "6E7781", description: null, isApplied: true },
        ],
        truncated: false,
      }),
    });
    await renderScreen();

    const firstRow = container.querySelector<HTMLElement>('[data-pulls-row$="#11"]');
    expect(firstRow?.querySelector("[data-pulls-row-author] [data-pr-actor-avatar]")).not.toBeNull();
    expect(firstRow?.querySelector("[data-pulls-row-author]")?.textContent).toContain("Jun");
    expect(firstRow?.querySelector("[data-pulls-row-excerpt]")?.textContent).toContain(
      "Isolates per-account model caches",
    );
    expect(firstRow?.querySelectorAll("[data-pr-label-chip]").length).toBe(3);
    expect(firstRow?.querySelector("[data-pulls-row-labels]")?.textContent).toContain("+1");

    await openViewMenu();
    const compactBtn = document.body.querySelector<HTMLElement>('[data-pulls-density-option="compact"]');
    expect(compactBtn).not.toBeNull();
    // A tick, and not only the fill, marks the current choice of every group.
    const choices = [...document.body.querySelectorAll<HTMLElement>('[role="menuitemradio"]')];
    const ticked = choices.filter((choice) => choice.querySelector('[data-slot="menu-radio-item-indicator"]'));
    expect(ticked).toEqual(choices.filter((choice) => choice.getAttribute("aria-checked") === "true"));
    expect(ticked).toHaveLength(document.body.querySelectorAll('[data-slot="menu-popup"] [role="group"]').length);
    await act(async () => {
      compactBtn?.click();
    });
    await flush();
    expect(document.body.querySelector('[data-pulls-density="compact"]')).not.toBeNull();
    expect(container.querySelector("[data-pulls-row-excerpt]")).toBeNull();
    expect(window.localStorage.getItem(PULL_REQUEST_FILTERS_STORAGE_KEY)).toContain('"density":"compact"');
  });

  it("auto-selects first PR on wide desktop viewports, supports J/K keyboard triage, and closes with Escape", async () => {
    const prevMatchMedia = window.matchMedia;
    Object.defineProperty(window, "matchMedia", {
      configurable: true,
      writable: true,
      value: (query: string) => ({
        matches: query === "(min-width: 1024px)",
        media: query,
        onchange: null,
        addListener: () => {},
        removeListener: () => {},
        addEventListener: () => {},
        removeEventListener: () => {},
        dispatchEvent: () => false,
      }),
    });
    try {
      installListPort();
      await renderScreen();
      // Auto-selects the first visible PR (#11 in Authored group) on wide desktop.
      expect(container.querySelector('[data-pulls-detail-pane] [data-pr-number="11"]')).not.toBeNull();

      // Press J to advance to #22 (Review requested group).
      await act(async () => {
        window.dispatchEvent(new KeyboardEvent("keydown", { key: "j", bubbles: true, cancelable: true }));
      });
      await flush();
      expect(container.querySelector('[data-pulls-detail-pane] [data-pr-number="22"]')).not.toBeNull();

      // Press K to go back to #11.
      await act(async () => {
        window.dispatchEvent(new KeyboardEvent("keydown", { key: "k", bubbles: true, cancelable: true }));
      });
      await flush();
      expect(container.querySelector('[data-pulls-detail-pane] [data-pr-number="11"]')).not.toBeNull();

      // Press Escape to dismiss detail pane.
      await act(async () => {
        window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
      });
      await flush();
      expect(container.querySelector("[data-pulls-detail-pane]")).toBeNull();
    } finally {
      Object.defineProperty(window, "matchMedia", {
        configurable: true,
        writable: true,
        value: prevMatchMedia,
      });
    }
  });

  it("clears stale row enrichment on manual refresh and debounces prefetch during rapid J/K triage", async () => {
    const extraPrs: PullRequestSummary[] = Array.from({ length: 8 }, (_, idx) => ({
      ...MINE,
      number: 100 + idx,
      title: `PR #${100 + idx}`,
      url: `https://github.com/acme/repo/pull/${100 + idx}`,
      headBranch: `feat/pr-${100 + idx}`,
      updatedAt: new Date(Date.parse("2026-12-01T10:00:00Z") - idx * 60_000).toISOString(),
    }));
    let labelGeneration = 1;
    const labelCalls: number[] = [];
    installForgePort({
      ...createTestForgePort({ enabled: true }),
      listPullRequests: async (input) =>
        listResult(input.involvement === "all" ? extraPrs : []),
      supportsPullRequestLabels: () => true,
      listPullRequestLabels: async ({ pullRequest }) => {
        labelCalls.push(pullRequest.number);
        return [{ name: `gen-${labelGeneration}-${pullRequest.number}`, color: "0E8A16" }];
      },
      getPullRequest: async ({ pullRequest }) => ({
        summary: extraPrs.find((p) => p.number === pullRequest.number) ?? extraPrs[0]!,
        detail: {
          ...PR_DETAIL,
          summary: extraPrs.find((p) => p.number === pullRequest.number) ?? extraPrs[0]!,
          body: `Body for #${pullRequest.number}`,
        },
      }),
    });
    await renderScreen();

    // First row shows generation-1 label.
    const row100 = () => container.querySelector<HTMLElement>('[data-pulls-row$="#100"]');
    expect(row100()?.textContent).toContain("gen-1-100");

    // Manual refresh invalidates prefetched label sets and re-hydrates generation-2 label.
    labelGeneration = 2;
    const refreshBtn = container.querySelector<HTMLButtonElement>('button[aria-label="Refresh pull requests"]');
    expect(refreshBtn).not.toBeNull();
    await act(async () => {
      refreshBtn?.click();
    });
    await flush();
    expect(row100()?.textContent).toContain("gen-2-100");

    // Rapid J/J/J/J/J/J across rows past initial prefetch window (#104 -> #107) debounces prefetch
    // so intermediate rows do not trigger synchronous request storms.
    vi.useFakeTimers();
    try {
      labelCalls.length = 0;
      for (let i = 0; i < 8; i += 1) {
        act(() => {
          window.dispatchEvent(new KeyboardEvent("keydown", { key: "j", bubbles: true, cancelable: true }));
        });
      }
      // Before 120ms debounce fires, zero label prefetch RPCs ran for the rapid key presses.
      expect(labelCalls).toEqual([]);
      await act(async () => {
        vi.advanceTimersByTime(150);
        await Promise.resolve();
      });
      // Only the final landed row (#107) was prefetched after debounce settled.
      expect(labelCalls).toEqual([107]);
    } finally {
      vi.useRealTimers();
    }
  });
});

describe("V1PullRequestsScreen GitHub-wide search", () => {
  it("searches every repository, groups by repository and continues with the search cursor", async () => {
    type SearchInput = Omit<CommandBody<"pull_request_search">, "type">;
    const searches: SearchInput[] = [];
    const lists: ListInput[] = [];
    const cursor = { updatedBefore: "2026-12-03T12:00:00Z", seenAt: [{ repository: "acme/web", number: 7 }], scopeHash: "a".repeat(64) };
    const elsewhere = (repository: string, number: number, title: string) =>
      pr(number, { repository, title, url: "https://github.com/" + repository + "/pull/" + number });
    window.localStorage.setItem(PULL_REQUEST_FILTERS_STORAGE_KEY, JSON.stringify({ ...DEFAULT_PULL_REQUEST_FILTERS, query: "login fix repo:acme/web org:tools" }));
    installForgePort({
      ...createTestForgePort({ enabled: true }),
      listPullRequests: async (input) => { lists.push(input); return listResult([OTHER]); },
      searchPullRequests: async (input) => {
        searches.push(input);
        if (input.cursor) return { scopeId: "s", host: "github.com", query: "q", items: [elsewhere("tools/cli", 8, "Older tools change")], truncated: false };
        return { scopeId: "s", host: "github.com", query: "q", truncated: true, nextCursor: cursor, unresolved: ["acme/web"],
          items: [elsewhere("acme/web", 7, "Web login fix"), elsewhere("tools/cli", 9, "CLI login fix")] };
      },
    });
    await renderScreen();
    expect(searches).toHaveLength(0);
    await openViewMenu();
    const github = document.body.querySelector<HTMLElement>('[data-pulls-scope-option="github"]');
    expect(github?.textContent).toBe("All of GitHub");
    await act(async () => { github?.click(); });
    await flush();
    expect(searches).toEqual([{ cwd: "/work/goat", relation: "all", state: DEFAULT_PULL_REQUEST_FILTERS.state, limit: expect.any(Number),
      query: "login fix", repositories: ["acme/web"], organizations: ["tools"] }]);
    expect(groupHeadings().join("|")).toContain("acme/web");
    expect(groupHeadings().join("|")).toContain("tools/cli");
    expect(container.textContent).not.toContain("Someone else's change");
    expect(container.querySelector("[data-pulls-search-unresolved]")?.textContent).toContain("acme/web");
    const more = [...container.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent?.includes("Load more pull requests"));
    expect(more).toBeDefined();
    await act(async () => { more?.click(); });
    await flush();
    expect(searches.at(-1)).toEqual({ ...searches[0], cursor });
    expect(container.textContent).toContain("Older tools change");
    expect(container.textContent).toContain("Web login fix");
    expect([...container.querySelectorAll<HTMLButtonElement>("button")].some((b) => b.textContent?.includes("Load more pull requests"))).toBe(false);
    // Back to the workspace lists.
    const listsBefore = lists.length;
    await act(async () => { document.body.querySelector<HTMLElement>('[data-pulls-scope-option="workspace"]')?.click(); });
    await flush();
    expect(lists.length).toBeGreaterThan(listsBefore);
    expect(container.querySelector("[data-pulls-search-unresolved]")).toBeNull();
  });

  it("asks for pull requests involving the viewer when nothing narrows the search, and shows a rate limit", async () => {
    const searches: Array<Omit<CommandBody<"pull_request_search">, "type">> = [];
    installForgePort({
      ...createTestForgePort({ enabled: true }),
      listPullRequests: async () => listResult([OTHER]),
      searchPullRequests: async (input) => {
        searches.push(input);
        throw Object.assign(new Error("GitHub rate limit reached; try again after 12:30."), { code: "rate_limited", reason: "rate_limited" });
      },
    });
    await renderScreen();
    await openViewMenu();
    await act(async () => { document.body.querySelector<HTMLElement>('[data-pulls-scope-option="github"]')?.click(); });
    await flush();
    expect(searches[0]?.relation).toBe("involved");
    expect(searches[0]?.query).toBeUndefined();
    expect(container.textContent).toContain("GitHub rate limit reached; try again after 12:30.");
  });

  it("hides the scope switch when the host cannot search", async () => {
    installListPort();
    await renderScreen();
    await openViewMenu();
    expect(document.body.querySelector("[data-pulls-density-toggle]")).not.toBeNull();
    expect(document.body.querySelector("[data-pulls-scope]")).toBeNull();
  });
});

it("keeps rows while renegotiating without issuing reads, then reconciles an empty list", async () => {
  const listeners = new Set<() => void>();
  let live = true;
  let epoch = 0;
  const listPullRequests = vi.fn(async () => listResult(epoch < 3 ? [MINE] : []));
  const port = {
    ...createTestForgePort({ enabled: true }),
    isEnabled: () => live,
    isReconnecting: () => !live,
    getVersion: () => epoch,
    subscribe: (listener: () => void) => { listeners.add(listener); return () => { listeners.delete(listener); }; },
    listPullRequests,
  };
  installForgePort(port);
  await renderScreen();
  expect(container.textContent).toContain(MINE.title);
  const calls = listPullRequests.mock.calls.length;
  const change = (next: boolean) => act(() => { live = next; epoch++; for (const cb of listeners) cb(); });
  change(false);
  expect(container.textContent).toContain(MINE.title);
  expect(listPullRequests.mock.calls).toHaveLength(calls);
  await act(async () => root.render(<V1PullRequestsScreen projects={[{ ...PROJECTS[0]!, id: "other", workspaceRoot: "/other" }]} projectsUnavailable={null} />));
  expect(container.textContent).not.toContain(MINE.title);
  change(true);
  await flush();
  expect(container.textContent).toContain(MINE.title);
  change(false);
  expect(container.textContent).toContain(MINE.title);
  change(true);
  await flush();
  expect(container.textContent).not.toContain(MINE.title);
});
