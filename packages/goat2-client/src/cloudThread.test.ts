import { describe, expect, it } from "vitest";
import { cloudThread, cloudThreadKey, cloudThreadKeyParts, type CloudThread, type CloudThreadMarks } from "./cloudThread.ts";
import { openSharedGolden } from "./testing/sharedGolden.test-utils.ts";

interface Case { readonly name: string; readonly session: Parameters<typeof cloudThread>[0]; readonly nodeId: string | null; readonly marks: CloudThreadMarks; readonly expect: CloudThread }
const { value: { cases } } = await openSharedGolden<{ readonly cases: readonly Case[] }>("tests/fixtures/cloud-threads.json");

describe("a cloud session as a row among the threads", () => {
  it.each(cases.map((entry) => [entry.name, entry] as const))("%s", (_name, entry) => {
    expect(cloudThread(entry.session, entry.nodeId, entry.marks)).toEqual(entry.expect);
  });

  it("reads its own keys and no other", () => {
    expect(cloudThreadKeyParts(cloudThreadKey(null, "s-1"))).toEqual({ nodeId: null, sessionId: "s-1" });
    expect(cloudThreadKeyParts(cloudThreadKey("node-1", "s-1"))).toEqual({ nodeId: "node-1", sessionId: "s-1" });
    for (const key of ["thr_1", "external-job:1", "cloud:", "cloud:local", "cloud:local:"]) expect(cloudThreadKeyParts(key)).toBeNull();
  });
});
