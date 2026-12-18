// @vitest-environment jsdom
// The Diff panel toolbar keeps one silhouette and one control grammar: every slot (refresh, collapse, the stacked and
// split layouts, wrap, whitespace, test files, file tree) renders as a 28px ghost control in a fixed order, and a
// control with nothing to act on stays in its slot, disabled, instead of disappearing and shifting its neighbours.
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { ThreadId } from "@goat2/contracts";
import { scopeThreadRef } from "@goat2/client/scoped-refs";
import type { DiffList } from "../host/wire.ts";
import { useDiffPanelStore } from "../diffPanelStore.ts";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";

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
  useEnvironmentQuery: () => ({ data: null, isPending: false, error: null, dataUpdatedAt: 0, refresh: vi.fn() }),
}));

vi.mock("@effect/atom-react", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@effect/atom-react")>();
  return { ...actual, useAtomValue: () => null };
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

vi.mock("../hooks/useTheme", () => ({ useRenderedAppearance: () => "light" }));

vi.mock("../hooks/useSettings", () => ({
  useClientSettings: (selector: (s: Record<string, unknown>) => unknown) =>
    selector({
      diffFilesCollapsed: false,
      diffIgnoreWhitespace: true,
      diffLayout: "split",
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
  return host;
}

const SLOTS = ["refresh", "collapse", "stacked", "split", "wrap", "whitespace", "tests", "tree"];

function toolbar(host: HTMLElement) {
  const strip = host.querySelector<HTMLElement>("[data-diff-toolbar]");
  expect(strip).not.toBeNull();
  const slots = [...strip!.querySelectorAll<HTMLButtonElement>("[data-diff-toolbar-slot]")];
  return { strip: strip!, slots, slot: (name: string) => slots.find((el) => el.dataset.diffToolbarSlot === name)! };
}

describe("Diff panel toolbar silhouette", () => {
  // Outside a Git repository there is nothing to refresh either; a repository without a base branch can still refresh.
  const cases: ReadonlyArray<readonly [string, DiffList, ReadonlyArray<string>]> = [
    ["not a Git repository", { scope: "branch", state: "not_repository", files: [], totals: { count: 0, additions: 0, deletions: 0 }, turns: [] }, ["refresh", "collapse", "tests", "tree"]],
    ["branch comparison unavailable", { scope: "branch", state: "unavailable", message: "No base branch found for this repository.", files: [], totals: { count: 0, additions: 0, deletions: 0 }, turns: [] }, ["collapse", "tests", "tree"]],
  ];
  for (const [label, list, disabled] of cases) {
    it(`keeps every slot in order, disabling the ones with nothing to act on (${label})`, () => {
      mockState.hostList = list;
      const host = mountDiffPanel(`t-toolbar-${list.state}`);
      const { strip, slots, slot } = toolbar(host);

      expect(slots.map((el) => el.dataset.diffToolbarSlot)).toEqual(SLOTS);
      // No files to collapse, filter or list: those slots stay, disabled. View options always act.
      for (const name of SLOTS) {
        expect(slot(name).disabled, name).toBe(disabled.includes(name));
      }
      // Groups (actions | layout | view options) are split by two hairline separators.
      expect(strip.querySelectorAll('[data-slot="separator"]')).toHaveLength(2);
    });
  }

  it("draws the layout pair in the same ghost grammar as the other toolbar toggles", () => {
    mockState.hostList = { scope: "branch", state: "not_repository", files: [], totals: { count: 0, additions: 0, deletions: 0 }, turns: [] };
    const host = mountDiffPanel("t-toolbar-grammar");
    const { strip, slot } = toolbar(host);

    expect(strip.querySelector('[data-slot="toggle-group"]')?.getAttribute("data-variant")).not.toBe("segmented");
    for (const name of ["stacked", "split", "wrap", "whitespace", "tests", "tree"]) {
      expect(slot(name).getAttribute("data-variant"), name).toBe("ghost");
      // Same 28px square (sm:h-7) as the ghost icon buttons.
      expect(slot(name).className, name).toContain("sm:h-7");
    }
    for (const name of ["refresh", "collapse"]) {
      expect(slot(name).className, name).toContain("sm:size-7");
    }
    // The chosen layout reads as pressed, the same way wrap and whitespace do.
    expect(slot("split").getAttribute("aria-pressed")).toBe("true");
    expect(slot("stacked").getAttribute("aria-pressed")).toBe("false");
    expect(slot("whitespace").getAttribute("aria-pressed")).toBe("true");
  });
});
