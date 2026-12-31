// discipline-allow: test-no-duplicate-sibling-file auth.test.ts covers the handshake inside this connection
// discipline-allow: test-bloat-ratio the check pairs tests with code in one folder, and the code they test is in src/
import { createServer, type AddressInfo } from "node:net";
import { CipherState } from "@goat2/pen-protocol/client/noise";
import { generateX25519 } from "@goat2/pen-protocol/client/crypto";
import { startLoopbackNode } from "@goat2/pen-protocol/testing/loopback-node";
import { afterEach, expect, it, vi } from "vitest";
import { startCpace } from "../cpace.ts";
import { Line } from "../line.ts";
import { SYSTEM_CLOCK } from "../nativePort.ts";
import { dialPen, LOCAL_HEAD_START_MS, nearest, readRoute, type Route } from "../near.ts";
import { MAX_HOST_FRAME_BYTES } from "../protocol.ts";
import { STORAGE_KEY_WS, WsCarrier } from "../wsCarrier.ts";
import { connectWsPort, LOCAL_HOST, type WsPortOptions } from "../wsPort.ts";
import { FakeClock, MemoryStorage } from "./testHelpers.ts";
/** What the Rust host answered to the random values and the hello below: a pairing, then a second connection. */
import host from "./wsPortHost.json" with { type: "json" };

afterEach(() => void vi.restoreAllMocks());

const EXTENSION_ID = "abcdefghijklmnopabcdefghijklmnop";
const HELLO = {
  v: 1, t: "hello", extensionId: EXTENSION_ID, extensionVersion: "0.1.0", protocolVersion: 1, browserFamily: "chrome",
  chromeVersion: "140", instanceId: "0123456789abcdef0123456789abcdef", profileLabel: "", clientNonce: "abcdefghijklmnop",
};
const bytes = (base64: string) => new Uint8Array(Buffer.from(base64, "base64"));
const hex = (text: string) => new Uint8Array(Buffer.from(text, "hex"));

function fixedRandom(seed: number) {
  let next = seed;
  return (length: number) => new Uint8Array(length).fill(next++);
}

/** Gives the recorded answers, one for each message that has one: the pairing share, message 1, and the hello. */
class RecordedHost extends EventTarget {
  binaryType = "";
  sent = 0;
  first: Uint8Array = new Uint8Array();
  close = vi.fn(() => this.end(1005));
  readonly #answers: Uint8Array[];
  #ended = false;

  constructor(answers: Uint8Array[]) {
    super();
    this.#answers = answers;
    queueMicrotask(() => this.dispatchEvent(new Event("open")));
  }

  send(message: Uint8Array): void {
    if (this.sent++ === 0) this.first = message;
    // The empty record that confirms the keys has no answer.
    const answer = message.length === 16 ? undefined : this.#answers.shift();
    if (answer) queueMicrotask(() => this.dispatchEvent(new MessageEvent("message", { data: answer.slice().buffer })));
  }

