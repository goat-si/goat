// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import type { RuntimeRequestId, ScopedThreadRef } from "@goat2/contracts";
import { setWebLocaleForTest, type WebLocale } from "~/i18n/index";
import type { PendingUserInput } from "../../session-logic";
import { ComposerPendingUserInputPanel } from "./ComposerPendingUserInputPanel";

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
  cleanup?.();
  cleanup = null;
  setWebLocaleForTest(null);
  document.body.innerHTML = "";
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

// Wave 6 PR-050: the question banner's toggle and dismiss controls speak the app's language.
it("names the question toggle and dismiss controls in Korean", () => {
  setWebLocaleForTest("ko");
  renderNotice();
  expect(document.querySelector("[data-pending-user-input-dismiss]")?.getAttribute("aria-label")).toBe("답하지 않고 질문 닫기");
  expect(document.querySelector("[data-pending-user-input-toggle]")?.getAttribute("title")).toBe("질문과 선택지 숨기기");
});
