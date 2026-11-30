import { afterEach, describe, expect, it, vi } from "vite-plus/test";
import { encodePairQr } from "../../../../packages/v1/pen-protocol/src/client/pairing";
import { toBase64Url } from "../../../../packages/v1/pen-protocol/src/client/bytes";
import { createPenPairing } from "./penPairing";

const relay = "wss://relay.example";
const nodeId = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
const secret = new Uint8Array(32).fill(2);
const qr = encodePairQr({ nodeId, serverNoisePub: new Uint8Array(32).fill(1), secret, expiresAt: 2000000000, relays: [relay] });
const hash = toBase64Url(new Uint8Array(32).fill(3));
const answer = { deviceId: "device-1", environmentId: "env-1", label: "Mac" };

function setup(polls: Array<{status: number; body: string} | Error>, probe?: () => Promise<string>) {
  const values = new Map<string, string>();
  const keys = new Map<string, string>();
  const targets: Array<any> = [];
  const views: Array<any> = [];
  let count = 0;
  const native = {
    pair: vi.fn(async (_options: { noiseKey: string }) => ({ pairingId: "pair", code: "000000", sas: "", handshakeHash: hash })),
    pairRequest: vi.fn(async (_id: string, method: string) => {
      if (method === "POST") return { status: 202, body: "" };
      const next = polls.shift();
      if (next instanceof Error) throw next;
      if (!next) throw new Error("missing test response");
      return next;
    }),
    closePairing: vi.fn(async () => {}),
    openSocket: vi.fn(async (_options: { relays: string[] }) => probe ? probe() : "socket"),
    closeSocket: vi.fn(async () => {}),
  };
  const storage = { getItem: async (key: string) => values.get(key) ?? null,
    setItem: async (key: string, value: string) => { values.set(key, value); },
    removeItem: async (key: string) => { values.delete(key); } };
  const client = createPenPairing({ native: native as never, storage,
    storePhoneKey: async (key, value) => { keys.set(key, value); },
    register: async (target) => { targets.push(target); },
    random: (n) => new Uint8Array(n).fill(4),
    clock: { now: Date.now, setTimer: (ms, fn) => { const timer = setTimeout(fn, ms); return { cancel: () => clearTimeout(timer) }; } },
    device: { name: "Phone", platform: "ios", appVersion: "1" },
    show: (view) => views.push(view), relays: async () => [relay], requestId: () => `r${++count}`,
  });
  return { client, native, keys, targets, views, values };
}

afterEach(() => vi.useRealTimers());

