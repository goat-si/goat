// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import type { FleetSnapshot, HostSample, PullRequestDetail, PullRequestSummary } from "@goat2/contracts-rs";
import { AgentAvatar } from "../../../agents/AgentAvatar.tsx";
import { AgentDetail } from "../../../agents/AgentDetail.tsx";
import { AgentListRow } from "../../../agents/AgentListRow.tsx";
import { AgentsSurface } from "../../../agents/AgentsSurface.tsx";
import type { AgentEntry, AgentProjection } from "../../../agents/model.ts";
import { PLANNED } from "../../../planned/registry.ts";
import { MemoryFileView } from "../../../settings/memory/MemoryFileView.tsx";
import { MemoryForgetDialog } from "../../../settings/memory/MemoryForgetDialog.tsx";
import { V1Boundary } from "../V1Boundary.tsx";
import { createGoat2FleetAdapter } from "./fleet/fleetAdapter.ts";
import { FleetAnalysis } from "./fleet/FleetAnalysis.tsx";
import { installForgePort, type ForgePort } from "./forge/forgePort.ts";
import { V1PullRequestDetailSurface } from "./forge/V1PullRequestDetailSurface.tsx";
import { V1PullRequestsSurface } from "./forge/V1PullRequestsSurface.tsx";
import { V1ThreadPrChip } from "./forge/V1ThreadPrChip.tsx";

const SRC_ROOT = join(dirname(fileURLToPath(import.meta.url)), "../../..");

const PR_OPEN: PullRequestSummary = {
  host: "github.com",
  repository: "goat-si/goat",
  number: 9042,
  url: "https://github.com/goat-si/goat/pull/9042",
  state: "open",
  title: "Improve pull request polish",
  headBranch: "feat/polish",
  baseBranch: "main",
  isDraft: false,
  updatedAt: "2026-12-01T08:00:00Z",
  syncedAt: "2026-12-01T08:00:00Z",
  author: { login: "dev", name: "Dev", avatarUrl: null },
  additions: 48,
  deletions: 12,
  changedFiles: 4,
  checksState: "passing",
  reviewDecision: "approved",
  mergeability: "mergeable",
};

const PR_DETAIL: PullRequestDetail = {
  summary: PR_OPEN,
  body: "Cleans up pull request surfaces.",
  headSha: "1234567890ab",
  reviewers: [{ login: "reviewer", name: "Reviewer", avatarUrl: null }],
  checks: [{ name: "ci", status: "success", description: "All checks passed", url: "https://ci.example/1" }],
  mergeCapabilities: { merge: true, squash: true, rebase: true },
};

function makeForgePort(): ForgePort {
  return {
    isEnabled: () => true,
    getVersion: () => 1,
    subscribe: () => () => {},
    getGitStatus: async () => ({
      isRepo: true,
      refName: "feat/polish",
      isDefaultRef: false,
      hasUpstream: true,
      hasPrimaryRemote: true,
      aheadCount: 0,
      behindCount: 0,
      aheadOfDefaultCount: 0,
      hasWorkingTreeChanges: false,
      workingTree: { rootPath: "/repo", files: [], insertions: 0, deletions: 0 },
      pr: null,
    }),
    initGit: async () => { throw new Error("not used"); },
    runGitAction: async (input) => ({
      action: input.action,
      branch: { status: "skipped_not_requested" },
      commit: { status: "skipped_not_requested" },
      push: { status: "skipped_not_requested" },
      pr: { status: "skipped_not_requested" },
    }),
    getThreadPullRequest: async () => ({ pullRequest: PR_OPEN, detail: PR_DETAIL }),
    getPullRequest: async () => ({ summary: PR_OPEN, detail: PR_DETAIL }),
    subscribePullRequest: () => () => {},
  };
}

function makeAgent(patch: Partial<AgentEntry> = {}): AgentEntry {
  return {
    key: "agent-1",
    origin: "app_owned",
    parentThreadId: "parent-1",
    childThreadId: "child-1",
    itemId: null,
    runId: "run-1",
    driver: "codex",
    subagentId: null,
    title: "Worker",
    task: "Run checks",
    providerInstanceId: "codex",
    model: "gpt-5",
    effort: null,
    lifecycle: "running",
    needsYou: false,
    createdAt: 1,
    updatedAt: 2,
    summary: null,
    canOpen: true,
    canStop: true,
    canOpenDetail: true,
    ...patch,
  };
}

