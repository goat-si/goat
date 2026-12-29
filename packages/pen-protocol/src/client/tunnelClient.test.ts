import { describe, expect, it } from "vite-plus/test";
import { closePayload, decodeFrame, encodeFrame, FrameType } from "../wire.ts";
import { fromHex, toHex } from "./bytes.ts";
import { generateX25519 } from "./crypto.ts";
import { PenError } from "./errors.ts";
import { GOAT2_NOISE_PROTO, Kind } from "./noise.ts";
import type { RelaySocketEvent } from "./relayClient.ts";
import { openStream } from "./stream.ts";
import { ManualClock } from "./testing/manualClock.ts";
import { respond, type ResponderAnswer } from "./testing/noiseResponder.ts";
import { seededRandom } from "./testing/seededRandom.ts";
import {
  connectTunnelWithTicket,
  dialTunnel,
  normalizeTunnelRelayOrigin,
  PEN_TICKET_SUBPROTOCOL_PREFIX,
  PEN_TUNNEL_SUBPROTOCOL,
  requestWsTicket,
  TUNNEL_LIMITS,
  type TunnelSocketLike,
} from "./tunnelClient.ts";

const NODE_ID = "cc5gqlek2e2rhfy6rnliqgvlrm";
const SAMPLE_TICKET = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";

class FakeTunnelSocket implements TunnelSocketLike {
  binaryType = "arraybuffer";
  readyState = 0;
  bufferedAmount = 0;
  extensions = "";
  protocol: string;
  readonly sent: Array<Uint8Array | string> = [];
  closedCode: number | undefined;
  readonly #listeners = new Map<string, Set<(event: RelaySocketEvent) => void>>();

  constructor(protocol = PEN_TUNNEL_SUBPROTOCOL) {
    this.protocol = protocol;
  }

  addEventListener(
    type: "open" | "message" | "close" | "error",
    listener: (event: RelaySocketEvent) => void,
  ): void {
    let set = this.#listeners.get(type);
    if (!set) {
      set = new Set();
      this.#listeners.set(type, set);
    }
    set.add(listener);
  }

  removeEventListener(
    type: "open" | "message" | "close" | "error",
    listener: (event: RelaySocketEvent) => void,
  ): void {
    this.#listeners.get(type)?.delete(listener);
  }

  send(data: Uint8Array | string): void {
    this.sent.push(typeof data === "string" ? data : data.slice());
  }

  close(code?: number): void {
    this.readyState = 3;
    this.closedCode = code;
  }

