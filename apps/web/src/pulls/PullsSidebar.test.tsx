// @vitest-environment jsdom
import { act, Suspense } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type {
  Project,
  PullRequestListResult,
  PullRequestSummary,
} from "@goat2/contracts-rs";
import { installForgePort } from "../surfaces.ts";
import type { ForgePort } from "../surfaces.ts";
import { PullsMode } from "./PullsMode.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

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

const PROJECT_DOCS: Project = {
  id: "proj-docs",
  title: "docs",
  workspaceRoot: "/workspace/docs",
  defaultModelSelection: null,
  scripts: [],
  createdAt: "2026-12-01T00:00:00Z",
  updatedAt: "2026-12-01T00:00:00Z",
  deletedAt: null,
};

const PROJECT_ARCHIVED: Project = {
  id: "proj-archived",
  title: "archived-repo",
  workspaceRoot: "/workspace/archived",
  defaultModelSelection: null,
  scripts: [],
  createdAt: "2026-12-01T00:00:00Z",
  updatedAt: "2026-12-01T00:00:00Z",
  archivedAt: "2026-12-02T00:00:00Z",
  deletedAt: null,
};

const PR_READY: PullRequestSummary = {
  host: "github.com",
  repository: "goat-si/goat",
  number: 501,
  url: "https://github.com/goat-si/goat/pull/501",
  state: "open",
  title: "Unified sidebar layout",
  headBranch: "feat/unified-sidebar",
  baseBranch: "goat2",
  isDraft: false,
  updatedAt: "2026-12-03T12:00:00Z",
  syncedAt: "2026-12-03T12:00:00Z",
  author: { login: "alice", name: "Alice", avatarUrl: null },
  additions: 85,
  deletions: 12,
  changedFiles: 4,
  checksState: "passing",
  reviewDecision: "approved",
  mergeability: "mergeable",
};

const PR_REVIEW_NEEDED: PullRequestSummary = {
  host: "github.com",
  repository: "goat-si/goat",
  number: 502,
  url: "https://github.com/goat-si/goat/pull/502",
  state: "open",
  title: "Fix flaky scheduler",
  headBranch: "fix/scheduler",
  baseBranch: "goat2",
  isDraft: true,
  updatedAt: "2026-12-03T11:00:00Z",
  syncedAt: "2026-12-03T11:00:00Z",
  author: { login: "bob", name: "Bob", avatarUrl: null },
  additions: 22,
  deletions: 8,
  changedFiles: 2,
  checksState: "failing",
  reviewDecision: "changes-requested",
  mergeability: "conflicting",
};

const PR_DOCS: PullRequestSummary = {
  host: "github.com",
  repository: "goat-si/docs",
  number: 88,
  url: "https://github.com/goat-si/docs/pull/88",
  state: "open",
  title: "Add keyboard guide",
  headBranch: "docs/keys",
  baseBranch: "main",
  isDraft: false,
  updatedAt: "2026-12-03T10:30:00Z",
  syncedAt: "2026-12-03T10:30:00Z",
  author: { login: "carol", name: "Carol", avatarUrl: null },
  additions: 40,
  deletions: 5,
  changedFiles: 1,
  checksState: "passing",
  reviewDecision: "approved",
  mergeability: "mergeable",
};

function setNativeValue(element: HTMLInputElement, value: string): void {
  const descriptor = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value");
  descriptor?.set?.call(element, value);
  element.dispatchEvent(new Event("input", { bubbles: true }));
  element.dispatchEvent(new Event("change", { bubbles: true }));
}

async function flushMicrotasks(): Promise<void> {
  await act(async () => {
    for (let i = 0; i < 8; i += 1) {
      await Promise.resolve();
    }
  });
}

