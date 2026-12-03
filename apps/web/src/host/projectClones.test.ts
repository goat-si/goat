import { describe, expect, it } from "vitest";
import { FakeHost } from "./fakeHost.ts";
import { HostClient } from "./client.ts";
import { memoryStorage } from "./outbox.ts";
import { demoWorld } from "./demoWorld.ts";

const tick = (ms = 0) => new Promise((resolve) => setTimeout(resolve, ms));
const setup = () => {
  const fake = new FakeHost(demoWorld(), { connect: "open", runStepMs: 5 });
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
  return { fake, client };
};

describe("project clone feed and commands", () => {
  it("shares snapshots, ignores stale frames, and sends clone and cancel commands", async () => {
    const { client, fake } = setup();
    await tick(5);
    const seen: unknown[] = [];
    const stop = client.watchProjectClones((feed) => seen.push(feed));
    await tick(5);
    expect(seen.at(-1)).toEqual({ clones: [], unavailable: null });
    const hidden = fake as unknown as { projectCloneSubs: Set<string>; emit: (frame: unknown) => void };
    const [subId] = [...hidden.projectCloneSubs];
    hidden.emit({ type: "project_clones", subId: "stale", clones: [] });
    await tick(5);
    expect(seen).toHaveLength(1);
    const late: unknown[] = [];
    const stopLate = client.watchProjectClones((feed) => late.push(feed));
    expect(late).toEqual([{ clones: [], unavailable: null }]);
    hidden.emit({ type: "error", subId, code: "not_available", message: "unavailable" });
    await tick(5);
    expect(seen.at(-1)).toEqual({ clones: [], unavailable: "unavailable" });
    expect((await client.cloneProject({ remoteUrl: "https://example.test/a", destinationPath: "/a" })).error?.reason).toBe("not_available");
    expect((await client.cancelProjectClone("clone-1")).error?.reason).toBe("not_available");
    expect(fake.received.some((frame) => frame.type === "clone_project")).toBe(true);
    expect(fake.received.some((frame) => frame.type === "cancel_project_clone" && frame.cloneId === "clone-1")).toBe(true);
    stopLate();
    stop();
  });
});
