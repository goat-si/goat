import { afterEach, describe, expect, it, vi } from "vite-plus/test";
import { encodePairQr } from "../../../../packages/pen-protocol/src/client/pairing";
import { toBase64Url } from "../../../../packages/pen-protocol/src/client/bytes";
import { createPenPairing, pairingDevice, PenPairingBusyError, PenPairingDecodeError, type PenPairingOptions } from "./penPairing";
import {
  freeRustHttpSlotsBeforeDial,
  PairDialCancelledError,
  setRunningRustHttpForTests,
  untilCancelled,
  type PairDialGuard,
} from "./penPhoneSlots";

/** The production bridge shape (penPairingServices on Rust): free the key's slots, check the attempt, then dial. */
async function dialRustAfterSlots<T>(
  options: { readonly noiseKey: string; readonly nodeId: string },
  guard: PairDialGuard | undefined,
  dial: () => Promise<T>,
): Promise<T> {
  await untilCancelled(freeRustHttpSlotsBeforeDial(options.noiseKey, options.nodeId), guard);
  if (guard?.cancelled()) throw new PairDialCancelledError();
  return dial();
}

const relay = "wss://relay.example";
const nodeId = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
const secret = new Uint8Array(32).fill(2);
const qr = encodePairQr({ nodeId, serverNoisePub: new Uint8Array(32).fill(1), secret, expiresAt: 2000000000, relays: [relay] });
const hash = toBase64Url(new Uint8Array(32).fill(3));
const answer = { deviceId: "device-1", environmentId: "env-1", label: "Mac" };
/** What expo-modules-core gives JS for promise.reject("ERR_PEN_REFUSED", message): a CodedError. */
const refused = (message = "ERR_PEN_REFUSED: refused") => Object.assign(new Error(message), { code: "ERR_PEN_REFUSED" });

function setup(polls: Array<{status: number; body: string} | Error>, probe?: () => Promise<string>, extra: Partial<PenPairingOptions> = {}) {
  const values = new Map<string, string>();
  const keys = new Map<string, string>();
  const targets: Array<any> = [];
  const views: Array<any> = [];
  let count = 0;
  const random = { fill: 4 };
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
    openSocket: vi.fn(async (_options: { relays: string[]; purpose?: string }) => probe ? probe() : "socket"),
    closeSocket: vi.fn(async () => {}),
  };
  const items = (map: Map<string, string>) => ({ getItem: async (key: string) => map.get(key) ?? null,
    setItem: async (key: string, value: string) => { map.set(key, value); },
    removeItem: async (key: string) => { map.delete(key); } });
  const storage = items(values);
  const client = createPenPairing({ native: native as never, storage,
    phoneKeys: items(keys),
    register: async (target) => { targets.push(target); },
    random: (n) => new Uint8Array(n).fill(random.fill),
    clock: { now: Date.now, setTimer: (ms, fn) => { const timer = setTimeout(fn, ms); return { cancel: () => clearTimeout(timer) }; } },
    device: { name: "Phone", platform: "ios", appVersion: "1" },
    show: (view) => views.push(view), relays: async () => [relay], requestId: () => `r${++count}`,
    ...extra,
  });
  return { client, native, keys, targets, views, values, random };
}

const pendingRecord = (publicKey: string, stage = "pre-202") => JSON.stringify({ pending: { key: { publicKey, privateKeyRef: `goat.pen.key.${publicKey}` },
  stage, server: { nodeId, noisePub: toBase64Url(new Uint8Array(32).fill(1)), relays: [relay] }, startedAt: 1 } });

afterEach(() => {
  vi.useRealTimers();
  setRunningRustHttpForTests(undefined);
});

/** A running Rust HTTP service whose idle close for the dial's key is held until `release`. */
function heldSlotClose() {
  let release!: () => void;
  const released = new Promise<void>((resolve) => { release = resolve; });
  let asked!: () => void;
  const waiting = new Promise<void>((resolve) => { asked = resolve; });
  setRunningRustHttpForTests({ started: () => true, closeIdleForNode: async () => { asked(); await released; } });
  return { release, waiting };
}

