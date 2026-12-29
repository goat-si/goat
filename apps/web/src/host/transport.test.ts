import { afterEach, describe, expect, it, vi } from "vitest";
import type { ClientWsZstdCodec } from "@goat2/client/client-ws-zstd";
import { isLoopbackWsUrl, WebSocketTransport, type TransportEndpoint } from "./transport.ts";
import { SwitchableTransport } from "./switchableTransport.ts";
import { readSendTrace, sendTraceDigest } from "./sendTrace.ts";
import { HostClient } from "./client.ts";
import { memoryStorage } from "./outbox.ts";

const localUrl = "ws://127.0.0.1:4123/ws";
const remoteUrl = "wss://studio.tailnet.ts.net:4123/ws";

class FakeSocket {
  static OPEN = 1;
  static instances: FakeSocket[] = [];
  readonly url: string;
  readyState = 0;
  bufferedAmount = 0;
  onopen: (() => void) | null = null;
  onclose: (() => void) | null = null;
  onmessage: ((event: { data: unknown }) => void) | null = null;

  constructor(url: string) {
    this.url = url;
    FakeSocket.instances.push(this);
  }

  open() {
    this.readyState = 1;
    this.onopen?.();
  }

  close() {
    this.readyState = 3;
    this.onclose?.();
  }

  send(_data?: string) {}
}

function jsonResponse(status: number, body: unknown): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json" },
  });
}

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

function useTimedSocket() {
  vi.useFakeTimers();
  vi.stubGlobal("WebSocket", FakeSocket);
}

function ticketTransport(
  fetchMock: (url: string, init?: RequestInit) => unknown,
  token = "secret-token",
  url = localUrl,
) {
  vi.stubGlobal("fetch", fetchMock);
  return new WebSocketTransport(url, token);
}

function pendingTickets() {
  useTimedSocket();
  const resolvers: Array<(res: Response) => void> = [];
  const signals: Array<AbortSignal | undefined> = [];
  const fetchMock = vi.fn((_url: string, init?: RequestInit) => {
    signals.push(init?.signal ?? undefined);
    return new Promise<Response>((resolve) => {
      resolvers.push(resolve);
    });
  });
  const transport = ticketTransport(fetchMock);
  expect(fetchMock).toHaveBeenCalledTimes(1);
  return { transport, resolvers, signals, fetchMock };
}

async function failedTicket(status: number, error: string) {
  vi.stubGlobal("WebSocket", FakeSocket);
  const transport = ticketTransport(vi.fn().mockResolvedValue(jsonResponse(status, { error })));
  const refusals: string[] = [];
  transport.onRefusal((r) => refusals.push(r));
  await until(() => transport.state === "closed", `HTTP ${status} to close the transport`);
  return { transport, refusals };
}

afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
  FakeSocket.instances = [];
});

