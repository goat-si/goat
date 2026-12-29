import { describe, expect, it, vi } from "vitest";
import type { ClientFrame } from "@goat2/contracts-rs";
import {
  attachWatch,
  type WatchLifecyclePort,
  type WatchRegistry,
} from "./watchCommands.ts";

function fakePort(open = true): WatchLifecyclePort & { sent: ClientFrame[]; open: boolean } {
  let counter = 0;
  const port = {
    sent: [] as ClientFrame[],
    open,
    isOpen: () => port.open,
    send: (frame: ClientFrame) => { port.sent.push(frame); },
    nextSubId: (prefix: string) => prefix + "-" + ++counter,
  };
  return port;
}

describe("watch lifecycle", () => {
  it("only registers while closed and sends nothing on release", () => {
    const port = fakePort(false);
    const registry: WatchRegistry<{ subId: string | null }> = { watches: new Set(), subs: new Map() };
    const subscribe = vi.fn();
    const release = attachWatch(registry, { subId: null }, port, subscribe);
    expect(subscribe).not.toHaveBeenCalled();
    release();
    expect(port.sent).toEqual([]);
  });

  it("forgets a live subscription without an unsubscribe frame once the socket closed", () => {
    const port = fakePort();
    const registry: WatchRegistry<{ subId: string | null }> = { watches: new Set(), subs: new Map() };
    const watch = { subId: null as string | null };
    const release = attachWatch(registry, watch, port, (w) => { w.subId = "s-1"; registry.subs.set("s-1", w); });
    port.open = false;
    release();
    expect(registry.subs.size).toBe(0);
    expect(watch.subId).toBeNull();
    expect(port.sent).toEqual([]);
  });
});