describe("Pen mobile pairing", () => {
  it("resumes a stored post-202 key accepted while the app was closed", async () => {
    const s = setup([], undefined, {
      readIdentity: async () => ({ ...answer, phoneId: answer.deviceId }),
    });
    const publicKey = toBase64Url(new Uint8Array(32).fill(3));
    const privateKey = toBase64Url(new Uint8Array(32).fill(4));
    const phoneKeyRef = `goat.pen.key.${publicKey}`;
    s.values.set("goat.pen.pairings", JSON.stringify([nodeId]));
    s.values.set(`goat.pen.pairing.${nodeId}`, pendingRecord(publicKey, "post-202"));
    s.keys.set(phoneKeyRef, privateKey);

    expect(await s.client.listPendingNodeIds()).toEqual([nodeId]);
    expect(await s.client.resume(nodeId)).toMatchObject({ tag: "paired" });
    expect(await s.client.identified()).toBe("completed");
    expect(s.native.pairRequest).not.toHaveBeenCalled();
    expect(s.native.openSocket).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ noiseKey: privateKey }),
      expect.objectContaining({ cancelled: expect.any(Function) }));
    expect(s.targets).toEqual([expect.objectContaining({ nodeId, environmentId: answer.environmentId, phoneKeyRef })]);
    expect(await s.client.listPendingNodeIds()).toEqual([]);
  });

  it("finishes saving an approved key promoted just before an app restart", async () => {
    const s = setup([], undefined, {
      readIdentity: async () => ({ ...answer, phoneId: answer.deviceId }),
    });
    const publicKey = toBase64Url(new Uint8Array(32).fill(3));
    const phoneKeyRef = `goat.pen.key.${publicKey}`;
    const { pending: { key, server } } = JSON.parse(pendingRecord(publicKey));
    s.values.set("goat.pen.pairings", JSON.stringify([nodeId]));
    s.values.set(`goat.pen.pairing.${nodeId}`, JSON.stringify({ current: { key, server, deviceId: answer.deviceId } }));
    s.keys.set(phoneKeyRef, toBase64Url(new Uint8Array(32).fill(4)));

    expect(await s.client.listPendingNodeIds()).toEqual([nodeId]);
    expect(await s.client.resume(nodeId)).toEqual({ tag: "paired", deviceId: answer.deviceId, machineNodeId: nodeId });
    expect(await s.client.identified()).toBe("completed");
    expect(s.native.pair).not.toHaveBeenCalled();
    expect(s.targets).toEqual([expect.objectContaining({ nodeId, phoneKeyRef })]);
    expect(await s.client.listPendingNodeIds()).toEqual([]);
  });

  it("names the invite and channel causes when native rejects the dial with ERR_PEN_REFUSED", async () => {
    const s = setup([]);
    s.native.pair.mockRejectedValueOnce(refused());
    const view = await s.client.pair(qr);
    expect(view).toMatchObject({ tag: "not-paired", reason: expect.stringContaining("different GOAT channel") });
    expect(s.views.at(-1)).toEqual(view);
    expect(s.targets).toHaveLength(0);
  });

  it("keeps v1's unreachable reason for other dial failures, whatever their text", async () => {
    const s = setup([]);
    s.native.pair.mockRejectedValueOnce(Object.assign(new Error("the node refused this phone (4401)"), { code: "ERR_PEN_OPEN" }));
    expect(await s.client.pair(qr)).toEqual({ tag: "not-paired", reason: "could not reach the server for pairing" });
  });

  it("says how to reach a relay-less machine when its QR's addresses do not answer (GOAT 1 pairing diagnostics)", async () => {
    const unreachable = () => Object.assign(new Error("no path"), { code: "ERR_PEN_OPEN" });
    const relayless = (direct: string[]) =>
      encodePairQr({ nodeId, serverNoisePub: new Uint8Array(32).fill(1), secret, expiresAt: 2000000000, relays: [], direct });
    const tailnet = setup([]);
    tailnet.native.pair.mockRejectedValueOnce(unreachable());
    expect(await tailnet.client.pair(relayless(["100.101.1.2:47021", "[fd7a:115c:a1e0::9]:47021"]))).toEqual({
      tag: "not-paired",
      reason: "Can't reach the machine over Tailscale. Open Tailscale on this phone, turn it on, and sign in to the same tailnet as the machine. If it is on, check the machine is awake.",
    });
    const lan = setup([]);
    lan.native.pair.mockRejectedValueOnce(unreachable());
    expect(await lan.client.pair(relayless(["192.168.1.20:47021", "100.101.1.2:47021"]))).toEqual({
      tag: "not-paired",
      reason: "Can't reach this machine. Check the phone is on the same network as the machine, or turn on Tailscale on both and pair again.",
    });
    // a refusal stays a refusal, never "unreachable"
    const refusedDirect = setup([]);
    refusedDirect.native.pair.mockRejectedValueOnce(refused());
    expect(await refusedDirect.client.pair(relayless(["100.101.1.2:47021"]))).toMatchObject({ reason: expect.stringContaining("different GOAT channel") });
    // a dial that answered and then failed is not a Tailscale problem (#4774)
    const answered = setup([]);
    answered.native.pair.mockResolvedValueOnce({ pairingId: "pair", code: "000000", sas: "", handshakeHash: "short" });
    expect(await answered.client.pair(relayless(["100.101.1.2:47021"]))).toEqual({ tag: "not-paired", reason: "could not reach the server for pairing" });
    expect(answered.native.closePairing).toHaveBeenCalledWith("pair");
  });

  it("polls 204 then saves the 200 machine and its exact key", async () => {
    const s = setup([{ status: 204, body: "" }, { status: 200, body: JSON.stringify(answer) }]);
    expect(await s.client.pair(qr)).toEqual({ tag: "paired", deviceId: answer.deviceId, machineNodeId: nodeId });
    const machine = await s.client.machines.load(nodeId);
    expect(machine).toMatchObject({ ...answer, nodeId, relays: [relay] });
    expect(s.targets[0]).toMatchObject({ environmentId: "env-1", phoneKeyRef: machine?.phoneKeyRef });
    expect(s.keys.get(machine!.phoneKeyRef)).toBe(s.native.pair.mock.calls[0]![0].noiseKey);
    expect(s.native.pairRequest.mock.calls.filter((x) => x[1] === "GET")).toHaveLength(2);
    expect(s.native.pair.mock.calls[0]![0]).toMatchObject({ service: "goat2", inviteSecret: toBase64Url(secret), relays: [relay] });
    expect(await s.client.resume(nodeId)).toEqual({ tag: "paired", deviceId: answer.deviceId, machineNodeId: nodeId });
    expect(await s.client.machines.load(nodeId)).toMatchObject(answer);
  });

  // Pairing QR v2 (CONTRACT v1.7): a machine with no relay this app dials pairs over its addresses, which every later
  // dial passes on; a v1 QR's machine keeps no direct list.
  it("pairs a machine from a version 2 QR over its direct addresses alone and keeps them for every later dial", async () => {
    const direct = ["100.101.1.2:47021", "192.168.1.20:47021"];
    const v2 = encodePairQr({ nodeId, serverNoisePub: new Uint8Array(32).fill(1), secret, expiresAt: 2000000000, relays: [], direct });
    const s = setup([{ status: 200, body: JSON.stringify(answer) }]);
    expect(await s.client.pair(v2)).toEqual({ tag: "paired", deviceId: answer.deviceId, machineNodeId: nodeId });
    expect(s.native.pair.mock.calls[0]![0]).toMatchObject({ relays: [], direct });
    expect(await s.client.machines.load(nodeId)).toMatchObject({ nodeId, relays: [], direct });
    expect(s.targets[0]).toMatchObject({ nodeId, relays: [], direct });

    const v1 = setup([{ status: 200, body: JSON.stringify(answer) }]);
    expect(await v1.client.pair(qr)).toEqual({ tag: "paired", deviceId: answer.deviceId, machineNodeId: nodeId });
    expect(v1.native.pair.mock.calls[0]![0]).not.toHaveProperty("direct");
    expect(await v1.client.machines.load(nodeId)).not.toHaveProperty("direct");
    expect(v1.targets[0]).toMatchObject({ relays: [relay] });
    expect(v1.targets[0].direct).toBeUndefined();
  });

  it("does not save a refused request and shows only known refusal reasons", async () => {
    const s = setup([{ status: 409, body: JSON.stringify({ reason: `denied ${toBase64Url(secret)}` }) }]);
    const warn = vi.spyOn(console, "warn");
    const error = vi.spyOn(console, "error");
    expect(await s.client.pair(qr)).toEqual({ tag: "refused", reason: "the machine refused this pairing" });
    expect(await s.client.machines.load(nodeId)).toBeUndefined();
    expect(JSON.stringify([s.views, warn.mock.calls, error.mock.calls])).not.toContain(toBase64Url(secret));
    expect(s.keys.size).toBe(0);
    warn.mockRestore(); error.mockRestore();
    for (const reason of ["mismatch", "declined", "expired", "full"]) {
      const known = setup([{ status: 409, body: JSON.stringify({ reason }) }]);
      expect(await known.client.pair(qr)).toEqual({ tag: "refused", reason });
    }
  });

  it("stores one item per node and the private key only in its key item", async () => {
    const s = setup([{ status: 200, body: JSON.stringify(answer) }]);
    await s.client.pair(qr);
    const noiseKey = s.native.pair.mock.calls[0]![0].noiseKey;
    const machine = await s.client.machines.load(nodeId);
    expect([...s.values.keys()].sort()).toEqual([`goat.pen.machine.${nodeId}`, "goat.pen.machines", `goat.pen.pairing.${nodeId}`, "goat.pen.pairings"]);
    expect(JSON.parse(s.values.get("goat.pen.pairings")!)).toEqual([nodeId]);
    expect(JSON.parse(s.values.get(`goat.pen.pairing.${nodeId}`)!).current.key).toEqual({
      publicKey: machine!.phoneKeyRef.slice("goat.pen.key.".length), privateKeyRef: machine!.phoneKeyRef });
    expect([...s.values.values()].join()).not.toContain(noiseKey);
    expect([...s.keys]).toEqual([[machine!.phoneKeyRef, noiseKey]]);
    expect(await s.client.pairingNodeIds()).toEqual([nodeId]);
  });

  it("deletes a dropped key item unless a machine still refers to it", async () => {
    const publicKey = toBase64Url(new Uint8Array(32).fill(9));
    const ref = `goat.pen.key.${publicKey}`;
    const dropped = setup([]);
    dropped.values.set(`goat.pen.pairing.${nodeId}`, pendingRecord(publicKey));
    dropped.values.set("goat.pen.pairings", JSON.stringify([nodeId]));
    dropped.keys.set(ref, toBase64Url(new Uint8Array(32).fill(8)));
    expect(await dropped.client.resume(nodeId)).toMatchObject({ tag: "not-paired" });
    expect(dropped.keys.size).toBe(0);
    expect(await dropped.client.pairingNodeIds()).toEqual([]);

    const kept = setup([]);
    kept.values.set(`goat.pen.pairing.${nodeId}`, pendingRecord(publicKey));
    kept.values.set("goat.pen.pairings", JSON.stringify([nodeId]));
    kept.values.set(`goat.pen.machine.${nodeId}`, JSON.stringify({ nodeId, noisePub: "pub", relays: [relay], phoneKeyRef: ref, pairedAt: 1 }));
    kept.values.set("goat.pen.machines", JSON.stringify([nodeId]));
    kept.keys.set(ref, "private");
    expect(await kept.client.resume(nodeId)).toMatchObject({ tag: "not-paired" });
    expect(kept.keys.get(ref)).toBe("private");
  });

  it("keeps the current key and deletes a refused replacement's key", async () => {
    const s = setup([{ status: 200, body: JSON.stringify(answer) }, { status: 409, body: JSON.stringify({ reason: "mismatch" }) }]);
    await s.client.pair(qr);
    const { phoneKeyRef } = (await s.client.machines.load(nodeId))!;
    s.random.fill = 5;
    expect(await s.client.pair(qr)).toEqual({ tag: "refused", reason: "mismatch" });
    expect(s.native.pair.mock.calls[1]![0].noiseKey).not.toBe(s.native.pair.mock.calls[0]![0].noiseKey);
    expect([...s.keys.keys()]).toEqual([phoneKeyRef]);
  });

  it("fails plainly when an index would pass SecureStore's 2048-byte value limit", async () => {
    const s = setup([{ status: 200, body: JSON.stringify(answer) }]);
    const others = Array.from({ length: 70 }, (_, i) => `b${"a".repeat(23)}${"abcdefghijklmnopqrstuvwxyz"[i % 26]}${"aeimquy4"[Math.floor(i / 26)]}`);
    s.values.set("goat.pen.pairings", JSON.stringify(others));
    await expect(s.client.pair(qr)).resolves.toEqual({ tag: "not-paired", reason: "this phone could not store its key" });
    expect(JSON.parse(s.values.get("goat.pen.pairings")!)).toEqual(others);
    expect(s.values.has(`goat.pen.pairing.${nodeId}`)).toBe(false);
    expect(s.keys.size).toBe(0);
  });

  it("records a probe-confirmed key with identity pending, then completes it", async () => {
    const s = setup([new Error("network")]);
    expect(await s.client.pair(qr)).toEqual({ tag: "paired", deviceId: null, machineNodeId: nodeId });
    expect(await s.client.machines.load(nodeId)).not.toHaveProperty("environmentId");
    expect(s.targets).toHaveLength(0);
    expect(await s.client.machines.list()).toHaveLength(1);
    await s.client.completeMachineIdentity(nodeId, { environmentId: "env-1", label: "Mac" });
    expect(s.targets[0]).toMatchObject({ environmentId: "env-1", label: "Mac" });
    expect(s.native.closeSocket).toHaveBeenCalledWith("socket", 1000, "");
  });

  it("asks the host for a lost-200 machine's phone_hello after the probe, and registers it", async () => {
    const readIdentity = vi.fn(async () => ({ environmentId: "env-1", label: "Mac", phoneId: "phone-1" }));
    const s = setup([new Error("network")], undefined, { readIdentity });
    expect(await s.client.pair(qr)).toEqual({ tag: "paired", deviceId: null, machineNodeId: nodeId });
    expect(await s.client.identified()).toBe("completed");
    const machine = await s.client.machines.load(nodeId);
    expect(readIdentity).toHaveBeenCalledWith({ nodeId, noisePub: machine!.noisePub, relays: [relay], phoneKeyRef: machine!.phoneKeyRef });
    expect(machine).toMatchObject({ environmentId: "env-1", label: "Mac" });
    expect(s.targets[0]).toMatchObject({ environmentId: "env-1", label: "Mac", phoneKeyRef: machine!.phoneKeyRef });
  });

  it("keeps a lost-200 machine pending when the host does not answer, and recovers it later", async () => {
    const readIdentity = vi.fn<NonNullable<PenPairingOptions["readIdentity"]>>(async () => { throw new Error("closed"); });
    const s = setup([new Error("network")], undefined, { readIdentity });
    expect(await s.client.pair(qr)).toEqual({ tag: "paired", deviceId: null, machineNodeId: nodeId });
    expect(await s.client.identified()).toBe("pending");
    expect(await s.client.machines.load(nodeId)).not.toHaveProperty("environmentId");
    expect(s.targets).toHaveLength(0);
    expect(await s.client.recoverMachineIdentities()).toEqual([{ nodeId, outcome: "pending" }]);
    readIdentity.mockResolvedValueOnce({ environmentId: "env-1", label: "Mac", phoneId: "phone-1" });
    expect(await s.client.recoverMachineIdentities()).toEqual([{ nodeId, outcome: "completed" }]);
    expect(s.targets[0]).toMatchObject({ environmentId: "env-1", label: "Mac" });
    expect(await s.client.recoverMachineIdentities()).toEqual([]);
    expect(readIdentity).toHaveBeenCalledTimes(3);
  });

  it("discards a late identity answer when a re-pairing replaced the key it was read with", async () => {
    for (const answer of ["success", "unlisted"] as const) {
      let finish!: () => void;
      const gate = new Promise<void>((resolve) => (finish = resolve));
      const readIdentity = vi.fn<NonNullable<PenPairingOptions["readIdentity"]>>(async () => {
        await gate;
        if (answer === "unlisted") {
          throw refused("ERR_PEN_REFUSED: ERR_PEN_UNLISTED: the node refused this phone (4401): GOAT there no longer lists this phone (it was removed or replaced there)");
        }
        return { environmentId: "env-1", label: "Mac", phoneId: "phone-1" };
      });
      const s = setup([new Error("network")], undefined, { readIdentity });
      expect(await s.client.pair(qr)).toEqual({ tag: "paired", deviceId: null, machineNodeId: nodeId });
      await vi.waitFor(() => expect(readIdentity).toHaveBeenCalledTimes(1));
      // A new pairing replaced the machine's key while the read through the old key was out.
      const recordKey = `goat.pen.machine.${nodeId}`;
      const record = JSON.parse(s.values.get(recordKey)!);
      s.values.set(recordKey, JSON.stringify({ ...record, phoneKeyRef: "goat.pen.key.replacement" }));
      finish();
      expect(await s.client.identified()).toBe("pending");
      const machine = await s.client.machines.load(nodeId);
      expect(machine).not.toHaveProperty("environmentId");
      expect(machine).not.toHaveProperty("refusedAt");
      expect(s.targets).toHaveLength(0);
    }
  });

  it("records the node's unlisted answer on the machine and stops dialling it until a new pairing", async () => {
    const unlisted = refused("ERR_PEN_REFUSED: ERR_PEN_UNLISTED: the node refused this phone (4401): GOAT there no longer lists this phone (it was removed or replaced there)");
    const readIdentity = vi.fn<NonNullable<PenPairingOptions["readIdentity"]>>(async () => { throw unlisted; });
    const s = setup([new Error("network")], undefined, { readIdentity });
    await s.client.pair(qr);
    expect(await s.client.identified()).toBe("refused");
    expect(await s.client.machines.load(nodeId)).toMatchObject({ refusedAt: expect.any(Number) });
    expect(await s.client.recoverMachineIdentities()).toEqual([]);
    expect(readIdentity).toHaveBeenCalledTimes(1);
    expect(s.targets).toHaveLength(0);
  });

  it("revalidates an already identified machine without treating a plain refusal as removal", async () => {
    const readIdentity = vi.fn<NonNullable<PenPairingOptions["readIdentity"]>>()
      .mockResolvedValueOnce({ environmentId: "env-1", label: "Mac", phoneId: "phone-1" })
      .mockRejectedValueOnce(refused("ERR_PEN_REFUSED: the node refused this phone (4401)"))
      .mockRejectedValueOnce(refused("ERR_PEN_REFUSED: ERR_PEN_UNLISTED: no longer listed"));
    const s = setup([new Error("network")], undefined, { readIdentity });
    await s.client.pair(qr);
    expect(await s.client.identified()).toBe("completed");
    const direct = ["192.168.1.8:47021"];
    await s.client.machines.setManualDirect(nodeId, direct);
    const machine = (await s.client.machines.load(nodeId))!;
    expect(await s.client.revalidateMachineIdentity(nodeId, machine.phoneKeyRef)).toBe("pending");
    expect(readIdentity.mock.lastCall?.[0].direct).toEqual(direct);
    expect(await s.client.machines.load(nodeId)).not.toHaveProperty("refusedAt");
    expect(await s.client.revalidateMachineIdentity(nodeId, machine.phoneKeyRef)).toBe("refused");
    expect(await s.client.machines.load(nodeId)).toMatchObject({
      environmentId: "env-1", label: "Mac", refusedAt: expect.any(Number),
    });
    expect(await s.client.revalidateMachineIdentity(nodeId, machine.phoneKeyRef)).toBe("pending");
    expect(readIdentity).toHaveBeenCalledTimes(3);
  });

  // Backlog P2 (Pen contract v1.15): GOAT quitting, crashing, updating or restarting leaves its node without a goat2
  // registration. The node then answers "unregistered", or a plain 4401 when it is older; neither is a removal, so the
  // machine stays paired and pending and completes once GOAT is back.
  it.each([
    ["the node's unregistered answer", "ERR_PEN_REFUSED: ERR_PEN_UNREGISTERED: the node refused this phone (4401): GOAT there is not running right now (it quit, crashed, or is updating or restarting)"],
    ["a plain 4401", "ERR_PEN_REFUSED: the node refused this phone (4401): the invite is spent, expired or cancelled, or this phone is not listed"],
  ])("keeps a machine pending on %s and completes it once GOAT is back", async (_why, message) => {
    const readIdentity = vi.fn<NonNullable<PenPairingOptions["readIdentity"]>>(async () => { throw refused(message); });
    const s = setup([new Error("network")], undefined, { readIdentity });
    await s.client.pair(qr);
    expect(await s.client.identified()).toBe("pending");
    expect(await s.client.machines.load(nodeId)).not.toHaveProperty("refusedAt");
    readIdentity.mockResolvedValueOnce({ environmentId: "env-1", label: "Mac", phoneId: "phone-1" });
    expect(await s.client.recoverMachineIdentities()).toEqual([{ nodeId, outcome: "completed" }]);
    expect(s.targets[0]).toMatchObject({ environmentId: "env-1", label: "Mac" });
  });

  // A node from Pen contract v1.6 answers a handshake that finds no free phone slot with 4429 (busy), which the bridge
  // passes on as ERR_PEN_OPEN, never ERR_PEN_REFUSED: the machine stays paired and is asked again (backlog P1.md:275).
  it("keeps a machine pending when its node is busy (4429), and completes it once a slot is free", async () => {
    const busy = () => Object.assign(new Error("the node is busy (4429): a relay or node cap, such as this phone's session slots, is full; try again"), { code: "ERR_PEN_OPEN" });
    const readIdentity = vi.fn<NonNullable<PenPairingOptions["readIdentity"]>>(async () => { throw busy(); });
    const s = setup([new Error("network")], undefined, { readIdentity });
    await s.client.pair(qr);
    expect(await s.client.identified()).toBe("pending");
    expect(await s.client.machines.load(nodeId)).not.toHaveProperty("refusedAt");
    readIdentity.mockResolvedValueOnce({ environmentId: "env-1", label: "Mac", phoneId: "phone-1" });
    expect(await s.client.recoverMachineIdentities()).toEqual([{ nodeId, outcome: "completed" }]);
    expect(s.targets[0]).toMatchObject({ environmentId: "env-1", label: "Mac" });
  });

  it("keeps a machine whose key item is gone pending, and recovery shares one run and never blocks a pairing", async () => {
    let release!: () => void;
    const gate = new Promise<void>((resolve) => { release = resolve; });
    const readIdentity = vi.fn<NonNullable<PenPairingOptions["readIdentity"]>>(async () => { await gate; throw new Error("stored Pen key is missing"); });
    const s = setup([new Error("network")], undefined, { readIdentity });
    await s.client.pair(qr);
    release();
    expect(await s.client.identified()).toBe("pending");
    let again!: () => void;
    readIdentity.mockImplementationOnce(async () => { await new Promise<void>((resolve) => { again = resolve; }); throw new Error("closed"); });
    const first = s.client.recoverMachineIdentities();
    const second = s.client.recoverMachineIdentities();
    expect(second).toBe(first);
    await vi.waitFor(() => expect(readIdentity).toHaveBeenCalledTimes(2));
    await expect(s.client.completeMachineIdentity(nodeId, { environmentId: "env-1", label: "Mac" })).resolves.toMatchObject({ environmentId: "env-1" });
    again();
    expect(await first).toEqual([{ nodeId, outcome: "pending" }]);
    expect(await s.client.machines.load(nodeId)).toMatchObject({ environmentId: "env-1", label: "Mac" });
  });

  it("retries an unissued probe and never passes unlisted relays to native", async () => {
    vi.useFakeTimers();
    let probes = 0;
    let firstProbe!: () => void;
    const started = new Promise<void>((resolve) => { firstProbe = resolve; });
    const s = setup([new Error("network")], async () => {
      if (++probes === 1) { firstProbe(); throw refused(); }
      return "socket";
    });
    const pending = s.client.pair(qr);
    await started;
    await vi.advanceTimersByTimeAsync(30001);
    expect(await pending).toMatchObject({ tag: "paired" });
    expect(s.native.openSocket).toHaveBeenCalledTimes(2);
    for (const [input] of s.native.openSocket.mock.calls) {
      expect(input.relays).toEqual([relay]);
      expect(input.purpose).toBe("pairing");
    }
  });

  it("keeps an unissued pairing unresolved until checking expires", async () => {
    vi.useFakeTimers();
    let firstProbe!: () => void;
    const started = new Promise<void>((resolve) => { firstProbe = resolve; });
    const s = setup([new Error("network")], async () => {
      firstProbe();
      throw refused();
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

  it("sends a device name and platform the goat2 host accepts, and waits past its 25 s result hold", async () => {
    const long = "J".repeat(70);
    expect(pairingDevice({ name: `  Jun's\u2028iPhone\t\n `, platform: "iOS", appVersion: "1" }))
      .toEqual({ name: "Jun's iPhone", platform: "ios", appVersion: "1" });
    expect(pairingDevice({ name: long, platform: "ios", appVersion: "1" }).name).toBe("J".repeat(64));
    expect(pairingDevice({ name: " \u0000 ", platform: "Windows Phone", appVersion: "1" }))
      .toMatchObject({ name: "Phone", platform: "unknown" });
    const s = setup([{ status: 200, body: JSON.stringify(answer) }]);
    await s.client.pair(qr);
    const post = (s.native.pairRequest.mock.calls as unknown as unknown[][]).find((call) => call[1] === "POST")!;
    expect(JSON.parse(post[3] as string)).toMatchObject({ name: "Phone", platform: "ios" });
    expect(s.native.pairRequest.mock.calls.every((call) => (call as unknown[])[4] === 35000)).toBe(true);
  });
it("rejects identity completion with PenPairingBusyError while a pairing runs, and completes after it", async () => {
    const s = setup([{ status: 200, body: JSON.stringify(answer) }]);
    let release!: () => void;
    const gate = new Promise<void>((resolve) => { release = resolve; });
    const opened = s.native.pair.getMockImplementation()!;
    s.native.pair.mockImplementationOnce(async (options) => { await gate; return opened(options); });
    const pairing = s.client.pair(qr);
    await vi.waitFor(() => expect(s.native.pair).toHaveBeenCalled());
    await expect(s.client.completeMachineIdentity(nodeId, { environmentId: "env-1", label: "Mac" }))
      .rejects.toBeInstanceOf(PenPairingBusyError);
    release();
    await pairing;
    await s.client.completeMachineIdentity(nodeId, { environmentId: "env-1", label: "Mac" });
    expect(await s.client.machines.load(nodeId)).toMatchObject({ environmentId: "env-1", label: "Mac" });
  });

  it("throws PenPairingDecodeError with safe closed code and zero secret/payload leakage", async () => {
    const s = setup([]);
    const expiredQr = encodePairQr({
      nodeId,
      serverNoisePub: new Uint8Array(32).fill(1),
      secret,
      expiresAt: 1,
      relays: [relay],
    });
    const secretB64 = toBase64Url(secret);
    let caught: unknown;
    try {
      await s.client.pair(`goat2://pair?pen=${toBase64Url(expiredQr)}`);
    } catch (error) {
      caught = error;
    }
    expect(caught).toBeInstanceOf(PenPairingDecodeError);
    expect((caught as PenPairingDecodeError).code).toBe("qr/expired");
    expect((caught as Error).message).toBe("Pen pairing failed");
    expect((caught as { cause?: unknown }).cause).toBeUndefined();
    expect(String(caught)).not.toContain(secretB64);
    expect(JSON.stringify(caught)).not.toContain(secretB64);
  });

  it("cancelActivePairing discards post-202 pending key, wakes checking immediately, rejects late 200, and releases pairingBusy", async () => {
    vi.useFakeTimers();
    let releasePoll!: (value: { status: number; body: string }) => void;
    const pollStarted = new Promise<void>((resolve) => {
      // resolved inside custom pairRequest
      void resolve;
    });
    void pollStarted;
    let pollArrived!: () => void;
    const waitPoll = new Promise<void>((resolve) => { pollArrived = resolve; });
    const s = setup([]);
    s.native.pairRequest.mockImplementation(async (_id: string, method: string) => {
      if (method === "POST") return { status: 202, body: "" };
      pollArrived();
      return await new Promise<{ status: number; body: string }>((resolve) => {
        releasePoll = resolve;
      });
    });

    const first = s.client.pair(qr);
    await waitPoll;
    expect(s.views.some((view) => view.tag === "code")).toBe(true);

    // Start cancel with discardPending: true before resolving the poll with a late 200.
    const cancelling = s.client.cancelActivePairing({ discardPending: true });
    releasePoll({ status: 200, body: JSON.stringify(answer) });
    await cancelling;
    const firstView = await first;
    expect(firstView).toEqual({ tag: "superseded" });
    expect(s.targets).toHaveLength(0);
    expect(await s.client.machines.load(nodeId)).toBeUndefined();

    // Next pair() must succeed immediately (no PenPairingBusyError and no pending-unresolved).
    s.native.pairRequest.mockImplementation(async (_id: string, method: string) => {
      if (method === "POST") return { status: 202, body: "" };
      return { status: 200, body: JSON.stringify(answer) };
    });
    expect(await s.client.pair(qr)).toEqual({ tag: "paired", deviceId: answer.deviceId, machineNodeId: nodeId });
  });

  it("cancelActivePairing during checking() sleep exits immediately without waiting 30s", async () => {
    vi.useFakeTimers();
    let firstProbe!: () => void;
    const probed = new Promise<void>((resolve) => { firstProbe = resolve; });
    const s = setup([new Error("network drop")], async () => {
      firstProbe();
      throw refused();
    });

    const pending = s.client.pair(qr);
    await probed;
    // Now checking() is sleeping for 30s; cancelActivePairing must wake it and settle without advancing fake timers.
    await s.client.cancelActivePairing({ discardPending: true });
    expect(await pending).toEqual({ tag: "superseded" });
    expect(await s.client.pairingNodeIds()).toEqual([]);
  });

  it("a pairing cancelled while its dial waits for a phone slot never calls Rust pair", async () => {
    const slot = heldSlotClose();
    const s = setup([]);
    const goPair = vi.fn(async () => ({ pairingId: "pair", code: "000000", sas: "", handshakeHash: hash }));
    s.native.pair.mockImplementation(((options: never, guard?: PairDialGuard) =>
      dialRustAfterSlots(options, guard, () => goPair())) as never);

    const pairing = s.client.pair(qr);
    await slot.waiting;
    await s.client.cancelActivePairing({ discardPending: true });
    expect(await pairing).toEqual({ tag: "superseded" });
    // The bridge call itself has ended with the cancel, while the slot close is still held: nothing of it runs later.
    await expect(s.native.pair.mock.results[0]!.value).rejects.toThrow("pairing cancelled");
    slot.release();
    expect(goPair).not.toHaveBeenCalled();
    expect(s.native.closePairing).not.toHaveBeenCalled();
    expect(await s.client.pairingNodeIds()).toEqual([]);
  });

  it("a resume cancelled while its probe waits for a phone slot never opens a Rust probe", async () => {
    const slot = heldSlotClose();
    const s = setup([]);
    const goOpenSocket = vi.fn(async () => "socket");
    s.native.openSocket.mockImplementation(((options: never, guard?: PairDialGuard) =>
      dialRustAfterSlots(options, guard, () => goOpenSocket())) as never);
    const publicKey = toBase64Url(new Uint8Array(32).fill(3));
    s.values.set("goat.pen.pairings", JSON.stringify([nodeId]));
    s.values.set(`goat.pen.pairing.${nodeId}`, pendingRecord(publicKey, "post-202"));
    s.keys.set(`goat.pen.key.${publicKey}`, toBase64Url(new Uint8Array(32).fill(4)));

    const resuming = s.client.resume(nodeId);
    await slot.waiting;
    await s.client.cancelActivePairing();
    await resuming.catch(() => undefined);
    await expect(s.native.openSocket.mock.results[0]!.value).rejects.toThrow("pairing cancelled");
    slot.release();
    expect(goOpenSocket).not.toHaveBeenCalled();
    expect(s.native.closeSocket).not.toHaveBeenCalled();
    expect(s.targets).toEqual([]);
  });

  it("cancelActivePairing sends POST /api/pen/pair/cancel before closePairing (#6752)", async () => {
    const order: string[] = [];
    let pollArrived!: () => void;
    const waitPoll = new Promise<void>((resolve) => { pollArrived = resolve; });
    let releasePoll!: (value: { status: number; body: string }) => void;
    const s = setup([]);
    s.native.pairRequest.mockImplementation(async (_id: string, method: string, path?: string) => {
      if (method === "POST" && path === "/api/pen/pair/cancel") {
        order.push("cancel");
        return { status: 204, body: "" };
      }
      if (method === "POST") {
        order.push("pair");
        return { status: 202, body: "" };
      }
      order.push("poll");
      pollArrived();
      return await new Promise<{ status: number; body: string }>((resolve) => {
        releasePoll = resolve;
      });
    });
    s.native.closePairing.mockImplementation(async () => {
      order.push("close");
    });

    const first = s.client.pair(qr);
    await waitPoll;

    const cancelling = s.client.cancelActivePairing({ discardPending: true });
    releasePoll({ status: 204, body: "" });
    await cancelling;
    expect(await first).toEqual({ tag: "superseded" });

    expect(order).toContain("cancel");
    expect(order.indexOf("cancel")).toBeLessThan(order.indexOf("close"));
  });
});
