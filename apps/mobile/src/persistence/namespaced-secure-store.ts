import { migratingStorage } from "@goat2/client-runtime/storage-migration";
import * as SecureStore from "expo-secure-store";
import { withSimulatorKeychainFallback } from "./simulator-keychain-fallback";

export const secureStore = migratingStorage(
  withSimulatorKeychainFallback({
    getItem: (key: string) => SecureStore.getItemAsync(key),
    setItem: (key: string, value: string) => SecureStore.setItemAsync(key, value),
    removeItem: (key: string) => SecureStore.deleteItemAsync(key),
  }),
);
