import { afterEach, describe, expect, it, vi } from "vitest";
import { desktopWakeups } from "./desktopWakeups.ts";
import { WebSocketTransport } from "./transport.ts";

class Socket {
  static OPEN = 1;
  static instances: Socket[] = [];
  readyState = 0;
  onopen: (() => void) | null = null;
  onclose: (() => void) | null = null;
  onmessage: ((event: { data: string }) => void) | null = null;
  constructor(_url: string) { Socket.instances.push(this); }
  open() { this.readyState = 1; this.onopen?.(); }
  close() { this.readyState = 3; this.onclose?.(); }
  send() {}
}
afterEach(() => { vi.useRealTimers(); vi.unstubAllGlobals(); Socket.instances = []; });
describe("desktop wake transport", () => {
  // Waits on what the transport did, polling with the real timer: vi.waitFor would advance the fake clock on
  // every check and could let a backoff timer satisfy an "at once" assertion. The count of microtasks a
  // fetch Response takes to resolve differs between Node versions (8 on v22, 4 on v26), so none is assumed.
  const realSetTimeout = globalThis.setTimeout;
  async function until(check: () => boolean, what: string, timeoutMs = 2000): Promise<void> {
    for (let waited = 0; !check(); waited += 5) {
      if (waited >= timeoutMs) throw new Error("timed out after " + timeoutMs + " ms waiting for " + what);
      await new Promise((resolve) => realSetTimeout(resolve, 5));
    }
  }
  // Lets every queued continuation (fetch, body read) run before asserting that something did NOT happen.
  async function drainEventLoop(): Promise<void> {
    for (let i = 0; i < 10; i++) await new Promise((resolve) => realSetTimeout(resolve, 0));
  }
  async function setup() {
    vi.useFakeTimers();
    vi.stubGlobal("WebSocket", Socket);
    vi.stubGlobal(
      "fetch",
      vi.fn(async () => new Response(JSON.stringify({ ticket: "test-ticket" }), { status: 200 })),
    );
    const transport = new WebSocketTransport("ws://localhost", "token");
    await until(() => Socket.instances.length > 0, "the first socket");
    return transport;
  }
  it("reconnects immediately on long resume while in backoff", async () => {
    const transport = await setup(); Socket.instances[0]!.close();
    transport.wake("application-active-long"); await until(() => Socket.instances.length > 1, "the resumed socket");
    expect(Socket.instances).toHaveLength(2);
    await vi.advanceTimersByTimeAsync(1000); expect(Socket.instances).toHaveLength(2); transport.close();
  });
  it("keeps an open socket receiving a frame after a probe", async () => {
    const transport = await setup(), socket = Socket.instances[0]!; socket.open();
    transport.wake("application-active-probe"); await vi.advanceTimersByTimeAsync(3000);
    socket.onmessage?.({ data: '{}' }); await vi.advanceTimersByTimeAsync(30000);
    expect(Socket.instances).toHaveLength(1); expect(socket.readyState).toBe(1); transport.close();
  });
  it("replaces a silent socket once", async () => {
    const transport = await setup(), socket = Socket.instances[0]!; socket.open();
    transport.wake("application-active-probe"); await vi.advanceTimersByTimeAsync(33000);
    await until(() => Socket.instances.length > 1, "the replacement socket");
    expect(socket.readyState).toBe(3); expect(Socket.instances).toHaveLength(2);
    await vi.advanceTimersByTimeAsync(1000); expect(Socket.instances).toHaveLength(2); transport.close();
  });
  it("throttles focus and visibility, resets on suspend, and reports online", () => {
    let listener: (event: { reason: "suspend" | "resume" | "unlock-screen"; asleepMs: number | null }) => void = () => {};
    let now = 100000; const events: string[] = []; const win = new EventTarget();
    const doc = Object.assign(new EventTarget(), { visibilityState: "visible" as DocumentVisibilityState });
    const cleanup = desktopWakeups({ onSystemWake: (cb) => { listener = cb; return () => {}; }, window: win, document: doc, nowMs: () => now }, (event) => events.push(event));
    win.dispatchEvent(new Event("focus")); doc.dispatchEvent(new Event("visibilitychange"));
    now += 30000; doc.dispatchEvent(new Event("visibilitychange"));
    listener({ reason: "suspend", asleepMs: null }); win.dispatchEvent(new Event("focus")); win.dispatchEvent(new Event("online"));
    expect(events).toEqual(["application-active-probe", "application-active-probe", "suspend", "application-active-probe", "network-changed"]);
    cleanup(); win.dispatchEvent(new Event("online")); expect(events).toHaveLength(5);
  });
  it("deduplicates resume and unlock but suspend starts a new cycle", () => {
    let listener: (event: { reason: "suspend" | "resume" | "unlock-screen"; asleepMs: number | null }) => void = () => {};
    const events: string[] = []; let now = 100000;
    const cleanup = desktopWakeups({ onSystemWake: (cb) => { listener = cb; return () => {}; }, window: new EventTarget(), nowMs: () => now }, (event) => events.push(event));
    listener({ reason: "suspend", asleepMs: null }); listener({ reason: "resume", asleepMs: null });
    now++; listener({ reason: "unlock-screen", asleepMs: null });
    listener({ reason: "suspend", asleepMs: null }); listener({ reason: "resume", asleepMs: null });
    expect(events).toEqual(["suspend", "application-active-long", "suspend", "application-active-long"]); cleanup();
  });
});
