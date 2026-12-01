import { expect, it } from "vitest";
import { HostClient } from "./client";
import { FakeHost } from "./fakeHost";
import { demoWorld } from "./demoWorld";
import { memoryStorage } from "./outbox";

it("sends inventory reads and keyed removal frames", async () => {
  const host = new FakeHost(demoWorld(), { connect: "open" });
  const client = new HostClient(host, { outbox: memoryStorage(), cache: null, demo: "test" });
  await new Promise(resolve => setTimeout(resolve, 5));
  expect(await client.listWorktrees({ repo: "/repo" })).toMatchObject({ ok: false, error: { reason: "not_available" } });
  expect(await client.removeWorktree({ threadId: "t" }, { force: true, deleteBranch: true })).toMatchObject({ ok: false, error: { reason: "not_available" } });
  expect(host.received.filter(f => f.type === "list_worktrees" || f.type === "remove_worktree")).toEqual([
    expect.objectContaining({ type: "list_worktrees", repo: "/repo", reqId: expect.any(String), clientRequestId: expect.any(String) }),
    expect.objectContaining({ type: "remove_worktree", threadId: "t", force: true, deleteBranch: true, reqId: expect.any(String), clientRequestId: expect.any(String) }),
  ]);
  client.close();
});

it("serves the dedicated scene, protects busy, main and unsaved work, and rescans reads", async () => {
  const host = new FakeHost(demoWorld(), { connect: "open" });
  host.enableWorktreeInventoryScene();
  const client = new HostClient(host, { outbox: memoryStorage(), cache: null, demo: "test" });
  await new Promise(resolve => setTimeout(resolve, 5));
  const read = () => client.command({ type: "list_worktrees" }, "read-key");
  const initial = await read();
  expect(initial.value?.worktreeInventory?.worktrees).toHaveLength(6);
  expect(initial.value?.worktreeInventory?.snapshots).toHaveLength(2);
  expect(await client.listWorktrees({ repo: "/other" })).toMatchObject({ ok: false, error: { reason: "invalid_request" } });
  expect(await client.removeWorktree({ path: "/demo/project" }, { force: true })).toMatchObject({ ok: false, error: { reason: "main_checkout" } });
  expect(await client.removeWorktree({ threadId: "t-busy" }, { force: true })).toMatchObject({ ok: false, error: { reason: "busy" } });
  expect(await client.removeWorktree({ path: "/demo/project/dirty" })).toMatchObject({ ok: false, error: { reason: "unsaved_work" } });
  expect(await client.removeWorktree({ path: "/demo/project/dirty" }, { force: true })).toMatchObject({ ok: true, value: { worktreeRemoval: { removed: true } } });
  expect((await read()).value?.worktreeInventory?.worktrees).toHaveLength(5);
  expect(await client.removeWorktree({ path: "/demo/project/dirty" })).toMatchObject({ ok: false, error: { reason: "not_a_worktree" } });
  client.close();
});
