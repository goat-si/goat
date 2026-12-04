// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { RuntimeRequestId, ScopedThreadRef } from "@goat/contracts";
import { setWebLocaleForTest, type WebLocale } from "~/i18n/index";
import type { PendingUserInput } from "../../session-logic";
import { ComposerPendingUserInputPanel } from "./ComposerPendingUserInputPanel";
import { dismissContextMenu, showContextMenuFallback } from "../../contextMenuFallback";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
let cleanup: (() => void) | null = null;

const prompt = {
  requestId: "req-restart" as RuntimeRequestId,
  createdAt: "2026-12-03T00:00:00.000Z",
  responseCapability: "live",
  responseMode: "message",
  resumedAfterRestart: true,
  dismissible: true,
  questions: [{ id: "notes", header: "Notes", question: "Continue?", options: [], multiSelect: false, allowCustomAnswer: true }],
} as PendingUserInput;

function renderNotice() {
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  act(() => root.render(
    <ComposerPendingUserInputPanel
      pendingUserInputs={[prompt]}
      cwd="/repo"
      threadRef={{ environmentId: "goat2-local", threadId: "thread-1" } as ScopedThreadRef}
      respondingRequestIds={[]}
      answers={{}}
      questionIndex={0}
      onToggleOption={() => {}}
      onAdvance={() => {}}
      onDismiss={() => {}}
    />,
  ));
  cleanup = () => {
    act(() => root.unmount());
    container.remove();
  };
  return container.textContent ?? "";
}

afterEach(() => {
  dismissContextMenu();
  cleanup?.();
  cleanup = null;
  setWebLocaleForTest(null);
  document.body.innerHTML = "";
});

it("does not answer a pending question with digit keys while a pointer-opened context menu has focus", () => {
  const onToggleOption = vi.fn();
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  cleanup = () => { act(() => root.unmount()); container.remove(); };
  const question = { ...prompt, questions: [{ ...prompt.questions[0]!, options: [{ label: "Yes", value: "yes" }], multiSelect: true }] };
  act(() => root.render(
    <ComposerPendingUserInputPanel
      pendingUserInputs={[question]} cwd="/repo"
      threadRef={{ environmentId: "goat2-local", threadId: "thread-1" } as ScopedThreadRef}
      respondingRequestIds={[]} answers={{}} questionIndex={0}
      onToggleOption={onToggleOption} onAdvance={() => {}} onDismiss={() => {}}
    />,
  ));
  act(() => { document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "1", bubbles: true })); });
  expect(onToggleOption).toHaveBeenCalledWith("notes", "yes");
  onToggleOption.mockClear();

  act(() => { void showContextMenuFallback([{ id: "copy", label: "Copy" }], { x: 0, y: 0 }, "pointer", { caption: "Unavailable elsewhere" }); });
  const menu = document.querySelector<HTMLElement>('[role="menu"]')!;
  expect(document.activeElement?.closest('[role="menu"]')).toBe(menu);
  expect(menu.getAttribute("aria-label")).toBe("Context menu");
  expect(document.getElementById(menu.getAttribute("aria-describedby")!)?.textContent).toBe("Unavailable elsewhere");
  act(() => { document.activeElement!.dispatchEvent(new KeyboardEvent("keydown", { key: "1", bubbles: true })); });
  expect(onToggleOption).not.toHaveBeenCalled();
});

describe("ComposerPendingUserInputPanel restart notice", () => {
  it.each([
    ["en", "Continued after restart. Answering starts a new run."],
    ["ko", "재시작 후 이어진 질문이에요. 답변하면 새 실행이 시작돼요."],
  ] as const)("renders the %s translation without an em dash", (locale: WebLocale, expected: string) => {
    setWebLocaleForTest(locale);
    const html = renderNotice();
    expect(html).toContain(expected);
    expect(html).not.toContain("Continued after restart — answering starts a new run.");
    expect(html).not.toContain("—");
  });
});
