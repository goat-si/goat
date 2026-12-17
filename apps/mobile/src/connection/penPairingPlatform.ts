import { EnvironmentRegistry } from "@goat2/client-runtime/connection";
import { createRuntimeCommand } from "@goat2/client-runtime/state/runtime";
import { AsyncResult } from "effect/reactivity";
import * as Effect from "effect/Effect";
import * as Crypto from "expo-crypto";
import * as Device from "expo-device";
import * as Application from "expo-application";
import { Platform } from "react-native";
import { loadPenNative } from "../native/lazyNativeModules";
import { nativeSecretStore, secureStore } from "../persistence/namespaced-secure-store";
import { appAtomRegistry } from "../state/atom-registry";
import { connectionAtomRuntime } from "./runtime";
import { requestMobilePeerConnection } from "./one-hop-demand-instance";
import { readPhoneHello } from "@goat2/client/phone-hello";
import { createPenPairing, PenPairingBusyError, type PairingView, type PenIdentityTarget } from "./penPairing";
import type { PenPairingNative } from "./penPairing";
import { PenSocket } from "./penSocket";
import { freeRustHttpSlotsBeforeGoDial } from "./penPhoneSlots";
import { loadPenShell } from "./penShell";
import type { Goat2PenConnectionTarget } from "@goat2/client-runtime/connection";

const registerPen = createRuntimeCommand(connectionAtomRuntime, {
  label: "mobile:connection:register-pen",
  execute: (target: Goat2PenConnectionTarget) => EnvironmentRegistry.EnvironmentRegistry.pipe(
    Effect.flatMap((registry) => registry.registerPen
      ? registry.registerPen(target)
      : Effect.fail(new Error("Pen registration is unavailable"))),
  ),
});

/** Dials the machine over Pen with its stored key, reads phone_hello and closes; the key never leaves the keychain and native. */
async function readMachineIdentity(machine: PenIdentityTarget) {
  const socket = new PenSocket({
    nodeId: machine.nodeId,
    noisePub: machine.noisePub,
    relays: [...machine.relays],
    ...(machine.direct !== undefined && machine.direct.length > 0 ? { direct: [...machine.direct] } : {}),
    purpose: "pairing",
    loadNoiseKey: async () => {
      const key = await nativeSecretStore.getItemAsync(machine.phoneKeyRef);
      if (key === null) throw new Error("stored Pen key is missing");
      return key;
    },
  });
  try { return await readPhoneHello(socket); }
  // readPhoneHello sees only the error event; the native error keeps ERR_PEN_REFUSED for a host that no longer lists this phone.
  catch (error) { throw socket.failure ?? error; }
  finally { socket.close(1000, ""); }
}

/**
 * The pairing bridge loads the Go-linked GoatPen module on its first call: a controller made only to note a session or
 * list the stored machines (getMobilePenMachines, the Direct connection section) never loads Go.
 */
const lazyPairingNative: PenPairingNative = {
  pair: async (options) => {
    // A pairing holds a phone slot: the key's idle Rust HTTP sessions at the node give theirs back first (L2-E).
    await freeRustHttpSlotsBeforeGoDial(options.noiseKey, options.nodeId);
    return (await loadPenNative()).pair(options);
  },
  pairRequest: async (id, method, path, body, timeoutMs) => (await loadPenNative()).pairRequest(id, method, path, body, timeoutMs),
  closePairing: async (id) => (await loadPenNative()).closePairing(id),
  openSocket: async (options) => {
    await freeRustHttpSlotsBeforeGoDial(options.noiseKey, options.nodeId);
    return (await loadPenNative()).openSocket(options);
  },
  closeSocket: async (id, code, reason) => (await loadPenNative()).closeSocket(id, code, reason),
};

