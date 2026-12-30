import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ClientFrame, HostFrame } from "@goat2/contracts-rs";
import { HostClient } from "./client.ts";
import { memoryStorage } from "./outbox.ts";
import { SwitchableTransport } from "./switchableTransport.ts";
import { WebSocketTransport } from "./transport.ts";
import { readTransportTrace } from "./transportTrace.ts";

const GRANTED = ["terminal_ws.binary/1", "client-ping/1", "terminal_seq/1"];

class FakeSocket {
  static OPEN = 1;
  static instances: FakeSocket[] = [];
  binaryType = "blob";
  readyState = 0;
  readonly sent: ClientFrame[] = [];
  readonly closes: Array<number | undefined> = [];
  onopen: (() => void) | null = null;
  onclose: (() => void) | null = null;
  onmessage: ((event: { data: string }) => void) | null = null;

  constructor() {
    FakeSocket.instances.push(this);
  }

  open() {
    this.readyState = 1;
    this.onopen?.();
  }

  /** The other side starts to close: frames are lost from here on, and the page is not told yet. */
  closing() {
    this.readyState = 2;
  }

  closed() {
    this.readyState = 3;
    this.onclose?.();
  }

  close(code?: number) {
    this.closes.push(code);
    this.readyState = 3;
  }

  send(data: string) {
    if (this.readyState !== 1) throw new Error("sent on a socket that is not open");
    this.sent.push(JSON.parse(data) as ClientFrame);
  }

  receive(frame: HostFrame | { type: "transport_negotiated"; granted: string[] }) {
    this.onmessage?.({ data: JSON.stringify(frame) });
  }

  of(type: ClientFrame["type"]) {
    return this.sent.filter((frame) => frame.type === type);
  }

  pong(after = 0) {
    vi.advanceTimersByTime(after);
    const ping = this.of("client_ping").at(-1) as Extract<ClientFrame, { type: "client_ping" }>;
    this.receive({ type: "client_pong", id: ping.id, clientTsMs: ping.clientTsMs, hostTsMs: 1 });
  }
}

const last = () => FakeSocket.instances.at(-1)!;
const resize = (terminalId: string, cols: number): ClientFrame => ({ type: "terminal_resize", terminalId, cols, rows: 24 });
const subscribe = (subId: string, terminalId: string): ClientFrame => ({ type: "subscribe_terminal", subId, terminalId, cols: 80, rows: 24 });

function connect(granted: string[] = GRANTED) {
  const transport = new WebSocketTransport("ws://127.0.0.1:4123/ws", "", { loadZstdCodec: async () => null });
  last().open();
  last().receive({ type: "transport_negotiated", granted });
  return transport;
}

beforeEach(() => {
  vi.useFakeTimers();
  vi.stubGlobal("WebSocket", FakeSocket);
});

afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
  FakeSocket.instances = [];
});

