// The Pool's brain shared by the web, the desktop tray and the phone (W2-Pool Step 3, host_status.poolBrain).
import { describe, expect, it } from "vitest";
import type { PoolBrainStatus } from "@goat2/contracts-rs";
import {
  MAX_DISMISSED_FAILOVERS,
  addDismissedFailover,
  parseDismissedFailovers,
  visibleFailover,
} from "./poolBrain.ts";

describe("failover dismissals", () => {
  it("parses only string lists, keeps the newest ids, and hides only the dismissed failover", () => {
    expect(parseDismissedFailovers(null)).toEqual([]);
    expect(parseDismissedFailovers("{")).toEqual([]);
    expect(parseDismissedFailovers('{"a":1}')).toEqual([]);
    expect(parseDismissedFailovers('["a",2,"b"]')).toEqual(["a", "b"]);
    let ids: readonly string[] = [];
    for (let i = 0; i < MAX_DISMISSED_FAILOVERS + 2; i++) ids = addDismissedFailover(ids, "id-" + i);
    expect(ids).toHaveLength(MAX_DISMISSED_FAILOVERS);
    expect(ids[0]).toBe("id-2");
    expect(addDismissedFailover(ids, "id-5")).toBe(ids);
    const brain: PoolBrainStatus = { machine: "m-b", failover: { id: "m-home:7", sleepingMachine: "m-home", answeredBy: "m-b" } };
    expect(visibleFailover(brain, [])).toEqual(brain.failover);
    expect(visibleFailover(brain, ["m-home:7"])).toBeNull();
    // The next lease is a new failover and shows again.
    expect(visibleFailover({ ...brain, failover: { ...brain.failover!, id: "m-home:8" } }, ["m-home:7"])?.id).toBe("m-home:8");
    expect(visibleFailover(null, [])).toBeNull();
  });
});
