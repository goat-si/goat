// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { DiffFileStat } from "../host/wire.ts";
import { useChangesFilterStore } from "./changesFilterStore.ts";
import {
  BRANCH_DEFAULT_SELECTION,
  ChangesFilterToolbar,
  LATEST_TURN_SELECTION,
  resolveDefaultDiffSelection,
} from "./V1ChangesSurface.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const FILES: readonly DiffFileStat[] = [
  { path: "src/a.ts", previousPath: null, changeType: "change", additions: 5, deletions: 2 },
  { path: "src/new.ts", previousPath: null, changeType: "new", additions: 12, deletions: 0 },
  { path: "docs/old.md", previousPath: null, changeType: "deleted", additions: 0, deletions: 4 },
  { path: "src/a.test.ts", previousPath: null, changeType: "change", additions: 8, deletions: 1 },
  { path: "pnpm-lock.yaml", previousPath: null, changeType: "change", additions: 40, deletions: 10 },
];

let cleanup: (() => void) | null = null;

afterEach(() => {
  cleanup?.();
  cleanup = null;
  document.body.innerHTML = "";
  useChangesFilterStore.setState({ byThreadId: {} });
});

function mountToolbar(options: {
  threadId?: string;
  files?: readonly DiffFileStat[];
  hideTestFiles?: boolean;
  onSelectFile?: (filePath: string) => void;
} = {}) {
  const {
    threadId = "t-filter-ui",
    files = FILES,
    hideTestFiles = false,
    onSelectFile = vi.fn(),
  } = options;
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  act(() => {
    root.render(
      createElement(ChangesFilterToolbar, { threadId, files, hideTestFiles, onSelectFile }),
    );
  });
  cleanup = () => {
    act(() => root.unmount());
    container.remove();
  };
  return { container, onSelectFile };
}