describe("active wake probe", () => {
  it("measures the round trip on the grant and with every host ping", () => {
    const transport = connect();
    const socket = last();
    expect(transport.getSmoothedRttMs()).toBeNull();
    socket.pong(80);
    expect(transport.getSmoothedRttMs()).toBe(80);
    socket.receive({ type: "ping", at: "2026-12-22T00:00:00Z" });
    socket.pong(160);
    expect(transport.getSmoothedRttMs()).toBe(90);
    expect(socket.of("client_ping")).toHaveLength(2);
    transport.close();
  });

  it.each(["application-active-long", "network-changed", "application-active-probe"] as const)("replaces a silent socket within a second of %s", (reason) => {
    const transport = connect();
    const states: string[] = [];
    transport.onState((state) => states.push(state));
    const dead = last();
    dead.pong(20);
    transport.wake(reason);
    expect(dead.of("client_ping")).toHaveLength(2);
    vi.advanceTimersByTime(999);
    expect(dead.closes).toEqual([]);
    vi.advanceTimersByTime(2);
    expect(dead.closes).toEqual([4008]);
    expect(states).toEqual(["closed", "connecting"]);
    expect(last()).not.toBe(dead);
    expect(readTransportTrace().at(-1)).toMatchObject({ kind: "wake_probe_timeout" });
    last().open();
    expect(transport.state).toBe("open");
    transport.close();
  });

  it("waits four round trips on a distant host, three seconds at most", () => {
    const transport = connect();
    const socket = last();
    socket.pong(600);
    transport.wake("application-active-long");
    vi.advanceTimersByTime(2_399);
    expect(socket.closes).toEqual([]);
    vi.advanceTimersByTime(2);
    expect(socket.closes).toEqual([4008]);
    transport.close();
  });

  it("keeps a socket that answers with any frame, and later wakes do not move a running deadline", () => {
    const transport = connect();
    const socket = last();
    socket.pong(20);
    transport.wake("application-active-long");
    socket.receive({ type: "ping", at: "2026-12-22T00:00:00Z" });
    vi.advanceTimersByTime(3_500);
    expect(socket.closes).toEqual([]);

    transport.wake("application-active-long");
    vi.advanceTimersByTime(700);
    transport.wake("application-active-probe");
    vi.advanceTimersByTime(302);
    expect(socket.closes).toEqual([4008]);
    transport.close();
  });

  it("lets an answer in that waited behind a late deadline timer", () => {
    const transport = connect();
    const socket = last();
    socket.pong(20);
    transport.wake("application-active-long");
    // The page stalls past the deadline: the timer runs first, the answer is the next task.
    vi.advanceTimersToNextTimer();
    socket.pong();
    vi.advanceTimersByTime(3_000);
    expect(socket.closes).toEqual([]);
    transport.close();
  });

  it("probes when the page's own timer comes back late", () => {
    const transport = connect();
    const socket = last();
    socket.pong(20);
    vi.advanceTimersByTime(10_000);
    expect(socket.of("client_ping")).toHaveLength(1);
    // Asleep for a minute: the clocks move, the timers do not.
    vi.setSystemTime(Date.now() + 60_000);
    vi.advanceTimersByTime(5_000);
    expect(socket.of("client_ping")).toHaveLength(2);
    vi.advanceTimersByTime(1_001);
    expect(socket.closes).toEqual([4008]);
    transport.close();
  });

  it("only watches a host without client-ping/1", () => {
    const transport = connect(["terminal_ws.binary/1"]);
    const socket = last();
    transport.wake("application-active-long");
    vi.advanceTimersByTime(20_000);
    transport.wake("application-active-probe");
    expect(socket.of("client_ping")).toHaveLength(0);
    vi.advanceTimersByTime(12_999);
    expect(socket.closes).toEqual([]);
    vi.advanceTimersByTime(1);
    expect(socket.closes).toEqual([undefined]);
    expect(FakeSocket.instances).toHaveLength(2);
    transport.close();
  });

  it("asks a host that missed three of its pings, and leaves one that keeps pinging alone", () => {
    const transport = connect();
    const socket = last();
    for (let pings = 0; pings < 6; pings++) {
      vi.advanceTimersByTime(30_000);
      socket.receive({ type: "ping", at: "2026-12-22T00:00:00Z" });
      socket.pong(20);
    }
    vi.advanceTimersByTime(89_000);
    expect(socket.of("client_ping")).toHaveLength(7);
    vi.advanceTimersByTime(6_000);
    expect(socket.of("client_ping")).toHaveLength(8);
    vi.advanceTimersByTime(1_001);
    expect(socket.closes).toEqual([4008]);
    transport.close();
  });

  it("hands the round trip through the app's switchable transport", () => {
    const socket = connect();
    const transport = new SwitchableTransport(socket);
    expect(transport.getSmoothedRttMs()).toBeNull();
    last().pong(400);
    expect(transport.getSmoothedRttMs()).toBe(400);
    transport.close();
    expect(transport.getSmoothedRttMs()).toBeNull();
  });
});

