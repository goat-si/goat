// Every native module the app loads on first use goes through one loader here. Each loader import()s a bridge in
// ./lazy/ that holds only `export * from "<package>"`, so:
// - the load stays where it was: off app start for packages nothing else starts (startupModuleGraph.test.ts lists
//   them), and out of the Node test graphs that never mock the package (most shared lib, state and persistence
//   modules reach 100+ test files);
// - import() lands on a small ES module, never on a CommonJS package's export object (a wildcard read of
//   react-native's exports closed the Release app, hermesRuntimeSafety.test.ts);
// - a test's vi.mock of the package reaches the bridge's re-export, partial mocks included;
// - no component or hook body holds an import() (React Compiler does not lower one).
// scripts/lib/ratchet-perf-safety.ts counts any other import() of a native package, and any import() of ./lazy/ from
// another file (mobile-unsafe-dynamic-imports).

/** GoatPen: requireNativeModule("GoatPen") runs on the first load and throws where the module is missing (Expo Go, web, Node). */
export const loadPenNative = () => import("./lazy/penNative");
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
/** Android home-screen widgets: callers check requireOptionalNativeModule("ExpoWidgets") first. */
export const loadWidgets = () => import("./lazy/widgets");
