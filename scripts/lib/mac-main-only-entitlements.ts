// Entitlements that only the main executable of the macOS app may claim. Shared by the build check
// (scripts/verify-electron-fuses.ts) and the release check (scripts/release/verify-binary-format.ts). No package imports.

/** macOS shows an iPhone or iPad on USB (iOS and iPadOS 17 to 26) as a camera. */
export const CAMERA_ENTITLEMENT_KEY = "com.apple.security.device.camera";
/** With the hardened runtime, macOS refuses Apple Events without asking unless the responsible app claims this. */
export const APPLE_EVENTS_ENTITLEMENT_KEY = "com.apple.security.automation.apple-events";

export const MAIN_ONLY_ENTITLEMENT_KEYS: readonly string[] = [CAMERA_ENTITLEMENT_KEY, APPLE_EVENTS_ENTITLEMENT_KEY];

/** The helper's own executable, one per channel: the names in scripts/build-computer-use-helper.sh. */
const COMPUTER_USE_HELPER_EXECUTABLES: ReadonlySet<string> = new Set(
  ["GOAT 2 Computer Use", "GOAT 2 Computer Use (Nightly)", "GOAT 2 Computer Use (Dev)"].map(
    (name) => `Contents/Helpers/${name}.app/Contents/MacOS/${name}`,
  ),
);

/**
 * The main-only keys among keys, claimed by a file other than the main executable. The computer use helper has its own
 * macOS identity and sends Apple Events itself, so its executable may claim that one key. Its driver may not.
 * file: the path inside the .app, with forward slashes.
 */
export function misplacedMainOnlyKeys(keys: readonly string[], file: string): readonly string[] {
  return MAIN_ONLY_ENTITLEMENT_KEYS.filter(
    (key) => keys.includes(key) && !(key === APPLE_EVENTS_ENTITLEMENT_KEY && COMPUTER_USE_HELPER_EXECUTABLES.has(file)),
  );
}