  end(code: number): void {
    if (this.#ended) return;
    this.#ended = true;
    queueMicrotask(() => this.dispatchEvent(Object.assign(new Event("close"), { code })));
  }
}

function dial(answers: Uint8Array[], trust: Uint8Array | string, seed: number, route: Route | null = null) {
  const socket = new RecordedHost(answers);
  const clock = new FakeClock();
  const seen = { messages: [] as unknown[], opened: [] as Uint8Array[], closed: [] as (number | null)[], routes: [] as unknown[], dialed: [] as string[], disconnected: 0 };
  const port = connectWsPort({
    ...LOCAL_HOST,
    extensionId: EXTENSION_ID,
    browserKey: generateX25519(fixedRandom(0x40)),
    random: fixedRandom(seed),
    trust,
    route,
    isIdle: () => true,
    onRoute: (route) => seen.routes.push(route),
    onOpen: (key) => seen.opened.push(key),
    onClosed: (code) => seen.closed.push(code),
    createSocket: (url) => {
      seen.dialed.push(url);
      return socket as unknown as WebSocket;
    },
    clock,
  });
  port.onMessage.addListener((message) => seen.messages.push(message));
  port.onDisconnect.addListener(() => (seen.disconnected += 1));
  port.postMessage(HELLO);
  return { port, socket, clock, seen };
}

it("computes the shares and key of the CPace draft (appendix B.3)", async () => {
  const input = {
    code: new TextEncoder().encode("Password"),
    channel: new TextEncoder().encode("oc\x0bB_responder\x0bA_initiator"),
    sid: hex("7e4b4791d6a8ef019b936c79fb7f2c57"),
    ada: new TextEncoder().encode("ADa"),
  };
  const ya = [...hex("da3d23700a9e5699258aef94dc060dfda5ebb61f02a5ea77fad53f4ff0976d08")];
  const cpace = await startCpace(input, ya.reduceRight((sum, byte) => (sum << 8n) | BigInt(byte), 0n));
  expect(cpace.share).toEqual(hex("d40fb265a7abeaee7939d91a585fe59f7053f982c296ec413c624c669308f87a"));
  const yb = hex("08bcf6e9777a9c313a3db6daa510f2d398403319c2341bd506a92e672eb7e307");
  expect(await cpace.key(yb, new TextEncoder().encode("ADb"))).toEqual(
    hex("4c5469a16b2364c4b944ebc1a79e51d1674ad47db26e8718154f59faebfaa52d8346f30aa58377117eb20d527f2cbc5c76381f7fd372e89df8239f87f2e02ed1"),
  );
  for (const refused of [new Uint8Array(32), yb.slice(1), new Uint8Array(32).fill(0xff)]) {
    await expect(cpace.key(refused, new Uint8Array())).rejects.toThrow();
  }
});

it("pairs with the host by code, then connects by its key", async () => {
  const first = dial(host.pairing.map(bytes), host.code, 1);
  await vi.waitFor(() => expect(first.seen.messages).toMatchObject([{ t: "auth.challenge" }]));
  expect(first.seen.opened).toEqual([bytes(host.hostKey)]);
  // A port this side closed says nothing more.
  first.port.disconnect();
  await new Promise(setImmediate);
  expect(first.seen).toMatchObject({ closed: [], disconnected: 0 });

  const again = dial(host.again.map(bytes), bytes(host.hostKey), 0x20);
  await vi.waitFor(() => expect(again.seen.messages).toMatchObject([{ t: "auth.challenge" }]));
  expect(again.seen.opened).toEqual([bytes(host.hostKey)]);
  // The challenge again: a repeated record ends the line.
  again.socket.dispatchEvent(new MessageEvent("message", { data: bytes(host.again[1]!).buffer }));
  await vi.waitFor(() => expect(again.seen.disconnected).toBe(1));
  expect(again.seen.messages).toHaveLength(1);
});

it("forgets the Pen address as soon as the paired host says so", async () => {
  vi.spyOn(Line.prototype, "open").mockImplementation(function (this: Line) {
    this.onRoute(false);
    throw new Error("The host ended the line.");
  });
  const again = dial(host.again.map(bytes), bytes(host.hostKey), 0x20);
  const pairing = dial(host.pairing.map(bytes), host.code, 1);
  await vi.waitFor(() => expect([again.seen.disconnected, pairing.seen.disconnected]).toEqual([1, 1]));
  expect([again.seen.routes, again.seen.opened, pairing.seen.routes]).toEqual([[null], [], []]);
});

it("stores no pairing and passes nothing on unless the host proves the code or its key", async () => {
  const changed = (messages: string[], at: number) =>
    messages.map(bytes).map((message, i) => (i === at ? message.with(-1, message.at(-1)! ^ 1) : message));
  const refused = [
    ...[0, 1, 2].map((at) => () => dial(changed(host.pairing, at), host.code, 1)),
    () => dial(host.pairing.map(bytes), "AAAAAA", 1),
    ...[0, 1].map((at) => () => dial(changed(host.again, at), bytes(host.hostKey), 0x20)),
    () => dial(host.again.map(bytes), generateX25519(fixedRandom(9)).publicKey, 0x20),
  ];
  for (const [i, start] of refused.entries()) {
    const { seen, socket } = start();
    await vi.waitFor(() => expect(seen.disconnected, `case ${i}`).toBe(1));
    expect(seen, `case ${i}`).toMatchObject({ messages: [], opened: [] });
    expect(socket.close).toHaveBeenCalledTimes(1);
  }
});

it("reports why the host closed and gives up on a silent host", async () => {
  const { seen, socket } = dial([], host.code, 1);
  await vi.waitFor(() => expect(socket.sent).toBe(1));
  socket.end(4403);
  await vi.waitFor(() => expect(seen).toMatchObject({ closed: [4403], disconnected: 1 }));

  const silent = dial([], bytes(host.hostKey), 1);
  await vi.waitFor(() => expect(silent.socket.sent).toBe(1));
  silent.clock.advance(10_000);
  await vi.waitFor(() => expect(silent.seen.disconnected).toBe(1));
});

it("carries whole frames in records and refuses the rest", () => {
  const key = new Uint8Array(32).fill(1);
  const line = () => new Line({ handshakeHash: key, send: new CipherState(key), recv: new CipherState(key) });
  const frame = new Uint8Array(200_000).map((_, i) => i % 251);
  const [a, b] = [line(), line()];
  const opened = a.seal(frame).map((record) => b.open(record));
  expect(opened.slice(0, -1).every((part) => part === null)).toBe(true);
  expect(opened.at(-1)).toEqual(frame);
  expect(() => a.seal(new Uint8Array(0))).toThrow();
  const raw = (...parts: Uint8Array[]) => {
    const [sender, receiver] = [new CipherState(key), line()];
    return () => parts.map((part) => receiver.open(sender.seal(part)));
  };
  expect(raw(Uint8Array.of(3, 7), Uint8Array.of(1, 5))()).toEqual([null, Uint8Array.of(5)]);
  const long = new Uint8Array(65_000);
  for (const parts of [[Uint8Array.of(1)], [Uint8Array.of(0)], [new Uint8Array(0)]]) {
    expect(raw(...parts)).toThrow();
  }
  expect(raw(...Array.from({ length: Math.ceil(MAX_HOST_FRAME_BYTES / 64_999) + 1 }, () => long))).toThrow();
});

/** A carrier whose sockets give the recorded answers, with the random values they were recorded for. */
async function recordedCarrier(pairing = host.pairing) {
  const storage = new MemoryStorage();
  const sockets: RecordedHost[] = [];
  const answers = [pairing, host.again].map((messages) => messages.map(bytes));
  const seeds = [0x40, 1, 2, 3, 0x20];
  vi.spyOn(crypto, "getRandomValues").mockImplementation(
    (array) => ((array as unknown as Uint8Array).fill(seeds.shift() ?? 0x50), array),
  );
  const ports: WsPortOptions[] = [];
  let port: chrome.runtime.Port | null = null;
  const connect = () => {
    port?.disconnect();
    port = carrier.connect();
    port?.postMessage(HELLO);
  };
  const carrier = new WsCarrier({
    storage,
    getExtensionId: () => EXTENSION_ID,
    reconnect: async () => connect(),
    isIdle: () => true,
    connectPort(options) {
      ports.push(options);
      return connectWsPort(options);
    },
    createSocket: () => {
      sockets.push(new RecordedHost(answers.shift() ?? []));
      return sockets.at(-1) as unknown as WebSocket;
    },
  });
  await carrier.load();
  const saved = async () => (await storage.get([STORAGE_KEY_WS]))[STORAGE_KEY_WS];
  return { carrier, connect, sockets, saved, ports };
}
const hostKey = Buffer.from(host.hostKey, "base64").toString("base64url");

it("keeps a pairing for later connections and spends a code on one", async () => {
  const { carrier, connect, sockets, saved } = await recordedCarrier();
  expect(carrier.connect()).toBeNull();
  await carrier.pair("O0O0O0");
  expect(carrier.failure).toContain("six");
  await carrier.pair(` ${host.code.toLowerCase().slice(0, 3)}-${host.code.slice(3)}`);
  expect([carrier.failure, await saved()]).toMatchObject([null, { hostKey }]);
  connect();
  await vi.waitFor(() => expect(sockets[1]!.sent).toBe(3));

  // A failed second pairing keeps the first, and its code is not offered again.
  const failed = carrier.pair("AAAAAA");
  await vi.waitFor(() => expect(sockets[2]!.sent).toBe(1));
  sockets[2]!.end(4403);
  await failed;
  expect(carrier.failure).toContain("no longer valid");
  connect();
  await vi.waitFor(() => expect(sockets[3]!.sent).toBe(1));
  expect(sockets[3]!.first[0]).toBe(1);
  // Whoever holds the port can say this, so the pairing stays.
  sockets[3]!.end(4401);
  await vi.waitFor(() => expect(carrier.failure).toContain("Pair again"));
  expect(await saved()).toMatchObject({ hostKey });
  await carrier.forget();
  expect([carrier.isPaired(), carrier.failure, carrier.connect()]).toEqual([false, null, null]);
});

it("does not bring back a pairing that was forgotten while it finished", async () => {
  const [last] = host.pairing.slice(2);
  const { carrier, sockets, saved } = await recordedCarrier(host.pairing.slice(0, 2));
  const pairing = carrier.pair(host.code);
  await vi.waitFor(() => expect(sockets[0]?.sent).toBe(4));
  const forgotten = carrier.forget();
  sockets[0]!.dispatchEvent(new MessageEvent("message", { data: bytes(last!).buffer }));
  await Promise.all([forgotten, pairing]);
  await new Promise(setImmediate);
  expect([carrier.isPaired(), carrier.failure]).toEqual([false, null]);
  expect(Object.keys((await saved()) as object)).toEqual(["browserKey"]);
});

const ROUTE = { nodeId: "a".repeat(26), noisePub: "B".repeat(43), relays: ["wss://one.example", "wss://two.example"] };

it("tries Pen only when the local port is slow or fails", async () => {
  const clock = new FakeClock();
  const pen = vi.fn(async () => "pen");
  expect(await nearest(Promise.resolve("local"), pen, clock)).toBe("local");
  clock.advance(LOCAL_HEAD_START_MS);
  await new Promise(setImmediate);
  expect(pen).toHaveBeenCalledTimes(0);
  expect(await nearest(Promise.reject(new Error("nobody")), pen, clock)).toBe("pen");
  const slow = nearest(new Promise<string>(() => {}), pen, clock);
  clock.advance(LOCAL_HEAD_START_MS - 1);
  await new Promise(setImmediate);
  expect(pen).toHaveBeenCalledTimes(1);
  clock.advance(1);
  expect(await slow).toBe("pen");
  await expect(nearest(Promise.reject(new Error("no")), () => Promise.reject(new Error("no")), clock)).rejects.toThrow();
});

it("takes a Pen address only in the form a host sends", () => {
  expect(readRoute({ ...ROUTE, relays: ["https://one.example", "wss://two.example", "https://three.example"] })).toEqual(ROUTE);
  for (const wrong of [null, { ...ROUTE, nodeId: "A" }, { ...ROUTE, noisePub: "x" }, { ...ROUTE, relays: ["http://one.example", "https://one.example:8443", "one", 1] }]) {
    expect(readRoute(wrong)).toBeNull();
  }
  const key = new Uint8Array(32).fill(1);
  const line = new Line({ handshakeHash: key, send: new CipherState(key), recv: new CipherState(key) });
  line.onRoute = vi.fn();
  const text = new TextEncoder().encode(JSON.stringify(ROUTE));
  expect(line.open(new CipherState(key).seal(Uint8Array.of(2, ...text)))).toBeNull();
  expect(line.onRoute).toHaveBeenCalledWith(ROUTE);
});

/** A Pen node whose service gives the recorded answers of a second connection. */
async function penHost() {
  const service = createServer((stream) => {
    const answers = host.again.map(bytes);
    let got = Buffer.alloc(0);
    stream.on("data", (data) => {
      for (got = Buffer.concat([got, data]); got.length >= 4 && got.length >= 4 + got.readUInt32BE(); ) {
        const length = got.readUInt32BE();
        got = got.subarray(4 + length);
        const answer = length === 16 ? undefined : answers.shift();
        if (answer) stream.write(Buffer.concat([Buffer.from(Uint32Array.of(answer.length).buffer).swap32(), answer]));
      }
    });
  });
  await new Promise<void>((resolve) => service.listen(0, "127.0.0.1", resolve));
  const random = (length: number) => crypto.getRandomValues(new Uint8Array(length));
  const key = generateX25519(random);
  const node = startLoopbackNode({ nodeId: ROUTE.nodeId, key, target: { host: "127.0.0.1", port: (service.address() as AddressInfo).port }, random });
  const route = { ...ROUTE, noisePub: Buffer.from(key.publicKey).toString("base64url"), relays: ["wss://one.example"] };
  return { node, route, random, close: () => (node.close(), service.close()) };
}

it("moves to Pen when nobody proves to be the host here, and home again only while idle", async () => {
  const pen = await penHost();
  const clock = new FakeClock();
  const locals: RecordedHost[] = [];
  const relays: { readonly readyState: number }[] = [];
  const seen = { opened: 0, closed: [] as unknown[], disconnected: 0 };
  let idle = false;
  // How many random values a Pen session takes. After one for the local handshake that fails and these, the recorded line begins.
  let forPen = 0;
  const counted = (length: number) => (forPen++, pen.random(length));
  const browserKey = generateX25519(fixedRandom(0x40));
  (await dialPen(pen.route, { browserKey, proto: "pen", random: counted }, SYSTEM_CLOCK, () => pen.node.factory("") as unknown as WebSocket)).close();
  let calls = 0;
  const protos = [LOCAL_HOST.proto, "pen", LOCAL_HOST.proto, LOCAL_HOST.proto];
  const port = connectWsPort({
    url: LOCAL_HOST.url,
    // The test node speaks another prologue than GOAT's own.
    get proto() {
      return protos.shift()!;
    },
    extensionId: EXTENSION_ID,
    browserKey,
    random: (length) => (calls++ > forPen ? new Uint8Array(length).fill(0x20) : pen.random(length)),
    trust: bytes(host.hostKey),
    route: pen.route,
    isIdle: () => idle,
    onRoute: () => {},
    onOpen: () => (seen.opened += 1),
    onClosed: (code) => seen.closed.push(code),
    createSocket: (url) => {
      if (url === LOCAL_HOST.url) {
        locals.push(new RecordedHost(locals.length === 0 ? [Uint8Array.of(0)] : host.again.map(bytes)));
        return locals.at(-1) as unknown as WebSocket;
      }
      const socket = pen.node.factory(url);
      relays.push(socket);
      return socket as unknown as WebSocket;
    },
    clock,
  });
  port.onDisconnect.addListener(() => (seen.disconnected += 1));
  port.postMessage(HELLO);
  await vi.waitFor(() => expect(seen.opened).toBe(1));
  expect([locals.length, relays.length]).toEqual([1, 1]);
  expect(locals[0]!.close).toHaveBeenCalledTimes(1);

  // In steps, so that the relay's pings are answered.
  const fiveMinutes = async () => {
    for (let at = 0; at < 60; at += 1) {
      clock.advance(5_000);
      await new Promise(setImmediate);
    }
  };
  await fiveMinutes();
  expect([locals.length, seen.disconnected]).toEqual([1, 0]);
  idle = true;
  await fiveMinutes();
  await vi.waitFor(() => expect(seen.disconnected).toBe(1));
  expect([locals.length, seen.closed]).toEqual([2, []]);
  expect(locals[1]!.close).toHaveBeenCalledTimes(1);
  await vi.waitFor(() => expect(relays[0]!.readyState).toBeGreaterThan(1));
  pen.close();
});

it("closes a port that is not the host at once, and the relays it is still dialing with the port", async () => {
  const { port, socket, seen } = dial([Uint8Array.of(0)], bytes(host.hostKey), 1, ROUTE);
  await vi.waitFor(() => expect(seen.dialed).toHaveLength(3));
  expect(socket.close).toHaveBeenCalledTimes(1);
  port.disconnect();
  await vi.waitFor(() => expect(socket.close.mock.calls.length).toBeGreaterThanOrEqual(3));
});

it("dials no relay after the port was closed", async () => {
  const { port, clock, socket, seen } = dial([], bytes(host.hostKey), 1, ROUTE);
  await vi.waitFor(() => expect(socket.sent).toBe(1));
  port.disconnect();
  await vi.waitFor(() => expect(socket.close).toHaveBeenCalledTimes(1));
  clock.advance(LOCAL_HEAD_START_MS);
  await new Promise(setImmediate);
  expect(seen).toMatchObject({ dialed: [LOCAL_HOST.url], closed: [], disconnected: 0 });
});

it("carries messages over a Pen stream and reads why the host ended it", async () => {
  // Answers with what it got, in pieces that fit no message, and then with the end the Rust host writes.
  const service = createServer((stream) => {
    let got = Buffer.alloc(0);
    stream.on("data", (data) => {
      got = Buffer.concat([got, data]);
      if (got.length < 4 + 65_535 + 4 + 1) return;
      for (let at = 0; at < got.length; at += 50_001) stream.write(got.subarray(at, at + 50_001));
      stream.write(Buffer.from([0, 0, 0, 0, 4410 >> 8, 4410 & 0xff]));
    });
  });
  await new Promise<void>((resolve) => service.listen(0, "127.0.0.1", resolve));
  const random = (length: number) => crypto.getRandomValues(new Uint8Array(length));
  const key = generateX25519(random);
  const target = { host: "127.0.0.1", port: (service.address() as AddressInfo).port };
  const node = startLoopbackNode({ nodeId: ROUTE.nodeId, key, target, random });
  const route = { ...ROUTE, noisePub: Buffer.from(key.publicKey).toString("base64url") };
  const options = { browserKey: generateX25519(random), proto: "pen", random };
  const pen = await dialPen(route, options, SYSTEM_CLOCK, () => node.factory("") as unknown as WebSocket);
  const large = new Uint8Array(65_535).map((_, i) => i % 251);
  pen.send(large);
  pen.send(Uint8Array.of(7));
  expect([await pen.next(), await pen.next(), pen.code()]).toEqual([large, Uint8Array.of(7), null]);
  await expect(pen.next()).rejects.toThrow();
  expect(pen.code()).toBe(4410);
  pen.close();
  node.close();
  service.close();
});

it("keeps the Pen address while remote use lasts, and only that long", async () => {
  const { carrier, connect, saved, ports } = await recordedCarrier();
  await carrier.pair(host.code);
  connect();
  const port = () => ports.at(-1)!;
  expect(port().route).toBeNull();
  port().onOpen(bytes(host.hostKey));
  port().onRoute(ROUTE);
  expect(await saved()).toMatchObject({ hostKey, route: ROUTE });
  connect();
  expect(port().route).toEqual(ROUTE);
  // Nobody proved to be GOAT, so this decides nothing.
  port().onClosed(4410);
  expect(await saved()).toMatchObject({ route: ROUTE });
  port().onClosed(null);
  expect(carrier.failure).toContain("over Pen");
  // A close code is sent outside the encryption, also on a connection where the host proved itself.
  port().onOpen(bytes(host.hostKey));
  port().onClosed(4410);
  expect(await saved()).toMatchObject({ route: ROUTE });
  port().onRoute(null);
  expect(await saved()).toMatchObject({ hostKey });
  expect(await saved()).not.toHaveProperty("route");
  port().onRoute(ROUTE);
  const late = port();
  await carrier.forget();
  late.onRoute(ROUTE);
  expect(Object.keys((await saved()) as object)).toEqual(["browserKey"]);
});