describe("control frames without an open socket", () => {
  it("sends what was asked for while connecting, once and in order, after the listeners", () => {
    const transport = new WebSocketTransport("ws://127.0.0.1:4123/ws", "", { loadZstdCodec: async () => null });
    expect(transport.trySend(subscribe("s1", "t1"))).toBe(true);
    transport.send(resize("t1", 90));
    transport.send(resize("t1", 120));
    transport.send(subscribe("s2", "t2"));
    transport.send({ type: "unsubscribe", subId: "s2" });
    expect(transport.trySend({ type: "terminal_input", terminalId: "t1", data: "x" })).toBe(false);
    transport.onState((state) => { if (state === "open") transport.send({ type: "set_push", coalesceMs: 100 }); });
    last().open();
    const { sent } = last();
    expect(sent.filter((frame) => frame.type !== ("transport_negotiate" as string))).toEqual([
      { type: "set_push", coalesceMs: 100 },
      subscribe("s1", "t1"),
      resize("t1", 120),
    ]);
    transport.close();
  });

  it("keeps a resize made while the socket closes, and drops everything on close, refusal and another host", async () => {
    const transport = connect();
    last().closing();
    expect(transport.trySend(resize("t1", 132))).toBe(true);
    expect(transport.trySend({ type: "terminal_input", terminalId: "t1", data: "rm" })).toBe(false);
    last().closed();
    vi.advanceTimersByTime(500);
    last().open();
    expect(last().of("terminal_resize")).toEqual([resize("t1", 132)]);
    expect(last().of("terminal_input")).toEqual([]);

    last().closing();
    transport.send(resize("t1", 80));
    transport.setEndpoint("ws://127.0.0.1:5000/ws", "");
    last().open();
    expect(last().of("terminal_resize")).toEqual([]);

    transport.close();
    expect(transport.trySend(resize("t1", 80))).toBe(false);
  });

  it("drops what waited when the host refuses this device", async () => {
    vi.useRealTimers();
    const answers = [new Response(null, { status: 401 }), new Response(JSON.stringify({ ticket: "ticket" }), { status: 200 })];
    vi.stubGlobal("fetch", async () => answers.shift());
    const transport = new WebSocketTransport("ws://127.0.0.1:4123/ws", "token", { loadZstdCodec: async () => null });
    transport.send(resize("t1", 80));
    await vi.waitFor(() => expect(transport.state).toBe("closed"));
    transport.reconnectNow();
    await vi.waitFor(() => expect(FakeSocket.instances).toHaveLength(1));
    last().open();
    expect(last().of("terminal_resize")).toEqual([]);
    transport.close();
  });
});

describe("control frames through the app's client", () => {
  function app() {
    const socket = connect();
    const client = new HostClient(new SwitchableTransport(socket), { outbox: memoryStorage(), cache: { load: () => null, save: () => {} }, demo: null });
    return { client, socket };
  }
  const reconnect = () => {
    last().closed();
    vi.advanceTimersByTime(500);
    last().open();
  };

  it("subscribes a terminal opened while the socket closes exactly once, with its last grid", () => {
    const { client } = app();
    last().closing();
    client.watchTerminal("t1", { cols: 80, rows: 24 }, () => {});
    client.resizeTerminal("t1", { cols: 132, rows: 50 });
    reconnect();
    expect(last().of("subscribe_terminal")).toEqual([
      expect.objectContaining({ terminalId: "t1", cols: 132, rows: 50 }),
    ]);
    expect(last().of("terminal_resize")).toEqual([]);
    client.close();
  });

  it.each(["wake", "reconnectNow"] as const)("ends a closing connection once before %s replaces it, and never sends its command again", async (how) => {
    const { client, socket } = app();
    const states: string[] = [];
    socket.onState((state) => states.push(state));
    const old = last();
    const result = client.command({ type: "delete_thread", clientRequestId: "c-1", threadId: "t-1" } as never);
    expect(old.of("delete_thread")).toHaveLength(1);
    old.closing();
    if (how === "wake") socket.wake("network-changed");
    else client.reconnectNow();
    expect(states).toEqual(["closed", "connecting"]);
    await expect(result).resolves.toMatchObject({ ok: false });
    old.closed();
    last().open();
    expect(states).toEqual(["closed", "connecting", "open"]);
    expect(last().of("delete_thread")).toEqual([]);
    client.close();
  });

  it("does not bring back a watch that was released after the close", () => {
    const { client } = app();
    last().closing();
    const release = client.watchTerminal("t1", { cols: 80, rows: 24 }, () => {});
    last().closed();
    release();
    vi.advanceTimersByTime(500);
    last().open();
    vi.advanceTimersByTime(100);
    expect(last().of("subscribe_terminal")).toEqual([]);
    client.close();
  });

  it("leaves a terminal of another machine to the client, which waits for host_status", () => {
    const { client } = app();
    const machine = { nodeId: "n1", name: "mini" };
    last().closing();
    client.watchTerminal("t1", { cols: 80, rows: 24 }, () => {}, { machine });
    reconnect();
    expect(last().of("subscribe_terminal")).toEqual([]);
    client.close();
  });
});
