// @vitest-environment jsdom
// Screen code, computer use and code mode rows in the person's language, with their times in the chosen clock.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { DEFAULT_CLIENT_SETTINGS } from "@goat2/contracts/settings";
import type { ScreenRunMeta } from "@goat2/contracts-rs";
import { computerUseRun } from "@goat2/client/runtime/work-log/computerUse";
import { afterEach, beforeAll, beforeEach, describe, expect, it } from "vitest";
import { V1AgentTimeLabel } from "../agents/V1AgentTimeLabel.tsx";
import { CodeModeInnerCallsCard } from "../components/chat/CodeModeInnerCallsCard.tsx";
import { ComputerUseHistorySection } from "../components/chat/ComputerUseHistorySection.tsx";
import { ComputerUseRunCard } from "../components/chat/ComputerUseRunCard.tsx";
import { ElapsedDuration } from "../components/chat/ElapsedDuration.tsx";
import { ScreenRunInlineSummary } from "../components/chat/ScreenRunInline.tsx";
import { ScreenRunMetaStrip } from "../components/chat/ScreenRunMetaStrip.tsx";
import { __setClientSettingsForTests } from "../hooks/useSettings.ts";
import { loadWebLocale, setWebLocaleForTest } from "../i18n/index.ts";
import { computerUseNoteLabel, computerUseSummaryLabel, computerUseTargetLabel } from "./computerUseText.ts";
import { createComputerUseHistoryTracker, cuaHistoryEntryTitle, type ComputerUseHistoryEntry } from "./cuaReceipts.ts";
import { ProofTimelineCard } from "./ProofTimelineCard.tsx";
import { screenActionLabel, screenRunPresentation } from "./screenCellRow.ts";
import { ToolRowDecorationsContext, type ToolRowDecoration } from "./toolRowDecorations.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup: (() => void) | null = null;
beforeAll(() => loadWebLocale("ko"));
beforeEach(() => setWebLocaleForTest("ko"));
afterEach(() => {
  cleanup?.();
  cleanup = null;
  setWebLocaleForTest(null);
});

function mount(node: React.ReactElement, decoration: ToolRowDecoration = {}) {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => root.render(<ToolRowDecorationsContext value={new Map([["i-1", decoration]])}>{node}</ToolRowDecorationsContext>));
  cleanup = () => {
    act(() => root.unmount());
    host.remove();
  };
  return host;
}

const CELL: ScreenRunMeta = {
  status: "deadline",
  durationMs: 20_000,
  targets: [{ kind: "tab", label: "web page" }],
  calls: [
    { method: "type_text", verb: "type", outcome: "confirmed", durationMs: 1200 },
    { method: "press_key", verb: "press key", shortcut: "cmd+Enter", outcome: "confirmed", durationMs: 40 },
    { method: "click", verb: "click", outcome: "refused", durationMs: 40 },
  ],
};

