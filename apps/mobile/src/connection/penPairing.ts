import { fromBase64Url, toBase64Url } from "../../../../packages/v1/pen-protocol/src/client/bytes";
import { runPairing, resumePairing, noteSessionIssued, type PairingDeps, type PairingRecord, type PairingStore, type PairingView, type PairResponse } from "../../../../packages/v1/pen-protocol/src/client/pairingFlow";
import type { Clock, Random } from "../../../../packages/v1/pen-protocol/src/client/runtime";
import { allowedPenRelays, decodeMobilePenPairQr, loadPenRelays } from "./penRelays";
import { createPenMachines, type PenMachineStorage } from "./penMachines";
import type { Goat2PenConnectionTarget } from "@goat/client-runtime/connection";

type NativePen = typeof import("@goat/mobile-pen-native");
type SecureStorage = PenMachineStorage & { removeItem(key: string): Promise<void> };
type Identity = { deviceId: string; environmentId: string; label: string };
const pairingStores = new WeakMap<SecureStorage, PairingStore>();
const pairingBusy = new WeakSet<SecureStorage>();
const validNodeId = (nodeId: string) => /^[a-z2-7]{25}[aeimquy4]$/.test(nodeId);
const refusedByNode = (error: unknown) => error instanceof Error && error.message.includes("the node refused this phone (4401)");
// Pen 2 derives the invite PSK from its channel's protocol name, so a Dev app and a release machine (or the reverse)
// meet as a 4401 refusal at dial. v1's flow reports any dial failure as unreachable; this names the real causes.
const REFUSED_INVITE = "the machine refused this invite: it was used, expired or cancelled, or the machine runs a different GOAT channel (Dev or release) than this app";

export interface PenPairingOptions {
  native: NativePen;
  storage: SecureStorage;
  storePhoneKey(ref: string, value: string): Promise<void>;
  register(target: Goat2PenConnectionTarget): Promise<void>;
  random: Random;
  clock: Clock;
  device: PairingDeps["device"];
  show(view: PairingView): void;
  relays?: () => Promise<readonly string[]>;
  requestId(): string;
}