describe("ChangesFilterToolbar", () => {
  it("renders nothing when there are no visible files to find", () => {
    const { container } = mountToolbar({ files: [] });
    expect(container.querySelector("[data-changes-frontier-filters]")).toBeNull();
  });

  it("finds files by status pills and Hide generated, omits duplicate Hide tests, and jumps on chip click", () => {
    const onSelectFile = vi.fn();
    const { container } = mountToolbar({ onSelectFile });

    expect(container.querySelector("[data-changes-frontier-filters]")).not.toBeNull();
    expect(container.querySelector("[data-changes-filtered-list]")).toBeNull();
    // DiffPanel owns the single "Hide test files" toggle; the finder must not duplicate it.
    expect(container.querySelector('[data-filter-toggle="hide-tests"]')).toBeNull();

    const allButton = container.querySelector<HTMLButtonElement>('[data-status-filter="all"]');
    const addedButton = container.querySelector<HTMLButtonElement>('[data-status-filter="added"]');
    const hideGeneratedButton = container.querySelector<HTMLButtonElement>(
      '[data-filter-toggle="hide-generated"]',
    );

    expect(allButton?.getAttribute("aria-pressed")).toBe("true");
    expect(allButton?.textContent).toContain("All");
    expect(allButton?.textContent).toContain("5");

    // Filter to Added and click the resulting file chip to jump/reveal
    act(() => {
      addedButton?.click();
    });
    expect(addedButton?.getAttribute("aria-pressed")).toBe("true");
    expect(container.querySelector("[data-changes-match-count]")?.textContent).toBe("1 / 5 files");
    const jumpButton = container.querySelector<HTMLButtonElement>(
      '[data-changes-file-jump="src/new.ts"]',
    );
    expect(jumpButton).not.toBeNull();
    act(() => {
      jumpButton?.click();
    });
    expect(onSelectFile).toHaveBeenCalledTimes(1);
    expect(onSelectFile).toHaveBeenCalledWith("src/new.ts");

    // Switch back to All and enable Hide generated
    act(() => {
      allButton?.click();
      hideGeneratedButton?.click();
    });
    expect(hideGeneratedButton?.getAttribute("aria-pressed")).toBe("true");
    expect(container.querySelector("[data-changes-match-count]")?.textContent).toBe("4 / 5 files");
    const listText = container.querySelector("[data-changes-filtered-list]")?.textContent ?? "";
    expect(listText).toContain("src/a.ts");
    expect(listText).toContain("src/new.ts");
    expect(listText).toContain("docs/old.md");
    expect(listText).toContain("src/a.test.ts");
    expect(listText).not.toContain("pnpm-lock.yaml");

    // Clear resets all filters
    const clearButton = [...container.querySelectorAll("button")].find(
      (btn) => btn.textContent?.trim() === "Clear",
    );
    expect(clearButton).toBeDefined();
    act(() => {
      clearButton?.click();
    });
    expect(container.querySelector("[data-changes-filtered-list]")).toBeNull();
    expect(hideGeneratedButton?.getAttribute("aria-pressed")).toBe("false");
  });

  it("syncs hidden test files from DiffPanel's hideTestFiles setting", () => {
    const { container } = mountToolbar({ hideTestFiles: true });
    const allButton = container.querySelector<HTMLButtonElement>('[data-status-filter="all"]');
    expect(allButton?.textContent).toContain("4");

    act(() => {
      useChangesFilterStore.getState().setQuery("t-filter-ui", "a.test.ts");
    });
    expect(container.querySelector("[data-changes-filter-empty]")).not.toBeNull();
    expect(container.querySelector("[data-changes-match-count]")?.textContent).toBe("0 / 4 files");
  });

  it("shows empty state with Reset button when nothing matches", () => {
    const { container } = mountToolbar();
    act(() => {
      useChangesFilterStore.getState().setQuery("t-filter-ui", "does-not-exist");
    });

    const empty = container.querySelector("[data-changes-filter-empty]");
    expect(empty?.textContent).toContain("No matching files in this diff");
    expect(container.querySelector("[data-changes-match-count]")?.textContent).toBe("0 / 5 files");

    const resetButton = [...(empty?.querySelectorAll("button") ?? [])].find(
      (btn) => btn.textContent?.trim() === "Reset",
    );
    expect(resetButton).toBeDefined();
    act(() => {
      resetButton?.click();
    });
    expect(container.querySelector("[data-changes-filter-empty]")).toBeNull();
  });

  it("guards Escape query clearing behind isImeComposingEvent", () => {
    const { container } = mountToolbar({ threadId: "t-ime-filter" });
    act(() => {
      useChangesFilterStore.getState().setQuery("t-ime-filter", "src");
    });

    const input = container.querySelector<HTMLInputElement>(
      'input[aria-label="Find changed files"]',
    );
    expect(input?.value).toBe("src");

    // Escape during IME composition must NOT clear query
    act(() => {
      const composingEsc = new KeyboardEvent("keydown", {
        key: "Escape",
        bubbles: true,
        cancelable: true,
        isComposing: true,
      });
      input?.dispatchEvent(composingEsc);
    });
    expect(useChangesFilterStore.getState().byThreadId["t-ime-filter"]?.query).toBe("src");

    // Escape outside IME composition clears query
    act(() => {
      const normalEsc = new KeyboardEvent("keydown", {
        key: "Escape",
        bubbles: true,
        cancelable: true,
        isComposing: false,
      });
      input?.dispatchEvent(normalEsc);
    });
    expect(useChangesFilterStore.getState().byThreadId["t-ime-filter"]).toBeUndefined();
  });

  it("styles modified file badges with cyan token instead of amber", () => {
    const { container } = mountToolbar({ threadId: "t-modified-badge" });
    act(() => {
      useChangesFilterStore.getState().setStatus("t-modified-badge", "modified");
    });

    const modifiedChip = container.querySelector<HTMLButtonElement>(
      '[data-changes-file-jump="src/a.ts"]',
    );
    expect(modifiedChip).not.toBeNull();
    const badge = modifiedChip?.querySelector("span");
    expect(badge?.textContent).toBe("M");
    expect(badge?.className).toContain("--goat2-diff-modified,#1ca1c7");
    expect(badge?.className).not.toContain("amber");
  });
});

describe("resolveDefaultDiffSelection", () => {
  it("defaults human coding threads to Branch vs base", () => {
    expect(resolveDefaultDiffSelection({ kind: "user", parent: null })).toEqual(
      BRANCH_DEFAULT_SELECTION,
    );
    expect(resolveDefaultDiffSelection(null)).toEqual(BRANCH_DEFAULT_SELECTION);
    expect(resolveDefaultDiffSelection(undefined)).toEqual(BRANCH_DEFAULT_SELECTION);
  });

  it("defaults bot, worker, delegated child, and launchedBy threads to This turn", () => {
    expect(resolveDefaultDiffSelection({ kind: "bot", parent: null })).toEqual(
      LATEST_TURN_SELECTION,
    );
    expect(resolveDefaultDiffSelection({ kind: "worker", parent: null })).toEqual(
      LATEST_TURN_SELECTION,
    );
    expect(
      resolveDefaultDiffSelection({
        kind: "user",
        parent: { threadId: "t-parent", itemId: "item-1", relation: "subagent" } as unknown as import("@goat2/contracts-rs").ParentRef,
      }),
    ).toEqual(LATEST_TURN_SELECTION);
    expect(
      resolveDefaultDiffSelection({
        kind: "user",
        parent: null,
        launchedBy: { threadId: "t-launcher", kind: "launch" } as unknown as import("@goat2/contracts-rs").LaunchLineage,
      }),
    ).toEqual(LATEST_TURN_SELECTION);
  });
});
