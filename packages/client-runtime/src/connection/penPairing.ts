import { EnvironmentId } from "@goat/contracts";
import { fromBase64Url, toBase64Url } from "@goat/pen-protocol/client/bytes";
import { Kind } from "@goat/pen-protocol/client/noise";
import {
  DEFAULT_PEN_RELAYS,
  GOAT_SERVICE,
  PAIR_LINK_SCHEMES,
  decodePairQr,
  encodePairQr,
  pairingCode,
  pairingSas,
  serviceInviteId,
  servicePairPayload,
  servicePayload,
  servicePsk,
  type PairQr,
  type PairQrFields,
} from "@goat/pen-protocol/client/pairing";
import {
  discardPairing,
  runPairing,
  type PairResponse,
  type PairingChannel,
  type PairingDeps,
  type PairingRecord,
  type PairingStore,
  type PairingView,
  type ProbeResult,
} from "@goat/pen-protocol/client/pairing-flow";
import { makePenFetch } from "@goat/pen-protocol/client/pen-fetch";
import { openSession } from "@goat/pen-protocol/client/race";
import type { RelaySocketFactory } from "@goat/pen-protocol/client/relay-client";
import type { Clock, Random } from "@goat/pen-protocol/client/runtime";
import { openStream } from "@goat/pen-protocol/client/stream";

import {
  PenConnectionCredential,
  PenConnectionProfile,
  PenConnectionRegistration,
} from "./catalog.ts";
import { PenConnectionTarget, penClientConnectionId } from "./model.ts";
import { defaultPenClock, defaultPenRandom, penOriginForNode } from "./penTransport.ts";

export {
  DEFAULT_PEN_RELAYS,
  GOAT_SERVICE,
  PAIR_LINK_SCHEMES,
  decodePairQr,
  discardPairing,
  encodePairQr,
  fromBase64Url,
  pairingCode,
  pairingSas,
  runPairing,
  serviceInviteId,
  servicePairPayload,
  servicePayload,
  servicePsk,
  toBase64Url,
  type PairQr,
  type PairQrFields,
  type PairResponse,
  type PairingChannel,
  type PairingDeps,
  type PairingRecord,
  type PairingStore,
  type PairingView,
  type ProbeResult,
  type RelaySocketFactory,
};

const PEN_PAIR_LINK_PATTERN = new RegExp(
  `^(?:${PAIR_LINK_SCHEMES.join("|")}):\\/\\/pair\\?pen=[A-Za-z0-9_-]+$`,
  "u",
);

export function isPenPairingLink(input: string): boolean {
  return PEN_PAIR_LINK_PATTERN.test(input.trim());
}

export function parsePenPairingLink(
  input: string,
  options?: {
    readonly compiledRelays?: ReadonlyArray<string>;
    readonly nowSeconds?: number;
  },
): PairQr {
  // @effect-diagnostics-next-line globalDate:off - Pure synchronous QR parser outside Effect.
  const nowSeconds = options?.nowSeconds ?? Math.floor(Date.now() / 1000);
  return decodePairQr(input.trim(), {
    compiledRelays: options?.compiledRelays ?? DEFAULT_PEN_RELAYS,
    nowSeconds,
  });
}

export type PenQrPairingResult =
  | {
      readonly status: "paired";
      readonly environmentId: EnvironmentId;
      readonly label: string;
      readonly deviceId: string;
      readonly registration: PenConnectionRegistration;
    }
  | {
      readonly status: "failed";
      readonly view: PairingView;
    };

function makeMemoryPairingStore(): PairingStore {
  const records = new Map<string, PairingRecord>();
  return {
    load: async (nodeId) => records.get(nodeId),
    save: async (nodeId, record) => {
      records.set(nodeId, record);
    },
    remove: async (nodeId) => {
      records.delete(nodeId);
    },
  };
}

async function parsePairResponse(response: Response): Promise<PairResponse> {
  if (response.status === 202) return { status: 202 };
  if (response.status === 204) return { status: 204 };
  const payload = (await response.json().catch(() => null)) as Record<string, unknown> | null;
  if (response.status === 200 && payload !== null) {
    const deviceId = typeof payload["deviceId"] === "string" ? payload["deviceId"] : "";
    const environmentId =
      typeof payload["environmentId"] === "string" ? payload["environmentId"] : "";
    const label = typeof payload["label"] === "string" ? payload["label"] : "";
    if (deviceId && environmentId) {
      return {
        status: 200,
        deviceId,
        environmentId,
        label: label || environmentId,
      };
    }
  }
  if (response.status === 409) {
    const reason =
      typeof payload?.["reason"] === "string"
        ? payload["reason"]
        : typeof payload?.["message"] === "string"
          ? payload["message"]
          : "Pairing was refused by the host.";
    return { status: 409, reason };
  }
  throw new Error(`Unexpected Pen pairing response status ${response.status}.`);
}

