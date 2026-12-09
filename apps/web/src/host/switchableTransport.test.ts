// P4-C SwitchableTransport: generation fencing, exactly-once send_input and refusal handling, alone and under HostClient
// with its real outbox over the fake host.
import { describe, expect, it, vi } from "vitest";
import { FakeHost } from "./fakeHost.ts";
import { HostClient } from "./client.ts";
import { memoryStorage } from "./outbox.ts";
import { demoWorld } from "./demoWorld.ts";
import { SwitchableTransport } from "./switchableTransport.ts";
import type { AccessRefusal, ConnectionState, Transport } from "./transport.ts";
import type { ClientFrame, HostFrame } from "./wire.ts";

const caughtUp = (client: HostClient) => vi.waitFor(() => expect(client.getSnapshot().state.cardsCaughtUp).toBe(true));

/** A transport the test drives by hand. Like a socket whose handlers outlive their removal, it keeps calling back after
 * unsubscribe, so only the generation fence can keep a retired one quiet. */
class ManualTransport implements Transport {
  state: ConnectionState = "connecting";
  readonly sent: ClientFrame[] = [];
  closed = false;
  private readonly frameCbs: Array<(frame: HostFrame) => void> = [];
  private readonly stateCbs: Array<(state: ConnectionState) => void> = [];
  private readonly refusalCbs: Array<(reason: AccessRefusal) => void> = [];
  send(frame: ClientFrame) { if (this.state === "open") this.sent.push(frame); }
  onFrame(cb: (frame: HostFrame) => void) { this.frameCbs.push(cb); return () => {}; }
  onState(cb: (state: ConnectionState) => void) { this.stateCbs.push(cb); return () => {}; }
  onRefusal(cb: (reason: AccessRefusal) => void) { this.refusalCbs.push(cb); return () => {}; }
  close() { this.closed = true; }
  emitState(state: ConnectionState) { this.state = state; for (const cb of this.stateCbs) cb(state); }
  emitFrame(frame: HostFrame) { for (const cb of this.frameCbs) cb(frame); }
  emitRefusal(reason: AccessRefusal) { for (const cb of this.refusalCbs) cb(reason); }
}

/** The fake host whose socket can refuse writes while it still reports open (a WebSocket that is closing). */
class ClosingSocketHost extends FakeHost {
  failWrites = false;
  trySend(frame: ClientFrame): boolean {
    if (this.failWrites || this.state !== "open") return false;
    this.send(frame);
    return true;
  }
}

const input = (clientRequestId: string, reqId: string): ClientFrame => ({ type: "send_input", reqId, clientRequestId, threadId: "t-main", text: "hi", mode: "followup" });
const sendInputs = (frames: readonly ClientFrame[], clientRequestId?: string) =>
  frames.filter((f) => f.type === "send_input" && (clientRequestId === undefined || f.clientRequestId === clientRequestId));
const accepted = (fake: FakeHost, threadId: string) => fake.world.threads[threadId]!.lines.filter((l) => l.type === "input.accepted");