function makePort(
  calls: Array<{ readonly cwd: string; readonly state: string; readonly involvement: string; readonly query?: string }>,
): ForgePort {
  return {
    isEnabled: () => true,
    getVersion: () => 1,
    subscribe: () => () => {},
    getGitStatus: async () => {
      throw new Error("not used");
    },
    initGit: async () => {
      throw new Error("not used");
    },
    runGitAction: async () => {
      throw new Error("not used");
    },
    getThreadPullRequest: async () => ({ pullRequest: null }),
    listPullRequests: async (input): Promise<PullRequestListResult> => {
      calls.push({
        cwd: input.cwd,
        state: input.state,
        involvement: input.involvement,
        ...(input.query ? { query: input.query } : {}),
      });
      if (input.cwd === "/workspace/docs") {
        const items = input.involvement === "reviewing" ? [] : [PR_DOCS];
        return {
          scopeId: "docs:scope",
          host: "github.com",
          repository: "goat-si/docs",
          items,
          truncated: false,
          continues: false,
        };
      }
      const items =
        input.involvement === "reviewing"
          ? [PR_REVIEW_NEEDED]
          : input.involvement === "authored"
            ? [PR_READY]
            : [PR_READY, PR_REVIEW_NEEDED];
      return {
        scopeId: "goat:scope",
        host: "github.com",
        repository: "goat-si/goat",
        items,
        truncated: false,
        continues: false,
      };
    },
    getPullRequest: async ({ pullRequest }) => ({
      summary: pullRequest.number === 502 ? PR_REVIEW_NEEDED : pullRequest.number === 88 ? PR_DOCS : PR_READY,
      detail: {
        summary: pullRequest.number === 502 ? PR_REVIEW_NEEDED : pullRequest.number === 88 ? PR_DOCS : PR_READY,
        body: "Detail body",
        headSha: "1234567890ab",
        reviewers: [],
        checks: [],
        mergeCapabilities: { merge: true, squash: true, rebase: true },
      },
    }),
    subscribePullRequest: () => () => {},
    listProviders: async () => [],
  };
}

let container: HTMLDivElement | null = null;
let root: Root | null = null;

beforeEach(() => {
  window.localStorage.clear();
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
  installForgePort(null);
  container?.remove();
  container = null;
  window.localStorage.clear();
  vi.restoreAllMocks();
});

