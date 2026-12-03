import { describe, expect, it } from "vitest";
import { Outbox, type OutboxStorage } from "./outbox.ts";
import { readSendTrace, recordSendTrace, sendTraceDigest } from "./sendTrace.ts";

describe("send diagnostics", () => {
  it("records persistence and target gates in order without message content", () => {
    const id = "abcdefgh-1-abc123";
    let duringSave: string[] = [];
    const storage: OutboxStorage = {
      load: () => [],
      save: (entries) => {
        if (entries.length) duringSave = readSendTrace().filter((e) => e.requestDigest === sendTraceDigest(id)).map((e) => e.stage);
      },
    };
    const box = new Outbox(storage, () => id);
    box.add({ threadId: "private-thread" }, "private-message", "followup");
    expect(duringSave).toEqual(["outbox_before_persist"]);
    box.flush(() => null, () => { throw new Error("must not send"); });
    const events = readSendTrace().filter((e) => e.requestDigest === sendTraceDigest(id));
    expect(events.map((e) => e.stage)).toEqual(["outbox_before_persist", "outbox_after_persist", "target_gate"]);
    expect(events[2]?.targetResolved).toBe(false);
    expect(JSON.stringify(events)).not.toContain("private-");
  });

  it("bounds its ring and hashes caller-controlled ids while discarding unrecognized fields", () => {
    for (let i = 0; i < 220; i++) recordSendTrace({ clientRequestId: `abcdefgh-${i.toString(36)}-abc123`, stage: "flush_gate", connectionOpen: false, cardsCaughtUp: true });
    recordSendTrace({ clientRequestId: "private message", stage: "outbox_before_persist" });
    recordSendTrace({ clientRequestId: "abcdefgh-z-abc123", stage: "outbox_before_persist", text: "private message" } as never);
    const events = readSendTrace();
    expect(events).toHaveLength(200);
    expect(JSON.stringify(events)).not.toContain("private message");
    expect(events.some((event) => event.requestDigest === sendTraceDigest("private message"))).toBe(true);
    expect(Object.keys(events.at(-1)!)).toEqual(["requestDigest", "stage", "at", "monotonicMs"]);
    expect(sendTraceDigest("abcdefgh-1-abc123")).toBe("af262c61a41e01197913c797f08e8140010b3403dde43fd26aaf579112c5d4b0");
  });
});