describe("SwitchableTransport", () => {
  it("a draft sent before the host connects goes out exactly once after it opens", async () => {
    const fake = new FakeHost(demoWorld(), { connect: "never", runStepMs: 5 });
    const transport = new SwitchableTransport(fake);
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: "test" });
    const stop = client.watchThread("t-main");
    const entry = client.sendMessage({ threadId: "t-main" }, "typed on frame 1", "followup");
    expect(transport.state).toBe("connecting");
    expect(client.getSnapshot().outbox[0]!.status).toBe("queued");
    expect(sendInputs(fake.received)).toHaveLength(0);

    fake.reconnect();
    await vi.waitFor(() => expect(client.getSnapshot().outbox).toHaveLength(0));
    expect(sendInputs(fake.received, entry.clientRequestId)).toHaveLength(1);
    expect(accepted(fake, "t-main")).toHaveLength(1);

    // A later reconnect writes nothing again.
    fake.drop();
    fake.reconnect();
    await caughtUp(client);
    expect(sendInputs(fake.received, entry.clientRequestId)).toHaveLength(1);
    stop();
    client.close();
  });

  it("a send the socket could not write is held and written once when the connection opens again", async () => {
    const fake = new ClosingSocketHost(demoWorld(), { connect: "open", runStepMs: 5 });
    const transport = new SwitchableTransport(fake);
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: "test" });
    const stop = client.watchThread("t-main");
    await caughtUp(client);
    fake.failWrites = true;
    const entry = client.sendMessage({ threadId: "t-main" }, "sent while the socket closes", "followup");
    expect(sendInputs(fake.received)).toHaveLength(0);
    expect(transport.heldCount).toBe(1);

    fake.drop();
    // The outbox does not know whether it left, so it says unconfirmed; the draft is kept.
    expect(client.getSnapshot().outbox[0]!.status).toBe("unconfirmed");
    fake.failWrites = false;
    fake.reconnect();
    await vi.waitFor(() => expect(accepted(fake, "t-main")).toHaveLength(1));
    expect(transport.heldCount).toBe(0);
    expect(sendInputs(fake.received, entry.clientRequestId)).toHaveLength(1);
    expect(accepted(fake, "t-main")).toHaveLength(1);
    const left = client.getSnapshot().outbox[0];
    expect(left === undefined || left.status === "confirmed").toBe(true);
    stop();
    client.close();
  });

  it("generation fencing: a replaced transport's late state, frames and refusals change nothing", () => {
    const endpointCache = { clear: vi.fn() };
    const first = new ManualTransport();
    const transport = new SwitchableTransport(first, { endpointCache });
    const states: ConnectionState[] = [];
    const frames: HostFrame[] = [];
    const refusals: AccessRefusal[] = [];
    transport.onState((s) => states.push(s));
    transport.onFrame((f) => frames.push(f));
    transport.onRefusal((r) => refusals.push(r));
    first.emitState("open");
    expect(transport.state).toBe("open");
    transport.send(input("held-across", "r0"));
    expect(first.sent).toHaveLength(1);

    const second = new ManualTransport();
    transport.switchTo(second);
    expect(first.closed).toBe(true);
    expect(states).toEqual(["open", "closed", "connecting"]);
    const gen = transport.generation;

    first.emitState("open");
    first.emitFrame({ type: "cards_caught_up", subId: "stale" } as HostFrame);
    first.emitRefusal("authentication");
    first.emitState("closed");
    expect(transport.state).toBe("connecting");
    expect(states).toEqual(["open", "closed", "connecting"]);
    expect(frames).toEqual([]);
    expect(refusals).toEqual([]);
    expect(endpointCache.clear).not.toHaveBeenCalled();
    expect(transport.generation).toBe(gen);

    // A send while the new endpoint connects waits for it, never for the old socket.
    transport.send(input("during-switch", "r1"));
    first.emitState("open");
    expect(first.sent).toHaveLength(1);
    second.emitState("open");
    expect(sendInputs(second.sent).map((f) => (f as { clientRequestId: string }).clientRequestId)).toEqual(["during-switch"]);
    second.emitFrame({ type: "cards_caught_up", subId: "fresh" } as HostFrame);
    expect(frames).toHaveLength(1);
  });

  it("refused clears the cached endpoint at once and drops held frames; the draft stays in the outbox", async () => {
    const order: string[] = [];
    const endpointCache = { clear: vi.fn(() => order.push("cache cleared")) };
    const inner = new ManualTransport();
    const transport = new SwitchableTransport(inner, { endpointCache });
    transport.onRefusal(() => order.push("refusal told"));
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    transport.send(input("held", "r1"));
    expect(transport.heldCount).toBe(1);

    inner.emitRefusal("authentication");
    expect(endpointCache.clear).toHaveBeenCalledTimes(1);
    expect(order).toEqual(["cache cleared", "refusal told"]);
    expect(transport.heldCount).toBe(0);
    expect(client.getSnapshot().accessRefused).toBe("authentication");

    inner.emitState("open");
    expect(sendInputs(inner.sent)).toHaveLength(0);
    client.close();
  });

  it("a duplicate submit with the same clientRequestId is written once", async () => {
    const inner = new ManualTransport();
    const transport = new SwitchableTransport(inner);
    // Held twice before the socket opens: one write.
    transport.send(input("c1", "r1"));
    transport.send(input("c1", "r2"));
    inner.emitState("open");
    expect(sendInputs(inner.sent, "c1")).toHaveLength(1);
    // In flight (no command_result yet): another write of the same message is dropped.
    transport.send(input("c1", "r3"));
    expect(sendInputs(inner.sent, "c1")).toHaveLength(1);
    // Answered: an explicit Resend may write it again (the host dedupes by clientRequestId).
    const firstReq = (sendInputs(inner.sent, "c1")[0] as { reqId: string }).reqId;
    inner.emitFrame({ type: "command_result", reqId: firstReq, ok: false, error: { code: "unavailable", reason: "x", message: "x", retryable: true } } as HostFrame);
    transport.send(input("c1", "r4"));
    expect(sendInputs(inner.sent, "c1")).toHaveLength(2);
  });

  it("a held copy is not written again once a newer copy of the same message went out", () => {
    class FlakySocket extends ManualTransport {
      failWrites = false;
      trySend(frame: ClientFrame): boolean {
        if (this.failWrites || this.state !== "open") return false;
        this.sent.push(frame);
        return true;
      }
    }
    const inner = new FlakySocket();
    const transport = new SwitchableTransport(inner);
    inner.emitState("open");
    inner.failWrites = true;
    transport.send(input("c1", "r1"));
    expect(transport.heldCount).toBe(1);
    inner.failWrites = false;
    transport.send(input("c1", "r2"));
    expect(transport.heldCount).toBe(0);
    inner.emitState("closed");
    inner.emitState("open");
    expect(sendInputs(inner.sent, "c1").map((f) => (f as { reqId: string }).reqId)).toEqual(["r2"]);
  });

  it("under HostClient a double submit of one outbox entry reaches the host once", async () => {
    const fake = new FakeHost(demoWorld(), { connect: "open", runStepMs: 5 });
    const transport = new SwitchableTransport(fake);
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: "test" });
    const stop = client.watchThread("t-main");
    await caughtUp(client);
    const entry = client.sendMessage({ threadId: "t-main" }, "once", "followup");
    const frame = sendInputs(fake.received, entry.clientRequestId)[0]!;
    transport.send({ ...frame, reqId: "double-click" } as ClientFrame);
    await vi.waitFor(() => expect(accepted(fake, "t-main")).toHaveLength(1));
    expect(sendInputs(fake.received, entry.clientRequestId)).toHaveLength(1);
    expect(accepted(fake, "t-main")).toHaveLength(1);
    stop();
    client.close();
  });
});
