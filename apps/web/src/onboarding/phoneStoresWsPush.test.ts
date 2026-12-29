// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { HostClient } from "../host/client.ts";
import { phoneAccountAdmitsStore, phoneAccountAdmitsStoreFor } from "./phoneAccountAdmitsStore.ts";
import { phoneSignKeyBindsStore, phoneSignKeyBindsStoreFor } from "./phoneSignKeyBindsStore.ts";

type StatusListener = (status: Record<string, unknown> | null) => void;

function makeStatusClient() {
  const listeners = new Set<StatusListener>();
  let latest: Record<string, unknown> | null = null;
  const client = {
    watchHostStatus(cb: StatusListener) {
      listeners.add(cb);
      cb(latest);
      return () => {
        listeners.delete(cb);
      };
    },
  } as unknown as HostClient;
  return {
    client,
    emit(status: Record<string, unknown> | null) {
      latest = status;
      for (const cb of [...listeners]) cb(status);
    },
  };
}

describe("WS-pushed phone account admits & sign-key binds (zero blind 3s HTTP polling)", () => {
  const HTTP = { baseUrl: "http://127.0.0.1:4193", token: "tok" };

  beforeEach(() => {
    vi.useFakeTimers();
  });

  afterEach(() => {
    phoneAccountAdmitsStore.__resetForTests();
    phoneSignKeyBindsStore.__resetForTests();
    vi.useRealTimers();
    vi.restoreAllMocks();
  });

  it("issues 0 HTTP GETs when host_status advertises phoneAccountAdmitsPush and delivers live WS updates", async () => {
    const fetchMock = vi.fn(async () => new Response(JSON.stringify({ requests: [] }), { status: 200 }));
    phoneAccountAdmitsStore.__resetForTests({ config: HTTP, fetchImpl: fetchMock as unknown as typeof fetch });

    const { client, emit } = makeStatusClient();
    const store = phoneAccountAdmitsStoreFor(client);
    const changes = vi.fn();
    const stop = store.subscribe(changes);

    // Before first host_status frame: no blind HTTP poll starts.
    await vi.advanceTimersByTimeAsync(15_000);
    expect(fetchMock).not.toHaveBeenCalled();

    // Host advertises WS push with 0 pending requests -> still 0 HTTP GETs across minutes.
    emit({ type: "host_status", phoneAccountAdmitsPush: true });
    await vi.advanceTimersByTimeAsync(120_000);
    expect(fetchMock).not.toHaveBeenCalled();
    expect(store.getSnapshot()).toEqual([]);

    // Host pushes a pending phone admit over WS -> surfaced immediately with 0 HTTP GETs.
    emit({
      type: "host_status",
      phoneAccountAdmitsPush: true,
      phoneAccountAdmits: [
        {
          id: "admit-1",
          deviceName: "Jun's iPhone",
          platform: "ios",
          code: "123456",
          fingerprint: "ABCD 1234",
          at: 1_000,
          expiresAt: 2_000,
        },
      ],
    });
    expect(store.getSnapshot()).toHaveLength(1);
    expect(store.getSnapshot()[0]?.deviceName).toBe("Jun's iPhone");
    expect(changes).toHaveBeenCalledTimes(1);
    expect(fetchMock).not.toHaveBeenCalled();

    // Host clears pending admits over WS -> empties immediately.
    emit({ type: "host_status", phoneAccountAdmitsPush: true });
    expect(store.getSnapshot()).toEqual([]);
    expect(changes).toHaveBeenCalledTimes(2);
    stop();
  });

  it("issues 0 HTTP GETs when host_status advertises phoneSignKeyBindsPush and delivers live WS updates", async () => {
    const fetchMock = vi.fn(async () => new Response(JSON.stringify({ requests: [] }), { status: 200 }));
    phoneSignKeyBindsStore.__resetForTests({ config: HTTP, fetchImpl: fetchMock as unknown as typeof fetch });

    const { client, emit } = makeStatusClient();
    const store = phoneSignKeyBindsStoreFor(client);
    const changes = vi.fn();
    const stop = store.subscribe(changes);

    emit({ type: "host_status", phoneSignKeyBindsPush: true });
    await vi.advanceTimersByTimeAsync(120_000);
    expect(fetchMock).not.toHaveBeenCalled();
    expect(store.getSnapshot()).toEqual([]);

    emit({
      type: "host_status",
      phoneSignKeyBindsPush: true,
      phoneSignKeyBinds: [
        {
          bindId: "bind-1",
          phoneId: "phone-1",
          phoneName: "Owner iPhone",
          noisePub: "AAAA",
          signPub: "BBBB11111111111111111111ZZZZ",
          pairingGen: 3,
          createdAtMs: 1_000,
          expiresAtMs: 2_000,
        },
      ],
    });
    expect(store.getSnapshot()).toHaveLength(1);
    expect(store.getSnapshot()[0]?.bindId).toBe("bind-1");
    expect(changes).toHaveBeenCalledTimes(1);
    expect(fetchMock).not.toHaveBeenCalled();
    stop();
  });

  it("falls back safely to HTTP polling ONLY when an older host lacks the WS push flag", async () => {
    const fetchMock = vi.fn(async () => new Response(JSON.stringify({ requests: [] }), { status: 200 }));
    phoneAccountAdmitsStore.__resetForTests({ config: HTTP, fetchImpl: fetchMock as unknown as typeof fetch });

    const { client, emit } = makeStatusClient();
    const store = phoneAccountAdmitsStoreFor(client);
    const stop = store.subscribe(() => {});

    // Older host omits phoneAccountAdmitsPush -> fallback polling activates.
    emit({ type: "host_status" });
    await vi.advanceTimersByTimeAsync(3_500);
    expect(fetchMock.mock.calls.length).toBeGreaterThanOrEqual(2);

    // Upgrading / reconnecting to a host with WS push immediately cancels fallback polling.
    fetchMock.mockClear();
    emit({ type: "host_status", phoneAccountAdmitsPush: true });
    await vi.advanceTimersByTimeAsync(30_000);
    expect(fetchMock).not.toHaveBeenCalled();
    stop();
  });
});