describe("WebSocketTransport /auth/ws-ticket", () => {
  it("records socket state and buffer without the send payload", () => {
    vi.stubGlobal("WebSocket", FakeSocket);
    const transport = new WebSocketTransport(localUrl, "");
    const socket = FakeSocket.instances[0]!;
    socket.open();
    socket.bufferedAmount = 42;
    transport.send({ type: "send_input", reqId: "r", clientRequestId: "abcdefgh-5-abc123", threadId: "thread", text: "private-message", mode: "followup" });
    const event = readSendTrace().findLast((entry) => entry.requestDigest === sendTraceDigest("abcdefgh-5-abc123"));
    expect(event).toMatchObject({ stage: "websocket_send", readyState: 1, bufferedAmount: 42 });
    expect(JSON.stringify(event)).not.toContain("private-message");
    transport.close();
  });
  it("mints a single-use ticket over POST /auth/ws-ticket and connects with ?ticket= (never ?token=)", async () => {
    useTimedSocket();
    const fetchMock = vi.fn().mockResolvedValue(
      jsonResponse(200, { ticket: "ticket-abc-123", expiresInSecs: 30, expiresAtMs: 999999 }),
    );
    const transport = ticketTransport(fetchMock, "secret-ui-token");
    await until(() => FakeSocket.instances.length > 0, "the ticket socket");

    expect(fetchMock).toHaveBeenCalledTimes(1);
    const [url, init] = fetchMock.mock.calls[0] as [string, RequestInit];
    expect(url).toBe("http://127.0.0.1:4123/auth/ws-ticket");
    expect(init.method).toBe("POST");
    expect((init.headers as Record<string, string>).Authorization).toBe("Bearer secret-ui-token");

    expect(FakeSocket.instances).toHaveLength(1);
    const wsUrl = new URL(FakeSocket.instances[0]!.url);
    expect(wsUrl.searchParams.get("ticket")).toBe("ticket-abc-123");
    expect(wsUrl.searchParams.get("token")).toBeNull();

    FakeSocket.instances[0]!.open();
    expect(transport.state).toBe("open");
    transport.close();
  });

  it("derives https://.../auth/ws-ticket for wss:// URLs", async () => {
    useTimedSocket();
    const fetchMock = vi.fn().mockResolvedValue(jsonResponse(200, { ticket: "wss-ticket-1" }));
    const transport = ticketTransport(fetchMock, "tls-token", "wss://127.0.0.1:8443/ws");
    await until(() => FakeSocket.instances.length > 0, "the ticket socket");

    expect(fetchMock.mock.calls[0]?.[0]).toBe("https://127.0.0.1:8443/auth/ws-ticket");
    expect(FakeSocket.instances).toHaveLength(1);
    expect(new URL(FakeSocket.instances[0]!.url).searchParams.get("ticket")).toBe("wss-ticket-1");
    transport.close();
  });

  it.each([404, 405, 501])(
    "falls back cleanly to ?token= when older host returns %i for /auth/ws-ticket",
    async (status) => {
      useTimedSocket();
      const fetchMock = vi.fn().mockResolvedValue(new Response(null, { status }));
      const transport = ticketTransport(fetchMock, "legacy-token");
      await until(() => FakeSocket.instances.length > 0, "the fallback socket");

      expect(FakeSocket.instances).toHaveLength(1);
      const wsUrl = new URL(FakeSocket.instances[0]!.url);
      expect(wsUrl.searchParams.get("token")).toBe("legacy-token");
      expect(wsUrl.searchParams.get("ticket")).toBeNull();
      transport.close();
    },
  );

  it("never leaks ?token= on 401 Unauthorized and reconnects with exponential backoff", async () => {
    useTimedSocket();
    const fetchMock = vi
      .fn()
      .mockResolvedValueOnce(jsonResponse(401, { error: "unauthorized" }))
      .mockResolvedValueOnce(jsonResponse(200, { ticket: "recovered-ticket" }));
    const states: string[] = [];
    const transport = ticketTransport(fetchMock);
    transport.onState((s) => states.push(s));
    await until(() => transport.state === "closed", "the 401 to close the transport");

    expect(FakeSocket.instances).toHaveLength(0);
    expect(transport.state).toBe("closed");

    // Advance past initial 500ms backoff -> retries ticket fetch and opens WS with ?ticket=.
    await vi.advanceTimersByTimeAsync(500);
    await until(() => FakeSocket.instances.length > 0, "the retried ticket socket");

    expect(fetchMock).toHaveBeenCalledTimes(2);
    expect(FakeSocket.instances).toHaveLength(1);
    const wsUrl = new URL(FakeSocket.instances[0]!.url);
    expect(wsUrl.searchParams.get("ticket")).toBe("recovered-ticket");
    expect(wsUrl.searchParams.get("token")).toBeNull();
    expect(states).toContain("closed");
    transport.close();
  });

  // P1-01.5 (GOAT 1 #3472/#3473): the host refusing this device is told apart from a passing failure (v1 blocks the
  // connection for authentication or permission and the client hides what it cached, useKeptPerComputer.ts:133-134).
  it.each([
    [401, "authentication"],
    [403, "permission"],
  ] as const)("tells its listeners the host refused this device when the ticket answers %i", async (status, reason) => {
    const { transport, refusals } = await failedTicket(status, "no");
    expect(refusals).toEqual([reason]);
    expect(FakeSocket.instances).toHaveLength(0);
    transport.close();
  });

  it.each([429, 500, 503])("a %i from the ticket is no refusal (guard)", async (status) => {
    const { transport, refusals } = await failedTicket(status, "busy");
    expect(refusals).toEqual([]);
    transport.close();
  });

  it("never leaks ?token= on network failure and schedules backoff reconnect", async () => {
    useTimedSocket();
    const fetchMock = vi
      .fn()
      .mockRejectedValueOnce(new TypeError("Failed to fetch"))
      .mockRejectedValueOnce(new TypeError("Failed to fetch"))
      .mockResolvedValueOnce(jsonResponse(200, { ticket: "after-net-recovery" }));
    const transport = ticketTransport(fetchMock);
    await until(() => transport.state === "closed", "the failed fetch to close the transport");

    expect(FakeSocket.instances).toHaveLength(0);
    expect(transport.state).toBe("closed");

    // First retry after 500ms fails too -> next retry waits 1000ms.
    await vi.advanceTimersByTimeAsync(500);
    await until(() => fetchMock.mock.calls.length === 2 && transport.state === "closed", "the second failed fetch");
    expect(fetchMock).toHaveBeenCalledTimes(2);
    expect(FakeSocket.instances).toHaveLength(0);

    await vi.advanceTimersByTimeAsync(500);
    await drainEventLoop();
    expect(fetchMock).toHaveBeenCalledTimes(2);

    await vi.advanceTimersByTimeAsync(500);
    await until(() => FakeSocket.instances.length > 0, "the recovered ticket socket");
    expect(fetchMock).toHaveBeenCalledTimes(3);
    expect(FakeSocket.instances).toHaveLength(1);
    expect(new URL(FakeSocket.instances[0]!.url).searchParams.get("ticket")).toBe(
      "after-net-recovery",
    );
    transport.close();
  });

  it("aborts in-flight ticket fetch on close() and never opens a stale WebSocket", async () => {
    const { transport, signals, resolvers } = pendingTickets();
    expect(signals[0]?.aborted).toBe(false);

    transport.close();
    expect(signals[0]?.aborted).toBe(true);

    // Even if the stale fetch resolves later, no WebSocket is opened.
    resolvers[0]!(jsonResponse(200, { ticket: "stale-ticket" }));
    await drainEventLoop();
    expect(FakeSocket.instances).toHaveLength(0);
  });

  it("aborts superseded ticket fetch on wake() and opens only the latest ticket's WebSocket", async () => {
    const { transport, signals, resolvers, fetchMock } = pendingTickets();

    // Wake while first fetch is still pending supersedes it.
    transport.wake("application-active-long");
    expect(signals[0]?.aborted).toBe(true);
    expect(fetchMock).toHaveBeenCalledTimes(2);
    expect(signals[1]?.aborted).toBe(false);

    // Resolving the first (superseded) fetch does nothing.
    resolvers[0]!(jsonResponse(200, { ticket: "old-ticket" }));
    await drainEventLoop();
    expect(FakeSocket.instances).toHaveLength(0);

    // Resolving the second (current) fetch opens the WebSocket with the new ticket.
    resolvers[1]!(jsonResponse(200, { ticket: "fresh-ticket" }));
    await until(() => FakeSocket.instances.length > 0, "the fresh ticket socket");
    await drainEventLoop();
    expect(FakeSocket.instances).toHaveLength(1);
    expect(new URL(FakeSocket.instances[0]!.url).searchParams.get("ticket")).toBe("fresh-ticket");
    transport.close();
  });
});

