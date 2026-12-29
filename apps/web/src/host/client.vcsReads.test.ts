// #5672: diff reads stay within the host's busy limit (four in flight per connection, then `busy`) and a read the host
// refused as busy is asked again, so the Diff surface never shows "too many diff reads in flight".
import { afterEach, describe, expect, it, vi } from "vitest";
import { connectClient, ScriptedTransport } from "./__tests__/clientFixtures.ts";
import type { HostClient } from "./client.ts";
import type { ClientFrame } from "./wire.ts";

const BUSY = "too many diff reads in flight on this connection";
type VcsDiffFrame = Extract<ClientFrame, { type: "vcs_diff" }>;

class DiffTransport extends ScriptedTransport {
  readonly diffs: VcsDiffFrame[] = [];
  onDiff: (frame: VcsDiffFrame) => void = () => {};

  override send(frame: ClientFrame) {
    super.send(frame);
    if (frame.type !== "vcs_diff") return;
    this.diffs.push(frame);
    queueMicrotask(() => this.onDiff(frame));
  }
  answer(frame: VcsDiffFrame) {
    this.emit({ type: "vcs_diff", reqId: frame.reqId, threadId: frame.threadId, diff: { state: "ready", threadId: frame.threadId } } as never);
  }
  refuse(frame: VcsDiffFrame, code: string, message: string) {
    this.emit({ type: "error", reqId: frame.reqId, code, message } as never);
  }
}

const connect = () => connectClient(new DiffTransport("closed", "single"));

const read = (client: HostClient, threadId: string) => client.vcsDiff({ threadId, scope: "uncommitted", ignoreWhitespace: true });

afterEach(() => { vi.useRealTimers(); });

describe("diff reads and the host's busy limit (#5672)", () => {
  it("keeps at most four reads in flight, so six at once all answer", async () => {
    const { transport, client } = connect();
    const held: VcsDiffFrame[] = [];
    let peak = 0;
    // The host's rule (crates/goat2-host-ws/src/ws/connection/dispatch.rs): a fifth read in flight is refused busy.
    transport.onDiff = (frame) => {
      if (held.length >= 4) return transport.refuse(frame, "busy", BUSY);
      held.push(frame);
      peak = Math.max(peak, held.length);
    };
    const reads = Array.from({ length: 6 }, (_, i) => read(client, `t-${i}`));
    for (let answered = 0; answered < 6; answered++) {
      await vi.waitFor(() => expect(held.length).toBeGreaterThan(0));
      const next = held.shift();
      if (next) transport.answer(next);
    }
    const settled = await Promise.allSettled(reads);
    expect(settled.map((r) => r.status)).toEqual(Array(6).fill("fulfilled"));
    expect(settled.map((r) => (r.status === "fulfilled" ? (r.value as { threadId?: string }).threadId : null))).toEqual(["t-0", "t-1", "t-2", "t-3", "t-4", "t-5"]);
    expect(peak).toBeLessThanOrEqual(4);
    // Six sends in all: no read was refused and sent again, so the client itself held the fifth and sixth back.
    expect(transport.diffs).toHaveLength(6);
    client.close();
  });

  it("gives each machine its own four: reads waiting on a peer never hold back this host's reads", async () => {
    const { transport, client } = connect();
    const status = transport.firstFrame("subscribe_host_status");
    transport.emit({ type: "host_status", subId: status.subId, remotePanels: true } as never);
    const peer = { nodeId: "peer-node", name: "Peer" };
    const held: VcsDiffFrame[] = [];
    transport.onDiff = (frame) => {
      if (frame.machine) held.push(frame);
      else transport.answer(frame);
    };
    const peerReads = Array.from({ length: 4 }, (_, i) => client.vcsDiff({ threadId: `t-peer-${i}`, scope: "uncommitted", ignoreWhitespace: true, machine: peer }));
    await vi.waitFor(() => expect(held).toHaveLength(4));
    await expect(read(client, "t-local")).resolves.toMatchObject({ threadId: "t-local" });
    for (const frame of held) transport.answer(frame);
    await expect(Promise.all(peerReads)).resolves.toHaveLength(4);
    client.close();
  });

  it("asks again when a peer host answers busy, and fails at once on any other error", async () => {
    vi.useFakeTimers();
    const { transport, client } = connect();
    let attempts = 0;
    transport.onDiff = (frame) => {
      attempts++;
      if (frame.threadId === "t-busy-once" && attempts === 1) transport.refuse(frame, "busy", "too many diff reads in flight");
      else if (frame.threadId === "t-gone") transport.refuse(frame, "thread_not_found", "no such thread");
      else transport.answer(frame);
    };
    const busyOnce = read(client, "t-busy-once");
    await vi.advanceTimersByTimeAsync(100);
    await expect(busyOnce).resolves.toMatchObject({ threadId: "t-busy-once" });
    expect(attempts).toBe(2);

    attempts = 0;
    await expect(read(client, "t-gone")).rejects.toThrow("no such thread");
    expect(attempts).toBe(1);
    client.close();
  });

  it("gives up on a host that stays busy after a bounded number of attempts", async () => {
    vi.useFakeTimers();
    const { transport, client } = connect();
    transport.onDiff = (frame) => transport.refuse(frame, "busy", BUSY);
    const outcome = read(client, "t-busy").then(() => "answered", (error: Error) => error.message);
    await vi.advanceTimersByTimeAsync(10_000);
    await expect(outcome).resolves.toBe(BUSY);
    // The first attempt and four retries (100, 250, 500 and 1000 ms), then the busy error is final.
    expect(transport.diffs).toHaveLength(5);
    client.close();
  });
});
