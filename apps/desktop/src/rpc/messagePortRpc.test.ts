import assert from "node:assert/strict";
import { EventEmitter } from "node:events";
import { readFileSync } from "node:fs";
import { describe, it } from "node:test";
import { IPC_CHANNELS } from "../ipcChannels.ts";
import { createMainMessagePortRpc } from "./mainMessagePortRpc.ts";
import { createPreloadMessagePortRpc } from "./preloadMessagePortRpc.ts";

class FakeMessagePort extends EventEmitter {
  peer: FakeMessagePort | null = null;
  started = false;
  closed = false;
  onmessage: ((event: { readonly data: unknown }) => void) | null = null;
  onclose: (() => void) | null = null;

  start(): void {
    this.started = true;
  }

  postMessage(data: unknown): void {
    if (this.closed || !this.peer || this.peer.closed) return;
    const target = this.peer;
    queueMicrotask(() => {
      if (target.closed) return;
      target.emit("message", { data });
      target.onmessage?.({ data });
    });
  }

  close(): void {
    if (this.closed) return;
    this.closed = true;
    const peer = this.peer;
    this.peer = null;
    this.emit("close");
    this.onclose?.();
    if (peer && !peer.closed) {
      peer.peer = null;
      peer.closed = true;
      peer.emit("close");
      peer.onclose?.();
    }
  }
}

function createFakeChannelPair(): { port1: FakeMessagePort; port2: FakeMessagePort } {
  const port1 = new FakeMessagePort();
  const port2 = new FakeMessagePort();
  port1.peer = port2;
  port2.peer = port1;
  return { port1, port2 };
}

class FakeWebContents extends EventEmitter {
  destroyed = false;
  posted: Array<{ channel: string; message: unknown; ports: FakeMessagePort[] }> = [];
  onPostMessage: ((channel: string, message: unknown, ports: FakeMessagePort[]) => void) | null = null;

  isDestroyed(): boolean {
    return this.destroyed;
  }

  postMessage(channel: string, message: unknown, transfer?: unknown[]): void {
    const ports = (transfer ?? []) as FakeMessagePort[];
    this.posted.push({ channel, message, ports });
    this.onPostMessage?.(channel, message, ports);
  }
}

function createFakePreloadIpc(sender: FakeWebContents, mainHandle: (event: { sender: FakeWebContents; senderFrame: object | null }) => void, trusted = true) {
  const listeners = new Map<string, Set<(event: { ports: FakeMessagePort[] }, payload: unknown) => void>>();
  sender.onPostMessage = (channel, message, ports) => {
    for (const fn of listeners.get(channel) ?? []) {
      fn({ ports }, message);
    }
  };
  return {
    send(channel: string): void {
      if (channel === IPC_CHANNELS.RPC_PORT) {
        mainHandle({ sender, senderFrame: trusted ? {} : null });
      }
    },
    on(channel: string, listener: (event: { ports: FakeMessagePort[] }, payload: unknown) => void): void {
      let set = listeners.get(channel);
      if (!set) {
        set = new Set();
        listeners.set(channel, set);
      }
      set.add(listener);
    },
    removeListener(channel: string, listener: (event: { ports: FakeMessagePort[] }, payload: unknown) => void): void {
      listeners.get(channel)?.delete(listener);
    },
  };
}