export async function executePenQrPairing(input: {
  readonly qr: PairQr;
  readonly relaySocketFactory: RelaySocketFactory;
  readonly device: {
    readonly name: string;
    readonly platform: string;
    readonly appVersion: string;
  };
  readonly store?: PairingStore;
  readonly onView?: (view: PairingView) => void;
  readonly clock?: Clock;
  readonly random?: Random;
}): Promise<PenQrPairingResult> {
  const clock = input.clock ?? defaultPenClock;
  const random = input.random ?? defaultPenRandom;
  const store = input.store ?? makeMemoryPairingStore();
  let confirmedEnvironmentId: string | null = null;
  let confirmedLabel: string | null = null;

  const deps: PairingDeps = {
    store,
    random,
    clock,
    device: input.device,
    show: (view) => {
      input.onView?.(view);
    },
    openPairing: async ({ qr, key, inviteId, psk }) => {
      const opened = await openSession({
        relays: qr.relays,
        nodeId: qr.nodeId,
        serverNoisePub: qr.serverNoisePub,
        kind: Kind.Join,
        payload: servicePairPayload(GOAT_SERVICE, inviteId),
        psk,
        localStatic: key,
        factory: input.relaySocketFactory,
        clock,
        random,
      });
      const stream = openStream(opened.session);
      const origin = penOriginForNode(qr.nodeId).httpBaseUrl;
      let streamUsed = false;
      const penFetch = makePenFetch({
        origin,
        clock,
        openStream: async () => {
          if (streamUsed) {
            throw new Error("Pen pairing stream already consumed.");
          }
          streamUsed = true;
          return stream;
        },
      });
      const channel: PairingChannel = {
        handshakeHash: opened.handshakeHash,
        request: async (body) => {
          const response = await penFetch(`${origin}/api/pen/pair`, {
            method: "POST",
            headers: { "content-type": "application/json" },
            body: JSON.stringify(body),
          });
          const parsed = await parsePairResponse(response);
          if (parsed.status === 200) {
            confirmedEnvironmentId = parsed.environmentId;
            confirmedLabel = parsed.label;
          }
          return parsed;
        },
        poll: async () => {
          const response = await penFetch(`${origin}/api/pen/pair/result`, {
            method: "GET",
          });
          const parsed = await parsePairResponse(response);
          if (parsed.status === 200) {
            confirmedEnvironmentId = parsed.environmentId;
            confirmedLabel = parsed.label;
          }
          return parsed;
        },
        close: () => {
          stream.close(1000);
        },
      };
      return channel;
    },
    probe: async ({ server, key }) => {
      const serverNoisePub = fromBase64Url(server.noisePub);
      if (serverNoisePub === null || serverNoisePub.length !== 32) {
        return { issued: false };
      }
      const opened = await openSession({
        relays: server.relays,
        nodeId: server.nodeId,
        serverNoisePub,
        kind: Kind.Session,
        payload: servicePayload(GOAT_SERVICE),
        localStatic: key,
        factory: input.relaySocketFactory,
        clock,
        random,
      });
      const stream = openStream(opened.session);
      const origin = penOriginForNode(server.nodeId).httpBaseUrl;
      let used = false;
      const penFetch = makePenFetch({
        origin,
        clock,
        openStream: async () => {
          if (used) {
            const reopened = await openSession({
              relays: server.relays,
              nodeId: server.nodeId,
              serverNoisePub,
              kind: Kind.Session,
              payload: servicePayload(GOAT_SERVICE),
              localStatic: key,
              factory: input.relaySocketFactory,
              clock,
              random,
            });
            return openStream(reopened.session);
          }
          used = true;
          return stream;
        },
      });
      try {
        const sessionResponse = await penFetch(`${origin}/api/pen/client/session`, {
          method: "POST",
          headers: { "content-type": "application/json" },
          body: "{}",
        });
        if (sessionResponse.status !== 200) {
          return { issued: false };
        }
        const sessionPayload = (await sessionResponse.json().catch(() => null)) as Record<
          string,
          unknown
        > | null;
        const descriptorResponse = await penFetch(`${origin}/.well-known/goat/environment`, {
          method: "GET",
        });
        if (descriptorResponse.status === 200) {
          const descriptor = (await descriptorResponse.json().catch(() => null)) as Record<
            string,
            unknown
          > | null;
          if (typeof descriptor?.["environmentId"] === "string") {
            confirmedEnvironmentId = descriptor["environmentId"];
          }
          if (typeof descriptor?.["label"] === "string") {
            confirmedLabel = descriptor["label"];
          }
        }
        const deviceId =
          typeof sessionPayload?.["deviceId"] === "string" ? sessionPayload["deviceId"] : undefined;
        return deviceId === undefined ? { issued: true } : { issued: true, deviceId };
      } finally {
        stream.close(1000);
      }
    },
  };

  const view = await runPairing(deps, input.qr);
  if (view.tag !== "paired") {
    return { status: "failed", view };
  }
  const record = await store.load(input.qr.nodeId);
  const current = record?.current;
  if (current === undefined || confirmedEnvironmentId === null) {
    return {
      status: "failed",
      view: { tag: "not-paired", reason: "The host did not confirm its environment identity." },
    };
  }
  const environmentId = EnvironmentId.make(confirmedEnvironmentId);
  const label = confirmedLabel ?? confirmedEnvironmentId;
  const deviceId = current.deviceId ?? view.deviceId ?? input.qr.nodeId;
  const connectionId = penClientConnectionId(input.qr.nodeId);
  const registration = new PenConnectionRegistration({
    target: new PenConnectionTarget({
      environmentId,
      label,
      connectionId,
    }),
    profile: new PenConnectionProfile({
      connectionId,
      environmentId,
      label,
      nodeId: input.qr.nodeId,
      serverNoisePub: current.server.noisePub,
      relays: [...current.server.relays],
      deviceId,
    }),
    credential: new PenConnectionCredential({
      clientSecretKey: current.key.privateKey,
      clientPublicKey: current.key.publicKey,
      deviceId,
    }),
  });
  return {
    status: "paired",
    environmentId,
    label,
    deviceId,
    registration,
  };
}
