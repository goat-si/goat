// The demo host matches the host (goat2-host-ws ws/mod.rs: a refused subscribe_pull_request removes its subId) when a
// pull request subscription reuses the subId of a live stream: the refusal ends that stream.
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
  host.send({ type: "subscribe_cards", subId: "s", after: null });
  await tick();
  expect(frames.some((f) => "subId" in f && f.subId === "s" && f.type !== "error")).toBe(true);
  host.send({ type: "subscribe_pull_request", subId: "s", cwd: "/demo/web-dashboard", threadId: "t-copy", pullRequest: { host: "github.com", repository: "a/b", number: 1 } } as ClientFrame);
  await tick();
  expect(frames.at(-1)).toMatchObject({ type: "error", subId: "s", code: "not_available" });
  const before = frames.length;
  host.send({ type: "send_input", reqId: "r1", clientRequestId: "c1", threadId: "t-copy", text: "hi", mode: "steer" } as unknown as ClientFrame);
  await new Promise((resolve) => setTimeout(resolve, 20));
  expect(frames.slice(before).some((f) => f.type === "command_result")).toBe(true);
  expect(frames.slice(before).filter((f) => "subId" in f && f.subId === "s")).toEqual([]);
});