function makeProjection(entries: AgentEntry[], patch: Partial<AgentProjection> = {}): AgentProjection {
  return {
    entries,
    counts: {
      total: entries.length,
      running: entries.filter((entry) => entry.lifecycle === "running").length,
      needsYou: entries.filter((entry) => entry.needsYou).length,
      failed: entries.filter((entry) => entry.lifecycle === "failed").length,
      done: entries.filter((entry) => entry.lifecycle === "done").length,
    },
    loading: false,
    stale: false,
    complete: true,
    nativeAgentsTruncated: false,
    nativeAgentsDropped: 0,
    sourceRevision: 1,
    ...patch,
  };
}

const METACOPY_PATTERN = /Slice 2|\(P3-|\(R-L\)|\(R-D\)|\(R-A\)/;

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
});

async function flush() {
  await act(async () => {
    await Promise.resolve();
    await Promise.resolve();
  });
}

describe("dev-design compliance", () => {
  it("contains zero internal slice or lane metacopy in PLANNED and rendered PR surfaces", async () => {
    for (const entry of Object.values(PLANNED)) {
      expect(entry.what).not.toMatch(METACOPY_PATTERN);
    }

    installForgePort(makeForgePort());

    await act(async () => {
      root.render(
        <V1Boundary>
          <V1ThreadPrChip threadId="t1" cwd="/repo" onOpenPullRequest={() => {}} />
          <V1PullRequestsSurface threadId="t1" cwd="/repo" visible onSelectPullRequest={() => {}} />
          <V1PullRequestDetailSurface
            threadId="t1"
            cwd="/repo"
            reference={{ host: PR_OPEN.host, repository: PR_OPEN.repository, number: PR_OPEN.number }}
            detailTab="summary"
            visible
            onChangeDetailTab={() => {}}
            onBackToList={() => {}}
          />
        </V1Boundary>,
      );
    });
    await flush();

    const checksTrigger = container.querySelector<HTMLButtonElement>("[data-thread-pr-checks-trigger]");
    await act(async () => {
      checksTrigger?.click();
    });
    await flush();

    expect(document.body.textContent ?? "").not.toMatch(METACOPY_PATTERN);
    expect(document.body.querySelector("[data-pr-merge-planned]")).toBeNull();
    expect(document.body.querySelector("[data-pr-detail-merge-planned]")).toBeNull();
    const detailTabs = [...container.querySelectorAll('[data-right-panel="pull-request"] [role="tab"]')].map(
      (tab) => tab.textContent?.trim(),
    );
    expect(detailTabs).toEqual(["Summary", "Timeline", "Code"]);
  });

  it("uses semantic color tokens in AgentListRow, AgentAvatar, and AgentDetail without primitive Tailwind hues", () => {
    const lifecycles: ReadonlyArray<AgentEntry["lifecycle"]> = [
      "running",
      "queued",
      "done",
      "failed",
      "interrupted",
      "unknown",
    ];

    for (const lifecycle of lifecycles) {
      const rowHtml = renderToStaticMarkup(<AgentListRow agent={makeAgent({ lifecycle })} />);
      expect(rowHtml).not.toContain("text-sky-600");
      expect(rowHtml).not.toContain("text-emerald-600");
      expect(rowHtml).not.toContain("text-red-600");
      if (lifecycle === "failed") {
        expect(rowHtml).toContain("text-destructive");
      } else {
        expect(rowHtml).toContain("text-muted-foreground");
      }

      const avatarHtml = renderToStaticMarkup(<AgentAvatar agent={makeAgent({ lifecycle })} />);
      expect(avatarHtml).not.toContain("bg-sky-500");
      expect(avatarHtml).not.toContain("bg-red-600");
    }

    act(() => {
      root.render(
        <AgentDetail
          agent={makeAgent({ lifecycle: "failed" })}
          visible
          loadDetail={() => new Promise(() => {})}
          onBack={() => {}}
          onOpenThread={() => {}}
        />,
      );
    });
    const detailFailedHtml = container.innerHTML;
    expect(detailFailedHtml).toContain("text-destructive");
    expect(detailFailedHtml).not.toContain("text-red-600");
    expect(detailFailedHtml).toContain('role="status"');
    expect(detailFailedHtml).toContain('aria-label="Loading activity"');
    expect(detailFailedHtml).toContain("data-agent-detail-skeleton");
  });

  it("renders AgentsSurface with an SVG stop button and geometry-matched loading skeleton", () => {
    const runningHtml = renderToStaticMarkup(
      <AgentsSurface
        projection={makeProjection([makeAgent({ lifecycle: "running" })])}
        providers={[]}
        visible
        onOpenThread={() => {}}
        loadDetail={async () => ({ kind: "unavailable", reason: "Unavailable" })}
        stopAgents={async () => []}
      />,
    );
    expect(runningHtml).toContain('aria-label="Stop all"');
    expect(runningHtml).toContain("<svg");
    expect(runningHtml).not.toContain("■");
    expect(runningHtml).not.toContain('title="Stop all"');

    const loadingHtml = renderToStaticMarkup(
      <AgentsSurface
        projection={makeProjection([], { loading: true })}
        providers={[]}
        visible
        onOpenThread={() => {}}
        loadDetail={async () => ({ kind: "unavailable", reason: "Unavailable" })}
      />,
    );
    expect(loadingHtml).toContain('role="status"');
    expect(loadingHtml).toContain('aria-label="Loading agents"');
    expect(loadingHtml).toContain("data-agents-loading-skeleton");
  });

  it("renders FleetAnalysis with a solid border divider and app.css without analysis gridline gradients", () => {
    const since = "2026-12-01T00:00:00.000Z";
    const sample: HostSample = {
      cpuPercent: 22,
      memoryUsedBytes: 8,
      memoryTotalBytes: 16,
      loadPerCore: 0.4,
      disk: { level: "ok", since, availableBytes: 50, totalBytes: 100 },
      maxThreads: null,
      heavySlots: 0,
      pressure: { level: "ok", since, reasons: [], loadPerCore: 0.4, eventLoopDelayMs: null },
      admission: { running: 1, waiting: 0, waitingThreadIds: [], maxRuns: null },
    };
    const snapshot: FleetSnapshot = {
      machines: [
        {
          status: { machine: { nodeId: "node-1", name: "Studio" }, state: "online", version: "1" },
          sample,
        },
      ],
    };
    const adapt = createGoat2FleetAdapter(() => Date.parse(since));
    const view = adapt(snapshot, true);
    const html = renderToStaticMarkup(
      <FleetAnalysis view={view} live tabs={null} unavailable={null} />,
    );
    expect(html).not.toContain("linear-gradient");
    expect(html).toContain("data-fleet-analysis-divider");
    expect(html).toContain("var(--goat2-border)");

    const css = readFileSync(join(SRC_ROOT, "app.css"), "utf8");
    const analysisBgLines = css
      .split("\n")
      .filter((line) => line.includes("--goat2-analysis-bg:"));
    expect(analysisBgLines).toHaveLength(2);
    for (const line of analysisBgLines) {
      expect(line).not.toContain("linear-gradient");
      expect(line).not.toContain("radial-gradient");
    }
  });

  it("renders MemoryFileView and MemoryForgetDialog blockquotes as full-bordered surfaces without one-sided borderLeft bars", () => {
    const fileHtml = renderToStaticMarkup(
      <MemoryFileView
        file={{
          path: "USER.md",
          content: "> Remember to keep copy plain.",
          bytes: 30,
          updatedAt: "2026-12-01T00:00:00.000Z",
          synced: true,
          conflicts: [],
          revision: "rev-1",
          history: [],
        }}
        loading={false}
        loadingHistory={false}
        error={null}
        showHistory={false}
        onToggleHistory={() => {}}
        onEdit={() => {}}
        onForgetFile={() => {}}
        onForgetHistoryLine={() => {}}
      />,
    );
    expect(fileHtml).toContain("<blockquote");
    expect(fileHtml).not.toContain("border-left:");
    expect(fileHtml).toContain("var(--goat2-surface-subtle)");
    expect(fileHtml).toContain("1px solid var(--goat2-border)");

    const dialogHtml = renderToStaticMarkup(
      <MemoryForgetDialog
        target={{ kind: "sentence", path: "USER.md", sentence: "Prefers concise updates." }}
        busy={false}
        error={null}
        onCancel={() => {}}
        onConfirm={() => {}}
      />,
    );
    expect(dialogHtml).toContain("<blockquote");
    expect(dialogHtml).not.toContain("border-left:");
    expect(dialogHtml).toContain("var(--goat2-surface-subtle)");
    expect(dialogHtml).toContain("1px solid var(--goat2-border)");
  });
});
