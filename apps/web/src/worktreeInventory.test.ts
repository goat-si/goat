import { expect, it, vi } from "vitest";
import { cleanInventoryBuildArtifacts, createWorktreeInventory, removeInventoryWorktree, type InventoryClient } from "./worktreeInventory";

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

it("cleans build output with typed refusals and refuses a host without the command", async () => {
  const cleanup = { removed: ["target"], bytesFreed: 2048, notes: [] };
  const clean = vi.fn().mockResolvedValueOnce({ ...unavailable, error: { ...unavailable.error, code: "conflict" as const, reason: "busy", message: "A thread is using this worktree." } })
    .mockResolvedValueOnce({ ...unavailable, error: { ...unavailable.error, reason: "disk_gone", message: "Disk went away" } })
    .mockResolvedValueOnce({ ...success, value: { worktreeBuildArtifactsCleanup: cleanup } })
    .mockResolvedValueOnce(success);
  const client: InventoryClient = { listWorktrees: async () => success, removeWorktree: async () => unavailable, cleanWorktreeBuildArtifacts: clean };
  expect(await cleanInventoryBuildArtifacts(client, "/wt")).toMatchObject({ ok: false, reason: "busy" });
  expect(await cleanInventoryBuildArtifacts(client, "/wt")).toMatchObject({ ok: false, reason: "other", error: { message: "Disk went away" } });
  expect(await cleanInventoryBuildArtifacts(client, "/wt")).toEqual({ ok: true, value: cleanup });
  await expect(cleanInventoryBuildArtifacts(client, "/wt")).rejects.toThrow("no build output cleanup result");
  expect(clean).toHaveBeenCalledWith("/wt");
  await expect(cleanInventoryBuildArtifacts({ listWorktrees: async () => success, removeWorktree: async () => unavailable }, "/wt")).rejects.toThrow("cannot clean build output");
});