describe("WebSocketTransport endpoint handover without reload (P4-A)", () => {
  it("waits without an address, connects when the endpoint arrives and rebinds on a new server start", () => {
    vi.stubGlobal("WebSocket", FakeSocket);
    let push: ((endpoint: TransportEndpoint) => void) | null = null;
    let unsubscribed = false;
    const transport = new WebSocketTransport(null, null, {
      subscribeEndpoint: (listener) => {
        push = listener;
        return () => {
          unsubscribed = true;
        };
      },
    });
    const states: string[] = [];
    transport.onState((state) => states.push(state));
    expect(transport.state).toBe("connecting");
    expect(FakeSocket.instances).toHaveLength(0);

    push!({ wsUrl: localUrl, token: "", status: "ready" });
    expect(FakeSocket.instances).toHaveLength(1);
    FakeSocket.instances[0]!.open();
    expect(transport.state).toBe("open");

    // Same endpoint again: nothing happens.
    push!({ wsUrl: localUrl, token: "", status: "ready" });
    expect(FakeSocket.instances).toHaveLength(1);

    // The host restarts on another port: the old socket is dropped (its close is ignored) and a new one opens.
    push!({ wsUrl: "ws://127.0.0.1:4999/ws", token: "", status: "ready" });
    expect(FakeSocket.instances).toHaveLength(2);
    expect(FakeSocket.instances[0]!.readyState).toBe(3);
    expect(new URL(FakeSocket.instances[1]!.url).port).toBe("4999");
    FakeSocket.instances[1]!.open();
    expect(transport.state).toBe("open");

    transport.close();
    expect(unsubscribed).toBe(true);
    // The restart reads as a disconnect ("closed") before the new connection, so the client's cleanup runs.
    expect(states).toEqual(["connecting", "open", "closed", "connecting", "open"]);
  });

  it("drops the socket at once when the endpoint is cleared and tells a host that is down", () => {
    useTimedSocket();
    const transport = new WebSocketTransport(localUrl, "");
    FakeSocket.instances[0]!.open();
    const states: string[] = [];
    transport.onState((state) => states.push(state));
    transport.setEndpoint(null, null, "pending");
    expect(transport.state).toBe("connecting");
    expect(states).toEqual(["closed", "connecting"]);
    expect(FakeSocket.instances[0]!.readyState).toBe(3);
    transport.setEndpoint(null, null, "down");
    expect(transport.state).toBe("closed");
    // No reconnect to the old address while there is no endpoint.
    vi.advanceTimersByTime(60_000);
    expect(FakeSocket.instances).toHaveLength(1);
    transport.close();
  });

  it("re-mints a ticket with the new token after a new server start (never the stale one)", async () => {
    useTimedSocket();
    const fetchMock = vi.fn().mockImplementation(() => Promise.resolve(jsonResponse(200, { ticket: "fresh" })));
    vi.stubGlobal("fetch", fetchMock);
    const transport = new WebSocketTransport(null, null);
    transport.setEndpoint(localUrl, "token-one");
    await until(() => FakeSocket.instances.length === 1, "the first socket");
    transport.setEndpoint(localUrl, "token-two");
    await until(() => FakeSocket.instances.length === 2, "the second socket");
    const auth = fetchMock.mock.calls.map(([, init]) => (init as RequestInit).headers as Record<string, string>);
    expect(auth.map((headers) => headers.Authorization)).toEqual(["Bearer token-one", "Bearer token-two"]);
    transport.close();
  });
});

