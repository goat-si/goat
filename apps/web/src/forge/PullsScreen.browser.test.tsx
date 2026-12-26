import { flushSync } from "react-dom";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import { page, userEvent } from "vitest/browser";
import type {
  Project,
  PullRequestDetail,
  PullRequestListResult,
  PullRequestSummary,
} from "@goat2/contracts-rs";
import { App } from "../App.tsx";
import { HostClient } from "../host/client.ts";
import { blankCard, FakeHost } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { demoWorld } from "../host/demoWorld.ts";
import type { OutboxEntry } from "../host/outbox.ts";
import { UiStore } from "../ui-state/uiState.ts";
import { installForgePort, type ForgePort } from "./forgePort.ts";

const PR_BROWSER: PullRequestSummary = {
  host: "github.com",
  repository: "goat-si/goat",
  number: 901,
  url: "https://github.com/goat-si/goat/pull/901",
  state: "open",
  title: "Dedicated Pulls route browser proof",
  headBranch: "feat/pulls-browser",
  baseBranch: "goat2",
  isDraft: false,
  updatedAt: "2026-12-03T12:00:00Z",
  syncedAt: "2026-12-03T12:00:00Z",
  author: { login: "jun", name: "Jun", avatarUrl: null },
  additions: 95,
  deletions: 12,
  changedFiles: 4,
  checksState: "passing",
  reviewDecision: "approved",
  mergeability: "mergeable",
  labels: [{ name: "bug", color: "ff0000" }],
};

const PR_BROWSER_DETAIL: PullRequestDetail = {
  summary: PR_BROWSER,
  body: "Renders in Chromium inside GOAT 2's full main area.",
  headSha: "cafebabe1234",
  reviewers: [{ login: "reviewer", name: "Reviewer", avatarUrl: null }],
  checks: [
    { name: "chromium-browser", status: "success", description: "All checks green", url: "https://ci.example/901" },
  ],
  mergeCapabilities: { merge: true, squash: true, rebase: true },
};

const PROJECT_GOAT: Project = {
  id: "proj-browser",
  title: "goat",
  workspaceRoot: "/workspace/goat",
  defaultModelSelection: null,
  scripts: [],
  createdAt: "2026-12-01T00:00:00Z",
  updatedAt: "2026-12-01T00:00:00Z",
  deletedAt: null,
};

function memoryStorage() {
  let entries: OutboxEntry[] = [];
  return {
    load: () => entries,
    save: (next: OutboxEntry[]) => {
      entries = next;
    },
  };
}

function makeBrowserForgePort(): ForgePort {
  return {
    isEnabled: () => true,
    getVersion: () => 1,
    subscribe: () => () => {},
    getGitStatus: async () => {
      throw new Error("unused");
    },
    initGit: async () => { throw new Error("not used"); },
    runGitAction: async () => {
      throw new Error("unused");
    },
    getThreadPullRequest: async () => ({ pullRequest: null }),
    listPullRequests: async (): Promise<PullRequestListResult> => ({
      scopeId: "browser:scope",
      host: "github.com",
      repository: "goat-si/goat",
      items: [PR_BROWSER],
      truncated: false,
      continues: false,
    }),
    getPullRequest: async () => ({ summary: PR_BROWSER, detail: PR_BROWSER_DETAIL }),
    subscribePullRequest: () => () => {},
    listProviders: async () => [],
  };
}

afterEach(() => {
  installForgePort(null);
});

// The Pull Requests route (PullsMode) and its list (V1PullRequestsScreen) are lazy chunks: the first visit after a rail
// click waits for both, which a loaded CI Chromium served after expect.poll's 1 s default (ci:full 49018194842).
const LAZY_ROUTE = { timeout: 15_000 };

