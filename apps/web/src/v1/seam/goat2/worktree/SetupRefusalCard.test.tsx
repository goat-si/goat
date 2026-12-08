// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { setWebLocaleForTest } from "../../../../i18n/index.ts";
import { SetupRefusalCard } from "./SetupRefusalCard.tsx";
import { SetupRefusalPrompt, setupRefusalActions } from "./setupRefusalContext.tsx";
import { setupApproveAvailable, setupCancelAvailable } from "../../../../threads/setupRetry.ts";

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

it("offers Approve & Run with the full digest and a disclosure that the preview is not the approved content", async () => {
  Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { configurable: true, value: true });
  const node = document.createElement("div");
  document.body.append(node);
  const root = createRoot(node);
  let reject!: (error: Error) => void;
  const approve = vi.fn(() => new Promise<void>((_, fail) => { reject = fail; }));
  const skip = vi.fn().mockResolvedValue(undefined), cancel = vi.fn().mockResolvedValue(undefined);
  const digest = "abcdef012345" + "0".repeat(52);
  act(() => root.render(<SetupRefusalPrompt actions={{ refusal: { name: "setup", command: "***", digest, kind: "setup_script" }, runId: "run", approve, skip, cancel }} />));
  expect(node.querySelector("[data-setup-digest]")?.textContent).toBe(digest);
  expect(node.textContent).toContain("Approving covers the full script or hook file with this SHA-256");
  const buttons = [...node.querySelectorAll("button")];
  expect(buttons.map((button) => button.textContent)).toEqual(["Approve & Run", "Start without setup", "Delete thread"]);
  act(() => buttons[0]!.click());
  expect(approve).toHaveBeenCalledOnce();
  expect(buttons.every((button) => button.disabled)).toBe(true);
  // A script changed after the card was drawn: the host refuses, the card stays with the reason and the choices.
  await act(async () => reject(new Error("The script changed after it was shown")));
  expect(node.querySelector('[role="alert"]')?.textContent).toContain("changed after it was shown");
  expect(buttons.every((button) => !button.disabled)).toBe(true);
  expect(skip).not.toHaveBeenCalled();
  act(() => root.unmount());
});

it("shows a Git hook refusal without a skip choice", () => {
  Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { configurable: true, value: true });
  const node = document.createElement("div");
  document.body.append(node);
  const root = createRoot(node);
  const digest = "b".repeat(64);
  act(() => root.render(<SetupRefusalPrompt actions={{ refusal: { name: "post-checkout", command: "/repo/.git/hooks/post-checkout", digest, kind: "worktree_hook" }, runId: "run", approve: vi.fn(), skip: vi.fn(), cancel: vi.fn() }} />));
  expect(node.querySelector("h3")?.textContent).toBe("Git hook requires approval");
  expect(node.textContent).toContain("/repo/.git/hooks/post-checkout");
  expect([...node.querySelectorAll("button")].map((button) => button.textContent)).toEqual(["Approve & Run", "Delete thread"]);
  act(() => root.unmount());
});

it("offers Approve & Run for a Git hook on another machine only when the connected host forwards it", async () => {
  Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { configurable: true, value: true });
  const node = document.createElement("div");
  document.body.append(node);
  const root = createRoot(node);
  const digest = "cd".repeat(32);
  const refusal = { name: "post-checkout", command: ".vite-hooks/_/post-checkout", digest, kind: "worktree_hook" as const };
  const approve = vi.fn().mockResolvedValue(undefined);
  const machine = { nodeId: "mbp-hub", name: "Hub" };
  const render = (worktreeScripts: boolean) => {
    const available = setupApproveAvailable({ machine }, { remoteLocked: false, remoteWorktreeScripts: worktreeScripts });
    const actions = setupRefusalActions(refusal, "prep-1", "prep-1", { approve: available ? approve : null, skip: vi.fn(), cancel: null });
    act(() => root.render(<SetupRefusalPrompt actions={actions} />));
  };
  // An older connected host: the existing guidance, the short digest, and no button that cannot work.
  render(false);
  expect(node.textContent).toContain("Open this thread on its host machine to review and approve the hook.");
  expect(node.querySelector("[data-setup-digest]")?.textContent).toBe(digest.slice(0, 12));
  expect(node.querySelectorAll("button")).toHaveLength(0);
  // A host that forwards it: the full digest the owner records, and Approve & Run for this exact refusal.
  render(true);
  expect(node.querySelector("[data-setup-digest]")?.textContent).toBe(digest);
  expect(node.textContent).not.toContain("Open this thread on its host machine");
  const buttons = [...node.querySelectorAll("button")];
  expect(buttons.map((button) => button.textContent)).toEqual(["Approve & Run"]);
  await act(async () => buttons[0]!.click());
  expect(approve).toHaveBeenCalledWith("prep-1", digest);
  act(() => root.unmount());
});

