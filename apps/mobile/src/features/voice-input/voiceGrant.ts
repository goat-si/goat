import type { EnvironmentId } from "@goat2/contracts";
import { AsyncResult, Atom } from "effect/reactivity";
import * as Effect from "effect/Effect";
import * as Device from "expo-device";
import { File, Paths } from "expo-file-system";
import { Platform } from "react-native";
import { whenProtectedDataAvailable } from "../../lib/protectedData";
import { nativeSecretStore, WHEN_UNLOCKED_THIS_DEVICE_ONLY } from "../../persistence/namespaced-secure-store";
import { isMissingKeychainEntitlementError } from "../../persistence/simulator-keychain-fallback";
import { appAtomRegistry } from "../../state/atom-registry";
import { uuidv4 } from "../../lib/uuid";
import { createVoiceGrantStorage, type VoiceGrant } from "./voiceGrantStorage";

const key = "goat.voice.environment-grant.v1";
const options = { keychainAccessible: WHEN_UNLOCKED_THIS_DEVICE_ONLY };
const marker = () => new File(Paths.document, "goat-voice-grant-id");
const isIosSimulator = () => Platform.OS === "ios" && Device.isDevice === false;
let simulatorGrantFallback: string | null = null;
let simulatorFallbackActive = false;

const storage = createVoiceGrantStorage({
  readSecret: async () => {
    if (simulatorFallbackActive) return simulatorGrantFallback;
    try {
      return await nativeSecretStore.getItemAsync(key, options);
    } catch (error) {
      if (isIosSimulator() && isMissingKeychainEntitlementError(error)) {
        simulatorFallbackActive = true;
        return simulatorGrantFallback;
      }
      throw error;
    }
  },
  writeSecret: (value) => {
    if (simulatorFallbackActive) {
      simulatorGrantFallback = value || null;
      return;
    }
    try {
      nativeSecretStore.setItem(key, value, options);
    } catch (error) {
      if (isIosSimulator() && isMissingKeychainEntitlementError(error)) {
        simulatorFallbackActive = true;
        simulatorGrantFallback = value || null;
        return;
      }
      throw error;
    }
  },
  // iOS can keep keychain items across a reinstall while the app's documents are erased.
  readMarker: () => {
    const file = marker();
    return file.exists ? file.textSync() : null;
  },
  writeMarker: (value) => marker().writeSync(value),
  newId: uuidv4,
});

async function readGrant(): Promise<VoiceGrant | null> {
  await whenProtectedDataAvailable();
  return storage.read();
}
const stored = Atom.make(
  Effect.tryPromise({
    try: readGrant,
    catch: (cause) => new Error("Could not read voice consent", { cause }),
  }).pipe(
    Effect.tapError((error) =>
      Effect.logWarning("Environment dictation stays off: voice consent is unreadable", error),
    ),
  ),
).pipe(Atom.keepAlive);
const choice = Atom.make<VoiceGrant | null | undefined>(undefined).pipe(Atom.keepAlive);
export const voiceGrantAtom = Atom.make((get) => {
  const current = get(choice);
  if (current !== undefined) return current;
  const loaded = get(stored);
  if (AsyncResult.isSuccess(loaded)) return loaded.value;
  // An unreadable grant is no grant; staying undefined would also block on-device voice input.
  return AsyncResult.isFailure(loaded) ? null : undefined;
}).pipe(Atom.keepAlive);

export function chooseVoiceEnvironment(environmentId: EnvironmentId | null) {
  appAtomRegistry.set(choice, null);
  // Two device-only stores must agree; a stale secure-store value cannot restore a revoked grant.
  const grant = storage.choose(environmentId);
  appAtomRegistry.set(choice, grant);
}