describe("MessagePort RPC unification", () => {
  it("establishes point-to-point MessagePort RPC for trusted main & thread popout windows and refuses untrusted frames", async () => {
    assert.equal(IPC_CHANNELS.RPC_PORT, "goat2:rpc-port");
    const mainContents = new FakeWebContents();
    const popoutContents = new FakeWebContents();
    const guestContents = new FakeWebContents();
    const trustedSet = new Set<unknown>([mainContents, popoutContents]);
    const channelsCreated: Array<{ port1: FakeMessagePort; port2: FakeMessagePort }> = [];

    const rpc = createMainMessagePortRpc({
      trustedInvoke: (event) => trustedSet.has(event.sender) && event.senderFrame !== null,
      createChannel: () => {
        const pair = createFakeChannelPair();
        channelsCreated.push(pair);
        return pair;
      },
      log: () => undefined,
      now: () => 1_700_000_000_000,
    });
    rpc.registerMethod("desktop.echo", async (params) => ({ echoed: params }));

    // Untrusted guest <webview> is refused cleanly without creating a channel.
    rpc.handlePortRequest({ sender: guestContents as never, senderFrame: {} as never });
    assert.equal(channelsCreated.length, 0);
    assert.equal(guestContents.posted.length, 0);

    // Main window + thread popout both connect and invoke methods.
    const mainClient = createPreloadMessagePortRpc({
      ipcRenderer: createFakePreloadIpc(mainContents, (ev) => rpc.handlePortRequest(ev as never)),
      channel: IPC_CHANNELS.RPC_PORT,
    });
    const popoutClient = createPreloadMessagePortRpc({
      ipcRenderer: createFakePreloadIpc(popoutContents, (ev) => rpc.handlePortRequest(ev as never)),
      channel: IPC_CHANNELS.RPC_PORT,
    });

    const ping = await mainClient.call("rpc.ping");
    assert.deepEqual(ping, { ok: true, ts: 1_700_000_000_000, methods: ["desktop.echo", "rpc.methods", "rpc.ping"] });
    assert.equal(mainClient.isConnected(), true);

    const echo = await popoutClient.call("desktop.echo", { popout: true });
    assert.deepEqual(echo, { echoed: { popout: true } });

    // Raw MessagePort is never exposed on the preload client surface.
    assert.deepEqual(Object.keys(mainClient).sort(), ["call", "isConnected", "subscribe"]);
    assert.equal("port" in mainClient, false);

    // Push events fan out to both main window and thread popout.
    const seenMain: unknown[] = [];
    const seenPopout: unknown[] = [];
    const mainDone = Promise.withResolvers<void>();
    const popoutDone = Promise.withResolvers<void>();
    const unsubMain = mainClient.subscribe("memory:watchdog", (p) => {
      seenMain.push(p);
      mainDone.resolve();
    });
    const unsubPopout = popoutClient.subscribe("memory:watchdog", (p) => {
      seenPopout.push(p);
      popoutDone.resolve();
    });
    rpc.publish("memory:watchdog", { severity: "warning", reason: "rss_high" });
    await Promise.all([mainDone.promise, popoutDone.promise]);
    assert.deepEqual(seenMain, [{ severity: "warning", reason: "rss_high" }]);
    assert.deepEqual(seenPopout, [{ severity: "warning", reason: "rss_high" }]);
    unsubMain();
    unsubPopout();
    rpc.dispose();
  });

  it("enforces closed Map allowlist and rejects prototype property names", async () => {
    const sender = new FakeWebContents();
    const rpc = createMainMessagePortRpc({
      trustedInvoke: () => true,
      createChannel: createFakeChannelPair,
      log: () => undefined,
    });
    const client = createPreloadMessagePortRpc({
      ipcRenderer: createFakePreloadIpc(sender, (ev) => rpc.handlePortRequest(ev as never)),
      channel: IPC_CHANNELS.RPC_PORT,
    });

    for (const forbidden of ["__proto__", "constructor", "toString", "hasOwnProperty", "unknown.method"]) {
      await assert.rejects(
        () => client.call(forbidden),
        (err: unknown) => err instanceof Error && err.message.includes("method_not_found"),
      );
    }
    rpc.dispose();
  });

  it("revokes ports on main-frame navigation, render-process-gone, replacement, and dispose while keeping in-place/subframe navigations alive", async () => {
    const sender = new FakeWebContents();
    const pairs: Array<{ port1: FakeMessagePort; port2: FakeMessagePort }> = [];
    const rpc = createMainMessagePortRpc({
      trustedInvoke: () => true,
      createChannel: () => {
        const pair = createFakeChannelPair();
        pairs.push(pair);
        return pair;
      },
      log: () => undefined,
    });
    const client = createPreloadMessagePortRpc({
      ipcRenderer: createFakePreloadIpc(sender, (ev) => rpc.handlePortRequest(ev as never)),
      channel: IPC_CHANNELS.RPC_PORT,
    });

    await client.call("rpc.ping");
    assert.equal(pairs.length, 1);
    assert.equal(pairs[0]?.port1.closed, false);

    // In-place hash navigation and subframe navigation do NOT revoke the port.
    sender.emit("did-start-navigation", {}, "https://app/#section", true, true);
    sender.emit("did-start-navigation", {}, "https://iframe.example/", false, false);
    assert.equal(pairs[0]?.port1.closed, false);

    // Cross-document main-frame navigation revokes and closes immediately.
    sender.emit("did-start-navigation", {}, "https://other.example/", false, true);
    assert.equal(pairs[0]?.port1.closed, true);
    assert.equal(rpc.activePortCount(), 0);

    // Next call cleanly requests a fresh port.
    await client.call("rpc.ping");
    assert.equal(pairs.length, 2);
    assert.equal(pairs[1]?.port1.closed, false);

    // Explicit replacement closes old port before issuing new one.
    rpc.handlePortRequest({ sender: sender as never, senderFrame: {} as never });
    assert.equal(pairs[1]?.port1.closed, true);
    assert.equal(pairs[2]?.port1.closed, false);

    // render-process-gone revokes cleanly.
    sender.emit("render-process-gone", {}, { reason: "crashed" });
    assert.equal(pairs[2]?.port1.closed, true);
    assert.equal(rpc.activePortCount(), 0);
    rpc.dispose();
  });

  it("never exposes rpc-port or MessagePort channels to preview guestPreload.cts", () => {
    const guestPreload = readFileSync(new URL("../preview/guestPreload.cts", import.meta.url), "utf8");
    assert.doesNotMatch(guestPreload, /rpc-port|MessagePort|MessageChannel/u);
  });
});
