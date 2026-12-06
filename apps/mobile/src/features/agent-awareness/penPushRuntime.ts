import Constants from "expo-constants";
import * as Crypto from "expo-crypto";
import * as Notifications from "expo-notifications";
import * as SecureStore from "expo-secure-store";
import { AppState, Platform } from "react-native";

import { loadOrCreateAgentAwarenessDeviceId } from "../../persistence/imperative";
import { secureStore } from "../../persistence/namespaced-secure-store";
import { createPenPushRegistrar, type NativePushToken, type PenPushNative, type PenPushRegistrar } from "./penPushRegistration";
import { configPenPushTarget, parsePenPushEntitlement, parsePenPushTarget } from "./penPushTarget";
import { resolveApsEnvironment } from "./registrationPayload";

const STATE_KEY = "goat.pen.push.registrations";
let askedForPermission = false;
// On Android the push channels must exist before a token read or permission prompt (Android 13+ shows the
// POST_NOTIFICATIONS prompt only once a channel exists). A session can hand over a push target before the
// notification hook has created them, so registration waits for the hook's first channel setup.
let firstChannelsSetup: ((ok: Promise<boolean>) => void) | undefined;
let pushChannelsReady: Promise<boolean> =
  Platform.OS === "android" ? new Promise<boolean>((resolve) => (firstChannelsSetup = resolve)) : Promise.resolve(true);

/** The notification hook's channel setup (true when both channels exist). */
export function notePushChannelsReady(ready: Promise<boolean>): void {
  const settled = ready.then(
    (ok) => ok,
    () => false,
  );
  if (firstChannelsSetup !== undefined) {
    firstChannelsSetup(settled);
    firstChannelsSetup = undefined;
  } else {
    pushChannelsReady = settled;
  }
}

// Bounded so a hook that never mounts cannot hold the registrar's queue (unpair removals wait behind it).
const CHANNELS_WAIT_MS = 30_000;
function channelsReadyWithin(ms: number): Promise<boolean> {
  return new Promise<boolean>((resolve) => {
    const timer = setTimeout(() => resolve(false), ms);
    void pushChannelsReady.then((ok) => {
      clearTimeout(timer);
      resolve(ok);
    });
  });
}

async function loadNative(): Promise<PenPushNative | null> {
  try {
    const native = await import("@goat/mobile-pen-native");
    return typeof native.registerPushDevice === "function" && typeof native.unregisterPushDevice === "function"
      ? native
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
    const channelsReady = await channelsReadyWithin(CHANNELS_WAIT_MS);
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
    loadNoiseKey: (phoneKeyRef) => SecureStore.getItemAsync(phoneKeyRef),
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
