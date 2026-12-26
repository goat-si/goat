// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { preloadWorkspaceRoutes } from "../app/workspaceRoutes.tsx";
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
import { resolveV1Navigation } from "../ui-state/v1Navigation.ts";
import { installForgePort } from "../surfaces.ts";
import type { ForgePort } from "../surfaces.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const PR_ALPHA: PullRequestSummary = {
  host: "github.com",
  repository: "goat-si/goat",
  number: 410,
  url: "https://github.com/goat-si/goat/pull/410",
  state: "open",
  title: "Pulls route screen",
  headBranch: "feat/pulls-screen",
  baseBranch: "goat2",
  isDraft: false,
  updatedAt: "2026-12-03T12:00:00Z",
  syncedAt: "2026-12-03T12:00:00Z",
  author: { login: "alice", name: "Alice", avatarUrl: null },
  additions: 120,
  deletions: 18,
  changedFiles: 5,
  checksState: "passing",
  reviewDecision: "approved",
  mergeability: "mergeable",
};

const PR_BETA: PullRequestSummary = {
  host: "github.com",
  repository: "goat-si/goat",
  number: 411,
  url: "https://github.com/goat-si/goat/pull/411",
  state: "open",
  title: "Fix flaky merge check",
  headBranch: "fix/merge-check",
  baseBranch: "goat2",
  isDraft: true,
  updatedAt: "2026-12-03T11:00:00Z",
  syncedAt: "2026-12-03T11:00:00Z",
  author: { login: "bob", name: "Bob", avatarUrl: null },
  additions: 14,
  deletions: 4,
  changedFiles: 2,
  checksState: "failing",
  reviewDecision: "changes-requested",
  mergeability: "conflicting",
};

const PR_DETAIL_ALPHA: PullRequestDetail = {
  summary: PR_ALPHA,
  body: "Moves Pulls out of the thread right panel into its own main-area route.",
  headSha: "1234567890ab",
  reviewers: [{ login: "carol", name: "Carol", avatarUrl: null }],
  checks: [
    { name: "web-typecheck", status: "success", description: "Passed", url: "https://ci.example/1" },
  ],
  mergeCapabilities: { merge: true, squash: true, rebase: true },
};

const PR_DETAIL_BETA: PullRequestDetail = {
  summary: PR_BETA,
  body: "Stabilizes flaky merge check.",
  headSha: "abcdef123456",
  reviewers: [],
  checks: [
    { name: "unit", status: "failure", description: "1 failure", url: "https://ci.example/2" },
  ],
  mergeCapabilities: { merge: true, squash: true, rebase: true },
};

