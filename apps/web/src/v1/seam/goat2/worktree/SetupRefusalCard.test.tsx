// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { setWebLocaleForTest } from "../../../../i18n/index.ts";
import { SetupRefusalCard } from "./SetupRefusalCard.tsx";
import { SetupRefusalPrompt } from "./setupRefusalContext.tsx";

afterEach(() => { setWebLocaleForTest(null); document.body.innerHTML = ""; });

it("shows host details and exposes distinct choices in English and Korean", () => {
  Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { configurable: true, value: true });
  const node = document.createElement("div");
  document.body.append(node);
  const root = createRoot(node);
  const skip = vi.fn(), cancel = vi.fn();
  const digest = "abcdef012345" + "0".repeat(52);
  act(() => root.render(<SetupRefusalCard name="setup" command={'echo "hello"\nmake setup'} digest={digest} busy={false} worktreePath="/repo/worktree" branch="feature/test" onSkip={skip} onCancel={cancel} />));
  expect(node.textContent).toContain('echo "hello"\nmake setup');
  expect(node.textContent).toContain(digest.slice(0, 12));
  expect(node.textContent).not.toContain(digest);
  expect(node.textContent).toContain("The worktree at /repo/worktree may be removed by your cleanup settings.");
  expect(node.textContent).toContain("The branch feature/test will be kept.");
  const buttons = [...node.querySelectorAll("button")];
  expect(buttons.map((button) => button.textContent)).toEqual(["Start without setup", "Delete thread"]);
  act(() => buttons.forEach((button) => button.click()));
  expect(skip).toHaveBeenCalledOnce(); expect(cancel).toHaveBeenCalledOnce();
  act(() => setWebLocaleForTest("ko"));
  expect(buttons.map((button) => button.textContent)).toEqual(["설정 없이 시작", "스레드 삭제"]);
  expect(node.textContent).toContain("/repo/worktree 워크트리는 정리 설정에 따라 삭제될 수 있어요.");
  expect(node.textContent).toContain("feature/test 브랜치는 유지돼요.");
  act(() => root.unmount());
});

it("keeps the refusal visible on failure, prevents duplicate submissions, and invokes deletion", async () => {
  Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { configurable: true, value: true });
  const node = document.createElement("div");
  document.body.append(node);
  const root = createRoot(node);
  let reject!: (error: Error) => void;
  const skip = vi.fn(() => new Promise<void>((_, fail) => { reject = fail; }));
  const cancel = vi.fn().mockResolvedValue(undefined);
  const digest = "a".repeat(64);
  act(() => root.render(<SetupRefusalPrompt actions={{ refusal: { name: "setup", command: "make", digest }, runId: "run", skip, cancel }} />));
  const buttons = [...node.querySelectorAll("button")];
  act(() => buttons[0]!.click());
  expect(skip).toHaveBeenCalledOnce();
  expect(buttons.every((button) => button.disabled)).toBe(true);
  act(() => buttons[0]!.click());
  expect(skip).toHaveBeenCalledOnce();
  await act(async () => reject(new Error("Script changed")));
  expect(node.querySelector('[role="alert"]')?.textContent).toBe("Script changed");
  expect(buttons.every((button) => !button.disabled)).toBe(true);
  await act(async () => buttons[1]!.click());
  expect(cancel).toHaveBeenCalledOnce();
  expect(node.querySelector("section")).not.toBeNull();
  expect(skip).toHaveBeenCalledOnce();
  act(() => root.unmount());
});

it("explains remote recovery without offering an unusable skip action", () => {
  Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { configurable: true, value: true });
  const node = document.createElement("div");
  document.body.append(node);
  const root = createRoot(node);
  act(() => root.render(<SetupRefusalPrompt actions={{ refusal: { name: "setup", command: "make", digest: "a".repeat(64) }, runId: "run", skip: null, cancel: null }} />));
  expect(node.textContent).toContain("Open this thread on its host machine");
  expect(node.querySelectorAll("button")).toHaveLength(0);
  act(() => root.unmount());
});
