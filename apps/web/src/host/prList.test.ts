import { expect, it } from "vitest";
import { FakeHost } from "./fakeHost.ts";
import { demoWorld } from "./demoWorld.ts";
import type { ClientFrame, HostFrame } from "./wire.ts";

it("serves a configured repository list and retains its scope for empty results", async () => {
  const world = demoWorld();
  world.forgePullRequests = { host: "github.com", repository: "fixture/repo", items: [] };
  const host = new FakeHost(world);
  const frames: HostFrame[] = [];
  host.onFrame((frame) => frames.push(frame));
  await new Promise((resolve) => setTimeout(resolve, 5));
  host.send({ type: "pull_request_list", reqId: "r", clientRequestId: "c", cwd: "/repo", state: "all", involvement: "all", limit: 20 } as ClientFrame);
  await new Promise((resolve) => setTimeout(resolve, 5));
  const reply = frames.find((frame) => frame.type === "command_result" && frame.reqId === "r");
  expect(reply).toMatchObject({ ok: true, value: { pullRequestList: { scopeId: expect.stringMatching(/^fake:[0-9a-f]{8}$/), items: [] } } });
  host.send({ type: "git_status", reqId: "git", clientRequestId: "git", cwd: "/repo" } as ClientFrame);
  await new Promise((resolve) => setTimeout(resolve, 5));
  expect(frames.find((frame) => frame.type === "command_result" && frame.reqId === "git")).toMatchObject({ ok: false, error: { reason: "not_available" } });
  host.close();
});
