// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { ThreadId } from "@goat2/contracts";
import { scopeThreadRef } from "~/runtime-overrides/client-runtime/environment/index.ts";
import type { DiffList } from "../host/wire.ts";
import { useDiffPanelStore } from "../diffPanelStore.ts";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { loadWebLocale, setWebLocaleForTest } from "../i18n/index.ts";

const mockState = vi.hoisted(() => ({
  hostList: null as DiffList | null,
}));

vi.mock("../state/review", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../state/review")>();
  return {
    ...actual,
    useGoat2DiffList: () => mockState.hostList,
    useGoat2BranchRefs: () => ({ data: null, isPending: false, error: null }),
  };
});

vi.mock("../state/query", () => ({
  useEnvironmentQuery: () => ({
    data: null,
    isPending: false,
    error: null,
    dataUpdatedAt: 0,
    refresh: vi.fn(),
  }),
}));

vi.mock("@effect/atom-react", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@effect/atom-react")>();
  return {
    ...actual,
    useAtomValue: () => null,
  };
});

vi.mock("../components/diffs/DiffPanelTurn", () => ({
  DiffPanelAwaitingCheckpoint: () => createElement("div", { "data-awaiting-checkpoint": "" }),
  useDiffPanelTurn: () => ({ edit: null }),
}));

vi.mock("../components/diffs/useReviewFilePatches", () => ({
  useReviewFilePatches: () => ({
    scope: "preview",
    isPending: false,
    fileStates: new Map(),
    retry: vi.fn(),
    requestFile: vi.fn(),
    readyFilePaths: null,
    renderableFiles: [],
    settledFileCount: 0,
    loadNextFiles: vi.fn(),
  }),
}));

vi.mock("../hooks/useTheme", () => ({
  useRenderedAppearance: () => "light",
}));

vi.mock("../hooks/useSettings", () => ({
  useClientSettings: (selector: (s: Record<string, unknown>) => unknown) =>
    selector({
      diffFilesCollapsed: false,
      diffIgnoreWhitespace: true,
      diffLayout: "stacked",
      timestampFormat: "12-hour",
      wordWrap: false,
    }),
  updateClientSettings: vi.fn(),
}));

import DiffPanel from "../components/DiffPanel.tsx";
import { V1Boundary } from "../V1Boundary.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup: (() => void) | null = null;

afterEach(() => {
  cleanup?.();
  setWebLocaleForTest(null);
  cleanup = null;
  mockState.hostList = null;
  useDiffPanelStore.setState({ byThreadKey: {}, branchBaseRefByThreadKey: {} });
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

function mountDiffPanel(threadId: string) {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  const threadRef = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(threadId));
  act(() => {
    root.render(
      createElement(
        V1Boundary,
        null,
        createElement(DiffPanel, {
          mode: "embedded",
          composerDraftTarget: threadRef,
          workspaceMutationId: null,
          visible: true,
          threadRef,
          cwd: "/tmp/non-git-folder",
          activeRunId: null,
          defaultSelection: { kind: "branch", baseRef: null },
        }),
      ),
    );
  });
  cleanup = () => {
    act(() => root.unmount());
    host.remove();
  };
  return { host, threadRef };
}

describe("DiffPanel non-git and unavailable-branch fallbacks", () => {
  it("localizes the non-git fallback in Japanese", async () => {
    await loadWebLocale("ja");
    setWebLocaleForTest("ja");
    mockState.hostList = {
      scope: "branch", state: "not_repository", files: [],
      totals: { count: 0, additions: 0, deletions: 0 }, turns: [],
    };
    const { host } = mountDiffPanel("t-not-git-ja");
    expect(host.querySelector("[data-diff-panel-not-git]")?.textContent).toContain("Gitリポジトリではありません");
  });
  it("renders a clean non-git fallback when host reports not_repository", () => {
    mockState.hostList = {
      scope: "branch",
      state: "not_repository",
      files: [],
      totals: { count: 0, additions: 0, deletions: 0 },
      turns: [],
    };
    const { host } = mountDiffPanel("t-not-git");

    const fallback = host.querySelector<HTMLElement>("[data-diff-panel-not-git]");
    expect(fallback).not.toBeNull();
    expect(fallback?.textContent).toContain("Not a Git repository");
    expect(fallback?.textContent).toContain("Branch and turn diffs require a Git repository");
  });

  it("renders a clean non-git fallback when host returns unavailable with a not-a-git-repository error", () => {
    mockState.hostList = {
      scope: "branch",
      state: "unavailable",
      message: "fatal: not a git repository (or any of the parent directories)",
      files: [],
      totals: { count: 0, additions: 0, deletions: 0 },
      turns: [],
    };
    const { host } = mountDiffPanel("t-not-git-msg");

    expect(host.querySelector("[data-diff-panel-not-git]")).not.toBeNull();
    expect(host.textContent).not.toContain("fatal:");
  });

  it("renders a branch-unavailable fallback with scope switch action when branch diff has no base ref", () => {
    mockState.hostList = {
      scope: "branch",
      state: "unavailable",
      message: "No base branch found for this repository.",
      files: [],
      totals: { count: 0, additions: 0, deletions: 0 },
      turns: [],
    };
    const { host, threadRef } = mountDiffPanel("t-no-base");

    const fallback = host.querySelector<HTMLElement>("[data-diff-panel-branch-unavailable]");
    expect(fallback).not.toBeNull();
    expect(fallback?.textContent).toContain("Branch comparison unavailable");
    expect(fallback?.textContent).toContain("No base branch found for this repository.");

    const uncommittedBtn = [...(fallback?.querySelectorAll("button") ?? [])].find((btn) =>
      btn.textContent?.includes("View uncommitted changes"),
    );
    expect(uncommittedBtn).toBeDefined();
    act(() => {
      uncommittedBtn?.click();
    });
    const selected = useDiffPanelStore.getState().byThreadKey[`${threadRef.environmentId}:${threadRef.threadId}`];
    expect(selected?.kind).toBe("uncommitted");
  });
});
