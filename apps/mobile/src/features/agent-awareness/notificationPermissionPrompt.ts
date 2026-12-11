// The first OS notification prompt. Before this, a paired phone was asked only while pairing, when its computer
// advertised a push gateway, or when the person flipped the bot alert switch, so most people never saw the prompt and
// never got an alert. Now the phone asks once, the first time a paired computer is connected with the app in front and
// bot alerts on this device on. The answer is the person's: a remembered flag keeps the phone from asking again by
// itself (Settings › Notifications still can).
import * as Notifications from "expo-notifications";
import { Platform } from "react-native";

import { secureStore } from "../../persistence/namespaced-secure-store";
import { pushChannelsReadyWithin } from "./pushChannelsReady";

export const NOTIFICATION_PROMPTED_KEY = "goat.notifications.permission-prompted";
// Bounded like the push registrar's wait (penPushRuntime.ts): a channel setup that never settles skips this launch.
const CHANNELS_WAIT_MS = 30_000;

export interface PermissionSnapshot {
  readonly granted: boolean;
  readonly status: string;
  readonly canAskAgain: boolean;
}

export interface PromptDeps {
  readonly platform: string;
  readonly read: () => Promise<PermissionSnapshot>;
  readonly request: () => Promise<PermissionSnapshot>;
  /** Android 13+ shows the POST_NOTIFICATIONS prompt only once a notification channel exists. */
  readonly channelsReady: () => Promise<boolean>;
  readonly wasPrompted: () => Promise<boolean>;
  readonly markPrompted: () => Promise<void>;
}

export type PromptOutcome = "unsupported" | "already-prompted" | "answered" | "channels-missing" | "granted" | "denied";

/** Never asked yet, and the OS still lets the app ask. */
export const notYetAsked = (permission: PermissionSnapshot): boolean =>
  !permission.granted && permission.status === "undetermined" && permission.canAskAgain;

export async function promptNotificationPermissionOnce(deps: PromptDeps): Promise<PromptOutcome> {
  if (deps.platform !== "ios" && deps.platform !== "android") return "unsupported";
  if (await deps.wasPrompted()) return "already-prompted";
  if (!notYetAsked(await deps.read())) return "answered";
  if (!(await deps.channelsReady())) return "channels-missing";
  // Another prompt (pairing, push registration, Settings) may have run while the channels were set up.
  if (!notYetAsked(await deps.read())) return "answered";
  // Remembered before the prompt so a crash or kill while it is up never asks again.
  await deps.markPrompted();
  const answer = await deps.request();
  return answer.granted ? "granted" : "denied";
}

const runtimeDeps: PromptDeps = {
  platform: Platform.OS,
  read: () => Notifications.getPermissionsAsync(),
  request: () =>
    Notifications.requestPermissionsAsync({ ios: { allowAlert: true, allowBadge: true, allowSound: true } }),
  channelsReady: () => (Platform.OS === "android" ? pushChannelsReadyWithin(CHANNELS_WAIT_MS) : Promise.resolve(true)),
  wasPrompted: async () => (await secureStore.getItem(NOTIFICATION_PROMPTED_KEY)) === "1",
  markPrompted: () => secureStore.setItem(NOTIFICATION_PROMPTED_KEY, "1"),
};

let inFlight: Promise<PromptOutcome> | null = null;

/** Asks for notification permission if this phone never asked; one prompt at a time. */
export function promptForNotificationsOnce(): Promise<PromptOutcome> {
  inFlight ??= promptNotificationPermissionOnce({ ...runtimeDeps, platform: Platform.OS }).finally(() => {
    inFlight = null;
  });
  return inFlight;
}

/**
 * The person turned on an alert setting on this phone: ask now if the phone never asked (the OS shows nothing
 * otherwise). Never sends anyone to system settings and never asks again after an answer.
 */
export async function askForNotificationsIfNeverAsked(): Promise<boolean> {
  if (Platform.OS !== "ios" && Platform.OS !== "android") return false;
  if (!notYetAsked(await Notifications.getPermissionsAsync())) return false;
  if (Platform.OS === "android" && !(await pushChannelsReadyWithin(CHANNELS_WAIT_MS))) return false;
  await secureStore.setItem(NOTIFICATION_PROMPTED_KEY, "1");
  const answer = await Notifications.requestPermissionsAsync({
    ios: { allowAlert: true, allowBadge: true, allowSound: true },
  });
  return answer.granted;
}