describe("Pen mobile pairing", () => {
  it("names the invite and channel causes when the node refuses the dial (4401)", async () => {
    const s = setup([]);
    s.native.pair.mockRejectedValueOnce(new Error("the node refused this phone (4401): the invite is spent, expired or cancelled, or this phone is not listed"));
    const view = await s.client.pair(qr);
    expect(view).toMatchObject({ tag: "not-paired", reason: expect.stringContaining("different GOAT channel") });
    expect(s.views.at(-1)).toEqual(view);
    expect(s.targets).toHaveLength(0);
  });

  it("keeps v1's unreachable reason for other dial failures", async () => {
    const s = setup([]);
    s.native.pair.mockRejectedValueOnce(new Error("dial timeout"));
    expect(await s.client.pair(qr)).toEqual({ tag: "not-paired", reason: "could not reach the server for pairing" });
  });

  it("polls 204 then saves the 200 machine and its exact key", async () => {
    const s = setup([{ status: 204, body: "" }, { status: 200, body: JSON.stringify(answer) }]);
    expect(await s.client.pair(qr)).toEqual({ tag: "paired", deviceId: answer.deviceId });
    const machine = await s.client.machines.load(nodeId);
    expect(machine).toMatchObject({ ...answer, nodeId, relays: [relay] });
    expect(s.targets[0]).toMatchObject({ environmentId: "env-1", phoneKeyRef: machine?.phoneKeyRef });
    expect(s.keys.get(machine!.phoneKeyRef)).toBe(s.native.pair.mock.calls[0]![0].noiseKey);
    expect(s.native.pairRequest.mock.calls.filter((x) => x[1] === "GET")).toHaveLength(2);
    expect(s.native.pair.mock.calls[0]![0]).toMatchObject({ service: "goat2", inviteSecret: toBase64Url(secret), relays: [relay] });
    expect(await s.client.resume(nodeId)).toEqual({ tag: "paired", deviceId: answer.deviceId });
    expect(await s.client.machines.load(nodeId)).toMatchObject(answer);
  });

  it("does not save a refused request or leak a response secret", async () => {
    const s = setup([{ status: 409, body: JSON.stringify({ reason: `denied ${toBase64Url(secret)}` }) }]);
    const warn = vi.spyOn(console, "warn");
    const error = vi.spyOn(console, "error");
    expect(await s.client.pair(qr)).toEqual({ tag: "refused", reason: "denied [redacted]" });
    expect(await s.client.machines.load(nodeId)).toBeUndefined();
    expect(JSON.stringify([s.views, warn.mock.calls, error.mock.calls])).not.toContain(toBase64Url(secret));
    warn.mockRestore(); error.mockRestore();
  });

  it("records a probe-confirmed key with identity pending, then completes it", async () => {
    const s = setup([new Error("network")]);
    expect(await s.client.pair(qr)).toEqual({ tag: "paired", deviceId: null });
    expect(await s.client.machines.load(nodeId)).not.toHaveProperty("environmentId");
    expect(s.targets).toHaveLength(0);
    expect(await s.client.machines.list()).toHaveLength(1);
    await s.client.completeMachineIdentity(nodeId, { environmentId: "env-1", label: "Mac" });
    expect(s.targets[0]).toMatchObject({ environmentId: "env-1", label: "Mac" });
    expect(s.native.closeSocket).toHaveBeenCalledWith("socket", 1000, "");
  });

  it("retries an unissued probe and never passes unlisted relays to native", async () => {
    vi.useFakeTimers();
    let probes = 0;
    let firstProbe!: () => void;
    const started = new Promise<void>((resolve) => { firstProbe = resolve; });
    const s = setup([new Error("network")], async () => {
      if (++probes === 1) { firstProbe(); throw new Error("the node refused this phone (4401): not listed"); }
      return "socket";
    });
    const pending = s.client.pair(qr);
    await started;
    await vi.advanceTimersByTimeAsync(30001);
    expect(await pending).toMatchObject({ tag: "paired" });
    expect(s.native.openSocket).toHaveBeenCalledTimes(2);
    for (const [input] of s.native.openSocket.mock.calls) expect(input.relays).toEqual([relay]);
  });

  it("keeps an unissued pairing unresolved until checking expires", async () => {
    vi.useFakeTimers();
    let firstProbe!: () => void;
    const started = new Promise<void>((resolve) => { firstProbe = resolve; });
    const s = setup([new Error("network")], async () => {
      firstProbe();
      throw new Error("the node refused this phone (4401): not listed");
    });
    const pending = s.client.pair(qr);
    await started;
    await vi.advanceTimersByTimeAsync(600001);
    expect(await pending).toEqual({ tag: "not-confirmed" });
    expect(await s.client.machines.load(nodeId)).toBeUndefined();
    expect(await s.client.pairingNodeIds()).toEqual([nodeId]);
  });

  it("refuses an unlisted QR before the native call", async () => {
    const s = setup([]);
    const other = encodePairQr({ nodeId, serverNoisePub: new Uint8Array(32).fill(1), secret,
      expiresAt: 2000000000, relays: ["wss://other.example"] });
    await expect(s.client.pair(other)).rejects.toThrow("Pen pairing failed");
    expect(s.native.pair).not.toHaveBeenCalled();
  });

  it("never exposes native errors containing key or invite secrets", async () => {
    const s = setup([]);
    s.native.pair.mockImplementationOnce(async ({ noiseKey }) => {
      throw new Error(`${noiseKey} ${toBase64Url(secret)}`);
    });
    const log = vi.spyOn(console, "error");
    const view = await s.client.pair(qr);
    expect(view).toEqual({ tag: "not-paired", reason: "could not reach the server for pairing" });
    expect(JSON.stringify([view, s.views, log.mock.calls])).not.toContain(toBase64Url(secret));
    expect(JSON.stringify([view, s.views, log.mock.calls])).not.toContain(s.native.pair.mock.calls[0]![0].noiseKey);
    log.mockRestore();
  });
});
