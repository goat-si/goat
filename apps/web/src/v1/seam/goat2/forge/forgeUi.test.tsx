// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type {
  ClientFrame,
  GitStatusResult,
  HostFrame,
  PullRequestDetail,
  PullRequestSummary,
} from "@goat2/contracts-rs";
import { HostClient } from "../../../../host/client.ts";
import { memoryStorage } from "../../../../host/outbox.ts";
import type { ConnectionState, Transport } from "../../../../host/transport.ts";
import { V1Boundary } from "../../V1Boundary.tsx";
import {
  installForgePort,
  useForgeCapability,
  useForgePort,
  type ForgeGitActionInput,
  type ForgePort,
} from "./forgePort.ts";
import { V1GitActionsControl } from "./V1GitActionsControl.tsx";
import { V1ThreadPrChip } from "./V1ThreadPrChip.tsx";
import { V1PullRequestsSurface } from "./V1PullRequestsSurface.tsx";
import { V1PullRequestDetailSurface } from "./V1PullRequestDetailSurface.tsx";
import { ThreadDetailsPrRows } from "../../components/chat/ThreadDetailsPrRows.tsx";
import { ThreadId, EnvironmentId } from "@goat/contracts";
import { useRightPanelStore } from "../../../rightPanelStore.ts";
import {
  openThreadPullRequestsList,
  rightPanelThreadRef,
  V1ThreadRightPanel,
} from "../rightPanel/V1ThreadRightPanel.tsx";

const PR_OPEN: PullRequestSummary = {
  host: "github.com",
  repository: "goat-si/goat",
  number: 7712,
  url: "https://github.com/goat-si/goat/pull/7712",
  state: "open",
  title: "S12 forge UI slice",
  headBranch: "goat2_neon_s12_forge_ui",
  baseBranch: "goat2",
  isDraft: false,
  updatedAt: "2026-12-01T08:00:00Z",
  syncedAt: "2026-12-01T08:00:00Z",
  author: { login: "jun", name: "Jun", avatarUrl: null },
  additions: 340,
  deletions: 12,
  changedFiles: 8,
  checksState: "failing",
  reviewDecision: "approved",
  mergeability: "mergeable",
};

const PR_DETAIL: PullRequestDetail = {
  summary: PR_OPEN,
  body: "Lifts GitActionsControl, PR chip, and Pull Requests tab.",
  headSha: "deadbeef1234",
  reviewers: [{ login: "reviewer", name: "Reviewer", avatarUrl: null }],
  checks: [
    { name: "typecheck", status: "success", description: "TypeScript passed", url: "https://ci.example/tc" },
    { name: "unit-tests", status: "failure", description: "1 test failed", url: "https://ci.example/ut" },
  ],
  mergeCapabilities: { merge: true, squash: true, rebase: true },
};

function createTestForgePort(options: {
  enabled: boolean;
  gitStatus?: GitStatusResult;
  threadPr?: PullRequestSummary | null;
  detail?: PullRequestDetail;
  onGitAction?: (input: ForgeGitActionInput) => void;
}): ForgePort {
  const gitStatus: GitStatusResult = options.gitStatus ?? {
    isRepo: true,
    refName: "goat2_neon_s12_forge_ui",
    isDefaultRef: false,
    hasUpstream: true,
    hasPrimaryRemote: true,
    aheadCount: 1,
    behindCount: 0,
    aheadOfDefaultCount: 1,
    hasWorkingTreeChanges: true,
    workingTree: {
      rootPath: "/repo",
      files: [
        { path: "apps/web/src/App.tsx", insertions: 12, deletions: 2 },
        { path: "apps/web/src/forge.ts", insertions: 88, deletions: 0 },
      ],
      insertions: 100,
      deletions: 2,
    },
    pr: null,
  };
  return {
    isEnabled: () => options.enabled,
    getVersion: () => 1,
    subscribe: () => () => {},
    getGitStatus: async () => gitStatus,
    runGitAction: async (input) => {
      options.onGitAction?.(input);
      const createsPr = input.action === "create_pr" || input.action === "commit_push_pr";
      return {
        action: input.action,
        branch: input.featureBranch ? { status: "created", name: "feat/auto" } : { status: "skipped_not_requested" },
        commit:
          input.action === "commit" || input.action === "commit_push" || input.action === "commit_push_pr"
            ? { status: "created", commitSha: "abc1234", subject: input.commitMessage ?? "Auto commit" }
            : { status: "skipped_not_requested" },
        push:
          input.action === "commit"
            ? { status: "skipped_not_requested" }
            : { status: "pushed", branch: "goat2_neon_s12_forge_ui" },
        pr: createsPr
          ? { status: "created", number: PR_OPEN.number, url: PR_OPEN.url, summary: PR_OPEN }
          : { status: "skipped_not_requested" },
      };
    },
    getThreadPullRequest: async () => {
      const pr = options.threadPr === undefined ? PR_OPEN : options.threadPr;
      return {
        pullRequest: pr,
        ...(pr && options.detail ? { detail: options.detail } : {}),
      };
    },
    getPullRequest: async () => {
      const detail = options.detail ?? PR_DETAIL;
      return { summary: detail.summary, detail };
    },
    subscribePullRequest: () => () => {},
  };
}

