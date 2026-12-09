// App-level singleton instance of MobileAccountDiscoveryController wired to native Pen,
// OS Keychain/Keystore, EnvironmentRegistry, and Pen HTTP tunnel.
import { EnvironmentRegistry, Goat2PenConnectionTarget } from "@goat/client-runtime/connection";
import { createRuntimeCommand } from "@goat/client-runtime/state/runtime";
import { EnvironmentId } from "@goat/contracts";
import * as PenNative from "@goat/mobile-pen-native";
import { AsyncResult } from "effect/reactivity";
import * as Effect from "effect/Effect";
import * as Schema from "effect/Schema";
import * as Application from "expo-application";
import Constants from "expo-constants";
import * as Device from "expo-device";
import * as SecureStore from "expo-secure-store";
import { Platform } from "react-native";

import { requestMobilePeerConnection } from "../../connection/one-hop-demand-instance";
import { createPenMachines, type PenMachine } from "../../connection/penMachines";
import { getMobilePenMachines } from "../../connection/penPairingPlatform";
import { PEN_KEY_PREFIX } from "../../connection/penSecureItems";
import { connectionAtomRuntime } from "../../connection/runtime";
import { secureStore } from "../../persistence/namespaced-secure-store";
import { appAtomRegistry } from "../../state/atom-registry";
import { penChannelForVariant } from "../connection/pairingClipboard";
import { fetchMobileAccountRoomKey } from "../settings/goat2AccountClient";
import {
  createMobileAccountDiscoveryController,
  type AdmittedMachineRegistrationInput,
  type DiscoveryNativeBridge,
  type MobileAccountDiscoveryController,
} from "./mobileAccountDiscovery";

const registerPenCommand = createRuntimeCommand(connectionAtomRuntime, {
  label: "mobile:cloud:register-admitted-pen",
  execute: (target: Goat2PenConnectionTarget) =>
    EnvironmentRegistry.EnvironmentRegistry.pipe(
      Effect.flatMap((registry) =>
        registry.registerPen
          ? registry.registerPen(target)
          : Effect.fail(new Error("Pen registration is unavailable")),
      ),
    ),
});

function buildConnectionTarget(
  input: AdmittedMachineRegistrationInput,
  phoneKeyRef: string,
): Goat2PenConnectionTarget {
  return new Goat2PenConnectionTarget({
    environmentId: Schema.decodeUnknownSync(EnvironmentId)(input.environmentId),
    label: input.label,
    connectionId: `pen:${input.nodeId}`,
    nodeId: input.nodeId,
    noisePub: input.noisePub,
    relays: [...input.relays],
    phoneKeyRef,
  });
}

async function registerAdmittedMachine(input: AdmittedMachineRegistrationInput): Promise<void> {
  const phoneKeyRef = `${PEN_KEY_PREFIX}${input.nodeId}`;
  await SecureStore.setItemAsync(phoneKeyRef, input.noiseKeyBase64, {
    keychainAccessible: SecureStore.AFTER_FIRST_UNLOCK_THIS_DEVICE_ONLY,
  });
  const target = buildConnectionTarget(input, phoneKeyRef);
  const machines = createPenMachines(
    secureStore,
    async (t) => {
      const result = await registerPenCommand.run(appAtomRegistry, t);
      if (!AsyncResult.isSuccess(result) || !result.value) {
        throw new Error("could not register admitted Pen machine");
      }
      requestMobilePeerConnection(t.environmentId);
    },
    async (relays) => [...relays],
  );
  const record: PenMachine = {
    nodeId: input.nodeId,
    noisePub: input.noisePub,
    relays: [...input.relays],
    phoneKeyRef,
    pairedAt: Date.now(),
    deviceId: input.deviceId,
    environmentId: input.environmentId,
    label: input.label,
    accountId: input.accountId,
    meshId: input.meshId,
  };
  await machines.put(record);
  await machines.completeMachineIdentity(input.nodeId, {
    environmentId: input.environmentId,
    label: input.label,
  });
  // Ensure target is registered even if completeMachineIdentity short-circuited.
  const res = await registerPenCommand.run(appAtomRegistry, target);
  if (!AsyncResult.isSuccess(res)) {
    throw new Error("could not register admitted Pen machine");
  }
  requestMobilePeerConnection(target.environmentId);
}

async function rollbackAdmittedMachine(nodeId: string): Promise<void> {
  const phoneKeyRef = `${PEN_KEY_PREFIX}${nodeId}`;
  await SecureStore.deleteItemAsync(phoneKeyRef, {
    keychainAccessible: SecureStore.AFTER_FIRST_UNLOCK_THIS_DEVICE_ONLY,
  }).catch(() => undefined);
}

