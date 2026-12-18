import { isGlassEffectAPIAvailable } from "expo-glass-effect";
import { Platform } from "react-native";

import { supportsNativeLiquidGlass } from "../lib/native-glass-capability";

interface GoatNativeControlsConstants {
  readonly legacyPreIos26Preview?: boolean;
}

function readLegacyPreIos26Preview(): boolean {
  if (Platform.OS !== "ios") return false;
  const expoGlobal = globalThis as {
    readonly expo?: {
      readonly modules?: { readonly GoatNativeControls?: GoatNativeControlsConstants };
    };
  };
  return expoGlobal.expo?.modules?.GoatNativeControls?.legacyPreIos26Preview === true;
}

// Evaluate expo-glass-effect first so Expo's JSI module host is installed on globalThis.expo.modules.
const glassApiAvailable = isGlassEffectAPIAvailable();

export const LEGACY_PRE_IOS26_PREVIEW = readLegacyPreIos26Preview();

export const NATIVE_LIQUID_GLASS_SUPPORTED =
  !LEGACY_PRE_IOS26_PREVIEW && supportsNativeLiquidGlass(Platform.OS, glassApiAvailable);