describe("screen code rows", () => {
  it("titles and summarizes a cell in Korean with key names kept, and keeps the host's outcome word", () => {
    const view = screenRunPresentation(CELL, "ko");
    expect(view.title).toBe("웹 페이지 · 입력, cmd+Enter 누르기, 클릭 · 제한 시간 20초 · 거부됨 1개");
    expect(view.summary).toBe("확인됨 2개 · 거부됨 1개 · 20초");
    expect(view.outcome).toBe("deadline");
    expect(screenRunPresentation(CELL, "en").title).toBe("web page · type, press cmd+Enter, click · deadline 20 s · 1 refused");
    expect(screenRunPresentation({ status: "completed" }, "ko").title).toBe("화면 도구");
    expect(screenActionLabel("a new word", "ko")).toBe("a new word");
  });

  it("shows the row, its target, time and outcome in Korean and follows a language change", () => {
    const host = mount(<ScreenRunInlineSummary screenRun={CELL} outcome="deadline" />);
    expect(host.querySelector("[data-screen-target-kind]")?.textContent).toBe("웹 페이지");
    expect(host.querySelector("[data-screen-run-duration]")?.textContent).toBe("20초");
    expect(host.querySelector('[data-screen-outcome="deadline"]')?.textContent).toBe("시간 초과");
    act(() => setWebLocaleForTest("en"));
    expect(host.querySelector("[data-screen-target-kind]")?.textContent).toBe("web page");
    expect(host.querySelector("[data-screen-run-duration]")?.textContent).toBe("20s");
    expect(host.querySelector('[data-screen-outcome="deadline"]')?.textContent).toBe("deadline");
  });

  it("lists each call's outcome and time in Korean beside its method name", () => {
    const host = mount(<ScreenRunMetaStrip itemId="i-1" expanded />, { screenRun: CELL });
    const calls = host.querySelectorAll("[data-screen-run-calls] > div");
    expect(calls[0]?.textContent).toBe("type_text · 확인됨 · 1.2초");
    expect(calls[2]?.textContent).toBe("click · 거부됨 · 40ms");
  });

  it("names a proof chapter's action and time in Korean", () => {
    const host = mount(
      <ProofTimelineCard
        threadId="thr_1"
        cellId="cell_1"
        initialRecord={{
          proofId: "p", threadId: "thr_1", cellId: "cell_1", title: "Check", status: "completed", createdAtMs: 0, totalDurationMs: 2400, surfaces: ["browser"],
          chapters: [{ chapterId: "c0", index: 0, surface: "browser", method: "press_key", verb: "press key", targetLabel: "web page", outcome: "confirmed", durationMs: 2400 }],
        }}
      />,
    );
    expect(host.querySelector("[data-proof-chapter-tab]")?.textContent).toBe("키 누르기");
    expect(host.querySelector("[data-proof-active-chapter]")?.textContent).toContain("키 누르기웹 페이지");
    expect(host.textContent).toContain("2.4초");
  });
});