/** Call once for a pairing UI controller; views are delivered to the caller. */
export async function createMobilePenPairing(show: (view: PairingView) => void) {
  return createPenPairing({
    native: lazyPairingNative, storage: secureStore,
    // The raw keychain: platform.ts reads a machine's phoneKeyRef with nativeSecretStore.getItemAsync.
    phoneKeys: {
      getItem: (ref) => nativeSecretStore.getItemAsync(ref),
      setItem: (ref, value) => nativeSecretStore.setItemAsync(ref, value),
      removeItem: (ref) => nativeSecretStore.deleteItemAsync(ref),
    },
    async register(target) {
      const result = await registerPen.run(appAtomRegistry, target);
      if (!AsyncResult.isSuccess(result) || !result.value) throw new Error("could not register Pen machine");
      // 1-hop: a just-paired machine is the user's pick, so it dials now whatever tab shows.
      requestMobilePeerConnection(target.environmentId);
    },
    random: Crypto.getRandomBytes,
    clock: { now: Date.now, setTimer: (ms, fn) => { const timer = setTimeout(fn, ms); return { cancel: () => clearTimeout(timer) }; } },
    device: { name: Device.deviceName ?? "Phone", platform: Platform.OS, appVersion: Application.nativeApplicationVersion ?? "unknown" },
    show, requestId: Crypto.randomUUID,
    readIdentity: readMachineIdentity,
  });
}
export { PenPairingBusyError };

/** Observes native Pen network path changes (Wi-Fi <-> cellular / offline) while pairing; no-op when native module is unavailable. */
export function subscribePenNetworkPath(
  listener: (event: { readonly summary: string; readonly satisfied: boolean }) => void,
): () => void {
  let disposed = false;
  let subscription: { remove: () => void } | null = null;
  void loadPenShell()
    .then((shell) => {
      if (disposed) return;
      subscription = shell.addNetworkPathListener(listener);
    })
    .catch(() => undefined);
  return () => {
    disposed = true;
    subscription?.remove();
  };
}
export type MobilePenMachines = Pick<
  Awaited<ReturnType<typeof createMobilePenPairing>>,
  | "completeMachineIdentity"
  | "discardPending"
  | "listPendingNodeIds"
  | "noteMachineSession"
  | "recoverMachineIdentities"
  | "revalidateMachineIdentity"
  | "registerAccountApprovedMachine"
  | "removeAccountApprovedMachines"
> & Awaited<ReturnType<typeof createMobilePenPairing>>["machines"];
let mobilePenMachines: Promise<MobilePenMachines> | undefined;
/**
 * The app-level handle the GOAT 2 session uses after the host's first frame (M-B): the stored Pen machines, identity
 * completion for a machine recovered from a lost 200, and noteMachineSession after the first accepted session. It
 * shares the secure storage, write queues and busy flag with every pairing controller; while a pairing runs,
 * completeMachineIdentity rejects with PenPairingBusyError and the caller retries after it ends.
 * The first call also asks every machine still saved without its identity (a lost 200) for its phone_hello, once.
 */
export function getMobilePenMachines(): Promise<MobilePenMachines> {
  return mobilePenMachines ??= createMobilePenPairing(() => undefined).then((pairing) => {
    // A machine the host does not answer stays pending (visible as such); a running pairing recovers its own machine.
    void pairing.recoverMachineIdentities().catch(() => undefined);
    return {
      completeMachineIdentity: pairing.completeMachineIdentity,
      discardPending: pairing.discardPending,
      listPendingNodeIds: pairing.listPendingNodeIds,
      noteMachineSession: pairing.noteMachineSession,
      recoverMachineIdentities: pairing.recoverMachineIdentities,
      revalidateMachineIdentity: pairing.revalidateMachineIdentity,
      registerAccountApprovedMachine: pairing.registerAccountApprovedMachine,
      removeAccountApprovedMachines: pairing.removeAccountApprovedMachines,
      list: pairing.machines.list,
      load: pairing.machines.load,
      setManualDirect: pairing.machines.setManualDirect,
    };
  }, (error: unknown) => { mobilePenMachines = undefined; throw error; });
}