describe("HostClient on a desktop transport that rebinds (P4-A)", () => {
  it("settles a retained command when the host restarts, instead of leaving it pending forever", async () => {
    vi.stubGlobal("WebSocket", FakeSocket);
    const transport = new WebSocketTransport(localUrl, "");
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    FakeSocket.instances[0]!.open();
    expect(client.getSnapshot().connection).toBe("open");
    // delete_thread is retained while connected: only a disconnect settles it.
    const result = client.command({ type: "delete_thread", clientRequestId: "c-1", threadId: "t-1" } as never);
    transport.setEndpoint(null, null, "pending");
    await expect(result).resolves.toMatchObject({ ok: false });
    expect(client.getSnapshot().connection).toBe("connecting");
    client.close();
  });
});

function recordingTransport(url = localUrl, loadZstdCodec: () => Promise<ClientWsZstdCodec | null> = async () => null) {
  const sent: string[] = [];
  const closes: Array<{ code?: number; reason?: string }> = [];
  class RecordingSocket extends FakeSocket {
    binaryType = "blob";
    override send(data: string) {
      sent.push(data);
    }
    override close(code?: number, reason?: string) {
      if (code !== undefined && code !== 1000 && (code < 3000 || code > 4999)) {
        throw new Error(`InvalidAccessError: invalid WebSocket close code ${code}`);
      }
      closes.push({ ...(code !== undefined ? { code } : {}), ...(reason !== undefined ? { reason } : {}) });
      super.close();
    }
    emitMessage(data: unknown) {
      this.onmessage?.({ data });
    }
    grant(granted: string[], zstdDictHash?: string) {
      this.emitMessage(JSON.stringify({ type: "transport_negotiated", granted, zstdDictHash }));
    }
  }
  vi.stubGlobal("WebSocket", RecordingSocket);
  const transport = new WebSocketTransport(url, "", { loadZstdCodec });
  const socket = FakeSocket.instances[0];
  if (!(socket instanceof RecordingSocket)) throw new Error("Expected a recording socket");
  return { transport, socket, sent, closes };
}

