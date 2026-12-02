// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import {
  ToolRowDecorationsContext,
  type ToolRowDecoration,
} from "../../goat2/timeline/toolRowDecorations.ts";
import { CodeModeInnerCallsCard } from "./CodeModeInnerCallsCard.tsx";
import { ScreenRunMetaStrip } from "./ScreenRunMetaStrip.tsx";
import { ScreenCellThumbnails } from "./ScreenCellThumbnails.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const cleanups: Array<() => void> = [];

afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

function mountWithDecorations(
  node: React.ReactElement,
  decorations: ReadonlyMap<string, ToolRowDecoration>,
  onParentClick?: () => void,
) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  const content = onParentClick
    ? createElement("div", { onClick: onParentClick }, node)
    : node;
  act(() => {
    root.render(
      createElement(ToolRowDecorationsContext, { value: decorations }, content),
    );
  });
  cleanups.push(() => {
    act(() => root.unmount());
    container.remove();
  });
  return { container };
}

describe("CodeModeInnerCallsCard", () => {
  it("returns null when no innerCalls exist for the item", () => {
    const { container } = mountWithDecorations(
      <CodeModeInnerCallsCard itemId="missing" />,
      new Map(),
    );
    expect(container.innerHTML).toBe("");
  });

  it("renders decomposed inner tool rows with status, parallel indicator, duration, and expandable detail without bubbling clicks", () => {
    const parentClick = vi.fn();
    const decorations = new Map<string, ToolRowDecoration>([
      [
        "code-1",
        {
          innerCalls: [
            {
              path: "project.list",
              argsSummary: '{"limit":10}',
              status: "completed",
              durationMs: 12,
              summary: "3 projects found",
            },
            {
              path: "worktree.status",
              status: "completed",
              durationMs: 1240,
              parallel: true,
              summary: "clean on goat2",
            },
            {
              path: "task.create",
              argsSummary: '{"title":"Ship fix"}',
              status: "failed",
              errorCode: "permission_denied",
            },
          ],
        },
      ],
    ]);

    const { container } = mountWithDecorations(
      <CodeModeInnerCallsCard itemId="code-1" />,
      decorations,
      parentClick,
    );

    expect(container.querySelector("[data-code-mode-inner-calls]")).not.toBeNull();
    const headerToggle = container.querySelector<HTMLButtonElement>(
      "[data-code-mode-inner-calls-toggle]",
    );
    expect(headerToggle?.textContent).toContain("3 inner calls");
    expect(headerToggle?.getAttribute("aria-expanded")).toBe("true");
    expect(container.querySelector('[data-code-mode-status="failed"]')?.textContent).toBe(
      "1 failed",
    );

    const rows = container.querySelectorAll("[data-code-mode-inner-call]");
    expect(rows).toHaveLength(3);
    expect(container.querySelector("[data-code-mode-parallel]")?.textContent).toBe("∥");
    const durations = [...container.querySelectorAll("[data-code-mode-call-duration]")].map(
      (el) => el.textContent,
    );
    expect(durations).toEqual(["12ms", "1.2s"]);

    // Click an individual inner call to reveal full argsSummary and summary.
    const firstRowBtn = container.querySelector<HTMLButtonElement>(
      '[data-code-mode-inner-call-toggle="project.list"]',
    );
    expect(firstRowBtn?.getAttribute("aria-expanded")).toBe("false");
    act(() => {
      firstRowBtn?.click();
    });
    expect(firstRowBtn?.getAttribute("aria-expanded")).toBe("true");
    const detailText =
      container.querySelector("[data-code-mode-inner-call-detail]")?.textContent ?? "";
    expect(detailText).toContain('{"limit":10}');
    expect(detailText).toContain("3 projects found");

    // Expand failed row to reveal errorCode.
    const failedBtn = container.querySelector<HTMLButtonElement>(
      '[data-code-mode-inner-call-toggle="task.create"]',
    );
    act(() => {
      failedBtn?.click();
    });
    expect(container.textContent).toContain("permission_denied");

    // Collapse the entire list and verify parent click never fired.
    act(() => {
      headerToggle?.click();
    });
    expect(headerToggle?.getAttribute("aria-expanded")).toBe("false");
    expect(container.querySelector("[data-code-mode-inner-calls-list]")).toBeNull();
    expect(parentClick).not.toHaveBeenCalled();
  });

  it("starts collapsed for > 8 completed calls with truncation indicator and expands on click", () => {
    const calls = Array.from({ length: 10 }, (_, idx) => ({
      path: `thread.read`,
      status: "completed",
      summary: `thread ${idx + 1}`,
    }));
    const decorations = new Map<string, ToolRowDecoration>([
      ["code-many", { innerCalls: calls, innerCallsTotal: 17 }],
    ]);

    const { container } = mountWithDecorations(
      <CodeModeInnerCallsCard itemId="code-many" />,
      decorations,
    );

    const toggle = container.querySelector<HTMLButtonElement>(
      "[data-code-mode-inner-calls-toggle]",
    );
    expect(toggle?.textContent).toContain("10 of 17 inner calls");
    expect(toggle?.getAttribute("aria-expanded")).toBe("false");
    expect(container.querySelector("[data-code-mode-inner-calls-list]")).toBeNull();

    act(() => {
      toggle?.click();
    });

    expect(toggle?.getAttribute("aria-expanded")).toBe("true");
    expect(container.querySelectorAll("[data-code-mode-inner-call]")).toHaveLength(10);
    expect(container.querySelector("[data-code-mode-truncated]")?.textContent).toContain(
      "Showing 10 of 17 inner calls",
    );
  });

  it("defaults to expanded while any inner call is running even when > 8 calls", () => {
    const calls = Array.from({ length: 9 }, (_, idx) => ({
      path: `goat.step_${idx}`,
      status: idx === 8 ? "running" : "completed",
    }));
    const decorations = new Map<string, ToolRowDecoration>([["code-live", { innerCalls: calls }]]);

    const { container } = mountWithDecorations(
      <CodeModeInnerCallsCard itemId="code-live" />,
      decorations,
    );

    expect(container.querySelector('[data-code-mode-status="running"]')?.textContent).toBe(
      "1 running",
    );
    expect(container.querySelector("[data-code-mode-inner-calls-list]")).not.toBeNull();
  });

  it("renders stopped inner calls distinctly from completed calls", () => {
    const decorations = new Map<string, ToolRowDecoration>([
      [
        "code-stopped",
        {
          innerCalls: [
            { path: "thread.list", status: "completed", durationMs: 10 },
            { path: "thread.read", status: "stopped" },
          ],
        },
      ],
    ]);
    const { container } = mountWithDecorations(
      <CodeModeInnerCallsCard itemId="code-stopped" />,
      decorations,
    );
    expect(container.querySelector('[data-code-mode-status="stopped"]')?.textContent).toBe(
      "1 stopped",
    );
    expect(
      container.querySelector('[data-code-mode-inner-call-status="stopped"]'),
    ).not.toBeNull();
    expect(container.querySelector("[data-code-mode-stopped-icon]")).not.toBeNull();
  });
});

