// Chromium proof for the All of GitHub scope on the full-screen Pull requests list (lane L5).
import { flushSync } from "react-dom";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import { page, userEvent } from "vitest/browser";
import type {
  Project,
  PullRequestDetail,
  PullRequestListResult,
  PullRequestSearchResult,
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
};

const elsewhere = (repository: string, number: number, title: string, overrides: Partial<PullRequestSummary> = {}): PullRequestSummary => ({
  ...PR_BROWSER, repository, number, title, url: "https://github.com/" + repository + "/pull/" + number, headBranch: "feat/" + number, ...overrides,
});
const SEARCH_ITEMS: PullRequestSummary[] = [
  elsewhere("acme/web", 412, "Retry the login redirect after a token refresh", { reviewDecision: "review-required", checksState: "pending", author: { login: "mira", name: "Mira", avatarUrl: null } }),
  elsewhere("acme/web", 409, "Show the billing banner only to owners", { checksState: "failing", reviewDecision: "changes-requested", author: { login: "sam", name: null, avatarUrl: null } }),
  elsewhere("tools/cli", 88, "cli: read GH_HOST before the config file", { author: { login: "jun", name: "Jun", avatarUrl: null } }),
  elsewhere("goat-si/goat", 902, "Search pull requests across repositories", { author: { login: "jun", name: "Jun", avatarUrl: null } }),
];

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

function makeBrowserForgePort(searches: unknown[]): ForgePort {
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
    searchPullRequests: async (input): Promise<PullRequestSearchResult> => {
      searches.push(input);
      return { scopeId: "browser:search", host: "github.com", query: "is:pr is:open involves:jun sort:updated-desc", truncated: false, items: SEARCH_ITEMS };
    },
    getPullRequest: async () => ({ summary: PR_BROWSER, detail: PR_BROWSER_DETAIL }),
    subscribePullRequest: () => () => {},
    listProviders: async () => [],
  };
}

afterEach(() => {
  installForgePort(null);
});

describe("Pull requests list, All of GitHub scope (Chromium browser)", () => {
  it("switches from the workspace lists to one search across repositories, grouped by repository", async () => {
    await page.viewport(1440, 900);
    const searches: unknown[] = [];
    installForgePort(makeBrowserForgePort(searches));
    const world = demoWorld();
    world.projects = [PROJECT_GOAT];
    world.forgePullRequests = { host: "github.com", repository: "goat-si/goat", items: [PR_BROWSER] };
    const card = blankCard("t-browser", "thread", "Browser thread", "2026-12-03T10:00:00Z", {
      botId: null, parent: null, model: "m", cwd: "/workspace/goat",
    });
    world.threads["t-browser"] = { card, lines: [] };
    const fakeHost = new FakeHost(world);
    const client = new HostClient(fakeHost, { outbox: memoryStorage(), cache: null, demo: null });
    const store = new UiStore({ mode: "bots", botId: "main", threadId: "t-browser", sidebarOpen: true }, null);
    const mount = document.createElement("div");
    mount.style.cssText = "width:1440px;height:900px;";
    document.body.append(mount);
    const root = createRoot(mount);
    try {
      flushSync(() =>
        root.render(
          <HostProvider value={{ client, desktop: false, build: null, now: () => new Date("2026-12-03T12:05:00Z") }}>
            <App ui={store} scene={null} />
          </HostProvider>,
        ),
      );
      await expect.poll(() => mount.querySelector('[data-rail-dest="pullRequests"] [role="button"]')).not.toBeNull();
      mount.querySelector<HTMLElement>('[data-rail-dest="pullRequests"] [role="button"]')!.click();
      // The Pull Requests route is lazy: its first visit waits for the chunk, which a loaded CI Chromium served after
      // expect.poll's 1 s default (ci:full 49013330795).
      await expect.poll(() => mount.querySelector('[data-pulls-row="github.com/goat-si/goat#901"]'), { timeout: 15_000 }).not.toBeNull();
      await page.getByRole("button", { name: "View options" }).click();
      const scope = page.getByRole("group", { name: "Where to look" });
      await expect.poll(() => scope.getByRole("menuitemradio").elements().map((item) => item.textContent)).toEqual(["Workspace", "All of GitHub"]);
      await scope.getByRole("menuitemradio", { name: "All of GitHub" }).click();
      await expect.poll(() => mount.querySelector('[data-pulls-row="github.com/tools/cli#88"]')).not.toBeNull();
      expect(searches).toHaveLength(1);
      expect(mount.querySelector('[data-pulls-row="github.com/goat-si/goat#901"]')).toBeNull();
      expect(scope.getByRole("menuitemradio", { name: "All of GitHub" }).element().getAttribute("aria-checked")).toBe("true");
      await userEvent.keyboard("{Escape}");
      const headings = [...mount.querySelectorAll("[data-pulls-group] h2")].map((node) => node.textContent ?? "");
      expect(headings.join("|")).toContain("acme/web");
      expect(headings.join("|")).toContain("tools/cli");
      await page.getByRole("button", { name: "Filter pull requests" }).click();
      await page.getByRole("textbox", { name: "Labels" }).fill("bug");
      await expect.poll(() => mount.querySelector('[data-pulls-label-unavailable]')?.textContent ?? "").toContain("Label filtering is unavailable");
      expect(mount.querySelector('[data-pulls-empty]')).toBeNull();
    } finally {
      root.unmount();
      client.close();
      fakeHost.close();
      mount.remove();
      window.localStorage.removeItem("goat2.pullRequests.preferences");
    }
  });
});
