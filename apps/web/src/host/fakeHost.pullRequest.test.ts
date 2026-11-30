// P3-G S4a: the demo host matches the host for a refused pull request subscription.
import { expect, it } from "vitest";
import { demoWorld } from "./demoWorld.ts";
import { FakeHost } from "./fakeHost.ts";
import type { ClientFrame, HostFrame } from "./wire.ts";

const tick = () => new Promise((resolve) => setTimeout(resolve, 0));

it("a refused pull request subscription replaces the stream its subId named", async () => {
  const host = new FakeHost(demoWorld(), { runStepMs: 60_000 });
  const frames: HostFrame[] = [];
  host.onFrame((frame) => frames.push(frame));
  await tick();
  host.send({ type: "subscribe_cards", subId: "s" } as ClientFrame);
  await tick();
  expect(frames.some((f) => "subId" in f && f.subId === "s" && f.type !== "error")).toBe(true);
  host.send({ type: "subscribe_pull_request", subId: "s", threadId: "t-copy", pullRequest: { host: "github.com", repository: "a/b", number: 1 } } as ClientFrame);
  await tick();
  const refused = frames.at(-1)!;
  expect(refused).toMatchObject({ type: "error", subId: "s", code: "not_available" });
  const before = frames.length;
  host.send({ type: "send_input", reqId: "r1", clientRequestId: "c1", threadId: "t-copy", text: "hi", mode: "steer" } as unknown as ClientFrame);
  await new Promise((resolve) => setTimeout(resolve, 20));
  expect(frames.slice(before).filter((f) => "subId" in f && f.subId === "s")).toEqual([]);
  expect(frames.slice(before).some((f) => f.type === "command_result")).toBe(true);
});

 it("refuses all pull request writes with the fixed error", async () => {
  const host = new FakeHost(demoWorld(), { runStepMs: 60_000 });
  const frames: HostFrame[] = [];
  host.onFrame((frame) => frames.push(frame));
  await tick();
  for (const type of ["pr_link", "pr_unlink", "pr_link_many", "pr_unlink_many"]) {
    const input = type.endsWith("_many") ? { pullRequests: ["https://github.com/a/b/pull/1"] } : { pullRequest: "https://github.com/a/b/pull/1" };
    host.send({ type, reqId: type, clientRequestId: "same", threadId: "t-copy", ...input } as ClientFrame);
  }
  await tick();
  for (const type of ["pr_link", "pr_unlink", "pr_link_many", "pr_unlink_many"]) {
    expect(frames.find((f) => f.type === "command_result" && f.reqId === type)).toMatchObject({ type: "command_result", error: { reason: "not_available", message: "pull requests are not available yet" } });
  }
});
