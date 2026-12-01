import { describe, expect, it } from "vitest";
import { demoWorld } from "./demoWorld.ts";
import { FakeHost } from "./fakeHost.ts";
import type { ClientFrame, HostFrame } from "./wire.ts";

describe("provider workspace refresh", () => {
  it("reserves the key, retries the read and conflicts on a different cwd", async () => {
    const host = new FakeHost(demoWorld());
    const frames: HostFrame[] = [];
    host.onFrame((frame) => frames.push(frame));
    await new Promise((resolve) => setTimeout(resolve, 5));
    const send = (reqId: string, cwd: string) => host.send({ type: "refresh_provider_workspace", reqId, clientRequestId: "key", providerInstanceId: "codex", cwd } as ClientFrame);
    send("one", "/one");
    send("two", "/one");
    send("three", "/two");
    await new Promise((resolve) => setTimeout(resolve, 5));
    const results = frames.filter((f) => f.type === "command_result");
    expect(results.map((r) => r.ok ? "ok" : r.error?.reason)).toEqual(["not_available", "not_available", "idempotency_conflict"]);
    host.close();
  });
});
