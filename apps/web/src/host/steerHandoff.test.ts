import { describe, expect, it } from "vitest";
import type { QueuedInput } from "@goat2/contracts-rs";
import type { SteeringInput } from "./deriveThread.ts";
import { newSteerHandoffSeen, splitSteerHandoff, STEER_HANDOFF_GRACE_MS } from "./steerHandoff.ts";

const queued = (inputId: string, mode: QueuedInput["mode"] = "steer"): QueuedInput => ({ inputId, text: inputId, mode, source: { kind: "user" } });
const accepted = (q: QueuedInput): SteeringInput => ({ ...q, clientRequestId: "c-" + q.inputId, hasClientRequestId: true, at: "", phase: "accepted" });

describe("splitSteerHandoff", () => {
  it("holds a steer that arrives live out of the banner until the grace ends", () => {
    const seen = newSteerHandoffSeen();
    splitSteerHandoff(seen, "t", [], [], true, 1000);
    const s = queued("s");
    const during = splitSteerHandoff(seen, "t", [s], [accepted(s)], true, 1000);
    expect(during.queued).toEqual([]);
    expect(during.steering.map((x) => x.inputId)).toEqual(["s"]);
    expect(during.nextExpiry).toBe(1000 + STEER_HANDOFF_GRACE_MS);
    const after = splitSteerHandoff(seen, "t", [s], [accepted(s)], true, 1000 + STEER_HANDOFF_GRACE_MS);
    expect(after.queued).toEqual([s]);
    expect(after.steering).toEqual([]);
    expect(after.nextExpiry).toBeNull();
  });

  it("leaves a queued message promoted to steer in the banner (it was already there)", () => {
    const seen = newSteerHandoffSeen();
    const followup = queued("q", "followup");
    splitSteerHandoff(seen, "t", [followup], [], true, 1000);
    const promoted = { ...followup, mode: "steer" };
    const split = splitSteerHandoff(seen, "t", [promoted], [accepted(promoted)], true, 1010);
    expect(split.queued).toEqual([promoted]);
    expect(split.steering).toEqual([]);
  });

  it("treats steers present when the thread opens or before it caught up as queued", () => {
    const seen = newSteerHandoffSeen();
    const s = queued("s");
    expect(splitSteerHandoff(seen, "t", [s], [accepted(s)], true, 1000).queued).toEqual([s]);
    const r = queued("r");
    expect(splitSteerHandoff(seen, "u", [], [], false, 1000).queued).toEqual([]);
    expect(splitSteerHandoff(seen, "u", [r], [accepted(r)], false, 1001).queued).toEqual([r]);
  });

  it("always shows a steer in flight to the engine and keeps the same list while nothing changes", () => {
    const seen = newSteerHandoffSeen();
    const sending: SteeringInput = { ...accepted(queued("s")), phase: "sending" };
    const first = splitSteerHandoff(seen, "t", [], [sending], true, 1000);
    const again = splitSteerHandoff(seen, "t", [], [sending], true, 999_999);
    expect(first.steering).toEqual([sending]);
    expect(again.steering).toBe(first.steering);
  });
});

