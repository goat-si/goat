// @vitest-environment jsdom
// Screen test for the queued-messages strip: its copy comes from the GOAT 2 web catalog, so Korean renders in Korean.
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import type { QueuedInput } from "@goat2/contracts-rs";
import { setWebLocaleForTest } from "../../../../i18n/index.ts";
import { ComposerQueuedMessages, type QueuedCommandResult } from "./ComposerQueuedMessages.tsx";

const queued: QueuedInput[] = [
  { inputId: "c1", text: "child result", mode: "followup", source: { kind: "child", threadId: "t-child" } },
  { inputId: "u1", text: "first follow-up", mode: "followup", source: { kind: "user" } },
];

afterEach(() => {
  setWebLocaleForTest(null);
  document.body.innerHTML = "";
});

it("renders the queued-messages strip from the Korean catalog", () => {
  Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { configurable: true, value: true });
  setWebLocaleForTest("ko");
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  act(() => {
    root.render(
      createElement(ComposerQueuedMessages, {
        queued,
        threadId: "t-1",
        running: true,
        run: async () => ({ ok: true }) as unknown as QueuedCommandResult,
        edit: () => {},
      }),
    );
  });

  expect(container.querySelector('[data-composer-queued-messages="true"]')?.getAttribute("aria-label")).toBe(
    "대기 중인 메시지 2개",
  );
  expect(container.textContent).toContain("대기 중");
  expect(container.textContent).toContain("하위 작업 결과 처리 후 실행");
  expect(container.querySelector('[aria-label="대기 중인 메시지 편집"]')).not.toBeNull();
  expect(container.textContent).not.toContain("Runs after child task results");
  act(() => root.unmount());
});