/** The native pairing bridge supplies the handshake hash; the v1 flow owns all transitions. */
export function createPenPairing(options: PenPairingOptions) {
  const filter = async (relays: readonly string[]) => allowedPenRelays(await (options.relays ?? loadPenRelays)(), relays);
  const machines = createPenMachines(options.storage, options.register, filter);
  const recordKey = "goat.pen.pairings.v1";
  const readRecords = async (): Promise<Record<string, PairingRecord>> => {
    const raw = await options.storage.getItem(recordKey);
    return raw === null ? {} : JSON.parse(raw) as Record<string, PairingRecord>;
  };
  let store = pairingStores.get(options.storage);
  if (!store) {
    let queue: Promise<void> = Promise.resolve();
    const update = async (nodeId: string, record?: PairingRecord) => {
      const write = queue.catch(() => undefined).then(async () => {
        const records = await readRecords();
        if (record === undefined) delete records[nodeId]; else records[nodeId] = record;
        await options.storage.setItem(recordKey, JSON.stringify(records));
      });
      queue = write;
      await write;
    };
    store = {
      async load(nodeId) { return (await readRecords())[nodeId]; },
      async save(nodeId, record) { await update(nodeId, record); },
      async remove(nodeId) { await update(nodeId); },
    };
    pairingStores.set(options.storage, store);
  }
  const pairingStore: PairingStore = store;
  let identity: Identity | undefined;
  let probedKey: Uint8Array | undefined;
  let refusedAtDial = false;
  let closing: Promise<void> = Promise.resolve();
  let closeFailed = false;
  const explain = (view: PairingView): PairingView =>
    view.tag === "not-paired" && refusedAtDial ? { tag: "not-paired", reason: REFUSED_INVITE } : view;
  const deps: PairingDeps = {
    store: pairingStore, random: options.random, clock: options.clock, device: options.device,
    show: (view) => { if (view.tag !== "paired") options.show(explain(view)); },
    async openPairing({ qr, key }) {
      // inviteId/psk from v1's flow use v1's "pen/1" labels; Pen 2 derives both in Go from the raw invite secret.
      let opened: Awaited<ReturnType<NativePen["pair"]>>;
      try {
        opened = await options.native.pair({
          nodeId: qr.nodeId, noisePub: toBase64Url(qr.serverNoisePub), relays: [...qr.relays],
          noiseKey: toBase64Url(key.privateKey), inviteSecret: toBase64Url(qr.secret),
          service: "goat2", timeoutMs: 120000, requestId: options.requestId(),
        });
      } catch (error) {
        refusedAtDial = refusedByNode(error);
        throw error;
      }
      const hash = fromBase64Url(opened.handshakeHash);
      if (hash === null || hash.length !== 32) {
        await options.native.closePairing(opened.pairingId);
        throw new Error("invalid Pen handshake hash");
      }
      const response = async (method: "GET" | "POST", path: string, body: string): Promise<PairResponse> => {
        const result = await options.native.pairRequest(opened.pairingId, method, path, body, 30000);
        if (result.status === 202 || result.status === 204) return { status: result.status };
        if (result.status === 409) {
          let body: unknown;
          try { body = JSON.parse(result.body); } catch { throw new Error("invalid pairing refusal"); }
          if (body === null || typeof body !== "object" || typeof (body as Record<string, unknown>).reason !== "string") throw new Error("invalid pairing refusal");
          const reason = (body as { reason: string }).reason
            .replaceAll(toBase64Url(key.privateKey), "[redacted]")
            .replaceAll(toBase64Url(qr.secret), "[redacted]");
          return { status: 409, reason };
        }
        if (result.status === 200) {
          let parsed: unknown;
          try { parsed = JSON.parse(result.body); } catch { throw new Error("invalid pairing response"); }
          if (parsed === null || typeof parsed !== "object") throw new Error("invalid pairing response");
          const value = parsed as Record<string, unknown>;
          if (typeof value.deviceId !== "string" || !value.deviceId || typeof value.environmentId !== "string" || !value.environmentId || typeof value.label !== "string" || !value.label.trim()) throw new Error("invalid pairing response");
          identity = { deviceId: value.deviceId, environmentId: value.environmentId, label: value.label };
          return { status: 200, ...identity };
        }
        throw new Error("unexpected pairing response");
      };
      return {
        handshakeHash: hash,
        request: (body) => response("POST", "/api/pen/pair", JSON.stringify(body)),
        poll: () => response("GET", "/api/pen/pair/result", ""),
        close: () => { closing = options.native.closePairing(opened.pairingId).catch(() => { closeFailed = true; }); },
      };
    },
    async probe({ server, key }) {
      let socket: string;
      try {
        socket = await options.native.openSocket({ nodeId: server.nodeId, noisePub: server.noisePub,
          relays: await filter(server.relays), noiseKey: toBase64Url(key.privateKey), service: "goat2",
          path: "/ws", timeoutMs: 30000, requestId: options.requestId() });
      } catch (error) {
        if (refusedByNode(error)) return { issued: false };
        throw new Error("Pen probe failed");
      }
      await options.native.closeSocket(socket, 1000, "");
      probedKey = key.publicKey;
      return { issued: true };
    },
  };
  const persistPaired = async (nodeId: string, view: PairingView) => {
    if (view.tag !== "paired") return view;
    const current = (await pairingStore.load(nodeId))?.current;
    if (!current) throw new Error("paired Pen key is unavailable");
    const phoneKeyRef = `goat.pen.key.${current.key.publicKey}`;
    await options.storePhoneKey(phoneKeyRef, current.key.privateKey);
    const relays = await filter(current.server.relays);
    const existing = await machines.load(nodeId);
    const retained = existing?.phoneKeyRef === phoneKeyRef ? existing : undefined;
    await machines.put({ ...retained, ...current.server, relays, phoneKeyRef, pairedAt: retained?.pairedAt ?? options.clock.now(),
      ...(current.deviceId === null ? {} : { deviceId: current.deviceId }) });
    const knownIdentity = identity ?? (retained?.environmentId && retained.label
      ? { environmentId: retained.environmentId, label: retained.label }
      : undefined);
    if (knownIdentity) await machines.completeMachineIdentity(nodeId, knownIdentity);
    if (probedKey) await noteSessionIssued({ store: pairingStore }, nodeId, probedKey);
    options.show(view);
    return view;
  };
  return {
    machines: {
      async list() { try { return await machines.list(); } catch { throw new Error("could not load Pen machines"); } },
      async load(nodeId: string) { try { return await machines.load(nodeId); } catch { throw new Error("could not load Pen machine"); } },
    },
    async pairingNodeIds() {
      try { return Object.keys(await readRecords()); } catch { throw new Error("could not load Pen pairings"); }
    },
    async pair(input: string | Uint8Array): Promise<PairingView> {
      if (pairingBusy.has(options.storage)) throw new Error("Pen pairing already in progress");
      pairingBusy.add(options.storage);
      try {
        const qr = decodeMobilePenPairQr(input, { nowSeconds: Math.floor(options.clock.now() / 1000), compiledRelays: await (options.relays ?? loadPenRelays)() });
        identity = undefined;
        probedKey = undefined;
        refusedAtDial = false;
        closeFailed = false;
        closing = Promise.resolve();
        const view = await runPairing(deps, qr);
        await closing;
        if (closeFailed) throw new Error("could not close Pen pairing");
        return await persistPaired(qr.nodeId, explain(view));
      } catch (error) {
        if (error instanceof Error && error.message === "this build has no Pen relay list") throw error;
        throw new Error("Pen pairing failed");
      } finally { pairingBusy.delete(options.storage); }
    },
    async resume(nodeId: string): Promise<PairingView | undefined> {
      if (!validNodeId(nodeId)) throw new Error("invalid Pen node id");
      if (pairingBusy.has(options.storage)) throw new Error("Pen pairing already in progress");
      pairingBusy.add(options.storage);
      try {
        identity = undefined;
        probedKey = undefined;
        refusedAtDial = false;
        const view = await resumePairing(deps, nodeId);
        return view === undefined ? undefined : await persistPaired(nodeId, explain(view));
      } catch { throw new Error("Pen pairing recovery failed"); } finally { pairingBusy.delete(options.storage); }
    },
    async completeMachineIdentity(nodeId: string, value: { environmentId: string; label: string }) {
      if (!validNodeId(nodeId)) throw new Error("invalid Pen node id");
      if (pairingBusy.has(options.storage)) throw new Error("Pen pairing already in progress");
      pairingBusy.add(options.storage);
      try { return await machines.completeMachineIdentity(nodeId, value); }
      catch { throw new Error("could not complete Pen machine identity"); }
      finally { pairingBusy.delete(options.storage); }
    },
    async noteMachineSession(nodeId: string, phoneKeyRef: string, deviceId?: string) {
      if (!validNodeId(nodeId)) throw new Error("invalid Pen node id");
      try {
        const prefix = "goat.pen.key.";
        const key = phoneKeyRef.startsWith(prefix) ? fromBase64Url(phoneKeyRef.slice(prefix.length)) : null;
        if (!key || key.length !== 32) throw new Error("key unavailable");
        await noteSessionIssued({ store: pairingStore }, nodeId, key, deviceId);
      } catch { throw new Error("could not record Pen machine session"); }
    },
  };
}

export type { PairingView };