  emitOpen(): void {
    this.readyState = 1;
    for (const fn of this.#listeners.get("open") ?? []) fn({});
  }

  emitMessage(data: Uint8Array | string): void {
    const payload = typeof data === "string" ? data : data.buffer.slice(data.byteOffset, data.byteOffset + data.byteLength);
    for (const fn of this.#listeners.get("message") ?? []) fn({ data: payload });
  }

  emitClose(code: number): void {
    this.readyState = 3;
    for (const fn of this.#listeners.get("close") ?? []) fn({ code });
  }
}

function makeFakeFetch(status: number, body: unknown, onCall?: (url: string, init?: RequestInit) => void) {
  return async (url: string, init?: RequestInit): Promise<Response> => {
    onCall?.(url, init);
    return new Response(JSON.stringify(body), {
      status,
      headers: { "Content-Type": "application/json", "Cache-Control": "no-store" },
    });
  };
}

describe("tunnelClient (/v2/ws-ticket + /v2/tunnel/<nodeId> binary mux over Noise_IK)", () => {
  it("normalizes wss/https and loopback ws/http origins and rejects insecure remote origins", () => {
    expect(normalizeTunnelRelayOrigin("wss://relay.trygoat.ai/")).toEqual({
      wsOrigin: "wss://relay.trygoat.ai",
      httpOrigin: "https://relay.trygoat.ai",
    });
    expect(normalizeTunnelRelayOrigin("https://relay.trygoat.ai")).toEqual({
      wsOrigin: "wss://relay.trygoat.ai",
      httpOrigin: "https://relay.trygoat.ai",
    });
    expect(normalizeTunnelRelayOrigin("ws://127.0.0.1:8080")).toEqual({
      wsOrigin: "ws://127.0.0.1:8080",
      httpOrigin: "http://127.0.0.1:8080",
    });
    expect(() => normalizeTunnelRelayOrigin("ws://relay.trygoat.ai")).toThrow(PenError);
    expect(() => normalizeTunnelRelayOrigin("http://evil.example")).toThrow(PenError);
  });

  it("requestWsTicket sends POST /v2/ws-ticket with Bearer header and zero query-string secrets", async () => {
    let seenUrl = "";
    let seenInit: RequestInit | undefined;
    const res = await requestWsTicket({
      relay: "wss://relay.trygoat.ai",
      nodeId: NODE_ID,
      entitlementToken: "hdr.pay.sig",
      fetch: makeFakeFetch(
        200,
        {
          ticket: SAMPLE_TICKET,
          expiresAtMs: 1_765_000_000_000,
          tunnelPath: "/v2/tunnel/" + NODE_ID,
        },
        (url, init) => {
          seenUrl = url;
          seenInit = init;
        },
      ),
    });

    expect(seenUrl).toBe("https://relay.trygoat.ai/v2/ws-ticket");
    expect(seenUrl).not.toContain("?");
    expect(seenInit?.method).toBe("POST");
    expect(seenInit?.cache).toBe("no-store");
    expect((seenInit?.headers as Record<string, string>)["Authorization"]).toBe("Bearer hdr.pay.sig");
    expect((seenInit?.headers as Record<string, string>)["Content-Type"]).toBe("application/json");
    expect(seenInit?.body).toBe(JSON.stringify({ nodeId: NODE_ID }));
    expect(res).toEqual({
      ticket: SAMPLE_TICKET,
      expiresAtMs: 1_765_000_000_000,
      tunnelPath: "/v2/tunnel/" + NODE_ID,
    });
  });

  it("requestWsTicket fails closed on HTTP 403/401 or mismatched tunnelPath", async () => {
    await expect(
      requestWsTicket({
        relay: "wss://relay.trygoat.ai",
        nodeId: NODE_ID,
        entitlementToken: "tok",
        fetch: makeFakeFetch(403, { error: "forbidden" }),
      }),
    ).rejects.toMatchObject({ code: "ws-ticket-failed", closeCode: 4403 });

    await expect(
      requestWsTicket({
        relay: "wss://relay.trygoat.ai",
        nodeId: NODE_ID,
        entitlementToken: "tok",
        fetch: makeFakeFetch(200, {
          ticket: SAMPLE_TICKET,
          expiresAtMs: 1_765_000_000_000,
          tunnelPath: "/v2/tunnel/nshymb635byhpjrkfgim4b6zji",
        }),
      }),
    ).rejects.toMatchObject({ code: "ws-ticket-invalid" });
  });

  it("connectTunnelWithTicket dials /v2/tunnel/<nodeId> with subprotocols [pen-v2, pen-ticket.<opaque>] and zero query-string secrets", async () => {
    const clock = new ManualClock(1000);
    let dialedUrl = "";
    let dialedProtocols: ReadonlyArray<string> = [];
    const sock = new FakeTunnelSocket(PEN_TUNNEL_SUBPROTOCOL);

    const connectPromise = connectTunnelWithTicket({
      relay: "wss://relay.trygoat.ai",
      nodeId: NODE_ID,
      entitlementToken: "secret.jwt.token",
      fetch: makeFakeFetch(200, {
        ticket: SAMPLE_TICKET,
        expiresAtMs: 1_765_000_030_000,
        tunnelPath: "/v2/tunnel/" + NODE_ID,
      }),
      factory: (url, protocols) => {
        dialedUrl = url;
        dialedProtocols = protocols;
        queueMicrotask(() => sock.emitOpen());
        return sock;
      },
      clock,
    });

    const tunnel = await connectPromise;
    expect(dialedUrl).toBe("wss://relay.trygoat.ai/v2/tunnel/" + NODE_ID);
    expect(dialedUrl).not.toContain(SAMPLE_TICKET);
    expect(dialedUrl).not.toContain("secret.jwt.token");
    expect(dialedUrl).not.toContain("?");
    expect(dialedProtocols).toEqual([
      PEN_TUNNEL_SUBPROTOCOL,
      PEN_TICKET_SUBPROTOCOL_PREFIX + SAMPLE_TICKET,
    ]);
    expect(tunnel.protocol).toBe(PEN_TUNNEL_SUBPROTOCOL);
    tunnel.close(1000);
  });

  it("rejects a relay that echoes pen-ticket.<opaque> or a wrong subprotocol with 4402", async () => {
    const clock = new ManualClock();
    for (const badProto of [PEN_TICKET_SUBPROTOCOL_PREFIX + SAMPLE_TICKET, "wrong-proto"]) {
      const sock = new FakeTunnelSocket(badProto);
      const p = dialTunnel({
        relay: "wss://relay.trygoat.ai",
        nodeId: NODE_ID,
        ticket: SAMPLE_TICKET,
        factory: () => {
          queueMicrotask(() => sock.emitOpen());
          return sock;
        },
        clock,
      });
      await expect(p).rejects.toMatchObject({ code: "relay-subprotocol", closeCode: 4402 });
      expect(sock.closedCode).toBe(4402);
    }
  });

  it("multiplexes multiple concurrent Noise_IK goat2-pen/1 E2EE streams over one tunnel socket with isolated stream close", async () => {
    const clock = new ManualClock(10_000);
    const rng = seededRandom(42);
    const serverStatic = generateX25519(rng.bytes);
    const clientStatic = generateX25519(rng.bytes);

    // Simulated relay + goat2-pen daemon responder sitting behind one /v2/tunnel/<nodeId> socket.
    const serverSessions = new Map<
      number,
      { answer?: ResponderAnswer; confirmed: boolean }
    >();
    const sock = new FakeTunnelSocket(PEN_TUNNEL_SUBPROTOCOL);
    const originalSend = sock.send.bind(sock);
    sock.send = (data) => {
      originalSend(data);
      if (typeof data === "string") {
        if (data === "ping") queueMicrotask(() => sock.emitMessage("pong"));
        return;
      }
      const frame = decodeFrame(data);
      if (!frame) return;
      if (frame.type === FrameType.Open) {
        serverSessions.set(frame.sid, { confirmed: false });
        return;
      }
      if (frame.type === FrameType.Close) {
        serverSessions.delete(frame.sid);
        return;
      }
      if (frame.type === FrameType.Data) {
        const entry = serverSessions.get(frame.sid);
        if (!entry) return;
        if (!entry.answer) {
          const answer = respond({
            kind: Kind.Session,
            nodeId: NODE_ID,
            localStatic: serverStatic,
            message1: frame.payload,
            psk: () => undefined,
            proto: GOAT2_NOISE_PROTO,
            random: rng.bytes,
          });
          entry.answer = answer;
          queueMicrotask(() =>
            sock.emitMessage(encodeFrame(FrameType.Data, frame.sid, answer.message2)),
          );
          return;
        }
        const pt = entry.answer.recv.open(frame.payload);
        if (!entry.confirmed) {
          expect(pt.length).toBe(0); // Empty key confirmation record
          entry.confirmed = true;
          return;
        }
        // Echo stream DATA records back with "echo:" prefix over the encrypted Noise stream.
        if (pt[0] === 0x00) {
          const text = new TextDecoder().decode(pt.subarray(1));
          const replyBody = new TextEncoder().encode(`echo[sid=${frame.sid}]:${text}`);
          const replyRecord = new Uint8Array(1 + replyBody.length);
          replyRecord[0] = 0x00;
          replyRecord.set(replyBody, 1);
          const sealed = entry.answer.send.seal(replyRecord);
          queueMicrotask(() => sock.emitMessage(encodeFrame(FrameType.Data, frame.sid, sealed)));
        }
      }
    };

    const tunnel = await dialTunnel({
      relay: "wss://relay.trygoat.ai",
      nodeId: NODE_ID,
      ticket: SAMPLE_TICKET,
      factory: () => {
        queueMicrotask(() => sock.emitOpen());
        return sock;
      },
      clock,
    });

    // Open two concurrent E2EE Noise_IK ("goat2-pen/1") sessions over the single tunnel socket.
    const [s1, s2] = await Promise.all([
      tunnel.openSession({
        kind: Kind.Session,
        serverNoisePub: serverStatic.publicKey,
        localStatic: clientStatic,
        payload: { v: 1, stream: "service", name: "goat" },
        random: rng.bytes,
      }),
      tunnel.openSession({
        kind: Kind.Session,
        serverNoisePub: serverStatic.publicKey,
        localStatic: clientStatic,
        payload: { v: 1, stream: "service", name: "goat" },
        random: rng.bytes,
      }),
    ]);

    expect(s1.sid).toBe(1);
    expect(s2.sid).toBe(2);
    expect(tunnel.activeStreams).toBe(2);
    expect(toHex(s1.handshakeHash)).toBe(toHex(serverSessions.get(1)!.answer!.handshakeHash));
    expect(toHex(s2.handshakeHash)).toBe(toHex(serverSessions.get(2)!.answer!.handshakeHash));

    const stream1 = openStream(s1.session);
    const stream2 = openStream(s2.session);

    await Promise.all([
      stream1.write(new TextEncoder().encode("hello-one")),
      stream2.write(new TextEncoder().encode("hello-two")),
    ]);

    const [r1, r2] = await Promise.all([stream1.read(), stream2.read()]);
    expect(new TextDecoder().decode(r1!)).toBe("echo[sid=1]:hello-one");
    expect(new TextDecoder().decode(r2!)).toBe("echo[sid=2]:hello-two");

    // Peer closes stream 1 with 4401: stream 1 closes 4401, while stream 2 stays healthy!
    sock.emitMessage(encodeFrame(FrameType.Close, 1, closePayload(4401)));
    expect(await stream1.closed).toBe(4401);
    expect(tunnel.activeStreams).toBe(1);

    await stream2.write(new TextEncoder().encode("still-alive"));
    const r2b = await stream2.read();
    expect(new TextDecoder().decode(r2b!)).toBe("echo[sid=2]:still-alive");

    // Tunnel closes 4403 (e.g. instant revocation): remaining stream 2 closes with 4403.
    sock.emitClose(4403);
    expect(await tunnel.closed).toBe(4403);
    expect(await stream2.closed).toBe(4403);
    expect(tunnel.activeStreams).toBe(0);
  });

  it("sends cumulative a:<bytes> ack every 64 KiB, periodic pings, and closes 4402 on unexpected server FrameOpen", async () => {
    const clock = new ManualClock();
    const sock = new FakeTunnelSocket(PEN_TUNNEL_SUBPROTOCOL);
    const tunnel = await dialTunnel({
      relay: "wss://relay.trygoat.ai",
      nodeId: NODE_ID,
      ticket: SAMPLE_TICKET,
      factory: () => {
        queueMicrotask(() => sock.emitOpen());
        return sock;
      },
      clock,
    });

    const link = tunnel.openLink();
    const chunk = new Uint8Array(TUNNEL_LIMITS.ackEvery);
    sock.emitMessage(encodeFrame(FrameType.Data, 1, chunk));
    const got = await link.receive();
    expect(got.length).toBe(TUNNEL_LIMITS.ackEvery);
    expect(sock.sent).toContain(`a:${TUNNEL_LIMITS.ackEvery + 5}`);

    // Periodic 30s keepalive ping -> pong resolves tunnel.pong.
    clock.advance(TUNNEL_LIMITS.pingMs);
    expect(sock.sent).toContain("ping");
    sock.emitMessage("pong");
    await tunnel.pong;

    // Server MUST NEVER send FrameOpen to a client tunnel -> close 4402.
    sock.emitMessage(encodeFrame(FrameType.Open, 99));
    expect(await tunnel.closed).toBe(4402);
    expect(sock.closedCode).toBe(4402);
    expect(await link.closed).toBe(4402);

    // Ensure hex helper import stays exercised cleanly.
    expect(fromHex("00")).toEqual(new Uint8Array([0]));
  });

  it("aborts connectTunnelWithTicket mid-connect via AbortSignal, closing socket and cancelling timers", async () => {
    const clock = new ManualClock(1000);
    const controller = new AbortController();
    const sock = new FakeTunnelSocket(PEN_TUNNEL_SUBPROTOCOL);
    let resolveFactory!: () => void;
    const factoryStarted = new Promise<void>((resolve) => {
      resolveFactory = resolve;
    });

    const connectPromise = connectTunnelWithTicket({
      relay: "wss://relay.trygoat.ai",
      nodeId: NODE_ID,
      entitlementToken: "secret.jwt.token",
      fetch: makeFakeFetch(200, {
        ticket: SAMPLE_TICKET,
        expiresAtMs: 1_765_000_030_000,
        tunnelPath: "/v2/tunnel/" + NODE_ID,
      }),
      factory: () => {
        resolveFactory();
        return sock;
      },
      clock,
      signal: controller.signal,
    });

    await factoryStarted;
    expect(sock.readyState).toBe(0);

    controller.abort();
    await expect(connectPromise).rejects.toMatchObject({ code: "dial-abandoned" });
    expect(sock.readyState).toBe(3);
    expect(clock.pending()).toBe(0);

    // A late socket open event after abort must not revive timers.
    sock.emitOpen();
    expect(clock.pending()).toBe(0);
  });

  it("rejects dialTunnel with dial-timeout and closes socket when WebSocket stalls past dial timeout", async () => {
    const clock = new ManualClock(5000);
    const sock = new FakeTunnelSocket(PEN_TUNNEL_SUBPROTOCOL);

    const dialPromise = dialTunnel({
      relay: "wss://relay.trygoat.ai",
      nodeId: NODE_ID,
      ticket: SAMPLE_TICKET,
      factory: () => sock,
      clock,
    });

    clock.advance(TUNNEL_LIMITS.dialMs);
    await expect(dialPromise).rejects.toMatchObject({ code: "dial-timeout", closeCode: 4408 });
    expect(sock.readyState).toBe(3);
    expect(clock.pending()).toBe(0);

    // Custom dialTimeoutMs is respected and pre-aborted signal rejects without invoking factory.
    const sock2 = new FakeTunnelSocket(PEN_TUNNEL_SUBPROTOCOL);
    const customPromise = dialTunnel({
      relay: "wss://relay.trygoat.ai",
      nodeId: NODE_ID,
      ticket: SAMPLE_TICKET,
      factory: () => sock2,
      clock,
      dialTimeoutMs: 2500,
    });
    clock.advance(2500);
    await expect(customPromise).rejects.toMatchObject({ code: "dial-timeout", closeCode: 4408 });
    expect(sock2.readyState).toBe(3);
    expect(clock.pending()).toBe(0);

    const preAborted = new AbortController();
    preAborted.abort();
    let preAbortedFactoryCalled = false;
    await expect(
      dialTunnel({
        relay: "wss://relay.trygoat.ai",
        nodeId: NODE_ID,
        ticket: SAMPLE_TICKET,
        factory: () => {
          preAbortedFactoryCalled = true;
          return new FakeTunnelSocket(PEN_TUNNEL_SUBPROTOCOL);
        },
        clock,
        signal: preAborted.signal,
      }),
    ).rejects.toMatchObject({ code: "dial-abandoned" });
    expect(preAbortedFactoryCalled).toBe(false);
    expect(clock.pending()).toBe(0);

    // Aborting signal AFTER open must not close the established tunnel.
    const postOpenAbort = new AbortController();
    const sock3 = new FakeTunnelSocket(PEN_TUNNEL_SUBPROTOCOL);
    const openPromise = dialTunnel({
      relay: "wss://relay.trygoat.ai",
      nodeId: NODE_ID,
      ticket: SAMPLE_TICKET,
      factory: () => {
        queueMicrotask(() => sock3.emitOpen());
        return sock3;
      },
      clock,
      signal: postOpenAbort.signal,
    });
    const openTunnel = await openPromise;
    postOpenAbort.abort();
    expect(sock3.readyState).toBe(1);
    openTunnel.close(1000);
    expect(clock.pending()).toBe(0);
  });

  it("openSession does not leak a stream slot or send FrameOpen when startInitiator throws", async () => {
    const clock = new ManualClock(10_000);
    const rng = seededRandom(99);
    const clientStatic = generateX25519(rng.bytes);
    const sock = new FakeTunnelSocket(PEN_TUNNEL_SUBPROTOCOL);

    const tunnel = await dialTunnel({
      relay: "wss://relay.trygoat.ai",
      nodeId: NODE_ID,
      ticket: SAMPLE_TICKET,
      factory: () => {
        queueMicrotask(() => sock.emitOpen());
        return sock;
      },
      clock,
    });

    const invalidServerNoisePub = new Uint8Array(16);
    await expect(
      tunnel.openSession({
        kind: Kind.Session,
        serverNoisePub: invalidServerNoisePub,
        localStatic: clientStatic,
        payload: { v: 1, stream: "service", name: "goat" },
        random: rng.bytes,
      }),
    ).rejects.toBeInstanceOf(PenError);

    expect(tunnel.activeStreams).toBe(0);
    const sentOpenFrames = sock.sent.filter((item) => {
      if (typeof item === "string") return false;
      const frame = decodeFrame(item);
      return frame !== null && frame.type === FrameType.Open;
    });
    expect(sentOpenFrames).toHaveLength(0);
    tunnel.close(1000);
  });

  it("closes tunnel and active streams with 4408 after 60 s of silence, and resets watchdog on pong or binary frame", async () => {
    // Silent tunnel closes 4408 at 60 s and propagates 4408 to active logical streams.
    const clock1 = new ManualClock();
    const sock1 = new FakeTunnelSocket(PEN_TUNNEL_SUBPROTOCOL);
    const tunnel1 = await dialTunnel({
      relay: "wss://relay.trygoat.ai",
      nodeId: NODE_ID,
      ticket: SAMPLE_TICKET,
      factory: () => {
        queueMicrotask(() => sock1.emitOpen());
        return sock1;
      },
      clock: clock1,
    });
    const stream1 = tunnel1.openLink();
    clock1.advance(59_999);
    expect(sock1.closedCode).toBeUndefined();
    clock1.advance(1);
    expect(sock1.closedCode).toBe(4408);
    expect(await tunnel1.closed).toBe(4408);
    expect(await stream1.closed).toBe(4408);
    expect(clock1.pending()).toBe(0);

    // Inbound pong at 30 s and valid binary frame at 75 s each reset the 60 s silence deadline.
    const clock2 = new ManualClock();
    const sock2 = new FakeTunnelSocket(PEN_TUNNEL_SUBPROTOCOL);
    const tunnel2 = await dialTunnel({
      relay: "wss://relay.trygoat.ai",
      nodeId: NODE_ID,
      ticket: SAMPLE_TICKET,
      factory: () => {
        queueMicrotask(() => sock2.emitOpen());
        return sock2;
      },
      clock: clock2,
    });
    const stream2 = tunnel2.openLink();
    stream2.attach(() => undefined);
    clock2.advance(30_000);
    sock2.emitMessage("pong");
    clock2.advance(45_000);
    expect(sock2.closedCode).toBeUndefined();
    sock2.emitMessage(encodeFrame(FrameType.Data, 1, Uint8Array.of(7)));
    clock2.advance(59_999);
    expect(sock2.closedCode).toBeUndefined();
    clock2.advance(1);
    expect(sock2.closedCode).toBe(4408);
    expect(await tunnel2.closed).toBe(4408);
    expect(await stream2.closed).toBe(4408);
    expect(clock2.pending()).toBe(0);
  });
});
