import { expect, it } from "vitest";
import { FakeHost } from "./fakeHost.ts";
import { demoWorld } from "./demoWorld.ts";
import type { ClientFrame, HostFrame } from "./wire.ts";

it("handles local machine commands and refuses unknown machines", async () => {
  const host = new FakeHost(demoWorld(), { now: () => "2026-01-01T00:00:00Z" });
  const frames: HostFrame[] = [];
  host.onFrame((frame) => frames.push(frame));
  await new Promise((resolve) => setTimeout(resolve, 5));
  const local = { nodeId: "demo-local", name: "This device" };
  host.send({ type: "open_machine", reqId: "o", clientRequestId: "open-local", machine: local } as unknown as ClientFrame);
  host.send({ type: "set_machine_interest", reqId: "i", clientRequestId: "interest-local", machine: local, level: "visible" } as unknown as ClientFrame);
  host.send({ type: "open_machine", reqId: "r", clientRequestId: "open-remote", machine: { nodeId: "remote", name: "Remote" } } as unknown as ClientFrame);
  host.send({ type: "start_thread", reqId: "s", clientRequestId: "start-remote", kind: "user", machine: { nodeId: "remote", name: "Remote" } } as unknown as ClientFrame);
  await new Promise((resolve) => setTimeout(resolve, 5));
  const results = frames.filter((frame) => frame.type === "command_result");
  expect(results.find((frame) => frame.reqId === "o")?.ok).toBe(true);
  expect(results.find((frame) => frame.reqId === "i")?.ok).toBe(true);
  expect(results.find((frame) => frame.reqId === "r")?.error?.reason).toBe("not_available");
  expect(results.find((frame) => frame.reqId === "s")?.error?.reason).toBe("not_available");
  host.close();
});

it("replays machine refusals and detects changed arguments", async () => {
  const host = new FakeHost(demoWorld(), { now: () => "2026-01-01T00:00:00Z" });
  const frames: HostFrame[] = [];
  host.onFrame((frame) => frames.push(frame));
  await new Promise((resolve) => setTimeout(resolve, 5));
  for (const type of ["open_machine", "set_machine_interest", "start_thread"]) {
    const command = { type, reqId: `${type}-first`, clientRequestId: type, machine: { nodeId: "remote", name: "Remote" }, ...(type === "set_machine_interest" ? { level: "visible" } : {}), ...(type === "start_thread" ? { kind: "user" } : {}) };
    host.send(command as ClientFrame);
    host.send({ ...command, reqId: `${type}-same` } as ClientFrame);
    host.send({ ...command, reqId: `${type}-different`, machine: { nodeId: "remote", name: "sentinel-secret" } } as ClientFrame);
  }
  await new Promise((resolve) => setTimeout(resolve, 5));
  const results = frames.filter((frame) => frame.type === "command_result");
  for (const type of ["open_machine", "set_machine_interest", "start_thread"]) {
    const first = results.find((frame) => frame.reqId === `${type}-first`);
    const same = results.find((frame) => frame.reqId === `${type}-same`);
    const different = results.find((frame) => frame.reqId === `${type}-different`);
    expect(first?.error?.reason).toBe("not_available");
    expect(same?.error).toEqual(first?.error);
    expect(same?.value).toBeUndefined();
    expect(different?.error?.reason).toBe("idempotency_conflict");
    expect(JSON.stringify(different)).not.toContain("sentinel-secret");
  }
  host.close();
});
