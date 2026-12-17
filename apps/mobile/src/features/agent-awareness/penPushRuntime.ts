import Constants from "expo-constants";
import * as Crypto from "expo-crypto";
import * as Notifications from "expo-notifications";
import { AppState, Platform } from "react-native";

import { penPairingServices } from "../../connection/penPairingServices";
import { loadPenNative } from "../../native/lazyNativeModules";
import { loadOrCreateAgentAwarenessDeviceId } from "../../persistence/imperative";
import { nativeSecretStore, secureStore } from "../../persistence/namespaced-secure-store";
import { createPenPushRegistrar, type NativePushToken, type PenPushNative, type PenPushRegistrar } from "./penPushRegistration";
import { configPenPushTarget, parsePenPushEntitlement, parsePenPushTarget } from "./penPushTarget";
import { pushChannelsReadyWithin } from "./pushChannelsReady";
import { resolveApsEnvironment } from "./registrationPayload";

export { notePushChannelsReady } from "./pushChannelsReady";

const STATE_KEY = "goat.pen.push.registrations";
let askedForPermission = false;
// Bounded so a hook that never mounts cannot hold the registrar's queue (unpair removals wait behind it).
const CHANNELS_WAIT_MS = 30_000;

async function loadNative(): Promise<PenPushNative | null> {
  // The pairing group routes push to Go or Rust (L2-A-wire); with GoatPenRs linked, nothing here loads Go.
  const services = penPairingServices();
  if (await services.rustLinked()) return services.pushNative;
  try {
    const native = await loadPenNative();
    return typeof native.registerPushDevice === "function" && typeof native.unregisterPushDevice === "function"
      ? services.pushNative
      : null;
  } catch {
    // Expo Go, web and tests have no GoatPen module.
    return null;
  }
}

/**
 * The direct APNs (hex) or FCM token: Pen sends to the platform gateways itself, never through Expo's push service.
 * Asks for permission (POST_NOTIFICATIONS on Android 13+) once, only while the person has not answered yet; a push
 * channel must exist before Android shows that prompt, and the notification hook creates both at startup.
 */
async function readPushToken(): Promise<NativePushToken | null> {
  if (Platform.OS !== "ios" && Platform.OS !== "android") return null;
  try {
    const channelsReady = await pushChannelsReadyWithin(CHANNELS_WAIT_MS);
    let permissions = await Notifications.getPermissionsAsync();
    if (
      channelsReady &&
      !permissions.granted &&
      permissions.status === "undetermined" &&
      permissions.canAskAgain &&
      !askedForPermission
    ) {
      askedForPermission = true;
      permissions = await Notifications.requestPermissionsAsync({
        ios: { allowAlert: true, allowBadge: true, allowSound: true },
      });
    }
    if (!permissions.granted) return null;
    const token = await Notifications.getDevicePushTokenAsync();
    if (token.type !== Platform.OS || typeof token.data !== "string" || token.data.trim() === "") return null;
    return { platform: Platform.OS, token: token.data.trim() };
  } catch {
    console.warn("Pen push registration could not read the native push token");
    return null;
  }
}

let registrar: PenPushRegistrar | null = null;

function penPushRegistrar(): PenPushRegistrar {
  return (registrar ??= createPenPushRegistrar({
    loadNative,
    loadNoiseKey: (phoneKeyRef) => nativeSecretStore.getItemAsync(phoneKeyRef),
    readPushToken,
    deviceId: loadOrCreateAgentAwarenessDeviceId,
    environment: () =>
      Platform.OS === "ios" ? resolveApsEnvironment(Constants.expoConfig?.extra?.appVariant) : "production",
    digest: (text) => Crypto.digestStringAsync(Crypto.CryptoDigestAlgorithm.SHA256, text),
    storage: {
      read: () => secureStore.getItem(STATE_KEY),
      write: (value) => secureStore.setItem(STATE_KEY, value),
    },
    configTarget: () => configPenPushTarget(Constants.expoConfig?.extra),
    warn: (message, detail) => console.warn(message, detail ?? {}),
  }));
}

/** From the session's phone_hello: the machine's push advertisement (untrusted until parsed) or null. */
export function notePenPushTarget(environmentId: string, phoneKeyRef: string, push: unknown): Promise<void> {
  return penPushRegistrar().setEnvironmentTarget(environmentId, {
    phoneKeyRef,
    push: parsePenPushTarget(push),
    entitlement: parsePenPushEntitlement(push),
  });
}

/** The machine was unpaired (its environment removed). */
export function forgetPenPushEnvironment(environmentId: string): Promise<void> {
  return penPushRegistrar().forgetEnvironment(environmentId);
}

/**
 * Whether the machine's own pushes reach this phone. Its pushes already follow its holds and presence rules, so
 * local alerts (goatBotLocalAlerts.ts) stand down for it and one event never alerts twice.
 */
export function machinePushesToThisPhone(environmentId: string): Promise<boolean> {
  return penPushRegistrar().pushesTo(environmentId);
}

/** Mounted once with the notification hook: syncs at startup, on every return to the foreground and on token refresh. */
export function startPenPushRegistration(): () => void {
  const current = penPushRegistrar();
  void current.sync();
  const appState = AppState.addEventListener("change", (state) => {
    if (state === "active") void current.sync();
  });
  const token = Notifications.addPushTokenListener((next) => {
    if (next.type === Platform.OS && typeof next.data === "string" && next.data.trim() !== "") {
      void current.sync(next.data.trim());
    }
  });
  return () => {
    appState.remove();
    token.remove();
  };
}