function collectFrames(transport: WebSocketTransport) {
  const frames: Array<{ type: string; bytes?: Uint8Array }> = [];
  transport.onFrame((frame) => frames.push(frame));
  return frames;
}

function expectTerminalOffer(sent: string[]) {
  expect(JSON.parse(sent[0] ?? "{}")).toEqual({
    type: "transport_negotiate",
    offer: ["terminal_ws.binary/1", "client-ping/1", "terminal_seq/1"],
  });
}

describe("WebSocketTransport client_ws.zstd/1 (P14-3)", () => {
  it("sets binaryType=arraybuffer, offers client_ws.zstd/1 + dict hash, decodes binary frames, and swallows transport_negotiated", async () => {
    const {
      CLIENT_WS_ZSTD_HEADER_LEN,
      CLIENT_WS_ZSTD_MAGIC_0,
      CLIENT_WS_ZSTD_MAGIC_1,
      CLIENT_WS_ZSTD_TAG_IDENTITY,
      createClientWsZstdCodec,
    } = await import("@goat2/client/client-ws-zstd");
    const codec = createClientWsZstdCodec();
    const { transport, socket, sent } = recordingTransport(remoteUrl, async () => codec);
    const frames = collectFrames(transport);
    expect(socket.binaryType).toBe("arraybuffer");
    socket.open();
    await until(() => sent.length > 0, "transport_negotiate offer");
    const offer = JSON.parse(sent[0] ?? "{}") as { type?: string; offer?: string[] };
    expect(offer.type).toBe("transport_negotiate");
    expect(offer.offer).toEqual(["client_ws.zstd/1", `dict:${codec.dictHash}`, "terminal_ws.binary/1", "client-ping/1", "terminal_seq/1"]);

    // Host grants client_ws.zstd/1 + dict hash; transport consumes it internally without emitting to frameCbs.
    socket.grant(["client_ws.zstd/1", `dict:${codec.dictHash}`], codec.dictHash);
    expect(frames).toHaveLength(0);

    // Deliver a valid Z1 binary frame (identity tag 0x00 carrying JSON HostFrame) as ArrayBuffer.
    const jsonText = JSON.stringify({ type: "ping", at: "2026-12-12T10:00:00Z" });
    const payload = new TextEncoder().encode(jsonText);
    const buf = new Uint8Array(CLIENT_WS_ZSTD_HEADER_LEN + payload.length);
    buf[0] = CLIENT_WS_ZSTD_MAGIC_0;
    buf[1] = CLIENT_WS_ZSTD_MAGIC_1;
    buf[2] = CLIENT_WS_ZSTD_TAG_IDENTITY;
    buf[3] = 0;
    buf[4] = (payload.length >>> 24) & 0xff;
    buf[5] = (payload.length >>> 16) & 0xff;
    buf[6] = (payload.length >>> 8) & 0xff;
    buf[7] = payload.length & 0xff;
    buf.set(payload, CLIENT_WS_ZSTD_HEADER_LEN);
    socket.emitMessage(buf.buffer);

    expect(frames).toEqual([{ type: "ping", at: "2026-12-12T10:00:00Z" }]);
    transport.close();
  });

  it("fails open to plain identity JSON when the lazy decoder fails to load", async () => {
    const { transport, socket, sent } = recordingTransport();
    const frames = collectFrames(transport);
    socket.open();
    await until(() => sent.length > 0, "standalone terminal_ws.binary/1 offer");

    expectTerminalOffer(sent);
    socket.emitMessage(JSON.stringify({ type: "ping", at: "now" }));
    expect(frames).toEqual([{ type: "ping", at: "now" }]);
    transport.close();
  });

  it("negotiates terminal_ws.binary/1 standalone when zstd is unavailable and decodes T1 split UTF-8 frames zero-copy", async () => {
    const buildT1 = (
      subId: string,
      terminalId: string,
      epoch: number,
      position: number,
      payload: Uint8Array,
      flags = 0,
    ): ArrayBuffer => {
      const enc = new TextEncoder();
      const subBytes = enc.encode(subId);
      const termBytes = enc.encode(terminalId);
      const buf = new Uint8Array(28 + subBytes.byteLength + termBytes.byteLength + payload.byteLength);
      const view = new DataView(buf.buffer);
      buf[0] = 0x54; // 'T'
      buf[1] = 0x31; // '1'
      buf[2] = 0x01;
      buf[3] = flags;
      view.setBigUint64(4, BigInt(epoch), false);
      view.setBigUint64(12, BigInt(position), false);
      view.setUint16(20, subBytes.byteLength, false);
      view.setUint16(22, termBytes.byteLength, false);
      view.setUint32(24, payload.byteLength, false);
      buf.set(subBytes, 28);
      buf.set(termBytes, 28 + subBytes.byteLength);
      buf.set(payload, 28 + subBytes.byteLength + termBytes.byteLength);
      return buf.buffer;
    };

    const { transport, socket, sent } = recordingTransport();
    const frames = collectFrames(transport);
    socket.open();
    await until(() => sent.length === 1, "single transport_negotiate offer");
    expectTerminalOffer(sent);

    socket.grant(["terminal_ws.binary/1"]);
    expect(frames).toHaveLength(0);

    const full = new TextEncoder().encode("한글🚀");
    const part1 = full.subarray(0, 2); // split inside '한'
    const part2 = full.subarray(2, 8); // rest of '한' + '글' + first 2 bytes of '🚀'
    const part3 = full.subarray(8); // final 2 bytes of '🚀'

    socket.emitMessage(buildT1("sub-1", "term-1", 7, part1.byteLength, part1, 0x02));
    socket.emitMessage(buildT1("sub-1", "term-1", 7, part1.byteLength + part2.byteLength, part2));
    socket.emitMessage(buildT1("sub-1", "term-1", 7, full.byteLength, part3));

    expect(frames).toHaveLength(3);
    expect(frames[0]).toMatchObject({ type: "terminal_output", data: "", reset: true });
    const reassembled = new Uint8Array(full.byteLength);
    let offset = 0;
    for (const frame of frames) {
      expect(frame.bytes).toBeInstanceOf(Uint8Array);
      reassembled.set(frame.bytes!, offset);
      offset += frame.bytes!.byteLength;
    }
    expect(new TextDecoder().decode(reassembled)).toBe("한글🚀");
    transport.close();
  });

  it("closes with 4007 fail-closed on unnegotiated or malformed T1 frames", async () => {
    const { transport, socket, closes } = recordingTransport();
    socket.open();
    await drainEventLoop();

    // T1 frame arriving before transport_negotiated grant must fail closed.
    const unnegotiated = new Uint8Array(28);
    unnegotiated[0] = 0x54;
    unnegotiated[1] = 0x31;
    unnegotiated[2] = 0x01;
    socket.emitMessage(unnegotiated.buffer);
    expect(closes).toEqual([{ code: 4007, reason: "terminal_ws_binary_unnegotiated" }]);
    transport.close();
  });

  it("closes and disables zstd for subsequent reconnects on a corrupt binary frame instead of silently dropping it", async () => {
    const { createClientWsZstdCodec } = await import("@goat2/client/client-ws-zstd");
    const codec = createClientWsZstdCodec();
    const { transport, socket, sent, closes } = recordingTransport(remoteUrl, async () => codec);
    socket.open();
    await until(() => sent.length === 1, "first offer");
    socket.grant(["client_ws.zstd/1", `dict:${codec.dictHash}`]);

    // Corrupt Z1 binary frame triggers browser-valid close(4007) + disables compression on reconnect.
    socket.emitMessage(new Uint8Array([0x5a, 0x31, 0x02, 0x00, 0, 0, 0, 10, 0xff, 0xff]).buffer);
    expect(closes).toEqual([{ code: 4007, reason: "client_ws_zstd_decode_error" }]);
    expect(transport.state).toBe("closed");
    transport.close();
  });

  it("skips client_ws.zstd/1 and lazy codec load on loopback URLs while keeping zstd on remote links", async () => {
    expect(isLoopbackWsUrl("ws://127.0.0.1:4123/ws")).toBe(true);
    expect(isLoopbackWsUrl("ws://127.0.0.2:4123/ws")).toBe(true);
    expect(isLoopbackWsUrl("ws://localhost:4123/ws")).toBe(true);
    expect(isLoopbackWsUrl("ws://app.localhost:4123/ws")).toBe(true);
    expect(isLoopbackWsUrl("ws://[::1]:4123/ws")).toBe(true);
    expect(isLoopbackWsUrl("wss://studio.tailnet.ts.net:4123/ws")).toBe(false);
    expect(isLoopbackWsUrl("ws://100.64.0.10:4123/ws")).toBe(false);
    expect(isLoopbackWsUrl("wss://relay.trygoat.ai/ws")).toBe(false);
    expect(isLoopbackWsUrl("ws://192.168.1.50:4123/ws")).toBe(false);
    expect(isLoopbackWsUrl(null)).toBe(false);

    const { createClientWsZstdCodec } = await import("@goat2/client/client-ws-zstd");
    const codec = createClientWsZstdCodec();
    for (const url of ["ws://127.0.0.1:4123/ws", "ws://localhost:4123/ws", "ws://[::1]:4123/ws"]) {
      FakeSocket.instances = [];
      const loadZstdCodec = vi.fn(async () => codec);
      const { transport, socket, sent } = recordingTransport(url, loadZstdCodec);
      socket.open();
      await until(() => sent.length === 1, `loopback offer for ${url}`);
      expect(loadZstdCodec).not.toHaveBeenCalled();
      expectTerminalOffer(sent);
      transport.close();
    }
  });

  it("H-41 reconnectNow() cancels backoff immediately and forwards through SwitchableTransport", async () => {
    useTimedSocket();
    const fetchMock = vi
      .fn()
      .mockRejectedValueOnce(new TypeError("offline"))
      .mockResolvedValueOnce(jsonResponse(200, { ticket: "manual-now" }));
    const inner = ticketTransport(fetchMock);
    const wrapped = new SwitchableTransport(inner);
    await until(() => inner.state === "closed", "initial failed fetch");
    expect(fetchMock).toHaveBeenCalledTimes(1);

    // Without waiting 500ms for the backoff timer, reconnectNow() retries immediately.
    wrapped.reconnectNow();
    await until(() => FakeSocket.instances.length === 1, "immediate reconnect socket");
    expect(fetchMock).toHaveBeenCalledTimes(2);
    expect(new URL(FakeSocket.instances[0]!.url).searchParams.get("ticket")).toBe("manual-now");
    wrapped.close();
  });
});
