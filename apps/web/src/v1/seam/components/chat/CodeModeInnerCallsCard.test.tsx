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

const PR_CALLS = [
  {
    path: "pull_request.link",
    argsSummary: '{"url":"https://github.com/goat-si/goat/pull/4848"}',
    status: "completed",
    durationMs: 859,
    summary: "thread thr_2c33188d9bc5409fb3b3773178b7e838",
  },
  {
    path: "pull_request.watch",
    argsSummary: '{"number":4848,"repo":"goat-si/goat"}',
    status: "completed",
    durationMs: 7900,
    summary: "watching",
  },
];

function cardOf(container: HTMLElement) {
  const card = container.querySelector<HTMLElement>("[data-code-mode-inner-calls]")!;
  const toggle = card.querySelector<HTMLButtonElement>("[data-code-mode-inner-calls-toggle]")!;
  return { card, toggle };
}

function classesUnder(root: HTMLElement): string {
  return [root, ...root.querySelectorAll<HTMLElement>("*")].map((el) => el.getAttribute("class") ?? "").join(" ");
}

describe("CodeModeInnerCallsCard", () => {
  it("returns null when no innerCalls exist for the item", () => {
    const { container } = mountWithDecorations(
      <CodeModeInnerCallsCard itemId="missing" />,
      new Map(),
    );
    expect(container.innerHTML).toBe("");
  });

  it("starts as one collapsed borderless row with path chips and total duration, even for 2 completed calls", () => {
    const { container } = mountWithDecorations(
      <CodeModeInnerCallsCard itemId="code-pr" />,
      new Map<string, ToolRowDecoration>([["code-pr", { innerCalls: PR_CALLS }]]),
    );
    const { card, toggle } = cardOf(container);
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    expect(toggle.getAttribute("aria-label")).toBe("2 inner calls");
    expect(container.querySelector("[data-code-mode-inner-calls-list]")).toBeNull();
    // No second header and no card box: the visible row is chips, duration and chevron only.
    expect(toggle.textContent).not.toContain("inner calls");
    expect(card.querySelectorAll("button")).toHaveLength(1);
    expect(classesUnder(card)).not.toMatch(/(^|\s)(border|border-[^\s]+|rounded-lg|bg-card[^\s]*)(\s|$)/);
    expect(
      [...toggle.querySelectorAll("[data-code-mode-path-chip]")].map((el) => el.textContent),
    ).toEqual(["pull_request.link", "pull_request.watch"]);
    expect(toggle.querySelector("[data-code-mode-more-chip]")).toBeNull();
    expect(toggle.querySelector("[data-code-mode-total-duration]")?.textContent).toBe("8.8s");
    expect(toggle.className).toContain("whitespace-nowrap");
    expect(classesUnder(card)).not.toContain("success");
  });

  it("caps the inline chips at three and adds a +N chip for the remaining calls", () => {
    const calls = Array.from({ length: 10 }, (_, idx) => ({
      path: `step.p${Math.floor(idx / 2)}`,
      status: idx === 7 ? "failed" : "completed",
      durationMs: 10,
      ...(idx === 7 ? { errorCode: "permission_denied" } : {}),
    }));
    const { container } = mountWithDecorations(
      <CodeModeInnerCallsCard itemId="code-many" />,
      new Map<string, ToolRowDecoration>([["code-many", { innerCalls: calls, innerCallsTotal: 17 }]]),
    );
    const { toggle } = cardOf(container);
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    expect(toggle.getAttribute("aria-label")).toBe("10 of 17 inner calls");
    expect(
      [...toggle.querySelectorAll("[data-code-mode-path-chip]")].map((el) => el.textContent),
    ).toEqual(["step.p0 ×2", "step.p1 ×2", "step.p2 ×2"]);
    // 6 calls are covered by the visible chips; 11 of the 17 remain.
    expect(toggle.querySelector("[data-code-mode-more-chip]")?.textContent).toBe("+11");
    // A partial list has no honest total, so no duration is shown.
    expect(toggle.querySelector("[data-code-mode-total-duration]")).toBeNull();
    const failed = toggle.querySelector<HTMLElement>('[data-code-mode-status="failed"]');
    expect(failed?.textContent).toBe("1 failed");
    expect(failed?.className).toContain("text-destructive");

    act(() => toggle.click());
    expect(container.querySelectorAll("[data-code-mode-inner-call]")).toHaveLength(10);
    expect(container.querySelector("[data-code-mode-truncated]")?.textContent).toBe(
      "Showing 10 of 17 inner calls",
    );
  });

  it("expands into flat indented sub-rows with readable targets and durations, without bubbling clicks", () => {
    const parentClick = vi.fn();
    const { container } = mountWithDecorations(
      <CodeModeInnerCallsCard itemId="code-pr" />,
      new Map<string, ToolRowDecoration>([
        [
          "code-pr",
          {
            innerCalls: [
              ...PR_CALLS,
              { path: "thread.read", status: "completed", durationMs: 12, summary: "thread thr_2c33188d9bc5409fb3b3773178b7e838" },
            ],
          },
        ],
      ]),
      parentClick,
    );
    const { card, toggle } = cardOf(container);
    act(() => toggle.click());
    expect(toggle.getAttribute("aria-expanded")).toBe("true");
    const list = card.querySelector<HTMLElement>("[data-code-mode-inner-calls-list]")!;
    expect(list.className).toContain("ps-4.5");
    expect(classesUnder(card)).not.toMatch(/(^|\s)(border|border-[^\s]+|divide-[^\s]+|rounded-lg)(\s|$)/);
    const targets = [...list.querySelectorAll("[data-code-mode-call-target]")].map((el) => el.textContent);
    expect(targets).toEqual(["#4848", "#4848", "thread thr_2c33188d…"]);
    expect(list.textContent).not.toContain("thr_2c33188d9bc5409fb3b3773178b7e838");
    expect(
      [...list.querySelectorAll("[data-code-mode-call-duration]")].map((el) => el.textContent),
    ).toEqual(["859ms", "7.9s", "12ms"]);
    act(() => toggle.click());
    expect(container.querySelector("[data-code-mode-inner-calls-list]")).toBeNull();
    expect(parentClick).not.toHaveBeenCalled();
  });

  it("opens and closes one sub-row's args and result", () => {
    const { container } = mountWithDecorations(
      <CodeModeInnerCallsCard itemId="code-detail" />,
      new Map<string, ToolRowDecoration>([
        [
          "code-detail",
          {
            innerCalls: [
              ...PR_CALLS,
              { path: "task.create", argsSummary: '{"title":"Ship fix"}', status: "failed", errorCode: "permission_denied" },
            ],
          },
        ],
      ]),
    );
    act(() => cardOf(container).toggle.click());
    const linkRow = container.querySelector<HTMLButtonElement>('[data-code-mode-inner-call-toggle="pull_request.link"]')!;
    expect(linkRow.getAttribute("aria-expanded")).toBe("false");
    act(() => linkRow.click());
    expect(linkRow.getAttribute("aria-expanded")).toBe("true");
    const detail = container.querySelector("[data-code-mode-inner-call-detail]")?.textContent ?? "";
    expect(detail).toContain("https://github.com/goat-si/goat/pull/4848");
    expect(detail).toContain("thread thr_2c33188d9bc5409fb3b3773178b7e838");
    act(() => linkRow.click());
    expect(container.querySelector("[data-code-mode-inner-call-detail]")).toBeNull();

    const failedRow = container.querySelector<HTMLButtonElement>('[data-code-mode-inner-call-toggle="task.create"]')!;
    expect(failedRow.textContent).toContain("Ship fix");
    expect(failedRow.querySelector("[data-code-mode-call-error]")?.textContent).toBe("permission_denied");
    act(() => failedRow.click());
    expect(container.querySelector("[data-code-mode-inner-call-detail]")?.textContent).toContain("permission_denied");
  });

  it("marks running, failed, stopped and waiting calls without green success chrome", () => {
    const { container } = mountWithDecorations(
      <CodeModeInnerCallsCard itemId="code-mixed" />,
      new Map<string, ToolRowDecoration>([
        [
          "code-mixed",
          {
            innerCalls: [
              { path: "thread.list", status: "completed", durationMs: 10 },
              { path: "thread.read", status: "running" },
              { path: "task.create", status: "failed", errorCode: "denied" },
              { path: "memory.search", status: "stopped" },
              { path: "handoff.create", status: "needs_human" },
            ],
          },
        ],
      ]),
    );
    const { card, toggle } = cardOf(container);
    // Live cells stay one compact row too; the status words carry the state.
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    expect(toggle.querySelector('[data-code-mode-status="running"]')?.textContent).toBe("1 running");
    expect(toggle.querySelector('[data-code-mode-status="failed"]')?.textContent).toBe("1 failed");
    expect(toggle.querySelector('[data-code-mode-status="stopped"]')?.textContent).toBe("1 stopped");
    expect(toggle.querySelector('[data-code-mode-status="needs_human"]')?.textContent).toBe("1 needs input");
    act(() => toggle.click());
    const icon = (status: string) =>
      card.querySelector<HTMLElement>(`[data-code-mode-inner-call-status="${status}"] [data-code-mode-call-icon]`)!;
    expect(icon("running").className).toContain("animate-pulse");
    expect(icon("failed").className).toContain("bg-destructive");
    expect(icon("completed").className).not.toMatch(/destructive|success|animate/);
    expect(icon("stopped").hasAttribute("data-code-mode-stopped-icon")).toBe(true);
    expect(icon("needs_human").className).not.toMatch(/destructive|success/);
    expect(classesUnder(card)).not.toContain("success");
  });

  it("offers the cell's JS behind a quiet toggle at the end of the list", () => {
    const { container } = mountWithDecorations(
      <CodeModeInnerCallsCard itemId="code-src" />,
      new Map<string, ToolRowDecoration>([
        ["code-src", { innerCalls: PR_CALLS, cellSource: 'await goat.call("pull_request.link", {});' }],
        ["code-nosrc", { innerCalls: PR_CALLS }],
      ]),
    );
    act(() => cardOf(container).toggle.click());
    const sourceToggle = container.querySelector<HTMLButtonElement>("[data-code-mode-cell-source-toggle]")!;
    expect(sourceToggle.textContent).toBe("View cell JS…");
    expect(sourceToggle.getAttribute("aria-expanded")).toBe("false");
    expect(container.querySelector("[data-code-mode-cell-source]")).toBeNull();
    act(() => sourceToggle.click());
    expect(container.querySelector("[data-code-mode-cell-source]")?.textContent).toBe(
      'await goat.call("pull_request.link", {});',
    );
    expect(sourceToggle.textContent).toBe("Hide cell JS");

    const other = mountWithDecorations(
      <CodeModeInnerCallsCard itemId="code-nosrc" />,
      new Map<string, ToolRowDecoration>([["code-nosrc", { innerCalls: PR_CALLS }]]),
    );
    act(() => cardOf(other.container).toggle.click());
    expect(other.container.querySelector("[data-code-mode-cell-source-toggle]")).toBeNull();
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

