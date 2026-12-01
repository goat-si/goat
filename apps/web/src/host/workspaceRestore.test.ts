import { expect, it } from "vitest";
import { HostClient } from "./client";
import { FakeHost } from "./fakeHost";
import { demoWorld } from "./demoWorld";
import { memoryStorage } from "./outbox";

it("sends the status read and restore command with correlation ids", async () => {
  const host = new FakeHost(demoWorld(), { connect: "open" });
  const client = new HostClient(host, { outbox: memoryStorage(), cache: null, demo: "test" });
  await new Promise(resolve => setTimeout(resolve, 5));
  expect(await client.getThreadWorkspaceStatus("thread-1")).toMatchObject({ ok: false, error: { reason: "not_available" } });
  expect(await client.restoreThreadWorkspace("thread-1", "fresh")).toMatchObject({ ok: false, error: { reason: "not_available" } });
  expect(host.received.filter(frame => frame.type === "get_thread_workspace_status" || frame.type === "restore_thread_workspace")).toEqual([
    expect.objectContaining({ type: "get_thread_workspace_status", threadId: "thread-1", reqId: expect.any(String), clientRequestId: expect.any(String) }),
    expect.objectContaining({ type: "restore_thread_workspace", threadId: "thread-1", mode: "fresh", reqId: expect.any(String), clientRequestId: expect.any(String) }),
  ]);
  client.close();
});