it("decides Approve & Run from the thread's machine and the connected host", () => {
  const machine = { nodeId: "mbp-hub", name: "Hub" };
  expect(setupApproveAvailable({}, { remoteLocked: false, remoteWorktreeScripts: false })).toBe(true);
  expect(setupApproveAvailable({ machine: null }, { remoteLocked: false, remoteWorktreeScripts: false })).toBe(true);
  expect(setupApproveAvailable({ machine }, { remoteLocked: false, remoteWorktreeScripts: false })).toBe(false);
  expect(setupApproveAvailable({ machine }, { remoteLocked: false, remoteWorktreeScripts: true })).toBe(true);
  // A host that cannot command the remote thread at all keeps it read-only.
  expect(setupApproveAvailable({ machine }, { remoteLocked: true, remoteWorktreeScripts: true })).toBe(false);
});

it("offers Delete thread on a remote refusal only when the connected host forwards delete to its machine", async () => {
  Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { configurable: true, value: true });
  const node = document.createElement("div");
  document.body.append(node);
  const root = createRoot(node);
  const digest = "ef".repeat(32);
  const refusal = { name: "post-checkout", command: ".vite-hooks/_/post-checkout", digest, kind: "worktree_hook" as const };
  const machine = { nodeId: "mbp-hub", name: "Hub" };
  const cancel = vi.fn().mockResolvedValue(undefined);
  const approve = vi.fn().mockResolvedValue(undefined);
  const render = (remoteDeleteArchive: boolean) => {
    const canCancel = setupCancelAvailable({ machine }, { canDelete: true, remoteDeleteArchive });
    const actions = setupRefusalActions(refusal, "prep-1", "prep-1", { approve, skip: null, cancel: canCancel ? cancel : null });
    act(() => root.render(<SetupRefusalPrompt actions={actions} />));
  };
  render(false);
  expect([...node.querySelectorAll("button")].map((button) => button.textContent)).toEqual(["Approve & Run"]);
  render(true);
  const buttons = [...node.querySelectorAll("button")];
  expect(buttons.map((button) => button.textContent)).toEqual(["Approve & Run", "Delete thread"]);
  await act(async () => buttons[1]!.click());
  expect(cancel).toHaveBeenCalledWith("prep-1");
  expect(approve).not.toHaveBeenCalled();
  act(() => root.unmount());
});

it("decides Delete thread from the thread's machine, the delete handler and the connected host", () => {
  const machine = { nodeId: "mbp-hub", name: "Hub" };
  expect(setupCancelAvailable({}, { canDelete: true, remoteDeleteArchive: false })).toBe(true);
  expect(setupCancelAvailable({}, { canDelete: false, remoteDeleteArchive: true })).toBe(false);
  expect(setupCancelAvailable({ machine }, { canDelete: true, remoteDeleteArchive: false })).toBe(false);
  expect(setupCancelAvailable({ machine }, { canDelete: true, remoteDeleteArchive: true })).toBe(true);
  expect(setupCancelAvailable({ machine }, { canDelete: false, remoteDeleteArchive: true })).toBe(false);
});