describe("PullsScreen (Chromium browser)", () => {
  it("keeps the view switch, New issue and the detail pane controls on one aligned top row", async () => {
    await page.viewport(1440, 900);
    installForgePort({ ...makeBrowserForgePort(), supportsIssueWrite: () => true, issueWrite: async () => ({ kind: "capabilities" as const, accountId: "viewer", create: true, comment: true, update: true, close: true, reopen: true, metadata: true }) });
    const world = demoWorld(); world.projects = [PROJECT_GOAT];
    const fakeHost = new FakeHost(world);
    const client = new HostClient(fakeHost, { outbox: memoryStorage(), cache: null, demo: null });
    const store = new UiStore({ mode: "bots", botId: "main", threadId: null, sidebarOpen: true }, null);
    const mount = document.createElement("div"); mount.style.cssText = "width:1440px;height:900px;"; document.body.append(mount);
    const root = createRoot(mount);
    const rect = (selector: string) => mount.querySelector(selector)!.getBoundingClientRect();
    try {
      flushSync(() => root.render(<HostProvider value={{ client, desktop: false, build: null, now: () => new Date("2026-12-03T12:05:00Z") }}><App ui={store} scene={null} /></HostProvider>));
      await expect.poll(() => mount.querySelector('[data-rail-dest="pullRequests"] [role="button"]')).not.toBeNull();
      mount.querySelector<HTMLElement>('[data-rail-dest="pullRequests"] [role="button"]')!.click();
      const rowSelect = '[data-pulls-row="github.com/goat-si/goat#901"] button[data-pulls-row-select]';
      await expect.poll(() => mount.querySelector(rowSelect), LAZY_ROUTE).not.toBeNull();
      if (!mount.querySelector("[data-pulls-detail-pane]")) mount.querySelector<HTMLButtonElement>(rowSelect)!.click();
      await expect.poll(() => mount.querySelector('[data-pulls-detail-pane] [aria-label="Close pull request detail"]')).not.toBeNull();

      const top = mount.querySelector<HTMLElement>("[data-pulls-toolbar-top]")!;
      const topButtons = [...top.querySelectorAll<HTMLElement>("button")];
      const names = topButtons.map((button) => button.textContent?.trim() || button.getAttribute("aria-label"));
      expect(names).toEqual(expect.arrayContaining(["Pull requests", "Issues", "New issue", "Refresh pull requests"]));
      // Beside the open detail pane every top-row control still shares one line.
      const centers = topButtons.map((button) => { const box = button.getBoundingClientRect(); return box.top + box.height / 2; });
      expect(Math.max(...centers) - Math.min(...centers)).toBeLessThanOrEqual(1);
      // Maximize and close live in the detail header row, centred on the list toolbar's top row.
      const headerRow = mount.querySelector<HTMLElement>("[data-pulls-detail-pane] [data-pr-detail-header-row]")!;
      expect(headerRow.querySelector('[aria-label="Close pull request detail"]')).not.toBeNull();
      expect(headerRow.querySelector('[aria-label="Maximize pull request detail"], [aria-label="Restore split view"]')).not.toBeNull();
      const headerBox = headerRow.getBoundingClientRect(), topBox = top.getBoundingClientRect();
      expect(Math.abs(headerBox.top + headerBox.height / 2 - (topBox.top + topBox.height / 2))).toBeLessThanOrEqual(1);

      // Switching to Issues keeps the switch where it was.
      const switchBefore = rect('[data-forge-list-view="pulls"]');
      await page.getByRole("button", { name: "Issues", exact: true }).click();
      await expect.poll(() => mount.querySelector('[data-forge-list-view="issues"]')).not.toBeNull();
      const switchAfter = rect('[data-forge-list-view="issues"]');
      expect(Math.abs(switchAfter.top - switchBefore.top)).toBeLessThanOrEqual(1);
      expect(Math.abs(switchAfter.left - switchBefore.left)).toBeLessThanOrEqual(1);
      mount.querySelector<HTMLButtonElement>('[data-forge-list-view-option="pulls"]')!.click();
      await expect.poll(() => mount.querySelector('[data-forge-list-view="pulls"]')).not.toBeNull();
    } finally {
      root.unmount(); client.close(); fakeHost.close(); mount.remove();
    }
  });

  it("keeps the toolbar on two rows, and the view menu owns the keyboard while it is open", async () => {
    await page.viewport(1440, 900);
    window.localStorage.removeItem("goat2.pullRequests.preferences");
    const base = makeBrowserForgePort();
    const second = { ...PR_BROWSER, number: 902, title: "Second pull request", url: "https://github.com/goat-si/goat/pull/902" };
    installForgePort({ ...base, supportsPullRequestListInvolvement: () => true,
      listPullRequests: async (input) => ({ ...(await base.listPullRequests!(input)), items: [PR_BROWSER, second] }),
      searchPullRequests: async () => ({ scopeId: "browser:search", host: "github.com", query: "", items: [], truncated: false }) });
    const world = demoWorld(); world.projects = [PROJECT_GOAT];
    const fakeHost = new FakeHost(world);
    const client = new HostClient(fakeHost, { outbox: memoryStorage(), cache: null, demo: null });
    const store = new UiStore({ mode: "bots", botId: "main", threadId: null, sidebarOpen: true }, null);
    const mount = document.createElement("div"); mount.style.cssText = "width:100vw;height:100vh;"; document.body.append(mount);
    const root = createRoot(mount);
    const rows = () => new Set([...mount.querySelectorAll<HTMLElement>("[data-pulls-toolbar] button")].filter((button) => button.offsetWidth > 0)
      .map((button) => { const box = button.getBoundingClientRect(); return Math.round(box.top + box.height / 2); })).size;
    const selected = () => mount.querySelector('[data-pulls-row-select][aria-current="true"]')?.closest("[data-pulls-row]")?.getAttribute("data-pulls-row");
    try {
      flushSync(() => root.render(<HostProvider value={{ client, desktop: false, build: null, now: () => new Date("2026-12-03T12:05:00Z") }}><App ui={store} scene={null} /></HostProvider>));
      await expect.poll(() => mount.querySelector('[data-rail-dest="pullRequests"] [role="button"]')).not.toBeNull();
      mount.querySelector<HTMLElement>('[data-rail-dest="pullRequests"] [role="button"]')!.click();
      await expect.poll(() => mount.querySelector("[data-pulls-detail-pane]"), LAZY_ROUTE).not.toBeNull();
      const before = selected();
      expect(before).toBeTruthy();
      expect(rows()).toBe(2);
      await page.viewport(1024, 768);
      await expect.poll(rows).toBe(2);
      await page.viewport(1440, 900);

      // Defaults show no mark; a changed choice does, and names itself in the button's description.
      const view = page.getByRole("button", { name: "View options" });
      expect(mount.querySelector("[data-pulls-view-changed]")).toBeNull();
      await view.click();
      await page.getByRole("group", { name: "Sort pull requests" }).getByRole("menuitemradio", { name: "Recently updated" }).click();
      await expect.poll(() => mount.querySelector("[data-pulls-view-changed]")).not.toBeNull();
      await expect.element(page.getByRole("button", { name: "View options", includeHidden: true })).toHaveAccessibleDescription("Recently updated");

      // J and the arrows move inside the menu, and Escape closes the menu before the detail pane.
      await userEvent.keyboard("j{ArrowDown}");
      expect(selected()).toBe(before);
      await userEvent.keyboard("{Escape}");
      await expect.poll(() => document.querySelector('[role="menu"]')).toBeNull();
      expect(mount.querySelector("[data-pulls-detail-pane]")).not.toBeNull();
      await userEvent.keyboard("{Escape}");
      await expect.poll(() => mount.querySelector("[data-pulls-detail-pane]")).toBeNull();
      // With the whole width the involvement choice is a segmented control again.
      await expect.element(page.getByRole("tab", { name: "Assigned to me" })).toBeVisible();
      expect(rows()).toBe(2);
    } finally {
      root.unmount(); client.close(); fakeHost.close(); mount.remove();
      window.localStorage.removeItem("goat2.pullRequests.preferences");
    }
  });

  it.each([
    { involvement: "assigned", initialSupport: undefined },
    { involvement: "mentions", initialSupport: false },
    { involvement: "assigned", initialSupport: true },
  ])("resets saved $involvement when host support becomes unavailable", async ({ involvement, initialSupport }) => {
    await page.viewport(1440, 900);
    let supported = initialSupport;
    const requests: string[] = [];
    const base = makeBrowserForgePort();
    installForgePort({ ...base, ...(initialSupport === undefined ? {} : { supportsPullRequestListInvolvement: () => supported === true }),
      listPullRequests: async (input) => { requests.push(input.involvement); if (!supported && (input.involvement === "assigned" || input.involvement === "mentions")) throw new Error("unsupported involvement"); return base.listPullRequests!(input); } });
    window.localStorage.setItem("goat2.pullRequests.preferences", JSON.stringify({ involvement }));
    const world = demoWorld(); world.projects = [PROJECT_GOAT];
    const fakeHost = new FakeHost(world);
    const client = new HostClient(fakeHost, { outbox: memoryStorage(), cache: null, demo: null });
    const store = new UiStore({ mode: "bots", botId: "main", threadId: null, sidebarOpen: true }, null);
    const mount = document.createElement("div"); document.body.append(mount);
    const root = createRoot(mount);
    try {
      flushSync(() => root.render(<HostProvider value={{ client, desktop: false, build: null, now: () => new Date("2026-12-03T12:05:00Z") }}><App ui={store} scene={null} /></HostProvider>));
      await expect.poll(() => mount.querySelector('[data-rail-dest="pullRequests"] [role="button"]')).not.toBeNull();
      mount.querySelector<HTMLElement>('[data-rail-dest="pullRequests"] [role="button"]')!.click();
      if (initialSupport) {
        await expect.poll(() => requests.includes(involvement), LAZY_ROUTE).toBe(true);
        supported = false;
        await page.getByRole("button", { name: "Refresh pull requests" }).click();
      }
      await expect.poll(() => mount.querySelector('[aria-label="Filter by involvement"] [role="tab"][aria-selected="true"]')?.textContent ?? "", LAZY_ROUTE).toContain("All");
      await expect.poll(() => JSON.parse(window.localStorage.getItem("goat2.pullRequests.preferences") ?? "{}").involvement).toBe("all");
      await expect.poll(() => mount.querySelector('[data-pulls-row="github.com/goat-si/goat#901"]')).not.toBeNull();
      expect(requests.filter((value) => value === involvement)).toHaveLength(initialSupport ? 1 : 0);
      expect(mount.querySelector('[data-pulls-error]')).toBeNull();
    } finally {
      root.unmount(); client.close(); fakeHost.close(); mount.remove();
      window.localStorage.removeItem("goat2.pullRequests.preferences");
    }
  });

  it.each(["old GitHub host", "non-GitHub provider"])("shows unavailable label filtering for %s when summaries omit labels", async (kind) => {
    await page.viewport(1440, 900);
    const { labels: _labels, ...bare } = PR_BROWSER;
    const item = kind === "old GitHub host" ? bare : { ...bare, host: "codeberg.org", url: "https://codeberg.org/goat-si/goat/pulls/901" };
    const base = makeBrowserForgePort();
    installForgePort({ ...base, supportsPullRequestAdvancedListFilters: () => kind !== "old GitHub host", listPullRequests: async () => ({
      scopeId: "browser:scope", host: item.host, repository: item.repository, items: [item], truncated: false, continues: false,
    }) });
    window.localStorage.setItem("goat2.pullRequests.preferences", JSON.stringify({ label: "bug" }));
    const world = demoWorld();
    world.projects = [PROJECT_GOAT];
    const fakeHost = new FakeHost(world);
    const client = new HostClient(fakeHost, { outbox: memoryStorage(), cache: null, demo: null });
    const store = new UiStore({ mode: "bots", botId: "main", threadId: null, sidebarOpen: true }, null);
    const mount = document.createElement("div");
    document.body.append(mount);
    const root = createRoot(mount);
    try {
      flushSync(() => root.render(<HostProvider value={{ client, desktop: false, build: null, now: () => new Date("2026-12-03T12:05:00Z") }}><App ui={store} scene={null} /></HostProvider>));
      await expect.poll(() => mount.querySelector('[data-rail-dest="pullRequests"] [role="button"]')).not.toBeNull();
      mount.querySelector<HTMLElement>('[data-rail-dest="pullRequests"] [role="button"]')!.click();
      await expect.poll(() => mount.querySelector('[data-pulls-label-unavailable]')?.textContent ?? "", LAZY_ROUTE).toContain("Label filtering is unavailable");
      expect(mount.querySelector('[data-pulls-empty]')).toBeNull();
    } finally {
      root.unmount(); client.close(); fakeHost.close(); mount.remove();
      window.localStorage.removeItem("goat2.pullRequests.preferences");
    }
  });

  it("opens Pulls in the full main area from the rail, opens inline PR detail on row click, and leaves cleanly via Escape/Back", async () => {
    await page.viewport(1440, 900);
    let labelReads = 0;
    let supportsFilters = false;
    const requests: Array<{ author?: string; draft?: boolean; review?: string; checks?: string; labels?: string[]; involvement?: string }> = [];
    const base = makeBrowserForgePort();
    installForgePort({ ...base, supportsPullRequestListFilters: () => supportsFilters, supportsPullRequestAdvancedListFilters: () => supportsFilters, supportsPullRequestListInvolvement: () => supportsFilters,
      listPullRequests: async (input) => { requests.push(input); const page = await base.listPullRequests!(input); const serverFilteredFields = (["review", "checks", "labels"] as const).filter((field) => input[field] !== undefined); return { ...page, ...(serverFilteredFields.length ? { serverFilteredFields } : {}) }; },
      searchPullRequests: async () => ({ scopeId: "browser:search", host: "github.com", query: "", items: [], truncated: false }),
      listPullRequestLabels: async () => { labelReads++; return []; } });
    const world = demoWorld();
    world.projects = [PROJECT_GOAT];
    world.forgePullRequests = {
      host: "github.com",
      repository: "goat-si/goat",
      items: [PR_BROWSER],
    };
    const card = blankCard("t-browser", "thread", "Browser thread", "2026-12-03T10:00:00Z", {
      botId: null,
      parent: null,
      model: "m",
      cwd: "/workspace/goat",
    });
    world.threads["t-browser"] = { card, lines: [] };

    const fakeHost = new FakeHost(world);
    const client = new HostClient(fakeHost, { outbox: memoryStorage(), cache: null, demo: null });
    const store = new UiStore(
      { mode: "bots", botId: "main", threadId: "t-browser", sidebarOpen: true },
      null,
    );

    const mount = document.createElement("div");
    mount.style.cssText = "width:1440px;height:900px;";
    document.body.append(mount);
    const root = createRoot(mount);

    try {
      flushSync(() =>
        root.render(
          <HostProvider
            value={{
              client,
              desktop: false,
              build: null,
              now: () => new Date("2026-12-03T12:05:00Z"),
            }}
          >
            <App ui={store} scene={null} />
          </HostProvider>,
        ),
      );

      await expect
        .poll(() => mount.querySelector('[data-rail-dest="pullRequests"] [role="button"]'))
        .not.toBeNull();

      const pullsBtn = mount.querySelector<HTMLElement>(
        '[data-rail-dest="pullRequests"] [role="button"]',
      )!;
      pullsBtn.click();

      await expect
        .poll(() => mount.querySelector('[data-pulls-row="github.com/goat-si/goat#901"] button[data-pulls-row-select]'), LAZY_ROUTE)
        .not.toBeNull();

      expect(store.get().mode).toBe("pulls");
      expect(mount.querySelector('[data-right-panel="pull-requests"]')).toBeNull();
      expect(mount.querySelector("[data-pulls-main]")).not.toBeNull();
      expect(mount.querySelector('[data-pulls-row="github.com/goat-si/goat#901"]')?.textContent).toContain("bug");

      const rowButton = mount.querySelector<HTMLButtonElement>(
        '[data-pulls-row="github.com/goat-si/goat#901"] button[data-pulls-row-select]',
      )!;
      rowButton.click();

      await expect
        .poll(() => mount.querySelector("[data-pulls-detail-pane]")?.textContent ?? "")
        .toContain("Renders in Chromium inside GOAT 2's full main area.");
      expect(labelReads).toBe(0);

      // First Escape closes the detail pane.
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
      await expect.poll(() => mount.querySelector("[data-pulls-detail-pane]")).toBeNull();
      expect(store.get().mode).toBe("pulls");

      // Second Escape leaves Pulls via history.back() back to Bots mode.
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
      await expect.poll(() => store.get().mode).toBe("bots");
      await expect.poll(() => mount.querySelector('[data-tile="main"], [data-bot-row="main"]')).not.toBeNull();
      mount.querySelector<HTMLElement>('[data-rail-dest="pullRequests"] [role="button"]')!.click();
      await page.getByRole("button", { name: "Filter pull requests" }).click();
      await page.getByRole("combobox", { name: "Author" }).click();
      await page.getByRole("option", { name: "@jun" }).click();
      await page.getByRole("combobox", { name: "Draft status" }).click();
      await page.getByRole("option", { name: "Hide drafts" }).click();
      await page.getByRole("combobox", { name: "Review status" }).click();
      await page.getByRole("option", { name: "Approved" }).click();
      await page.getByRole("combobox", { name: "Checks" }).click();
      await page.getByRole("option", { name: "Passing" }).click();
      await page.getByRole("textbox", { name: "Labels" }).fill('bug" is:open');
      await expect.poll(() => document.body.textContent ?? "").toContain("without quotes or backslashes");
      await page.getByRole("textbox", { name: "Labels" }).fill("bug\nneeds review");
      expect(requests.every((request) => request.author === undefined && request.draft === undefined && request.review === undefined && request.checks === undefined && request.labels === undefined)).toBe(true);
      supportsFilters = true;
      await page.getByRole("button", { name: "Refresh pull requests" }).click();
      await expect.poll(() => requests.some((request) => request.author === "jun" && request.draft === false && request.review === "approved" && request.checks === "passing" && request.labels?.join("|") === "bug|needs review")).toBe(true);
      await expect.poll(() => mount.querySelector('[data-pulls-row="github.com/goat-si/goat#901"]')).not.toBeNull();
      await page.getByRole("button", { name: "Filter pull requests" }).click();
      await page.getByRole("combobox", { name: "Checks" }).click();
      await page.getByRole("option", { name: "Pending" }).click();
      await expect.poll(() => requests.some((request) => request.checks === "pending")).toBe(true);
      await page.getByRole("button", { name: "Filter pull requests" }).click();
      // Beside the open detail pane the involvement choice is a select.
      await page.getByRole("combobox", { name: "Filter by involvement" }).click();
      await page.getByRole("option", { name: "Assigned to me" }).click();
      await expect.poll(() => requests.some((request) => request.involvement === "assigned")).toBe(true);
      await page.getByRole("combobox", { name: "Filter by involvement" }).click();
      await page.getByRole("option", { name: "Mentions me" }).click();
      await expect.poll(() => requests.some((request) => request.involvement === "mentions")).toBe(true);
      await page.getByRole("button", { name: "View options" }).click();
      await page.getByRole("menuitemradio", { name: "All of GitHub" }).click();
      await expect.poll(() => [...mount.querySelectorAll('[role="tab"]')].some((tab) => tab.textContent?.includes("Mentions me"))).toBe(false);
      await expect.poll(() => mount.querySelector('[aria-label="Filter by involvement"] [role="tab"][aria-selected="true"]')?.textContent ?? "").toContain("All");
      await expect.poll(() => JSON.parse(window.localStorage.getItem("goat2.pullRequests.preferences") ?? "{}").involvement).toBe("all");
    } finally {
      root.unmount();
      client.close();
      fakeHost.close();
      mount.remove();
    }
  });
});
