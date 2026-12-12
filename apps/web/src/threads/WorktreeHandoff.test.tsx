// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import type { ThreadCard } from "@goat2/contracts-rs";
import { threadOffersWorktreeHandoff, useWorktreeHandoffFeedback, WorktreeHandoff, WorktreeHandoffResult } from "./WorktreeHandoff";
import { loadWebLocale, setWebLocaleForTest } from "../i18n/index.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const handoff = { worktreePath: "/repo/topic", branch: "feature", baseRef: "main", startedFromOrigin: false, setupScript: { status: "no-script" }, continuation: { status: "not-requested" }, note: null } as const;

let unmount: (() => Promise<void>) | null = null;
afterEach(async () => { await unmount?.(); unmount = null; setWebLocaleForTest(null); useWorktreeHandoffFeedback.getState().dismiss(); });

async function render(element: React.ReactElement) {
  const node = document.createElement("div"); document.body.append(node);
  const root = createRoot(node);
  await act(async () => root.render(element));
  unmount = async () => { await act(async () => root.unmount()); node.remove(); };
  return node;
}
const row = (node: HTMLElement) => node.querySelector<HTMLButtonElement>("[data-worktree-handoff-row]")!;
async function type(input: HTMLInputElement, value: string) {
  await act(async () => { Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, value); input.dispatchEvent(new Event("input", { bubbles: true })); });
}

it("is a details row whose branch form opens under it, and hands the thread to a worktree after an owner refusal", async () => {
  const command = vi.fn().mockResolvedValueOnce({ ok: false, error: { message: "Update GOAT 2 on Studio" } }).mockResolvedValueOnce({ ok: true, value: { worktreeHandoff: handoff } });
  const onComplete = vi.fn();
  const node = await render(<WorktreeHandoff threadId="remote-key" command={command} onComplete={onComplete} />);
  // A row, not a <details> disclosure: no form until it is opened.
  expect(node.querySelector("details")).toBeNull();
  expect(row(node).textContent).toBe("Create worktree for this thread");
  expect(row(node).getAttribute("aria-expanded")).toBe("false");
  expect(node.querySelector("form")).toBeNull();
  await act(async () => row(node).click());
  expect(row(node).getAttribute("aria-expanded")).toBe("true");
  const form = node.querySelector("form")!;
  expect(row(node).getAttribute("aria-controls")).toBe(form.id);
  await type(node.querySelector("input")!, "feature");
  await act(async () => form.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true })));
  expect(node.querySelector('[role="alert"]')?.textContent).toContain("Update GOAT 2 on Studio");
  expect(command).toHaveBeenCalledWith({ type: "handoff_worktree", threadId: "remote-key", branch: "feature" });
  await act(async () => form.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true })));
  expect(onComplete).toHaveBeenCalledWith(handoff);
});

it("Escape folds the form back into its row and keeps the key from the details card", async () => {
  const node = await render(<WorktreeHandoff threadId="t" command={async () => ({ ok: true })} onComplete={() => {}} />);
  const outer = vi.fn();
  // The details popover listens above the React root.
  document.body.addEventListener("keydown", outer);
  await act(async () => row(node).click());
  const input = node.querySelector("input")!;
  await act(async () => { input.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true })); });
  expect(node.querySelector("form")).toBeNull();
  expect(document.activeElement).toBe(row(node));
  expect(outer).not.toHaveBeenCalled();
  document.body.removeEventListener("keydown", outer);
});

it("renders the handoff controls in the selected language", async () => {
  await loadWebLocale("ko"); setWebLocaleForTest("ko");
  const node = await render(<WorktreeHandoff threadId="t" command={async () => ({ ok: true })} onComplete={() => {}} />);
  expect(node.textContent).toContain("이 스레드의 워크트리 만들기");
  await act(async () => row(node).click());
  expect(node.textContent).toContain("새 브랜치");
});

it("offers the handoff only for an idle, unarchived thread in its workspace's own folder", () => {
  const card = { workspace: { mode: "local", root: "/repo", worktreePath: null, branch: "main", baseRef: null, managed: false, preparation: null }, archivedAt: null, fenced: null, status: "idle", activeRunId: null, appliedSeq: 3 } as unknown as ThreadCard;
  expect(threadOffersWorktreeHandoff(card)).toBe(true);
  expect(threadOffersWorktreeHandoff(null)).toBe(false);
  expect(threadOffersWorktreeHandoff({ ...card, workspace: null } as unknown as ThreadCard)).toBe(false);
  expect(threadOffersWorktreeHandoff({ ...card, workspace: { ...card.workspace!, mode: "worktree", worktreePath: "/repo/wt" } } as ThreadCard)).toBe(false);
  expect(threadOffersWorktreeHandoff({ ...card, archivedAt: "2026-12-12T00:00:00Z" } as ThreadCard)).toBe(false);
  expect(threadOffersWorktreeHandoff({ ...card, status: "running" } as ThreadCard)).toBe(false);
  expect(threadOffersWorktreeHandoff({ ...card, activeRunId: "run-1" } as ThreadCard)).toBe(false);
  // A fenced thread runs nothing, whatever its card last said (as the composer column treated it).
  expect(threadOffersWorktreeHandoff({ ...card, status: "running", fenced: { reason: "log write failed" } } as unknown as ThreadCard)).toBe(true);
});

it("keeps the last result per thread until it is dismissed, with a failed setup script as an alert", async () => {
  useWorktreeHandoffFeedback.getState().show("t-1", handoff as never);
  expect(useWorktreeHandoffFeedback.getState().feedback).toEqual({ threadId: "t-1", result: handoff });
  const failed = { ...handoff, setupScript: { status: "completed", scriptName: "pnpm install", exitCode: 1, outputTail: "boom" } };
  const onDismiss = vi.fn();
  const node = await render(<WorktreeHandoffResult result={failed as never} onDismiss={onDismiss} />);
  const alert = node.querySelector('[role="alert"]')!;
  expect(alert.textContent).toContain("Worktree created.");
  expect(alert.textContent).toContain("The setup script failed.");
  expect(alert.textContent).toContain("boom");
  // A drawn close icon, not a "×" character.
  const dismiss = node.querySelector<HTMLButtonElement>('button[aria-label="Dismiss"]')!;
  expect(dismiss.textContent).toBe("");
  expect(dismiss.querySelector("svg")).not.toBeNull();
  await act(async () => dismiss.click());
  expect(onDismiss).toHaveBeenCalled();
  useWorktreeHandoffFeedback.getState().dismiss();
  expect(useWorktreeHandoffFeedback.getState().feedback).toBeNull();
});
