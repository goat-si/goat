// Every native module the app loads on first use goes through one loader here. Each loader import()s a bridge in
// ./lazy/ that holds one `export * from "<package>"`, so:
// - the load stays where it was: off app start for packages nothing else starts (startupModuleGraph.test.ts lists
//   them), and out of the Node test graphs that never mock the package (most shared lib, state and persistence
//   modules reach 100+ test files);
// - loading a bridge reads every export of its package (Metro compiles export * that way), so bridges exist only for
//   Expo and app packages, ESM builds with plain exports; react-native's export object has a getter that throws in
//   Release (PushNotificationIOS, hermesRuntimeSafety.test.ts), so it never gets a bridge;
// - a test's vi.mock of the package reaches the bridge's re-export, partial mocks included;
// - no component or hook body holds an import() (React Compiler does not lower one).
// scripts/lib/ratchet-perf-safety.ts (mobile-unsafe-dynamic-imports) counts any other import() of a native package,
// any import, re-export or require of ./lazy/ from another file, and a bridge that is anything else.

import { guardPenNativeLoad } from "./penGoGuard";

/**
 * GoatPen (the Go-linked Pen module): requireNativeModule("GoatPen") runs on the first load and throws where the module
 * is missing (Expo Go, web, Node). The Go-blocked diagnostic build answers a refusing stand-in instead (penGoGuard.ts).
 */
export const loadPenNative = () => guardPenNativeLoad(() => import("./lazy/penNative"));
export const loadFileSystem = () => import("./lazy/fileSystem");
export const loadCrypto = () => import("./lazy/crypto");
export const loadClipboard = () => import("./lazy/clipboard");
export const loadHaptics = () => import("./lazy/haptics");
export const loadExpo = () => import("./lazy/expo");
export const loadImage = () => import("./lazy/image");
export const loadDevice = () => import("./lazy/device");
export const loadImagePicker = () => import("./lazy/imagePicker");
export const loadDocumentPicker = () => import("./lazy/documentPicker");
/** Kept off app start: startupModuleGraph.test.ts guards expo-sharing. */
export const loadSharing = () => import("./lazy/sharing");
export const loadImageManipulator = () => import("./lazy/imageManipulator");
export const loadSqlite = () => import("./lazy/sqlite");
/** Starts with the app on iOS (inline players) but not on Android, where video thumbnails load it. */
export const loadVideo = () => import("./lazy/video");
export const loadWebBrowser = () => import("./lazy/webBrowser");