describe("PullsMode + PullsSidebar", () => {
  it("renders unified resizable PullsSidebar inside P.Frame and genuinely drives search, status (All Open / Needs review / Ready), project filtering, and Source Control link", async () => {
    const calls: Array<{ readonly cwd: string; readonly state: string; readonly involvement: string; readonly query?: string }> = [];
    installForgePort(makePort(calls));
    const onOpenSourceControl = vi.fn();

    await act(async () => {
      root!.render(
        <Suspense fallback={null}>
          <PullsMode
            top={<div data-test-top="" />}
            rail={<div data-test-rail="" />}
            projects={[PROJECT_GOAT, PROJECT_DOCS, PROJECT_ARCHIVED]}
            projectsUnavailable={null}
            onExit={() => {}}
            onOpenSourceControl={onOpenSourceControl}
          />
        </Suspense>,
      );
    });
    await vi.waitFor(() => {
      expect(container!.querySelectorAll("[data-pulls-row]").length).toBe(3);
    });

    // Unified 3-pane structure with resizable sidebar, resize handle, and floating main well.
    expect(container!.querySelector("[data-resizable-sidebar]")).not.toBeNull();
    expect(container!.querySelector("[data-sidebar-resize-handle]")).not.toBeNull();
    expect(container!.querySelector("[data-pulls-sidebar]")).not.toBeNull();
    expect(container!.querySelector("[data-main-well]")).not.toBeNull();

    // Only one search input (toolbar search suppressed when sidebar owns search).
    expect(container!.querySelectorAll('[aria-label="Search pull requests"]').length).toBe(0);
    const searchInput = container!.querySelector<HTMLInputElement>("[data-pulls-sidebar-search]");
    expect(searchInput).not.toBeNull();

    // Active projects exclude archived repos.
    expect(container!.querySelector('[data-pulls-sidebar-project="proj-goat"]')).not.toBeNull();
    expect(container!.querySelector('[data-pulls-sidebar-project="proj-docs"]')).not.toBeNull();
    expect(container!.querySelector('[data-pulls-sidebar-project="proj-archived"]')).toBeNull();

    // Initially all 3 PRs across both active projects are visible.
    expect(container!.querySelectorAll("[data-pulls-row]").length).toBe(3);

    // 1. Sidebar search genuinely filters PRs immediately.
    await act(async () => {
      setNativeValue(searchInput!, "keyboard");
    });
    await flushMicrotasks();
    expect(container!.querySelectorAll("[data-pulls-row]").length).toBe(1);
    expect(container!.querySelector('[data-pulls-row="github.com/goat-si/docs#88"]')).not.toBeNull();

    // Clear search button restores all 3 PRs.
    await act(async () => {
      container!.querySelector<HTMLButtonElement>("[data-pulls-sidebar-clear-search]")?.click();
    });
    await flushMicrotasks();
    expect(container!.querySelectorAll("[data-pulls-row]").length).toBe(3);

    // 2. Sidebar status "Ready" filters to open, non-draft, approved, checks-passing PRs.
    await act(async () => {
      container!.querySelector<HTMLButtonElement>('[data-pulls-sidebar-status-item="ready"]')?.click();
    });
    await flushMicrotasks();
    expect(
      container!
        .querySelector('[data-pulls-sidebar-status-item="ready"]')
        ?.getAttribute("aria-selected"),
    ).toBe("true");
    expect(container!.querySelector('[data-pulls-row="github.com/goat-si/goat#501"]')).not.toBeNull();
    expect(container!.querySelector('[data-pulls-row="github.com/goat-si/docs#88"]')).not.toBeNull();
    expect(container!.querySelector('[data-pulls-row="github.com/goat-si/goat#502"]')).toBeNull();

    // 3. Sidebar status "Needs review" queries involvement="reviewing" on host and filters list.
    calls.length = 0;
    await act(async () => {
      container!.querySelector<HTMLButtonElement>('[data-pulls-sidebar-status-item="needs-review"]')?.click();
    });
    await flushMicrotasks();
    expect(calls.some((call) => call.involvement === "reviewing")).toBe(true);
    expect(container!.querySelectorAll("[data-pulls-row]").length).toBe(1);
    expect(container!.querySelector('[data-pulls-row="github.com/goat-si/goat#502"]')).not.toBeNull();

    // 4. Sidebar status "All Open" restores all open PRs.
    await act(async () => {
      container!.querySelector<HTMLButtonElement>('[data-pulls-sidebar-status-item="all-open"]')?.click();
    });
    await flushMicrotasks();
    expect(container!.querySelectorAll("[data-pulls-row]").length).toBe(3);

    // 5. Clicking a project in PullsSidebar scopes listPullRequests and visible rows to that project.
    calls.length = 0;
    await act(async () => {
      container!.querySelector<HTMLButtonElement>('[data-pulls-sidebar-project="proj-docs"]')?.click();
    });
    await flushMicrotasks();
    expect(calls.length).toBeGreaterThan(0);
    expect(calls.every((call) => call.cwd === "/workspace/docs")).toBe(true);
    expect(container!.querySelectorAll("[data-pulls-row]").length).toBe(1);
    expect(container!.querySelector('[data-pulls-row="github.com/goat-si/docs#88"]')).not.toBeNull();

    // Clicking "All projects" restores every active project.
    await act(async () => {
      container!.querySelector<HTMLButtonElement>('[data-pulls-sidebar-project=""]')?.click();
    });
    await flushMicrotasks();
    expect(container!.querySelectorAll("[data-pulls-row]").length).toBe(3);

    // 6. Footer Source Control link invokes callback cleanly.
    const sourceControlBtn = container!.querySelector<HTMLButtonElement>(
      "[data-pulls-sidebar-source-control]",
    );
    expect(sourceControlBtn).not.toBeNull();
    await act(async () => {
      sourceControlBtn!.click();
    });
    expect(onOpenSourceControl).toHaveBeenCalledTimes(1);
  });

  it("shows honest empty/unavailable project states and omits Source Control footer when no callback is provided", async () => {
    installForgePort(makePort([]));

    await act(async () => {
      root!.render(
        <Suspense fallback={null}>
          <PullsMode
            top={<div />}
            rail={<div />}
            projects={[]}
            projectsUnavailable={null}
            onExit={() => {}}
          />
        </Suspense>,
      );
    });
    await vi.waitFor(() => {
      expect(container!.querySelector("[data-pulls-sidebar-projects-empty]")).not.toBeNull();
    });
    expect(container!.querySelector("[data-pulls-sidebar-source-control]")).toBeNull();

    await act(async () => {
      root!.render(
        <Suspense fallback={null}>
          <PullsMode
            top={<div />}
            rail={<div />}
            projects={[]}
            projectsUnavailable="Host refused project list"
            onExit={() => {}}
          />
        </Suspense>,
      );
    });
    await vi.waitFor(() => {
      expect(container!.querySelector("[data-pulls-sidebar-projects-unavailable]")).not.toBeNull();
    });
  });

  it("drives the issues list: repository, status and search", async () => {
    const searches: Array<{ cwd: string; state: string; query: string; assignedToMe: boolean }> = [];
    installForgePort({
      ...makePort([]),
      supportsIssueSearch: () => true,
      searchIssues: async ({ cwd, input }) => {
        searches.push({ cwd, state: input.state, query: input.query ?? "", assignedToMe: input.assignedToMe ?? false });
        return { items: [], hasMore: false, incomplete: false };
      },
    });
    await act(async () => {
      root!.render(
        <Suspense fallback={null}>
          <PullsMode top={null} rail={null} projects={[PROJECT_GOAT, PROJECT_DOCS]} projectsUnavailable={null} onExit={() => {}} />
        </Suspense>,
      );
    });
    await vi.waitFor(() => expect(container!.querySelectorAll("[data-pulls-row]").length).toBe(3));
    await act(async () => { [...container!.querySelectorAll<HTMLElement>("button")].find((b) => b.textContent === "Issues")?.click(); });
    await vi.waitFor(() => expect(searches.at(-1)).toEqual({ cwd: "/workspace/goat", state: "open", query: "", assignedToMe: false }));
    const press = (selector: string) => act(async () => { container!.querySelector<HTMLButtonElement>(selector)?.click(); });

    await press('[data-pulls-sidebar-project="proj-docs"]');
    await vi.waitFor(() => expect(searches.at(-1)?.cwd).toBe("/workspace/docs"));
    expect(container!.querySelector<HTMLSelectElement>("[data-issues-filters] select")?.value).toBe("proj-docs");
    await press('[data-pulls-sidebar-status-item="closed"]');
    await vi.waitFor(() => expect(searches.at(-1)).toMatchObject({ cwd: "/workspace/docs", state: "closed" }));
    expect(container!.querySelector('[data-pulls-sidebar-status-item="closed"]')?.getAttribute("aria-selected")).toBe("true");
    await press('[data-pulls-sidebar-status-item="assigned"]');
    await vi.waitFor(() => expect(searches.at(-1)).toMatchObject({ state: "open", assignedToMe: true }));
    await act(async () => { setNativeValue(container!.querySelector<HTMLInputElement>("[data-pulls-sidebar-search]")!, "crash"); });
    await vi.waitFor(() => expect(searches.at(-1)).toEqual({ cwd: "/workspace/docs", state: "open", query: "crash", assignedToMe: true }));
  });
});