async function cleanupSignedOutAccountKeys(accountId: string): Promise<boolean> {
  let ok = true;
  try {
    const machines = createPenMachines(
      secureStore,
      async () => undefined,
      async (relays) => [...relays],
    );
    const list = await machines.list();
    for (const machine of list) {
      // Delete per-node Noise key copies ONLY for machines linked to the signed-out accountId,
      // and mark the non-secret record signedOutAt so re-sign-in offers fresh SAS re-admission.
      // QR-paired machines (accountId === undefined) and other accounts are NEVER touched.
      if (machine.accountId === accountId) {
        try {
          await SecureStore.deleteItemAsync(machine.phoneKeyRef, {
            keychainAccessible: SecureStore.AFTER_FIRST_UNLOCK_THIS_DEVICE_ONLY,
          });
          await machines.put({ ...machine, signedOutAt: Date.now() });
        } catch {
          ok = false;
        }
      }
    }
    await PenNative.evictPenTunnelSessions().catch(() => undefined);
    return ok;
  } catch {
    return false;
  }
}

function targetFromPairedMachine(machine: PenMachine): Goat2PenConnectionTarget | null {
  if (!machine.environmentId) return null;
  try {
    return new Goat2PenConnectionTarget({
      environmentId: Schema.decodeUnknownSync(EnvironmentId)(machine.environmentId),
      label: machine.label || machine.nodeId,
      connectionId: `pen:${machine.nodeId}`,
      nodeId: machine.nodeId,
      noisePub: machine.noisePub,
      relays: [...machine.relays],
      phoneKeyRef: machine.phoneKeyRef,
    });
  } catch {
    return null;
  }
}

const nativeBridge: DiscoveryNativeBridge = {
  newIdentity: () => PenNative.newIdentity(),
  signPubFromKey: (noiseKey) => PenNative.signPubFromKey(noiseKey),
  normalizePenDeviceName: (raw) => PenNative.normalizePenDeviceName(raw),
  signDeviceStartProof: (noiseKey, name) => PenNative.signDeviceStartProof(noiseKey, name),
  signDevicePollProof: (noiseKey, deviceCode) => PenNative.signDevicePollProof(noiseKey, deviceCode),
  verifyLoginToken: (options) => PenNative.verifyLoginToken(options),
  penChannel: () => PenNative.penChannel(),
  allowedRelays: () => PenNative.allowedRelays(),
  subscribeChannelAccountRoom: (options) => PenNative.subscribeChannelAccountRoom(options),
  stopAccountRoom: (roomId) => PenNative.stopAccountRoom(roomId),
  onAccountRoomPresence: (roomId, listener) => PenNative.onAccountRoomPresence(roomId, listener),
  onAccountRoomState: (roomId, listener) => PenNative.onAccountRoomState(roomId, listener),
  onAccountRoomError: (roomId, listener) => PenNative.onAccountRoomError(roomId, listener),
  requestPhoneAccountAdmission: (options) => PenNative.requestPhoneAccountAdmission(options),
  cancelPhoneAccountAdmission: (admissionId) => PenNative.cancelPhoneAccountAdmission(admissionId),
  addPhoneAdmissionListener: (handlers) => PenNative.addPhoneAdmissionListener(handlers),
};

let singleton: MobileAccountDiscoveryController | null = null;

export function getMobileAccountDiscoveryController(): MobileAccountDiscoveryController {
  if (singleton) return singleton;
  const appVariant = Constants.expoConfig?.extra?.appVariant;
  const expectedChannel = penChannelForVariant(appVariant) ?? "release";
  singleton = createMobileAccountDiscoveryController({
    appVariant,
    expectedChannel,
    deviceName: Device.deviceName ?? "Phone",
    platform: Platform.OS === "android" ? "android" : "ios",
    appVersion: Application.nativeApplicationVersion ?? undefined,
    native: nativeBridge,
    listPairedMachines: async () => {
      try {
        const handle = await getMobilePenMachines();
        return await handle.list();
      } catch {
        return [];
      }
    },
    registerAdmittedMachine,
    rollbackAdmittedMachine,
    cleanupSignedOutAccountKeys,
    fetchRoomKeyFromHost: async (input) => {
      const target = buildConnectionTarget(input, `${PEN_KEY_PREFIX}${input.nodeId}`);
      return await fetchMobileAccountRoomKey(target);
    },
    fetchRoomKeyFromPairedMachine: async (machine) => {
      const target = targetFromPairedMachine(machine);
      if (!target) return null;
      return await fetchMobileAccountRoomKey(target);
    },
    openPairedMachine: async (machine) => {
      if (!machine.environmentId) return;
      requestMobilePeerConnection(Schema.decodeUnknownSync(EnvironmentId)(machine.environmentId));
    },
  });
  return singleton;
}