describe("ScreenRunMetaStrip & ScreenCellThumbnails composite seam", () => {
  it("renders title, bound app/tab chips, action count, steps, duration, and error code without propagating clicks", () => {
    const parentClick = vi.fn();
    const decorations = new Map<string, ToolRowDecoration>([
      [
        "screen-1",
        {
          screenRun: {
            title: "Submit release checklist",
            actionCount: 3,
            durationMs: 640,
            steps: ["bindApp", "observe", "click"],
            targets: [
              { kind: "app", label: "Safari", bundleId: "com.apple.Safari" },
              { kind: "tab", label: "github.com" },
            ],
            errorCode: "target_closed",
          },
        },
      ],
    ]);

    const { container } = mountWithDecorations(
      <ScreenCellThumbnails itemId="screen-1" />,
      decorations,
      parentClick,
    );

    const strip = container.querySelector<HTMLElement>("[data-screen-run-meta]");
    expect(strip).not.toBeNull();
    expect(strip?.querySelector("[data-screen-run-title]")?.textContent).toBe(
      "Submit release checklist",
    );

    const appChip = strip?.querySelector('[data-screen-target-kind="app"]');
    expect(appChip?.textContent).toContain("Safari");
    expect(appChip?.getAttribute("data-screen-target-bundle-id")).toBe("com.apple.Safari");

    const tabChip = strip?.querySelector('[data-screen-target-kind="tab"]');
    expect(tabChip?.textContent).toContain("github.com");

    expect(strip?.querySelector("[data-screen-run-action-count]")?.textContent).toBe("3 actions");
    expect(
      [...(strip?.querySelectorAll("[data-screen-run-step]") ?? [])].map((el) => el.textContent),
    ).toEqual(["bindApp", "observe", "click"]);
    expect(strip?.querySelector("[data-screen-run-duration]")?.textContent).toContain("640ms");
    expect(strip?.querySelector("[data-screen-run-error]")?.textContent).toBe("target_closed");

    act(() => {
      strip?.click();
    });
    expect(parentClick).not.toHaveBeenCalled();
  });

  it("omits generic 'Screen tool' title and renders null when no displayable metadata exists", () => {
    const decorations = new Map<string, ToolRowDecoration>([
      ["screen-empty", { screenRun: { title: "Screen tool" } }],
    ]);
    const { container } = mountWithDecorations(
      <ScreenRunMetaStrip itemId="screen-empty" />,
      decorations,
    );
    expect(container.innerHTML).toBe("");
  });
});


describe("screen receipt details", () => {
  it.each([
    ["completed", "unverifiable", undefined],
    ["completed", "refused", "screen_paused"],
    ["deadline", "unknown", "deadline"],
  ])("shows %s %s details", (status, outcome, errorCode) => {
    const decorations = new Map<string, ToolRowDecoration>([["screen-receipt", { screenRun: {
      status, durationMs: 125, calls: [{ method: "click", verb: "click", outcome, durationMs: 12, ...(errorCode ? { errorCode } : {}) }],
    } }]]);
    const { container } = mountWithDecorations(createElement(ScreenRunMetaStrip, { itemId: "screen-receipt", expanded: true }), decorations);
    expect(container.textContent).toContain("click");
    expect(container.textContent).toContain(outcome);
    expect(container.textContent).toContain("12ms");
    if (errorCode) expect(container.textContent).toContain(errorCode);
    if (errorCode === "screen_paused") expect(container.textContent).toContain("Resume computer use before retrying.");
  });
});
