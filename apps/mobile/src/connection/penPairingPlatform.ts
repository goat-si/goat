import { EnvironmentRegistry } from "@goat/client-runtime/connection";
import { createRuntimeCommand } from "@goat/client-runtime/state/runtime";
import { AsyncResult } from "effect/reactivity";
import * as Effect from "effect/Effect";
import * as Crypto from "expo-crypto";
import * as Device from "expo-device";
import * as Application from "expo-application";
import * as SecureStore from "expo-secure-store";
import { Platform } from "react-native";
import { secureStore } from "../persistence/namespaced-secure-store";
import { appAtomRegistry } from "../state/atom-registry";
import { connectionAtomRuntime } from "./runtime";
import { createPenPairing, PenPairingBusyError, type PairingView } from "./penPairing";
import type { Goat2PenConnectionTarget } from "@goat/client-runtime/connection";

const registerPen = createRuntimeCommand(connectionAtomRuntime, {
  label: "mobile:connection:register-pen",
  execute: (target: Goat2PenConnectionTarget) => EnvironmentRegistry.EnvironmentRegistry.pipe(
    Effect.flatMap((registry) => registry.registerPen
      ? registry.registerPen(target)
      : Effect.fail(new Error("Pen registration is unavailable"))),
  ),
});

/** Call once for a pairing UI controller; views are delivered to the caller. */
export async function createMobilePenPairing(show: (view: PairingView) => void) {
  const native = await import("@goat/mobile-pen-native");
  return createPenPairing({
    native, storage: secureStore,
    // Raw SecureStore: platform.ts reads a machine's phoneKeyRef with expo-secure-store's getItemAsync.
    phoneKeys: {
      getItem: (ref) => SecureStore.getItemAsync(ref),
      setItem: (ref, value) => SecureStore.setItemAsync(ref, value),
      removeItem: (ref) => SecureStore.deleteItemAsync(ref),
    },
    async register(target) {
      const result = await registerPen.run(appAtomRegistry, target);
      if (!AsyncResult.isSuccess(result) || !result.value) throw new Error("could not register Pen machine");
    },
    random: Crypto.getRandomBytes,
    clock: { now: Date.now, setTimer: (ms, fn) => { const timer = setTimeout(fn, ms); return { cancel: () => clearTimeout(timer) }; } },
    device: { name: Device.deviceName ?? "Phone", platform: Platform.OS, appVersion: Application.nativeApplicationVersion ?? "unknown" },
    show, requestId: Crypto.randomUUID,
  });
}
export { PenPairingBusyError };
export type MobilePenMachines = Pick<Awaited<ReturnType<typeof createMobilePenPairing>>, "completeMachineIdentity" | "noteMachineSession">
  & Awaited<ReturnType<typeof createMobilePenPairing>>["machines"];
let mobilePenMachines: Promise<MobilePenMachines> | undefined;
/**
 * The app-level handle the GOAT 2 session uses after the host's first frame (M-B): the stored Pen machines, identity
 * completion for a machine recovered from a lost 200, and noteMachineSession after the first accepted session. It
 * shares the secure storage, write queues and busy flag with every pairing controller; while a pairing runs,
 * completeMachineIdentity rejects with PenPairingBusyError and the caller retries after it ends.
 */
export function getMobilePenMachines(): Promise<MobilePenMachines> {
  return mobilePenMachines ??= createMobilePenPairing(() => undefined).then((pairing) => ({
    completeMachineIdentity: pairing.completeMachineIdentity,
    noteMachineSession: pairing.noteMachineSession,
    list: pairing.machines.list,
    load: pairing.machines.load,
  }), (error: unknown) => { mobilePenMachines = undefined; throw error; });
}