let container: HTMLDivElement;
let root: Root;

beforeEach(() => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  if (typeof window.matchMedia !== "function") {
    Object.defineProperty(window, "matchMedia", {
      writable: true,
      value: () => ({
        matches: false,
        media: "",
        onchange: null,
        addListener: () => {},
        removeListener: () => {},
        addEventListener: () => {},
        removeEventListener: () => {},
        dispatchEvent: () => false,
      }),
    });
  }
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
  useRightPanelStore.getState().removeThread(rightPanelThreadRef("t-panel-gate"));
});

async function flush() {
  await act(async () => {
    await Promise.resolve();
    await Promise.resolve();
  });
}

describe("S12 Forge UI components (bound to @goat2/contracts-rs)", () => {
  it("hides GitActionsControl and ThreadPrChip when host forge capability is disabled", async () => {
    installForgePort(createTestForgePort({ enabled: false }));
    await act(async () => {
      root.render(
        <V1Boundary>
          <V1GitActionsControl threadId="t1" gitCwd="/repo" displayMode="toolbar" />
          <V1ThreadPrChip threadId="t1" cwd="/repo" onOpenPullRequest={() => {}} />
        </V1Boundary>,
      );
    });
    await flush();
    expect(container.querySelector("[data-git-actions-control]")).toBeNull();
    expect(container.querySelector("[data-thread-pr-chip]")).toBeNull();
  });

  it("renders GitActionsControl, executes commit_push_pr, and notifies onOpenPullRequest", async () => {
    const actions: ForgeGitActionInput[] = [];
    const openedPrs: PullRequestSummary[] = [];
    installForgePort(createTestForgePort({ enabled: true, onGitAction: (input) => actions.push(input) }));

    await act(async () => {
      root.render(
        <V1Boundary>
          <V1GitActionsControl
            threadId="t1"
            gitCwd="/repo"
            displayMode="toolbar"
            onOpenPullRequest={(pr) => openedPrs.push(pr)}
          />
        </V1Boundary>,
      );
    });
    await flush();

    const control = container.querySelector("[data-git-actions-control]");
    expect(control).not.toBeNull();
    expect(control?.textContent).toContain("Commit, push & PR");

    const primary = control?.querySelector("button");
    await act(async () => {
      primary?.click();
    });
    await flush();
    expect(actions).toHaveLength(1);
    expect(actions[0]?.action).toBe("commit_push_pr");
    expect(openedPrs.map((pr) => pr.number)).toEqual([7712]);
  });

  it("prompts for confirmation before pushing on the default branch", async () => {
    const actions: ForgeGitActionInput[] = [];
    installForgePort(
      createTestForgePort({
        enabled: true,
        gitStatus: {
          isRepo: true,
          refName: "main",
          isDefaultRef: true,
          hasUpstream: true,
          hasPrimaryRemote: true,
          aheadCount: 1,
          behindCount: 0,
          aheadOfDefaultCount: 0,
          hasWorkingTreeChanges: true,
          workingTree: {
            rootPath: "/repo",
            files: [{ path: "README.md", insertions: 2, deletions: 0 }],
            insertions: 2,
            deletions: 0,
          },
          pr: null,
        },
        onGitAction: (input) => actions.push(input),
      }),
    );

    await act(async () => {
      root.render(
        <V1Boundary>
          <V1GitActionsControl threadId="t1" gitCwd="/repo" displayMode="toolbar" />
        </V1Boundary>,
      );
    });
    await flush();

    const primary = container.querySelector("[data-git-actions-control] button");
    await act(async () => {
      primary?.click();
    });
    await flush();

    expect(actions).toHaveLength(0);
    expect(document.body.textContent).toContain("Commit & push to default ref?");
  });

  it("sends prDraft: true (NOT draft) when creating a draft PR from the Create PR modal", async () => {
    const actions: ForgeGitActionInput[] = [];
    installForgePort(createTestForgePort({ enabled: true, onGitAction: (input) => actions.push(input) }));

    await act(async () => {
      root.render(
        <V1Boundary>
          <V1GitActionsControl threadId="t1" gitCwd="/repo" displayMode="toolbar" />
        </V1Boundary>,
      );
    });
    await flush();

    const menuTrigger = container.querySelector<HTMLButtonElement>('[aria-label="Git action options"]');
    await act(async () => {
      menuTrigger?.click();
    });
    await flush();

    const createPrItem = [...document.body.querySelectorAll<HTMLElement>('[role="menuitem"]')].find(
      (item) => item.textContent?.trim() === "Create PR",
    );
    expect(createPrItem).not.toBeNull();
    await act(async () => {
      createPrItem?.click();
    });
    await flush();

    const draftCheckbox = document.body.querySelector<HTMLElement>('[aria-label="Create as draft"]');
    expect(draftCheckbox).not.toBeNull();
    await act(async () => {
      draftCheckbox?.click();
    });
    await flush();

    const submitBtn = [...document.body.querySelectorAll<HTMLButtonElement>("button")].find(
      (btn) => btn.textContent?.trim() === "Create draft PR",
    );
    expect(submitBtn).not.toBeNull();
    await act(async () => {
      submitBtn?.click();
    });
    await flush();

    expect(actions).toHaveLength(1);
    expect(actions[0]).toMatchObject({ action: "create_pr", prDraft: true });
    expect("draft" in (actions[0] ?? {})).toBe(false);
  });

  it("renders ThreadPrChip, loads checks popover, applies live pull_request_changed updates, and provides external host link without Slice 2 stub", async () => {
    const opened: PullRequestSummary[] = [];
    let liveCb: ((detail: PullRequestDetail) => void) | null = null;
    let currentDetail: PullRequestDetail = PR_DETAIL;
    const basePort = createTestForgePort({ enabled: true });
    installForgePort({
      ...basePort,
      getPullRequest: async () => ({ summary: currentDetail.summary, detail: currentDetail }),
      subscribePullRequest: (_input, cb) => {
        liveCb = cb;
        return () => { liveCb = null; };
      },
    });

    await act(async () => {
      root.render(
        <V1Boundary>
          <V1ThreadPrChip threadId="t1" cwd="/repo" onOpenPullRequest={(pr) => opened.push(pr)} />
        </V1Boundary>,
      );
    });
    await flush();

    const chip = container.querySelector("[data-thread-pr-chip]");
    expect(chip?.textContent).toContain("#7712");
    expect(chip?.textContent).toContain("Checks failing");

    // Live pull_request_changed frame updates chip immediately.
    const passingDetail: PullRequestDetail = {
      ...PR_DETAIL,
      summary: { ...PR_OPEN, checksState: "passing" },
      checks: [{ name: "typecheck", status: "success", description: "Passed", url: "https://ci.example/tc" }],
    };
    currentDetail = passingDetail;
    await act(async () => {
      liveCb?.(passingDetail);
    });
    await flush();
    expect(container.querySelector("[data-thread-pr-chip]")?.textContent).toContain("Checks passing");

    const openBtn = container.querySelector<HTMLButtonElement>("[data-thread-pr-chip-open]");
    await act(async () => {
      openBtn?.click();
    });
    expect(opened.map((pr) => pr.number)).toEqual([7712]);

    const checksTrigger = container.querySelector<HTMLButtonElement>("[data-thread-pr-checks-trigger]");
    await act(async () => {
      checksTrigger?.click();
    });
    await flush();
    expect(document.body.textContent).toContain("typecheck");
    expect(document.body.querySelector("[data-pr-merge-planned]")).toBeNull();
    expect(document.body.textContent).not.toContain("Slice 2");
    const externalLink = document.body.querySelector<HTMLAnchorElement>("[data-pr-open-external]");
    expect(externalLink).not.toBeNull();
    expect(externalLink?.href).toBe(PR_OPEN.url);
    expect(externalLink?.textContent).toContain("Open on github.com");
  });

  it("renders Pull Requests right-panel tab and Detail tabs (Summary / Timeline / Code)", async () => {
    const selected: PullRequestSummary[] = [];
    const openDiff = vi.fn();
    installForgePort(createTestForgePort({ enabled: true }));

    await act(async () => {
      root.render(
        <V1Boundary>
          <V1PullRequestsSurface
            threadId="t1"
            cwd="/repo"
            visible
            onSelectPullRequest={(pr) => selected.push(pr)}
          />
        </V1Boundary>,
      );
    });
    await flush();

    expect(container.textContent).toContain("Linked to this thread");
    expect(container.textContent).toContain("#7712");
    const scopeNote = container.querySelector("[data-pr-list-scope-note]");
    expect(scopeNote?.textContent).toBe("Showing pull requests linked to this thread.");
    expect(container.textContent).not.toContain("Slice 2");

    const rowButton = container.querySelector<HTMLButtonElement>('[data-pr-list-row="7712"] button');
    await act(async () => {
      rowButton?.click();
    });
    expect(selected.map((pr) => pr.number)).toEqual([7712]);

    let activeTab: "summary" | "guide" | "timeline" | "code" = "summary";
    const renderDetail = () => (
      <V1Boundary>
        <V1PullRequestDetailSurface
          threadId="t1"
          cwd="/repo"
          reference={{ host: "github.com", repository: "goat-si/goat", number: 7712 }}
          detailTab={activeTab}
          visible
          onChangeDetailTab={(next) => {
            if (next === "summary" || next === "guide" || next === "timeline" || next === "code") {
              activeTab = next;
            }
          }}
          onBackToList={() => {}}
          onOpenDiffTab={openDiff}
        />
      </V1Boundary>
    );

    await act(async () => {
      root.render(renderDetail());
    });
    await flush();

    expect(container.textContent).toContain("Lifts GitActionsControl, PR chip, and Pull Requests tab.");
    expect(container.textContent).toContain("unit-tests");
    expect(container.textContent).toContain("@reviewer");
    expect(container.querySelector("[data-pr-detail-merge-planned]")).toBeNull();
    expect(container.textContent).not.toContain("Slice 2");
    expect(container.querySelector("[data-pr-detail-open-external]")?.textContent).toContain("Open on github.com");
    const tabLabels = [...container.querySelectorAll('[role="tab"]')].map((tab) => tab.textContent?.trim());
    expect(tabLabels).toEqual(["Summary", "Timeline", "Code"]);

    // Legacy "guide" tab selection falls back cleanly to Summary instead of rendering a dead-end view.
    activeTab = "guide";
    await act(async () => {
      root.render(renderDetail());
    });
    await flush();
    expect(container.textContent).toContain("Lifts GitActionsControl, PR chip, and Pull Requests tab.");

    activeTab = "code";
    await act(async () => {
      root.render(renderDetail());
    });
    await flush();
    expect(container.textContent).toContain("8 changed file(s)");
    const openChangesBtn = [...container.querySelectorAll("button")].find((btn) =>
      btn.textContent?.includes("Open in Changes tab"),
    );
    await act(async () => {
      openChangesBtn?.click();
    });
    expect(openDiff).toHaveBeenCalledTimes(1);
  });

  it("opens Commit modal from dropdown, edits file selection, and submits commit", async () => {
    const actions: ForgeGitActionInput[] = [];
    installForgePort(createTestForgePort({ enabled: true, onGitAction: (input) => actions.push(input) }));

    await act(async () => {
      root.render(
        <V1Boundary>
          <V1GitActionsControl threadId="t1" gitCwd="/repo" displayMode="toolbar" />
        </V1Boundary>,
      );
    });
    await flush();

    const menuTrigger = container.querySelector<HTMLButtonElement>('[aria-label="Git action options"]');
    await act(async () => {
      menuTrigger?.click();
    });
    await flush();

    const commitItem = [...document.body.querySelectorAll<HTMLElement>('[role="menuitem"]')].find(
      (item) => item.textContent?.trim() === "Commit",
    );
    await act(async () => {
      commitItem?.click();
    });
    await flush();

    const editBtn = [...document.body.querySelectorAll<HTMLButtonElement>("button")].find(
      (btn) => btn.textContent?.trim() === "Edit",
    );
    await act(async () => {
      editBtn?.click();
    });
    await flush();

    const fileCheckbox = document.body.querySelector<HTMLElement>('[aria-label="Include apps/web/src/forge.ts"]');
    await act(async () => {
      fileCheckbox?.click();
    });
    await flush();

    const submitBtn = [...document.body.querySelectorAll<HTMLButtonElement>("button")].find(
      (btn) => btn.textContent?.trim() === "Commit",
    );
    await act(async () => {
      submitBtn?.click();
    });
    await flush();

    expect(actions).toHaveLength(1);
    expect(actions[0]?.action).toBe("commit");
    expect(actions[0]?.filePaths).toEqual(["apps/web/src/App.tsx"]);
  });

  it("switches V1ThreadRightPanel Pull Requests tab dynamically from Planned shell to live surface on forge capability", async () => {
    const threadId = "t-panel-gate";
    openThreadPullRequestsList(threadId);

    installForgePort(createTestForgePort({ enabled: false }));
    await act(async () => {
      root.render(
        <V1Boundary>
          <V1ThreadRightPanel threadId={threadId} cwd="/repo" container={container} />
        </V1Boundary>,
      );
    });
    await flush();
    expect(container.querySelector('[data-planned-surface="pull-requests"]')).not.toBeNull();
    expect(container.querySelector('[data-right-panel="pull-requests"]')).toBeNull();

    await act(async () => {
      installForgePort(createTestForgePort({ enabled: true }));
    });
    await flush();
    expect(container.querySelector('[data-planned-surface="pull-requests"]')).toBeNull();
    expect(container.querySelector('[data-right-panel="pull-requests"]')).not.toBeNull();
    expect(container.textContent).toContain("#7712");
  });

  it("clears stale PR detail, checks, and popover when switching thread A -> thread B (P1 #2)", async () => {
    const PR_B: PullRequestSummary = {
      ...PR_OPEN,
      number: 7799,
      url: "https://github.com/goat-si/goat/pull/7799",
      title: "Thread B PR",
      headBranch: "feat/thread-b",
      checksState: "passing",
    };
    let resolveDetailB: ((res: { summary: PullRequestSummary; detail?: PullRequestDetail }) => void) | null = null;
    const basePort = createTestForgePort({ enabled: true });
    installForgePort({
      ...basePort,
      getThreadPullRequest: async ({ threadId }) =>
        threadId === "thread-a" ? { pullRequest: PR_OPEN } : { pullRequest: PR_B },
      getPullRequest: async ({ pullRequest }) => {
        if (pullRequest.number === 7712) return { summary: PR_OPEN, detail: PR_DETAIL };
        return new Promise((resolve) => {
          resolveDetailB = resolve;
        });
      },
    });

    await act(async () => {
      root.render(
        <V1Boundary>
          <V1ThreadPrChip threadId="thread-a" cwd="/repo-a" onOpenPullRequest={() => {}} />
        </V1Boundary>,
      );
    });
    await flush();

    const triggerA = container.querySelector<HTMLButtonElement>("[data-thread-pr-checks-trigger]");
    await act(async () => {
      triggerA?.click();
    });
    await flush();
    expect(document.body.textContent).toContain("unit-tests");

    await act(async () => {
      root.render(
        <V1Boundary>
          <V1ThreadPrChip threadId="thread-b" cwd="/repo-b" onOpenPullRequest={() => {}} />
        </V1Boundary>,
      );
    });
    await flush();

    expect(document.body.querySelector("[data-thread-pr-popover]")).toBeNull();
    const chipB = container.querySelector("[data-thread-pr-chip]");
    expect(chipB?.textContent).toContain("#7799");
    expect(chipB?.textContent).toContain("Checks passing");
    expect(chipB?.textContent).not.toContain("#7712");

    const triggerB = container.querySelector<HTMLButtonElement>("[data-thread-pr-checks-trigger]");
    await act(async () => {
      triggerB?.click();
    });
    await flush();
    expect(document.body.textContent).toContain("Loading checks…");
    expect(document.body.textContent).not.toContain("unit-tests");

    await act(async () => {
      resolveDetailB?.({ summary: PR_B, detail: { summary: PR_B, checks: [] } });
    });
    await flush();
  });

  it("clears stale detail when V1PullRequestDetailSurface switches reference (P1 #2)", async () => {
    let resolveSecond: ((res: { summary: PullRequestSummary; detail?: PullRequestDetail }) => void) | null = null;
    const basePort = createTestForgePort({ enabled: true });
    installForgePort({
      ...basePort,
      getPullRequest: async ({ pullRequest }) => {
        if (pullRequest.number === 7712) return { summary: PR_OPEN, detail: PR_DETAIL };
        return new Promise((resolve) => {
          resolveSecond = resolve;
        });
      },
    });

    await act(async () => {
      root.render(
        <V1Boundary>
          <V1PullRequestDetailSurface
            threadId="t1"
            cwd="/repo"
            reference={{ host: "github.com", repository: "goat-si/goat", number: 7712 }}
            detailTab="summary"
            visible
            onChangeDetailTab={() => {}}
            onBackToList={() => {}}
          />
        </V1Boundary>,
      );
    });
    await flush();
    expect(container.textContent).toContain("S12 forge UI slice");

    await act(async () => {
      root.render(
        <V1Boundary>
          <V1PullRequestDetailSurface
            threadId="t1"
            cwd="/repo"
            reference={{ host: "github.com", repository: "goat-si/goat", number: 7799 }}
            detailTab="summary"
            visible
            onChangeDetailTab={() => {}}
            onBackToList={() => {}}
          />
        </V1Boundary>,
      );
    });
    await flush();

    expect(container.textContent).toContain("Loading pull request…");
    expect(container.textContent).not.toContain("S12 forge UI slice");
    expect(container.textContent).not.toContain("Lifts GitActionsControl");

    await act(async () => {
      resolveSecond?.({
        summary: { ...PR_OPEN, number: 7799, title: "PR 7799 title" },
        detail: { summary: { ...PR_OPEN, number: 7799, title: "PR 7799 title" }, body: "PR 7799 body" },
      });
    });
    await flush();
    expect(container.textContent).toContain("PR 7799 title");
  });

  it("forces refresh: true only once per explicit refresh across list and detail views (P1 #3)", async () => {
    const threadRefreshFlags: Array<boolean | undefined> = [];
    const detailRefreshFlags: Array<boolean | undefined> = [];
    const basePort = createTestForgePort({ enabled: true });

    installForgePort({
      ...basePort,
      getThreadPullRequest: async (input) => {
        threadRefreshFlags.push(input.refresh);
        return basePort.getThreadPullRequest(input);
      },
      getPullRequest: async (input) => {
        detailRefreshFlags.push(input.refresh);
        return basePort.getPullRequest(input);
      },
    });

    // 1. V1PullRequestsSurface: initial (undefined) -> explicit refresh (true) -> thread re-read (undefined)
    await act(async () => {
      root.render(
        <V1Boundary>
          <V1PullRequestsSurface threadId="t1" cwd="/repo" visible onSelectPullRequest={() => {}} />
        </V1Boundary>,
      );
    });
    await flush();

    const listRefreshBtn = container.querySelector<HTMLButtonElement>('[aria-label="Refresh pull requests"]');
    await act(async () => {
      listRefreshBtn?.click();
    });
    await flush();

    await act(async () => {
      root.render(
        <V1Boundary>
          <V1PullRequestsSurface threadId="t2" cwd="/repo" visible onSelectPullRequest={() => {}} />
        </V1Boundary>,
      );
    });
    await flush();
    expect(threadRefreshFlags).toEqual([undefined, true, undefined]);

    // 2. V1PullRequestDetailSurface: initial (undefined) -> explicit refresh (true) -> reference switch (undefined)
    await act(async () => {
      root.render(
        <V1Boundary>
          <V1PullRequestDetailSurface
            threadId="t1"
            cwd="/repo"
            reference={{ host: "github.com", repository: "goat-si/goat", number: 7712 }}
            detailTab="summary"
            visible
            onChangeDetailTab={() => {}}
            onBackToList={() => {}}
          />
        </V1Boundary>,
      );
    });
    await flush();

    const detailRefreshBtn = container.querySelector<HTMLButtonElement>('[aria-label="Refresh pull request"]');
    await act(async () => {
      detailRefreshBtn?.click();
    });
    await flush();

    await act(async () => {
      root.render(
        <V1Boundary>
          <V1PullRequestDetailSurface
            threadId="t1"
            cwd="/repo"
            reference={{ host: "github.com", repository: "goat-si/goat", number: 7799 }}
            detailTab="summary"
            visible
            onChangeDetailTab={() => {}}
            onBackToList={() => {}}
          />
        </V1Boundary>,
      );
    });
    await flush();
    expect(detailRefreshFlags).toEqual([undefined, true, undefined]);
  });

  it("keeps useForgeCapability and useForgePort subscribed stably across re-renders without subscribe_host_status thrashing", async () => {
    installForgePort(null);
    const sent: ClientFrame[] = [];
    let frameCb: ((frame: HostFrame) => void) | null = null;
    let stateCb: ((state: ConnectionState) => void) | null = null;
    const transport: Transport = {
      send(frame) { sent.push(frame); },
      onFrame(cb) { frameCb = cb; return () => { frameCb = null; }; },
      onState(cb) { stateCb = cb; return () => { stateCb = null; }; },
      close() {},
    };
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null });
    stateCb?.("open");

    function Probe({ tick }: { readonly tick: number }) {
      const cap = useForgeCapability(client);
      const { enabled, version } = useForgePort(client);
      return <div data-probe={`${tick}:${cap ? 1 : 0}:${enabled ? 1 : 0}:${version}`} />;
    }

    await act(async () => {
      root.render(<Probe tick={1} />);
    });
    await flush();

    const subFrames = sent.filter((f) => f.type === "subscribe_host_status");
    expect(subFrames).toHaveLength(1);
    const subId = (subFrames[0] as Extract<ClientFrame, { type: "subscribe_host_status" }>).subId;

    await act(async () => {
      frameCb?.({ type: "host_status", subId, forge: true } as HostFrame);
    });
    await flush();
    expect(container.querySelector("[data-probe]")?.getAttribute("data-probe")).toMatch(/^1:1:1:/);

    // Force multiple re-renders while mounted; subscription must never tear down or resend subscribe_host_status.
    await act(async () => {
      root.render(<Probe tick={2} />);
    });
    await act(async () => {
      root.render(<Probe tick={3} />);
    });
    await flush();

    expect(container.querySelector("[data-probe]")?.getAttribute("data-probe")).toMatch(/^3:1:1:/);
    expect(sent.filter((f) => f.type === "subscribe_host_status")).toHaveLength(1);
    expect(sent.filter((f) => f.type === "unsubscribe")).toHaveLength(0);
  });

  it("masks stale scope synchronously on cwd switch in V1ThreadPrChip and V1GitActionsControl", async () => {
    const subCalls: Array<{ readonly cwd: string; readonly number: number }> = [];
    const basePort = createTestForgePort({ enabled: true });
    let pendingChipResolve: ((res: { readonly pullRequest: PullRequestSummary | null }) => void) | null = null;
    let pendingGitResolve: ((res: GitStatusResult) => void) | null = null;

    installForgePort({
      ...basePort,
      getThreadPullRequest: async (input) => {
        if (input.threadId === "t1") return { pullRequest: PR_OPEN };
        return new Promise((resolve) => {
          pendingChipResolve = resolve;
        });
      },
      subscribePullRequest: (input) => {
        subCalls.push({ cwd: input.cwd, number: input.pullRequest.number });
        return () => {};
      },
      getGitStatus: async (input) => {
        if (input.cwd === "/repo-a") return basePort.getGitStatus(input);
        return new Promise((resolve) => {
          pendingGitResolve = resolve;
        });
      },
    });

    await act(async () => {
      root.render(
        <V1Boundary>
          <V1ThreadPrChip threadId="t1" cwd="/repo-a" onOpenPullRequest={() => {}} />
          <V1GitActionsControl threadId="t1" gitCwd="/repo-a" />
        </V1Boundary>,
      );
    });
    await flush();
    expect(subCalls).toEqual([{ cwd: "/repo-a", number: 7712 }]);
    expect(container.querySelector("[data-git-actions-control]")?.textContent).toContain("Commit");

    // Switch to t2 / /repo-b in place while new requests are still pending:
    // Chip must NEVER subscribe with old #7712 + /repo-b, and GitActionsControl must clear old status immediately.
    await act(async () => {
      root.render(
        <V1Boundary>
          <V1ThreadPrChip threadId="t2" cwd="/repo-b" onOpenPullRequest={() => {}} />
          <V1GitActionsControl threadId="t2" gitCwd="/repo-b" />
        </V1Boundary>,
      );
    });
    await flush();

    expect(subCalls).toEqual([{ cwd: "/repo-a", number: 7712 }]);
    expect(container.querySelector("[data-thread-pr-chip]")).toBeNull();
    expect(container.querySelector("[data-git-actions-control] button")?.getAttribute("aria-disabled")).toBe("true");

    await act(async () => {
      pendingChipResolve?.({ pullRequest: null });
      pendingGitResolve?.({
        isRepo: true,
        refName: "feat-b",
        isDefaultRef: false,
        hasUpstream: true,
        hasPrimaryRemote: true,
        aheadCount: 0,
        behindCount: 0,
        aheadOfDefaultCount: 0,
        hasWorkingTreeChanges: false,
        workingTree: { rootPath: "/repo-b", files: [], insertions: 0, deletions: 0 },
        pr: null,
      });
    });
    await flush();
  });

  it("renders PR description as sanitized Markdown and shows empty state when body is empty", async () => {
    const markdownBody = [
      "# Summary Heading",
      "",
      "This fixes **critical** rendering with `inlineCode()` and a [reference link](https://example.com/docs).",
      "",
      "- First checklist item",
      "- Second checklist item",
      "",
      "```ts",
      "export const ok = true;",
      "```",
      "",
      "<script>window.__xss = true;</script>",
      "[bad](javascript:alert(1))",
    ].join("\n");

    installForgePort(
      createTestForgePort({
        enabled: true,
        detail: {
          ...PR_DETAIL,
          body: markdownBody,
        },
      }),
    );

    const renderPr = (prNumber: number) => (
      <V1Boundary>
        <V1PullRequestDetailSurface
          threadId="t1"
          cwd="/repo"
          reference={{ host: "github.com", repository: "goat-si/goat", number: prNumber }}
          detailTab="summary"
          visible
          onChangeDetailTab={() => {}}
          onBackToList={() => {}}
        />
      </V1Boundary>
    );

    await act(async () => {
      root.render(renderPr(7712));
    });
    await flush();

    const bodyEl = container.querySelector("[data-pr-detail-body]");
    expect(bodyEl).not.toBeNull();
    expect(bodyEl?.querySelector("h1")?.textContent).toContain("Summary Heading");
    expect(bodyEl?.querySelector("strong")?.textContent).toBe("critical");
    const listItems = [...(bodyEl?.querySelectorAll("li") ?? [])].map((li) => li.textContent?.trim());
    expect(listItems).toEqual(["First checklist item", "Second checklist item"]);
    expect(bodyEl?.querySelector("code")?.textContent).toContain("inlineCode()");
    expect(bodyEl?.textContent).toContain("export const ok = true;");
    const safeLink = bodyEl?.querySelector<HTMLAnchorElement>('a[href="https://example.com/docs"]');
    expect(safeLink?.textContent).toContain("reference link");
    // Dangerous HTML/links must be sanitized
    expect(bodyEl?.querySelector("script")).toBeNull();
    expect(bodyEl?.querySelector('a[href^="javascript:"]')).toBeNull();

    // Empty/whitespace body still renders "No description provided."
    await act(async () => {
      installForgePort(
        createTestForgePort({
          enabled: true,
          detail: {
            ...PR_DETAIL,
            summary: { ...PR_OPEN, number: 7713 },
            body: "   \n  ",
          },
        }),
      );
      root.render(renderPr(7713));
    });
    await flush();

    expect(container.querySelector("[data-pr-detail-body]")).toBeNull();
    expect(container.textContent).toContain("No description provided.");
  });

  it("renders multi-PR #123 · +2 chip with current-branch-first ordering, single worst-state dot, popover switcher, and multi-PR list/details rows", async () => {
    const pr1: PullRequestSummary = { ...PR_OPEN, number: 121, title: "Base PR", headBranch: "feat/base", checksState: "passing", reviewDecision: "approved" };
    const pr2: PullRequestSummary = { ...PR_OPEN, number: 123, title: "Current branch PR", headBranch: "feat/current", checksState: "passing", reviewDecision: "approved" };
    const pr3: PullRequestSummary = { ...PR_OPEN, number: 125, title: "Failing sibling PR", headBranch: "feat/sibling", checksState: "failing", reviewDecision: "review-required" };
    const opened: PullRequestSummary[] = [];
    const basePort = createTestForgePort({ enabled: true });

    installForgePort({
      ...basePort,
      getThreadPullRequest: async () => ({ pullRequest: pr1, pullRequests: [pr1, pr2, pr3] }),
      getPullRequest: async ({ pullRequest }) => {
        const match = [pr1, pr2, pr3].find((item) => item.number === pullRequest.number) ?? pr2;
        return {
          summary: match,
          detail: {
            summary: match,
            checks: [{ name: `check-${match.number}`, status: match.checksState === "failing" ? "failure" : "success", description: null, url: null }],
          },
        };
      },
    });

    await act(async () => {
      root.render(
        <V1Boundary>
          <V1ThreadPrChip threadId="t-multi" cwd="/repo" currentBranch="feat/current" onOpenPullRequest={(pr) => opened.push(pr)} />
          <V1PullRequestsSurface threadId="t-multi" cwd="/repo" visible onSelectPullRequest={(pr) => opened.push(pr)} />
          <ThreadDetailsPrRows threadRef={{ environmentId: EnvironmentId.make("goat2"), threadId: ThreadId.make("t-multi") }} currentBranch="feat/current" />
        </V1Boundary>,
      );
    });
    await flush();

    // Chip renders current-branch PR #123 first with `· +2`, single worst-state dot (`destructive` from #125), and descriptive aria-label.
    const chip = container.querySelector("[data-thread-pr-chip]");
    expect(chip?.textContent).toContain("#123");
    expect(chip?.textContent).toContain("· +2");
    expect(container.querySelector("[data-thread-pr-worst-dot]")?.getAttribute("data-thread-pr-worst-dot")).toBe("destructive");
    const checksTrigger = container.querySelector<HTMLButtonElement>("[data-thread-pr-checks-trigger]");
    expect(checksTrigger?.getAttribute("aria-label")).toContain("#123");
    expect(checksTrigger?.getAttribute("aria-label")).toContain("3 total");
    expect(checksTrigger?.getAttribute("aria-label")).toContain("Checks failing");

    // Popover switcher lists all 3 linked PRs, switches active checks preview, and opens PR detail directly.
    await act(async () => {
      checksTrigger?.click();
    });
    await flush();
    expect(document.body.querySelector("[data-thread-pr-switcher]")).not.toBeNull();
    expect(document.body.textContent).toContain("check-123");

    const switchTo125 = document.body.querySelector<HTMLButtonElement>('[data-thread-pr-switcher-item="125"]');
    await act(async () => {
      switchTo125?.click();
    });
    await flush();
    expect(document.body.textContent).toContain("check-125");

    const open121 = document.body.querySelector<HTMLButtonElement>('[data-thread-pr-switcher-open="121"]');
    await act(async () => {
      open121?.click();
    });
    expect(opened.map((pr) => pr.number)).toEqual([121]);

    // V1PullRequestsSurface renders all 3 linked PRs.
    expect(container.querySelector('[data-pr-list-row="123"]')).not.toBeNull();
    expect(container.querySelector('[data-pr-list-row="121"]')).not.toBeNull();
    expect(container.querySelector('[data-pr-list-row="125"]')).not.toBeNull();

    // ThreadDetailsPrRows renders primary #123 + "Show 2 more" expanding to #121 and #125.
    expect(container.querySelector('[data-thread-details-pr-row="123"]')).not.toBeNull();
    const showMoreBtn = [...container.querySelectorAll<HTMLButtonElement>("[data-thread-details-pr-rows] button")].find(
      (btn) => btn.textContent?.includes("Show 2 more"),
    );
    expect(showMoreBtn).not.toBeNull();
    await act(async () => {
      showMoreBtn?.click();
    });
    expect(container.querySelector('[data-thread-details-pr-row="121"]')).not.toBeNull();
    expect(container.querySelector('[data-thread-details-pr-row="125"]')).not.toBeNull();
  });
});
