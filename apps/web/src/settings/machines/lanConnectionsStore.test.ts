// waitForLanListener (review r1 P1): only a reported listener address counts; a status without "direct" (Pen not
// answered yet, or older than v1.12) or with "off" keeps waiting, and the watcher is always released.
import { describe, expect, it, vi } from "vitest";
import type { LanConnectionsStatus } from "@goat2/contracts-rs";
import type { HostClient } from "../../host/client.ts";
import { readLanConnections, waitForLanListener } from "./lanConnectionsStore.ts";

function fakeClient(replay: LanConnectionsStatus | null) {
  let cb: ((lan: LanConnectionsStatus | null) => void) | null = null;
  const stop = vi.fn(() => { cb = null; });
  const client = {
    watchLanConnections(next: (lan: LanConnectionsStatus | null) => void) {
      cb = next;
      next(replay);
      return stop;
    },
  } as unknown as HostClient;
  return { client, stop, push: (lan: LanConnectionsStatus | null) => cb?.(lan) };
}

const on = (direct?: string, directError?: string): LanConnectionsStatus =>
  ({ enabled: true, setting: true, leased: false, relayOnly: false, ...(direct !== undefined ? { direct } : {}), ...(directError !== undefined ? { directError } : {}) }) as LanConnectionsStatus;

describe("waitForLanListener", () => {
  it("waits through a status without a listener address and resolves on the address", async () => {
    const f = fakeClient(on());
    let result: unknown = null;
    const wait = waitForLanListener(f.client, 1000).then((r) => { result = r; });
    await Promise.resolve();
    expect(result, "no direct field is not a listener").toBeNull();
    f.push(on("off"));
    await Promise.resolve();
    expect(result).toBeNull();
    f.push(on(null as unknown as string));
    await Promise.resolve();
    expect(result).toBeNull();
    f.push(on("100.101.102.103:47021"));
    await wait;
    expect(result).toEqual({ kind: "listening" });
    expect(f.stop).toHaveBeenCalled();
  });

  it("resolves at once from a replayed address and releases the watcher", async () => {
    const f = fakeClient(on("192.168.1.20:47021"));
    expect(await waitForLanListener(f.client, 1000)).toEqual({ kind: "listening" });
    expect(f.stop).toHaveBeenCalled();
  });

  it("reports a failed open, and times out when Pen never reports", async () => {
    const failed = fakeClient(on("failed", "address already in use"));
    expect(await waitForLanListener(failed.client, 1000)).toEqual({ kind: "failed", message: "address already in use" });
    vi.useFakeTimers();
    try {
      const silent = fakeClient(on());
      const wait = waitForLanListener(silent.client, 1000);
      vi.advanceTimersByTime(1001);
      expect(await wait).toEqual({ kind: "timeout" });
      expect(silent.stop).toHaveBeenCalled();
    } finally {
      vi.useRealTimers();
    }
  });

  it("can be abandoned: abort stops waiting without an answer", async () => {
    const f = fakeClient(on());
    const ctl = new AbortController();
    const wait = waitForLanListener(f.client, 1000, ctl.signal);
    ctl.abort();
    expect(await wait).toEqual({ kind: "aborted" });
    expect(f.stop).toHaveBeenCalled();
  });
});

describe("readLanConnections", () => {
  it("parses host_status.lanConnections through @goat2/client and ignores malformed payloads", async () => {
    const readWith = async (replay: Record<string, unknown>) => {
      const stop = vi.fn();
      const client = { watchHostStatus(next: (s: Record<string, unknown>) => void) { next(replay); return stop; } } as unknown as HostClient;
      const res = await readLanConnections(client, 1000);
      expect(stop).toHaveBeenCalledTimes(1);
      return res;
    };
    expect(await readWith({ lanConnections: { enabled: true, mode: "tailnet", extra: 1 } })).toEqual({ kind: "known", lan: { enabled: true, mode: "tailnet" } });
    expect(await readWith({ lanConnections: { mode: "lan" } })).toEqual({ kind: "known", lan: null });
  });
});
