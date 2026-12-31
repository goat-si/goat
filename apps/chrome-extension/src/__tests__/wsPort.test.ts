// discipline-allow: test-no-duplicate-sibling-file auth.test.ts covers the handshake inside this connection
// discipline-allow: test-bloat-ratio the check pairs tests with code in one folder, and this code is in src/
import { CipherState } from "@goat2/pen-protocol/client/noise";
import { generateX25519 } from "@goat2/pen-protocol/client/crypto";
import { afterEach, expect, it, vi } from "vitest";
import { startCpace } from "../cpace.ts";
import { Line } from "../line.ts";
import { MAX_HOST_FRAME_BYTES } from "../protocol.ts";
import { STORAGE_KEY_WS, WsCarrier } from "../wsCarrier.ts";
import { connectWsPort, LOCAL_HOST } from "../wsPort.ts";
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

function dial(answers: Uint8Array[], trust: Uint8Array | string, seed: number) {
  const socket = new RecordedHost(answers);
  const clock = new FakeClock();
  const seen = { messages: [] as unknown[], opened: [] as Uint8Array[], closed: [] as number[], disconnected: 0 };
  const port = connectWsPort({
    ...LOCAL_HOST,
    extensionId: EXTENSION_ID,
    browserKey: generateX25519(fixedRandom(0x40)),
    random: fixedRandom(seed),
    trust,
    onOpen: (key) => seen.opened.push(key),
    onClosed: (code) => seen.closed.push(code),
    createSocket: () => socket as unknown as WebSocket,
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
  expect(raw(Uint8Array.of(2, 7), Uint8Array.of(1, 5))()).toEqual([null, Uint8Array.of(5)]);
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
    createSocket: () => {
      sockets.push(new RecordedHost(answers.shift() ?? []));
      return sockets.at(-1) as unknown as WebSocket;
    },
  });
  await carrier.load();
  const saved = async () => (await storage.get([STORAGE_KEY_WS]))[STORAGE_KEY_WS];
  return { carrier, connect, sockets, saved };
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
