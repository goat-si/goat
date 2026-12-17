// Resolves the paired GOAT 2 host context (accountId, meshId, phoneId, noisePub) needed for
// biometric approval signing and key binding. Hermes-safe.
import type { Goat2PenConnectionTarget } from "@goat2/client-runtime/connection";

import { PEN_HTTP_HOST, penAwareFetch } from "../../connection/penHttpTunnel";
import { mobileCloudSession } from "../cloud/mobileCloudSession";
import { encodeBase64Url } from "./biometricGate";
import { loadCrypto } from "../../native/lazyNativeModules";
import { penPairingServices } from "../../connection/penPairingServices";

async function fetchAccountIdOverPen(target: Goat2PenConnectionTarget): Promise<string> {
  try {
    const res = await penAwareFetch(
      `http://${PEN_HTTP_HOST}/api/account/status`,
      { method: "GET" },
      globalThis.fetch,
      { target },
    );
    if (!res.ok) return "";
    const raw = (await res.json().catch(() => null)) as {
      readonly account?: { readonly accountId?: unknown } | null;
    } | null;
    const id = raw?.account?.accountId;
    return typeof id === "string" && id.trim().length > 0 ? id.trim() : "";
  } catch {
    return "";
  }
}

export interface QrApprovalHostOption {
  readonly environmentId: string;
  readonly label: string;
  readonly connected: boolean;
  readonly target: Goat2PenConnectionTarget;
}

export interface ResolvedPhoneApprovalContext {
  readonly accountId: string;
  readonly meshId: string;
  readonly phoneId: string;
  readonly noisePub: string;
}

export async function generateGrantIdBase64Url(): Promise<string> {
  const Crypto = await loadCrypto();
  return encodeBase64Url(Crypto.getRandomBytes(16));
}

async function readPairingRecordDeviceId(nodeId: string): Promise<string | null> {
  try {
    const { secureStore } = await import("../../persistence/namespaced-secure-store");
    const raw = await secureStore.getItem(`goat.pen.pairing.${nodeId}`);
    if (!raw) return null;
    const parsed = JSON.parse(raw) as { readonly current?: { readonly deviceId?: unknown } };
    const id = parsed?.current?.deviceId;
    return typeof id === "string" && id.trim().length > 0 ? id.trim() : null;
  } catch {
    return null;
  }
}

export async function resolvePhoneApprovalContext(
  target: Goat2PenConnectionTarget,
  hints?: { readonly accountId?: string; readonly meshId?: string },
): Promise<ResolvedPhoneApprovalContext> {
  const cloudSnap = mobileCloudSession.getSnapshot().account;
  let accountId = hints?.accountId?.trim() || cloudSnap?.accountId?.trim() || "";
  let meshId = hints?.meshId?.trim() || cloudSnap?.meshId?.trim() || "";

  if (!accountId) {
    accountId = await fetchAccountIdOverPen(target);
  }

  const { nativeSecretStore } = await import("../../persistence/namespaced-secure-store");
  const noiseKey = await nativeSecretStore.getItemAsync(target.phoneKeyRef);
  if (!noiseKey) {
    throw new Error("This phone's pairing key for the selected machine is missing.");
  }

  const services = penPairingServices();
  const noisePub = await services.accountBridge.noisePubFromKey(noiseKey);

  if (!accountId || !meshId) {
    const rk = await services
      .fetchAccountRoomKey({
        noiseKey,
        requestId: `qr-ctx-${Date.now()}`,
        nodeId: target.nodeId,
        noisePub: target.noisePub,
        relays: [...target.relays],
        service: "goat2",
        timeoutMs: 4000,
      })
      .catch(() => null);
    if (rk && rk.status === 200) {
      if (!accountId && rk.accountId) accountId = rk.accountId;
      if (!meshId && rk.meshId) meshId = rk.meshId;
    }
  }

  const { getMobilePenMachines } = await import("../../connection/penPairingPlatform");
  const machines = await getMobilePenMachines().catch(() => null);
  const machine = machines ? await machines.load(target.nodeId).catch(() => undefined) : undefined;
  const phoneId =
    machine?.deviceId?.trim() ||
    (await readPairingRecordDeviceId(target.nodeId)) ||
    "";

  if (!phoneId) {
    throw new Error(
      "Phone ID for this machine is not recorded yet. Connect to the machine once and retry.",
    );
  }
  if (!accountId) {
    throw new Error("Sign in to your GOAT Cloud account on this machine first.");
  }
  if (!meshId) {
    throw new Error("This machine's mesh ID is unavailable. Reconnect and retry.");
  }

  return {
    accountId,
    meshId,
    phoneId,
    noisePub,
  };
}
