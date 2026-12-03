import { describe, expect, it, vi } from "vitest";
import { HostClient } from "./client.ts";
import { defaultFakeHostSettings } from "./fakeHost.ts";
import { memoryStorage } from "./outbox.ts";
import type { ConnectionState, Transport } from "./transport.ts";
import type { ClientFrame, HostFrame } from "./wire.ts";

describe("settings watcher isolation", () => {
  it("reports a throwing watcher once and still delivers updates and refusals to later watchers", () => {
    class Scripted implements Transport {
      state: ConnectionState = "connecting";
      sent: ClientFrame[] = [];
      private frameCbs = new Set<(frame: HostFrame) => void>();
      private stateCbs = new Set<(state: ConnectionState) => void>();
      send(frame: ClientFrame) { this.sent.push(frame); }
      onFrame(cb: (frame: HostFrame) => void) { this.frameCbs.add(cb); return () => { this.frameCbs.delete(cb); }; }
      onState(cb: (state: ConnectionState) => void) { this.stateCbs.add(cb); return () => { this.stateCbs.delete(cb); }; }
      open() { this.state = "open"; for (const cb of this.stateCbs) cb("open"); }
      close() { this.state = "closed"; for (const cb of this.stateCbs) cb("closed"); }
      emit(frame: HostFrame) { for (const cb of this.frameCbs) cb(frame); }
    }
    const transport = new Scripted();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    transport.open();
    const error = new Error("watcher failed");
    const log = vi.spyOn(console, "error").mockImplementation(() => {});
    try {
      const stopFirst = client.watchSettings(() => { throw error; });
      const seen: unknown[] = [];
      const stopSecond = client.watchSettings((settings) => seen.push(settings));
      const sub = transport.sent.find((frame) => frame.type === "subscribe_settings");
      if (!sub || sub.type !== "subscribe_settings") throw new Error("missing settings subscription");
      const settings = defaultFakeHostSettings();
      transport.emit({ type: "settings", subId: sub.subId, settings });
      expect(seen.at(-1)).toEqual(settings);
      expect(log).toHaveBeenCalledTimes(1);
      expect(log).toHaveBeenLastCalledWith("Host settings watcher failed", error);
      transport.emit({ type: "error", subId: sub.subId, code: "not_available", message: "unavailable" });
      expect(seen.at(-1)).toBeNull();
      expect(log).toHaveBeenCalledTimes(2);
      expect(log).toHaveBeenLastCalledWith("Host settings watcher failed", error);
      stopFirst(); stopSecond();
    } finally {
      log.mockRestore();
    }
  });
});

