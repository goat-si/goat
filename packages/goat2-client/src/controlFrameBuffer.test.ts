import { describe, expect, it, vi } from "vitest";
import type { ClientFrame } from "@goat2/contracts-rs";
import { ControlFrameBuffer, MAX_CONTROL_AGE_MS, MAX_CONTROL_BYTES, MAX_CONTROL_FRAMES } from "./controlFrameBuffer.ts";

const subscribe = (subId: string, terminalId = "t1"): ClientFrame => ({ type: "subscribe_terminal", subId, terminalId, cols: 80, rows: 24 });
const resize = (terminalId: string, cols: number): ClientFrame => ({ type: "terminal_resize", terminalId, cols, rows: 24 });
const watch = (subId: string, directories: string[] = ["src"]): ClientFrame => ({ type: "subscribe_workspace", subId, cwd: "/work", directories });

function buffer(now = () => 0) {
  const onDropped = vi.fn();
  return { kept: new ControlFrameBuffer({ now, onDropped }), onDropped };
}

describe("ControlFrameBuffer", () => {
  it("keeps the newest frame of a kind, in the order of the last send", () => {
    const { kept } = buffer();
    expect(kept.offer(resize("t1", 80))).toBe(true);
    expect(kept.offer(watch("w1"))).toBe(true);
    expect(kept.offer(resize("t2", 90))).toBe(true);
    expect(kept.offer(resize("t1", 120))).toBe(true);
    expect(kept.offer(watch("w1", ["src", "docs"]))).toBe(true);
    expect(kept.take()).toEqual([resize("t2", 90), resize("t1", 120), watch("w1", ["src", "docs"])]);
    expect(kept.take()).toEqual([]);
  });

  it("never keeps typing, messages or requests", () => {
    const { kept } = buffer();
    for (const frame of [
      { type: "terminal_input", terminalId: "t1", data: "rm -rf /\r" },
      { type: "send_input", reqId: "r", clientRequestId: "c", threadId: "t", text: "hi", mode: "followup" },
      { type: "terminal_close", reqId: "r", clientRequestId: "c", terminalId: "t1" },
      { type: "subscribe_cards", subId: "cards-1", after: null },
    ] as ClientFrame[]) {
      expect(kept.offer(frame)).toBe(false);
    }
    expect(kept.size).toBe(0);
  });

  it("lets an unsubscribe cancel the kept subscription and keeps nothing itself", () => {
    const { kept } = buffer();
    kept.offer(subscribe("s1"));
    kept.offer(subscribe("s2"));
    expect(kept.offer({ type: "unsubscribe", subId: "s1" })).toBe(true);
    expect(kept.offer({ type: "unsubscribe", subId: "unknown" })).toBe(true);
    expect(kept.take()).toEqual([subscribe("s2")]);
  });

  it("drops what a frame sent on the open socket replaces", () => {
    const { kept } = buffer();
    kept.offer(resize("t1", 120));
    kept.offer(resize("t2", 100));
    kept.offer(subscribe("s1", "t3"));
    kept.noteSent(subscribe("s9", "t1"));
    kept.noteSent({ type: "unsubscribe", subId: "s1" });
    expect(kept.take()).toEqual([resize("t2", 100)]);
  });

  it("tells the same terminal id on two machines apart", () => {
    const { kept } = buffer();
    const remote = { ...resize("t1", 70), machine: { nodeId: "n1", name: "mini" } } as ClientFrame;
    kept.offer(resize("t1", 120));
    kept.offer(remote);
    expect(kept.size).toBe(2);
    kept.noteSent({ ...subscribe("s1", "t1"), machine: { nodeId: "n1", name: "mini" } } as ClientFrame);
    expect(kept.take()).toEqual([resize("t1", 120)]);
  });

  it("keeps only this host's resizes when the connection closes", () => {
    const { kept } = buffer();
    kept.offer(subscribe("s1"));
    kept.offer(watch("w1"));
    kept.offer(resize("t1", 120));
    kept.offer({ ...resize("t1", 70), machine: { nodeId: "n1", name: "mini" } } as ClientFrame);
    kept.connectionLost();
    expect(kept.take()).toEqual([resize("t1", 120)]);
  });

  it("forgets frames older than 30 s", () => {
    let now = 0;
    const { kept, onDropped } = buffer(() => now);
    kept.offer(resize("t1", 80));
    now = 1;
    kept.offer(resize("t2", 80));
    now = MAX_CONTROL_AGE_MS + 1;
    expect(kept.take()).toEqual([resize("t2", 80)]);
    expect(onDropped).toHaveBeenCalledExactlyOnceWith("expired", 1);
  });

  it("drops the oldest frames above its caps and says how many", () => {
    const { kept, onDropped } = buffer();
    for (let i = 0; i <= MAX_CONTROL_FRAMES; i++) kept.offer(resize("t" + i, 80));
    expect(kept.size).toBe(MAX_CONTROL_FRAMES);
    expect(onDropped).toHaveBeenCalledExactlyOnceWith("overflow", 1);
    expect(kept.take()[0]).toEqual(resize("t1", 80));

    kept.offer(watch("a", ["x".repeat(MAX_CONTROL_BYTES / 2)]));
    kept.offer(watch("b", ["y".repeat(MAX_CONTROL_BYTES / 2)]));
    expect(kept.size).toBe(1);
    expect(kept.offer(watch("c", ["z".repeat(MAX_CONTROL_BYTES)]))).toBe(false);
  });
});