const PROJECT_GOAT: Project = {
  id: "proj-goat",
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

function makeFakeForgePort(options: {
  enabled: boolean;
  listPullRequests?: ForgePort["listPullRequests"];
  getPullRequest?: ForgePort["getPullRequest"];
}): ForgePort {
  return {
    isEnabled: () => options.enabled,
    getVersion: () => 1,
    subscribe: () => () => {},
    getGitStatus: async () => {
      throw new Error("not used");
    },
    initGit: async () => { throw new Error("not used"); },
    runGitAction: async () => {
      throw new Error("not used");
    },
    getThreadPullRequest: async () => ({ pullRequest: null }),
    listPullRequests:
      options.listPullRequests ??
      (async (): Promise<PullRequestListResult> => ({
        scopeId: "test:scope",
        host: "github.com",
        repository: "goat-si/goat",
        items: [PR_ALPHA, PR_BETA],
        truncated: false,
        continues: false,
      })),
    getPullRequest:
      options.getPullRequest ??
      (async ({ pullRequest }) => {
        const detail = pullRequest.number === PR_BETA.number ? PR_DETAIL_BETA : PR_DETAIL_ALPHA;
        return { summary: detail.summary, detail };
      }),
    subscribePullRequest: () => () => {},
    listProviders: async () => [],
  };
}

async function flush(ms = 30): Promise<void> {
  await act(async () => {
    await new Promise((resolve) => setTimeout(resolve, ms));
  });
}

// Waits, bounded, for a user-visible milestone instead of a fixed sleep. The Pulls route is a lazy chunk
// (App.tsx PullsMode) and every forge call is async, so on a loaded machine (CI, the full parallel suite) the
// first render can take longer than any fixed delay.
async function waitFor<T>(probe: () => T | null | undefined | false, milestone: string, timeoutMs = 5_000): Promise<T> {
  const deadline = Date.now() + timeoutMs;
  for (;;) {
    const value = probe();
    if (value) return value;
    if (Date.now() > deadline) throw new Error(`timed out after ${timeoutMs} ms waiting for ${milestone}`);
    await flush(10);
  }
}

// Several bounded waits in one test; the per-wait bound above is what catches a real hang.
const MULTI_STEP_TIMEOUT_MS = 20_000;

let container: HTMLDivElement | null = null;
let root: Root | null = null;
let activeClient: HostClient | null = null;
let activeHost: FakeHost | null = null;

// As main.tsx: the bots and threads route chunks (app/workspaceRoutes.tsx) load before the first render.
beforeAll(() => preloadWorkspaceRoutes());

beforeEach(() => {
  window.localStorage.clear();
  window.history.replaceState(null, "");
  Object.defineProperty(window, "innerWidth", { writable: true, configurable: true, value: 1440 });
  Object.defineProperty(window, "matchMedia", {
    writable: true,
    configurable: true,
    value: vi.fn().mockImplementation((query: string) => ({
      matches: false,
      media: query,
      onchange: null,
      addEventListener: () => {},
      removeEventListener: () => {},
      addListener: () => {},
      removeListener: () => {},
      dispatchEvent: () => true,
    })),
  });
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
});

afterEach(() => {
  if (root) {
    act(() => root?.unmount());
    root = null;
  }
  activeClient?.close();
  activeClient = null;
  activeHost?.close();
  activeHost = null;
  installForgePort(null);
  container?.remove();
  container = null;
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

async function mountApp(initialMode: "bots" | "threads" = "bots") {
  const world = demoWorld();
  world.projects = [PROJECT_GOAT];
  world.forgePullRequests = {
    host: "github.com",
    repository: "goat-si/goat",
    items: [PR_ALPHA, PR_BETA],
  };
  const threadCard = blankCard("t-keep", "thread", "Existing thread", "2026-12-03T10:00:00Z", {
    botId: null,
    parent: null,
    model: "m",
    cwd: "/workspace/goat",
  });
  world.threads["t-keep"] = { card: threadCard, lines: [] };

  const host = new FakeHost(world);
  activeHost = host;
  const client = new HostClient(host, { outbox: memoryStorage(), cache: null, demo: null });
  activeClient = client;

  const store = new UiStore(
    {
      mode: initialMode,
      botId: "main",
      threadId: "t-keep",
      sidebarOpen: true,
    },
    null,
  );

  await act(async () => {
    root!.render(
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
    );
  });
  await flush(50);
  return { store, client, host };
}

describe("Pulls rail route and full-screen main area", () => {
  it("routes /pull-requests in resolveV1Navigation to mode 'pulls'", () => {
    expect(resolveV1Navigation({ pathname: "/pull-requests" }, { bots: [], projects: [] })).toEqual({
      mode: "pulls",
    });
  });

  it("opens Pulls in the main area without mutating sidebar list/thread right panel, exits via Back/rail, and opens inline detail on PR click", async () => {
    installForgePort(makeFakeForgePort({ enabled: true }));
    const { store } = await mountApp("bots");

    // Verify we start in Bots mode with the bot sidebar visible.
    expect(store.get().mode).toBe("bots");
    await waitFor(() => container!.querySelector('[data-tile="main"], [data-bot-row="main"]'), "the bot sidebar row");
    expect(container!.querySelector("[data-pulls-main]")).toBeNull();

    // Click the Pulls button on the left rail.
    const pullsButton = container!.querySelector<HTMLElement>(
      '[data-rail-dest="pullRequests"] [role="button"]',
    );
    expect(pullsButton).not.toBeNull();

    await act(async () => {
      pullsButton!.click();
    });
    await waitFor(
      () => container!.querySelector('[data-pulls-row="github.com/goat-si/goat#411"]'),
      "the Pulls screen with its PR rows",
    );

    // Pulls screen renders in the main area; did NOT route to threads mode or open thread right-panel PR tab.
    expect(store.get().mode).toBe("pulls");
    expect(store.get().threadId).toBe("t-keep");
    expect(store.get().botId).toBe("main");
    expect(container!.querySelector("[data-pulls-main]")).not.toBeNull();
    expect(container!.querySelector("[data-pulls-screen]")).not.toBeNull();
    expect(container!.querySelector('[data-right-panel="pull-requests"]')).toBeNull();
    const activePullsButton = container!.querySelector<HTMLElement>(
      '[data-rail-dest="pullRequests"] [role="button"]',
    );
    expect(activePullsButton?.getAttribute("data-active")).toBe("true");
    expect(activePullsButton?.getAttribute("aria-current")).toBe("page");

    // PR rows render with title, number, author, checks & review metadata.
    const alphaRow = container!.querySelector<HTMLButtonElement>(
      '[data-pulls-row="github.com/goat-si/goat#410"] button[data-pulls-row-select]',
    );
    const betaRow = container!.querySelector<HTMLButtonElement>(
      '[data-pulls-row="github.com/goat-si/goat#411"] button[data-pulls-row-select]',
    );
    expect(alphaRow).not.toBeNull();
    expect(betaRow).not.toBeNull();
    expect(container!.textContent).toContain("Pulls route screen");
    expect(container!.textContent).toContain("#410");
    expect(container!.textContent).toContain("Fix flaky merge check");

    // Clicking a PR row opens the inline PR detail pane on the right (GOAT 1 PullRequestsPage behavior).
    await act(async () => {
      alphaRow!.click();
    });
    await waitFor(
      () => container!.querySelector("[data-pulls-detail-pane]")?.textContent?.includes("goat-si/goat#410"),
      "the #410 detail pane",
    );

    expect(alphaRow!.getAttribute("aria-current")).toBe("true");
    const detailPane = container!.querySelector("[data-pulls-detail-pane]");
    expect(detailPane).not.toBeNull();
    expect(detailPane!.textContent).toContain("goat-si/goat#410");
    expect(detailPane!.textContent).toContain(
      "Moves Pulls out of the thread right panel into its own main-area route.",
    );

    // Clicking a second PR row switches the inline detail pane to that PR.
    await act(async () => {
      betaRow!.click();
    });
    await waitFor(
      () => container!.querySelector("[data-pulls-detail-pane]")?.textContent?.includes("goat-si/goat#411"),
      "the #411 detail pane",
    );
    expect(betaRow!.getAttribute("aria-current")).toBe("true");

    // First Escape closes the detail pane (stays on Pulls).
    await act(async () => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    });
    await waitFor(() => container!.querySelector("[data-pulls-detail-pane]") === null, "the detail pane to close");
    expect(store.get().mode).toBe("pulls");

    // Back navigation returns to Bots mode with the original sidebar list intact.
    await act(async () => {
      window.history.back();
    });
    await waitFor(
      () => store.get().mode === "bots" && container!.querySelector('[data-tile="main"], [data-bot-row="main"]'),
      "Back to restore the bot sidebar",
    );
    expect(container!.querySelector("[data-pulls-main]")).toBeNull();

    // Enter Pulls again and exit by clicking another rail button (Inbox).
    await act(async () => {
      container!
        .querySelector<HTMLElement>('[data-rail-dest="pullRequests"] [role="button"]')!
        .click();
    });
    await waitFor(() => container!.querySelector("[data-pulls-main]"), "the Pulls screen again");
    expect(store.get().mode).toBe("pulls");

    const inboxButton = container!.querySelector<HTMLElement>(
      '[data-rail-dest="decisions"] [role="button"]',
    );
    expect(inboxButton).not.toBeNull();
    await act(async () => {
      inboxButton!.click();
    });
    await waitFor(() => store.get().mode === "inbox", "the Inbox route");
    await waitFor(() => container!.querySelector("[data-pulls-main]") === null, "the Pulls screen to unmount");
  }, MULTI_STEP_TIMEOUT_MS);

  it("from Threads mode, keeps threadId and thread right-panel state untouched and restores Threads on Back", async () => {
    installForgePort(makeFakeForgePort({ enabled: true }));
    const { store } = await mountApp("threads");

    expect(store.get().mode).toBe("threads");
    expect(store.get().threadId).toBe("t-keep");
    expect(container!.querySelector('[data-right-panel="pull-requests"]')).toBeNull();

    const pullsButton = container!.querySelector<HTMLElement>(
      '[data-rail-dest="pullRequests"] [role="button"]',
    );
    expect(pullsButton).not.toBeNull();
    await act(async () => {
      pullsButton!.click();
    });
    await waitFor(() => container!.querySelector("[data-pulls-main]"), "the Pulls screen");

    expect(store.get().mode).toBe("pulls");
    expect(store.get().threadId).toBe("t-keep");
    expect(container!.querySelector("[data-pulls-main]")).not.toBeNull();
    expect(container!.querySelector('[data-right-panel="pull-requests"]')).toBeNull();

    // Unclaimed Escape leaves Pulls via history.back() and restores Threads mode.
    await act(async () => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    });
    await waitFor(() => store.get().mode === "threads", "Escape to restore Threads");

    expect(store.get().threadId).toBe("t-keep");
    expect(container!.querySelector('[data-right-panel="pull-requests"]')).toBeNull();
  }, MULTI_STEP_TIMEOUT_MS);

  it("supports state, involvement, pagination, and honest unavailable/no-projects/error/partial-error states", async () => {
    const calls: Array<{ state: string; involvement: string; hasCursor: boolean }> = [];
    const pagedPort = makeFakeForgePort({
      enabled: true,
      listPullRequests: async (input) => {
        calls.push({ state: input.state, involvement: input.involvement, hasCursor: Boolean(input.cursor) });
        if (input.cursor) {
          return {
            scopeId: "test:scope",
            host: "github.com",
            repository: "goat-si/goat",
            items: [PR_BETA],
            truncated: false,
            continues: false,
          };
        }
        return {
          scopeId: "test:scope",
          host: "github.com",
          repository: "goat-si/goat",
          items: [PR_ALPHA],
          truncated: true,
          continues: true,
          nextCursor: {
            updatedBefore: "2026-12-03T12:00:00Z",
            delivered: 1,
            scopeHash: "abc123",
          },
        };
      },
    });
    installForgePort(pagedPort);
    const { store, host } = await mountApp("bots");

    // Navigate to Pulls.
    await act(async () => {
      store.set({ mode: "pulls" });
    });
    await waitFor(
      () => container!.querySelector('[data-pulls-row="github.com/goat-si/goat#410"]'),
      "the first page of PR rows",
    );

    expect(container!.querySelector('[data-pulls-row="github.com/goat-si/goat#411"]')).toBeNull();

    // Click Load more pull requests.
    const loadMoreBtn = [...container!.querySelectorAll<HTMLButtonElement>("button")].find((btn) =>
      btn.textContent?.includes("Load more pull requests"),
    );
    expect(loadMoreBtn).not.toBeUndefined();
    await act(async () => {
      loadMoreBtn!.click();
    });
    await waitFor(
      () => container!.querySelector('[data-pulls-row="github.com/goat-si/goat#411"]'),
      "the second page row #411",
    );
    expect(calls.some((call) => call.hasCursor)).toBe(true);

    // Switch involvement to Authored.
    const authoredTab = [...container!.querySelectorAll<HTMLButtonElement>('[role="tab"]')].find((tab) =>
      tab.textContent?.includes("Authored"),
    );
    expect(authoredTab).not.toBeUndefined();
    await act(async () => {
      authoredTab!.click();
    });
    await waitFor(() => calls.some((call) => call.involvement === "authored"), "an Authored list request");

    // Honest no-projects state when workspace has zero projects.
    await act(async () => {
      host.replaceProjects([]);
    });
    await waitFor(() => container!.querySelector("[data-pulls-no-projects]"), "the no-projects state");

    // Restore project and simulate host error + Retry.
    let failNext = true;
    installForgePort(
      makeFakeForgePort({
        enabled: true,
        listPullRequests: async () => {
          if (failNext) {
            throw Object.assign(new Error("GitHub token expired"), {
              code: "unauthenticated",
              reason: "unauthenticated",
            });
          }
          return {
            scopeId: "test:scope",
            host: "github.com",
            repository: "goat-si/goat",
            items: [PR_ALPHA],
            truncated: false,
            continues: false,
          };
        },
      }),
    );
    await act(async () => {
      host.replaceProjects([PROJECT_GOAT]);
    });
    await waitFor(() => container!.querySelector("[data-pulls-error]"), "the error state");
    expect(container!.textContent).toContain("GitHub token expired");

    failNext = false;
    const retryBtn = [...container!.querySelectorAll<HTMLButtonElement>("button")].find((btn) =>
      btn.textContent?.includes("Retry"),
    );
    expect(retryBtn).not.toBeUndefined();
    await act(async () => {
      retryBtn!.click();
    });
    await waitFor(
      () => container!.querySelector('[data-pulls-row="github.com/goat-si/goat#410"]'),
      "Retry to load row #410",
    );
    expect(container!.querySelector("[data-pulls-error]")).toBeNull();

    // Honest unavailable state when forge capability is disabled.
    await act(async () => {
      installForgePort(makeFakeForgePort({ enabled: false }));
    });
    await waitFor(() => container!.querySelector("[data-pulls-unavailable]"), "the unavailable state");
  }, MULTI_STEP_TIMEOUT_MS);

  it("clears loadingMore when scope changes mid-flight, shows truncated-without-cursor hint, merges partial load-more errors, and exits cleanly via Escape on first history entry", async () => {
    let resolveStaleLoadMore: ((res: PullRequestListResult) => void) | null = null;
    const PROJECT_OTHER: Project = {
      id: "proj-other",
      title: "other",
      workspaceRoot: "/workspace/other",
      defaultModelSelection: null,
      scripts: [],
      createdAt: "2026-12-01T00:00:00Z",
      updatedAt: "2026-12-01T00:00:00Z",
      deletedAt: null,
    };

    installForgePort(
      makeFakeForgePort({
        enabled: true,
        listPullRequests: async (input) => {
          if (input.cwd === "/workspace/other") {
            throw Object.assign(new Error("Other repo auth failed"), {
              code: "unauthenticated",
              reason: "unauthenticated",
            });
          }
          if (input.cursor && input.involvement === "all") {
            return new Promise<PullRequestListResult>((resolve) => {
              resolveStaleLoadMore = resolve;
            });
          }
          if (input.involvement === "authored") {
            return {
              scopeId: "test:authored",
              host: "github.com",
              repository: "goat-si/goat",
              items: [PR_ALPHA],
              truncated: true,
              continues: false,
            };
          }
          return {
            scopeId: "test:all",
            host: "github.com",
            repository: "goat-si/goat",
            items: [PR_ALPHA],
            truncated: true,
            continues: true,
            nextCursor: {
              updatedBefore: "2026-12-03T12:00:00Z",
              delivered: 1,
              scopeHash: "abc",
            },
          };
        },
      }),
    );

    const world = demoWorld();
    world.projects = [PROJECT_GOAT, PROJECT_OTHER];
    world.forgePullRequests = {
      host: "github.com",
      repository: "goat-si/goat",
      items: [PR_ALPHA],
    };
    const host = new FakeHost(world);
    activeHost = host;
    const client = new HostClient(host, { outbox: memoryStorage(), cache: null, demo: null });
    activeClient = client;
    // Start directly on Pulls as the very first in-app history entry (index 0).
    const store = new UiStore(
      { mode: "pulls", botId: "main", threadId: "t-keep", sidebarOpen: true },
      null,
    );
    await act(async () => {
      root!.render(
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
      );
    });
    // Partial error banner shows the failed unrelated project.
    await waitFor(
      () => container!.querySelector("[data-pulls-partial-error]")?.textContent?.includes("Other repo auth failed"),
      "the partial error banner",
    );

    // Start Load more (hangs in-flight).
    const loadMoreBtn = [...container!.querySelectorAll<HTMLButtonElement>("button")].find((btn) =>
      btn.textContent?.includes("Load more pull requests"),
    );
    expect(loadMoreBtn).not.toBeUndefined();
    await act(async () => {
      loadMoreBtn!.click();
    });
    await waitFor(() => container!.textContent?.includes("Loading more"), "Load more to be in flight");

    // Change involvement mid-flight before Load more settles.
    const authoredTab = [...container!.querySelectorAll<HTMLButtonElement>('[role="tab"]')].find((tab) =>
      tab.textContent?.includes("Authored"),
    );
    await act(async () => {
      authoredTab!.click();
    });
    // The Authored page is truncated without a cursor, so its hint marks that the new scope has loaded.
    await waitFor(() => container!.querySelector("[data-pulls-truncated-notice]"), "the Authored page to load");

    // Resolve the stale Load more promise; loadingMore must remain cleared and truncated-without-cursor hint must show.
    await act(async () => {
      resolveStaleLoadMore?.({
        scopeId: "test:all",
        host: "github.com",
        repository: "goat-si/goat",
        items: [PR_BETA],
        truncated: false,
        continues: false,
      });
    });
    await flush(40);
    expect(container!.textContent).not.toContain("Loading more");
    expect(container!.querySelector("[data-pulls-truncated-notice]")?.textContent).toContain(
      "Narrow your search to find more pull requests.",
    );

    // Escape at history index 0 does not call window.history.back() out of the app; it falls back to onExit -> threads.
    const backSpy = vi.spyOn(window.history, "back");
    await act(async () => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    });
    await waitFor(() => store.get().mode === "threads", "Escape to fall back to Threads");
    expect(backSpy).not.toHaveBeenCalled();
  }, MULTI_STEP_TIMEOUT_MS);
});
