import { expect, it, vi } from "vitest";
import { createWorktreeInventory, removeInventoryWorktree, type InventoryClient } from "./worktreeInventory";

const unavailable = { type: "command_result" as const, reqId: "r", ok: false, error: { code: "unavailable" as const, reason: "not_available", message: "Unavailable", retryable: false } };
const inventory = { worktrees: [], snapshots: [], truncated: false };
const success = { type: "command_result" as const, reqId: "r", ok: true, value: { worktreeInventory: inventory } };

it("loads on mount and refreshes only on demand", async () => {
  const list = vi.fn().mockResolvedValueOnce(unavailable).mockResolvedValue(success);
  const client: InventoryClient = { listWorktrees: list, removeWorktree: async () => unavailable };
  const store = createWorktreeInventory(client, "/repo");
  const stop = store.subscribe(() => {});
  await vi.waitFor(() => expect(store.getSnapshot()).toEqual({ status: "unavailable" }));
  expect(list).toHaveBeenCalledTimes(1);
  await store.refresh();
  expect(store.getSnapshot()).toEqual({ status: "ready", inventory });
  expect(list).toHaveBeenCalledWith({ repo: "/repo" });
  stop();
});

it("exposes typed refusals and does not hide malformed successes", async () => {
  const client: InventoryClient = { listWorktrees: async () => success, removeWorktree: async () => ({ ...unavailable, error: { ...unavailable.error, reason: "unsaved_work" } }) };
  expect(await removeInventoryWorktree(client, { path: "/dirty" })).toMatchObject({ ok: false, reason: "unsaved_work" });
  await expect(removeInventoryWorktree({ ...client, removeWorktree: async () => success }, { threadId: "t" })).rejects.toThrow("no worktree removal result");
});

it("does not publish an older request after a newer refresh", async () => {
  let resolveOld: ((value: typeof success) => void) | undefined;
  const list = vi.fn().mockImplementationOnce(() => new Promise(resolve => { resolveOld = resolve; })).mockResolvedValue(unavailable);
  const store = createWorktreeInventory({ listWorktrees: list, removeWorktree: async () => unavailable });
  const stop = store.subscribe(() => {});
  await store.refresh();
  resolveOld?.(success);
  await Promise.resolve();
  expect(store.getSnapshot()).toEqual({ status: "unavailable" });
  stop();
});