describe("computer use rows", () => {
  it("words the work log's fixed summaries, targets and settle notes", () => {
    const run = (toolName: string, input: object) =>
      computerUseRun({ type: "dynamic_tool", toolName: "cua-driver." + toolName, input } as unknown as Parameters<typeof computerUseRun>[0])!;
    const cases: ReadonlyArray<readonly [string, object, string, string]> = [
      ["click", { element_index: 3 }, "Click element 3", "요소 3 클릭"],
      ["right_click", { x: 10, y: 20 }, "Right-click at 10, 20", "10, 20 위치 오른쪽 클릭"],
      ["press_key", { key: "Enter", modifiers: ["cmd"] }, "Press cmd+Enter", "cmd+Enter 누르기"],
      ["press_key", {}, "Press a key", "키 누르기"],
      ["scroll", { direction: "down" }, "Scroll down", "아래로 스크롤"],
      ["launch_app", { name: "Notes" }, "Open Notes", "Notes 열기"],
      ["launch_app", {}, "Open an app", "앱 열기"],
      ["type_text", { text: "abc" }, "Type 3 characters", "3자 입력"],
      ["zoom", {}, "Zoom in", "확대"],
    ];
    for (const [tool, input, english, korean] of cases) {
      const presented = run(tool, input);
      expect(presented.summary).toBe(english);
      expect(computerUseSummaryLabel(presented, "en")).toBe(english);
      expect(computerUseSummaryLabel(presented, "ko")).toBe(korean);
    }
    expect(computerUseSummaryLabel({ tool: "new_tool", summary: "new tool" }, "ko")).toBe("new tool");
    expect(computerUseTargetLabel("Process 12, window 4", "ko")).toBe("프로세스 12, 창 4");
    expect(computerUseTargetLabel("Safari", "ko")).toBe("Safari");
    for (const [note, korean] of [
      ["Window closed before it settled", "안정되기 전에 창이 닫혔어요"],
      ["Window did not settle: focus is private or unknown (tree children unsupported: AXGroup)", "창이 안정되지 않았어요: 포커스가 비공개이거나 알 수 없음 (tree children unsupported: AXGroup)"],
      ["Window did not settle: a new reason", "창이 안정되지 않았어요: a new reason"],
    ] as const) {
      expect(computerUseNoteLabel(note, "en")).toBe(note);
      expect(computerUseNoteLabel(note, "ko")).toBe(korean);
    }
  });

  it("renders the run card and the input history in Korean, with the time in the chosen clock", () => {
    using _settings = __setClientSettingsForTests({ ...DEFAULT_CLIENT_SETTINGS, timestampFormat: "24-hour" });
    const props = {
      run: { tool: "click", summary: "Click element 3", target: "Safari", app: null },
      status: "succeeded",
      projectedItem: { sourceThreadId: "t-1", item: { type: "dynamic_tool", toolName: "cua-driver.click", status: "completed", durationMs: 4500 } },
      environmentId: "local",
    } as unknown as React.ComponentProps<typeof ComputerUseRunCard>;
    const card = mount(<ComputerUseRunCard {...props} />);
    expect(card.querySelector("[data-computer-use-run]")?.textContent).toContain("요소 3 클릭Safari");
    expect(card.querySelector("[data-computer-use-duration]")?.textContent).toBe("4.5초");
    cleanup?.();

    const history = mount(
      <ComputerUseHistorySection
        environmentId={"local" as never}
        threadId={"t-1" as never}
        entries={[{ id: "a", timestamp: new Date(2026, 11, 1, 15, 5, 9).toISOString(), action: "Click", status: "completed", target: "Screen tool", durationMs: 1200 }]}
      />,
    );
    act(() => history.querySelector<HTMLButtonElement>("[data-computer-use-history-toggle]")!.click());
    const entry = history.querySelector("[data-computer-use-history-entry]")?.textContent;
    expect(entry).toContain("화면 도구");
    expect(entry).toContain("1.2초");
    expect(entry).toContain("15:05:09");
  });

  it("writes receipts and their times in Korean", () => {
    using _settings = __setClientSettingsForTests({ ...DEFAULT_CLIENT_SETTINGS, timestampFormat: "24-hour" });
    const entry = (decision: "allowed_once" | "cancelled"): ComputerUseHistoryEntry =>
      ({ kind: "approval_receipt", id: "a", requestId: "cua_1", decision, target: "Safari", at: "", timestampLabel: null });
    expect(cuaHistoryEntryTitle(entry("allowed_once"), "ko")).toBe("Safari 한 번 허용");
    expect(cuaHistoryEntryTitle(entry("allowed_once"), "en")).toBe("Allowed Safari once");
    expect(cuaHistoryEntryTitle(entry("cancelled"), "en")).toBe("Dismissed Safari request");
    const resolved = createComputerUseHistoryTracker().onResolved(
      { type: "request.resolved", requestId: "cua_1", outcome: "accept", at: new Date(2026, 11, 1, 15, 5).toISOString() } as never,
    );
    expect(resolved?.timestampLabel).toBe("15:05");
  });
});

describe("times on code mode and agent rows", () => {
  it("shows code mode times in Korean, also in the row's accessible name", () => {
    const host = mount(<CodeModeInnerCallsCard itemId="i-1" />, {
      innerCalls: [{ path: "thread.read", status: "completed", durationMs: 7900 }],
    } as unknown as ToolRowDecoration);
    expect(host.querySelector("[data-code-mode-total-duration]")?.textContent).toBe("7.9초");
    expect(host.querySelector("[data-code-mode-inner-calls-toggle]")?.getAttribute("aria-label")).toContain("7.9초");
  });

  it("shows elapsed times in Korean and in English after a language change", () => {
    const host = mount(
      <>
        <ElapsedDuration startedAt="2026-12-01T12:00:00Z" endedAt="2026-12-01T12:01:05Z" live={false} className="" />
        <V1AgentTimeLabel startedAt={0} endedAt={65_000} live={false} />
      </>,
    );
    expect(host.textContent).toBe("1분 5초1분 5초");
    act(() => setWebLocaleForTest("en"));
    expect(host.textContent).toBe("1m 5s1m 5s");
  });
});
