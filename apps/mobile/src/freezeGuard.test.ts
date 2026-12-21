import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import { describe, expect, it } from "vite-plus/test";

/**
 * Freeze guard (mobile freeze audit, docs/design/devlog/2026-12-10-mobile-freeze-exhaustive-audit.md).
 *
 * The app froze on every foreground resume because one GoatPen AsyncFunction waited in Go on Expo's default
 * AsyncFunction queue: one serial queue for every module on iOS (expo-modules-core AsyncFunctionDefinition.swift)
 * and one thread on Android (AppContext.kt), shared with SQLite, SecureStore, expo-network and FileSystem. A sync
 * Function runs on the JS thread and a view's AsyncFunction on the main thread. So:
 *
 * 1. Every native entry point in apps/mobile/modules records the thread it runs on and why it cannot stall it.
 *    A new or moved entry fails here until it is reviewed.
 * 2. No module source blocks a thread on purpose (main-queue sync, runBlocking, sleeps, semaphores, latches).
 * 3. Code highlighting expands every line into token objects on the JS thread: each caller is listed with the
 *    bound that keeps it small.
 */

const MOBILE_ROOT = NodePath.resolve(__dirname, "..");
const MODULES_ROOT = NodePath.join(MOBILE_ROOT, "modules");
const KNOWN_P2 = "known P2, mobile freeze audit 2026-12-10";
const MAIN_UI = "UIKit or Android view work that must run on main, constant time";
const VIEW_MAIN = "view function: runs on main";
const SHOWCASE = "showcase capture builds only (launch arguments and the scene file the runner writes)";
const CLIENT_CORE_SOCKETS =
  "goat-pen-rs (linked when its Rust artifacts are built): one lock around the per-socket map and one short Rust engine call, no I/O and no wait on another thread";
const Z1_OFFER = "One local serialization of two fixed tokens and a bounded request id. The socket sends the result outside the native call.";
const Z1_DECODE = "One in-memory frame per call. The direct adapter caps the wire bytes before Expo copies them. Rust limits the window and output to 8 MiB with no socket I/O or queue waits.";
const GOAT_PEN_RS_STATS =
  "reads three core counters under the engine's core lock, the listener counts under its listener lock and one atomic; no listener is called under either lock and the core lock is held only for one frame apply, one byte-budgeted drain or snapshot (crates/goat2-client-ffi/src/engine.rs stats); before the first attachSocket there is no engine and it returns null without touching Rust";
const CONVERSATION_CACHE =
  "goat-pen-rs conversation cache (P12-15): runs on the module's own serial queue, never the JS thread, main or Expo's shared queue";
const BOARD_BRIDGE =
  "goat-pen-rs board projector (C07b): one bridge lock and one Rust BoardProjectorHandle call on one open board, no I/O and no wait on another thread; Rust caps the JSON (8 MiB snapshot, 1 MiB update) and decodes it before its own lock";
const BOARD_FULL_PATCH = `${BOARD_BRIDGE}; answers the board's full projected patch, sized by the board's retained window (incremental drains are the follow-up for large boards)`;

// Both OS bridges mirror the same synchronous UniFFI surface. Keep the reviewed
// names explicit so an added export or a move to another queue fails the guard.
const PEN_TRANSPORT_CALLS = {
  claimDirectHints: "Claims the process registry and starts a background load. The JS thread never waits for cache contents.",
  directHintsClaimed: "Reads whether the process registry holds the Rust provider, under the registry lock held only for that read (L3-A).",
  penTransportAvailable: "Returns a constant without constructing a transport.",
  penCompiledRelays: "Parses the relay list compiled into the library (a few lines of static text). No storage or network operations.",
  penNewIdentity: "Generates one ephemeral key pair locally and encodes fixed-size keys. No storage or network operations.",
  penOpenSocket: "Validates options, reserves one of 16 slots and starts the lazy worker runtime. DNS, TLS, Noise and WebSocket work run on the worker.",
  penCancelOpen: "Checks the generation, removes the slot and signals cancellation without joining workers. Terminal event delivery holds no manager locks.",
  penSendText: "Copies one frame up to 8 MiB and tries a bounded queue. A full queue fails immediately.",
  penSendBinary: "Decodes one bounded PCM chunk and tries a bounded queue without waiting for a socket write.",
  penOfferSchemaBinary: "Builds a fixed capability offer with a request id capped at 128 bytes and tries the outbound queue.",
  penOfferClientWsZstd: "Builds a fixed zstd capability offer (SchemaBinary optional) with a request id capped at 128 bytes and tries the outbound queue; a full queue takes the offer back.",
  penSendSchemaBinary: "Encodes a single bounded uncompressed control frame in memory and tries the outbound queue.",
  penCloseSocket: "Reserves the terminal queue slot or cancels a pending open. Only the worker flushes and closes the socket.",
  penSocketPath: "One lookup in the bounded slot table and a read of the winning path.",
  penForgetRelayWinners: "Clears the in-memory relay winner list capped at 1024 nodes.",
  penForgetPaths: "Advances one atomic path generation and clears the MagicDNS name cache under its lock (L2-E). No transport is created and no lookup is awaited.",
  penRetireTunnels: "Marks each live relay tunnel of the process retired under its state lock; an idle one is ended by signaling its socket task, which closes it (L2-E). No wait on a socket.",
  penForgetNodeRelayWinner: "Removes one node from the bounded relay winner list.",
  penForgetDirectAddrs: "Advances a node epoch and drops its in-memory hints without waiting for a refresh.",
  penClearDirectAddrs: "Advances the global epoch and clears the 32-node cache and bounded refresh bookkeeping.",
  penTransportStats: "Copies fixed-size counters and runtime state without initializing the manager.",
  penSetActiveScope: "Takes the frame pipeline's in-memory lock (held only for batching, never for I/O), stores the scope and emits the queued batches it brings into view. No transport is created.",
  penClearActiveScope: "Takes the frame pipeline's in-memory lock, caps each queue's deadline and emits the batches already due. No transport is created.",
};

function reviewedPenTransport(platform: "android" | "ios"): Record<string, string> {
  const entries = Object.fromEntries(Object.entries(PEN_TRANSPORT_CALLS).map(([name, why]) => [
    `goat-pen-rs/${platform} sync ${name}`, why,
  ]));
  for (const name of ["Ready", "Forget", "ForgetStoredBefore", "Clear", "NetworkChanged"]) {
    entries[`goat-pen-rs/${platform} async-own-queue directHints${name}`] =
      "The serial direct hint queue handles bounded load waits, manager invalidation and durable storage off Expo's shared queue.";
  }
  entries[`goat-pen-rs/${platform} async-own-queue discardDirectHints`] =
    "The serial direct hint queue deletes the unclaimed hint file and its temporary siblings under the registry lock, without loading them (L3-A).";
  return entries;
}

/** GoatApprovalSigning (mobile Pen L3-A, moved unchanged from GoatPen): each entry hands its Promise to the module's queue. */
function reviewedApprovalSigning(): Record<string, string> {
  const why = `${HANDOFF}: gives the Promise to the approval signing module's own queue (iOS a concurrent DispatchQueue, Android a cached executor), where the Keychain or Keystore work and the biometric prompt's completion run`;
  const entries: Record<string, string> = {};
  for (const platform of ["ios", "android"]) {
    for (const name of ["getApprovalSigningKeyStatus", "provisionApprovalSigningKey", "signApprovalTranscript", "resetApprovalSigningKey"]) {
      entries[`goat-native-controls/${platform} async-shared-queue ${name}`] = why;
    }
  }
  return entries;
}

const SLEEP_CONTROL =
  "GoatPenRs.Sleep (L2-C-wire) on the group's serial control queue: one Rust call, CPU only (crypto on an envelope capped at 64 KiB, the registry or queue lock held for one operation), no network and no wait on another thread";
const SLEEP_IO =
  "GoatPenRs.Sleep (L2-C-wire) on the group's own I/O queue: waits on the relay, bounded by its timeout (at most 120 s), at most 4 in flight per module owner (Rust refuses a fifth) and aborted by stop or OnDestroy; never Expo's shared queue or the control queue";
// The goat.mobile.pen_services.v1 group classes (GoatPenRs+<Group>.swift / GoatPenRs<Group>.kt).
const SLEEP_CALLS: Readonly<Record<string, string>> = {
  create: `${SLEEP_CONTROL}: generates one P-256 key`,
  restore: `${SLEEP_CONTROL}: parses a state of at most 1 MiB`,
  exportState: SLEEP_CONTROL,
  setLeaseDuration: SLEEP_CONTROL,
  releaseLease: SLEEP_CONTROL,
  releaseDelivery: SLEEP_CONTROL,
  pinSender: SLEEP_CONTROL,
  setRequireAuth: SLEEP_CONTROL,
  enqueue: SLEEP_CONTROL,
  withdraw: SLEEP_CONTROL,
  open: SLEEP_CONTROL,
  drain: `${SLEEP_CONTROL}: opens at most 256 queued envelopes`,
  settleDrain: SLEEP_CONTROL,
  seal: SLEEP_CONTROL,
  sealSigned: SLEEP_CONTROL,
  stop: `${SLEEP_CONTROL}: cancels the handle's requests without joining them`,
  pull: SLEEP_IO,
  ack: SLEEP_IO,
  post: SLEEP_IO,
};

/**
 * A shared-queue entry that only reads its arguments and hands the Promise and the work to the module's own queue or a
 * Rust runtime, then returns. The guard checks that every entry recorded with it takes a Promise.
 */
const HANDOFF = "hands off at once";
const PAIRING_HANDOFF =
  `${HANDOFF}: pairingCall gives the Promise to the pairing group's own concurrent queue (iOS pairingQueue, Android pairingExecutor), where the Rust pairing, login, room and push calls block`;
const PAIRING_CALLS = [
  "newIdentity", "identityFromNoiseKey", "compiledRelays", "pairOpen", "pairRequest", "pairClose", "pairProbe",
  "readFirstFrame", "startDeviceLogin", "pollDeviceToken", "signInWithApple", "requestAccountPhoneAdmit",
  "fetchAccountRoomKey", "subscribeAccountRoom", "updateAccountRoomNetworkState", "stopAccountRoom", "registerPushDevice",
  "unregisterPushDevice",
];
const HTTP_MEDIA_HANDOFF =
  `${HANDOFF}: parses the request JSON and spawns the transfer on the Rust HTTP service's own runtime (two Tokio workers, built by the first request), then returns; Rust settles the Promise through its completion`;
const HTTP_MEDIA_SERVICE = "the process's one Rust HTTP service; creating it builds tables and no runtime";
const HTTP_MEDIA_SYNC: Readonly<Record<string, string>> = {
  started: "reads whether the Rust HTTP service exists, under one lock",
  compiledRelays: "parses the relay list compiled into the library (a few lines of static text)",
  ownerGeneration: `one owner-table read on ${HTTP_MEDIA_SERVICE}`,
  unregisterMediaProxyRoute: "removes one route from an existing media proxy and signals its streams to stop; nothing without a service",
  cancel: `one lookup under the operation table's lock and a cancel signal on ${HTTP_MEDIA_SERVICE}`,
  evict: "one pass over the pool under its lock: drops idle sessions and signals pending setups, no wait",
  commitOwnerRetirement: "signals the owner's live dials to stop and increments one atomic generation; nothing without a service",
  sweepOwner: "signals the owner's older operations and each sweeper to stop them, no wait; nothing without a service",
};

const OUTBOX_RUST =
  "GoatPenRs.Outbox (L2-D-wire): one synchronous call into the module's PenOutboxRegistry (built by the first call that needs it), CPU only, no I/O and no wait on another thread; the registry lock is held only to look a handle up, then one outbox lock for one operation; Rust caps every input before decoding it";
const OUTBOX_SYNC: Readonly<Record<string, string>> = {
  closeAll: `${OUTBOX_RUST}: drops the module's open outboxes (at most 64), zeroizing their keys; nothing before the registry exists`,
  close: `${OUTBOX_RUST}: drops one outbox, zeroizing its keys; nothing before the registry exists`,
  create: `${OUTBOX_RUST}: parses 4 KiB of options, derives the Ed25519 identity and draws or parses one P-256 key`,
  restore: `${OUTBOX_RUST}: one AES-256-GCM open and JSON parse of a sealed state capped at 36 Mi characters (a full queue of 256 x 64 KiB measured 31 ms in a release build; a normal queue is a few small approvals)`,
  recipientPublicKey: `${OUTBOX_RUST}: encodes one 65-byte public key`,
  uplinkEpoch: `${OUTBOX_RUST}: reads one field`,
  tombstone: `${OUTBOX_RUST}: copies the tombstone JSON`,
  openDownlinkJson: `${OUTBOX_RUST}: one P-256 ECDH, one Ed25519 verify and one AES-256-GCM open of an envelope capped at 96 Ki characters`,
  commitDownlink: `${OUTBOX_RUST}: one insert into a replay set capped at 4096`,
  enqueueApproval: `${OUTBOX_RUST}: one HKDF, one AES-256-GCM seal and one Ed25519 signature over a payload capped at 64 KiB`,
  leaseJson: `${OUTBOX_RUST}: one pass over at most 256 queued approvals, copying their envelopes into the lease JSON`,
  ack: `${OUTBOX_RUST}: one pass over at most 256 queued approvals for at most 256 sequences`,
  release: `${OUTBOX_RUST}: one pass over at most 256 queued approvals`,
  purge: `${OUTBOX_RUST}: one pass over the queue and the answer records`,
  pendingCount: `${OUTBOX_RUST}: reads the queue length`,
  exportSealedState: `${OUTBOX_RUST}: one JSON encode and one AES-256-GCM seal of the state (a full queue of 256 x 64 KiB measured 103 ms in a release build; a normal queue is a few small approvals)`,
  revoke: `${OUTBOX_RUST}: zeroizes the outbox's keys and queue and returns the tombstone JSON`,
};

function reviewedServiceGroups(platform: "android" | "ios"): Record<string, string> {
  const entries: Record<string, string> = {
    [`goat-pen-rs/${platform} sync version`]: "Returns the group's constant native version (penServicesSwitch.ts OTA gate).",
  };
  for (const [name, why] of Object.entries(SLEEP_CALLS)) entries[`goat-pen-rs/${platform} async-own-queue ${name}`] = why;
  for (const name of PAIRING_CALLS) entries[`goat-pen-rs/${platform} async-shared-queue ${name}`] = PAIRING_HANDOFF;
  for (const name of ["fetchToSink", "upload", "uploadWithProgress", "uploadBytes", "registerMediaProxyRoute"]) {
    entries[`goat-pen-rs/${platform} async-shared-queue ${name}`] = HTTP_MEDIA_HANDOFF;
  }
  // L2-E: before a Go or listed Rust dial, the key's idle Rust HTTP sessions at the node give their phone slots back.
  entries[`goat-pen-rs/${platform} async-shared-queue closeIdleForNode`] =
    `${HANDOFF}: without a running service resolves at once; else parses the request JSON, derives the key's public key (one X25519 base multiplication) and spawns the close on the Rust HTTP service's own runtime, then returns; Rust settles the Promise through its completion`;
  for (const [name, why] of Object.entries(HTTP_MEDIA_SYNC)) entries[`goat-pen-rs/${platform} sync ${name}`] = why;
  for (const [name, why] of Object.entries(OUTBOX_SYNC)) entries[`goat-pen-rs/${platform} sync ${name}`] = why;
  return entries;
}

/** "<module>/<platform> <thread> <name>" for every native entry point, with why it cannot stall that thread. */
const REVIEWED_NATIVE_ENTRIES: Readonly<Record<string, string>> = {
  "goat-agent-notifications/android sync configure": `${KNOWN_P2}: NotificationManager binder calls and SharedPreferences under AgentNotifications' monitor on the JS thread, on push registration only`,
  "goat-agent-notifications/android sync clear": `${KNOWN_P2}: cancels notifications and clears preferences on the JS thread, on sign-out only`,
  "goat-agent-notifications/android sync showShowcaseActivity": SHOWCASE,
  "goat-agent-notifications/android sync postLocalAlert": `${KNOWN_P2}: creates the channel and schedules one notification on the JS thread, per GOAT Bot alert`,
  "goat-agent-notifications/android sync setThreadOnScreen": "writes one volatile field",
  "goat-agent-notifications/android sync openLiveUpdateSettings": "startActivity from a Settings tap",
  "goat-android-updater/android sync getDeviceInfo": "reads Build.SUPPORTED_ABIS, package metadata and canRequestPackageInstalls, constant time with no disk or network I/O",
  "goat-android-updater/android sync canRequestPackageInstalls": "reads PackageManager.canRequestPackageInstalls, constant time",
  "goat-android-updater/android sync cancelDownload": "sets one AtomicBoolean cancellation flag, constant time",
  "goat-android-updater/android async-main openUnknownSourcesSettings": "launches Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES from a user tap on main, constant time",
  "goat-android-updater/android async-own-queue downloadAndVerifyApk": "streams APK and .sha256 verification on dedicated single-thread moduleScope executor, never touching main or Expo shared queue",
  "goat-android-updater/android async-own-queue installVerifiedApk": "re-verifies SHA-256 and package signature on dedicated single-thread moduleScope executor before starting ACTION_VIEW",
  "goat-android-updater/android async-own-queue clearCachedUpdates": "deletes cached APK files in cacheDir/goat-apk-updates on dedicated single-thread moduleScope executor",
  "goat-composer-editor/android async-shared-queue writeContextClipboard": `${KNOWN_P2}: parses the copied fragment and sets the clipboard on the shared queue, per copy action (owned by the composer lane)`,
  "goat-composer-editor/android view-async-main focus": VIEW_MAIN,
  "goat-composer-editor/android view-async-main blur": VIEW_MAIN,
  "goat-composer-editor/android view-async-main setSelection": VIEW_MAIN,
  "goat-composer-editor/ios async-main writeContextClipboard": "one UIPasteboard write per copy action",
  "goat-composer-editor/ios view-async-main focus": VIEW_MAIN,
  "goat-composer-editor/ios view-async-main blur": VIEW_MAIN,
  "goat-composer-editor/ios view-async-main setSelection": VIEW_MAIN,
  "goat-highlights/android sync tokenize": "the native lexer takes about 4 ms per MiB; what callers expand is bounded (HIGHLIGHT_CALLERS below)",
  "goat-highlights/android sync trimMemory":
    "releases the cached wasm2c lexer instance and its linear memory under HighlightsNative's serializer lock; constant-time free with zero I/O",
  "goat-highlights/ios sync tokenize": "the native lexer takes about 4 ms per MiB; what callers expand is bounded (HIGHLIGHT_CALLERS below)",
  "goat-highlights/ios sync trimMemory":
    "releases the cached wasm2c lexer instance and its linear memory under GoatHighlightsTokenizer's serializer lock; constant-time free with zero I/O",
  "goat-native-controls/android async-own-queue capture": "the module serial executor starts AudioRecord, a separate reader handles blocking reads and PCM buffers so stop can run",
  "goat-native-controls/android async-own-queue speak": "the audio executor owns TTS setup, engine calls and completion callbacks, never the UI looper",
  "goat-native-controls/android async-own-queue stop": "the audio executor stops the recorder and shuts down TTS without joining the reader",
  "goat-native-controls/android async-main setNavigationBarStyle": MAIN_UI,
  "goat-native-controls/android async-main setSecureWindow": "one window flag update on the UI thread per first reveal or last conceal",
  "goat-native-controls/android async-main clearClipboardIfText": "two clipboard binder calls on the UI thread (read the primary clip's text, then clear it; no content I/O), once per pasted pairing link that paired",
  "goat-native-controls/android sync is24HourFormat": "reads one system setting",
  "goat-native-controls/android sync hasWindowFocus": "reads the current activity's window-focus flag, constant time with no I/O, at app start and when a protected secret surface refreshes focus",
  "goat-native-controls/android async-shared-queue openFile": `${KNOWN_P2}: canonicalFile and isFile on the shared queue before startActivity, when the user opens a download`,
  "goat-native-controls/android sync getShowcasePairingUrl": SHOWCASE,
  "goat-native-controls/android sync getShowcaseScene": SHOWCASE,
  "goat-native-controls/android sync getShowcaseTheme": SHOWCASE,
  "goat-native-controls/android sync prepareShowcaseCapture": SHOWCASE,
  "goat-native-controls/android sync markShowcaseReady": SHOWCASE,
  "goat-native-controls/ios async-own-queue capture": "the serial audio queue configures and starts AVAudioEngine, only the foreground state read hops asynchronously to main",
  "goat-native-controls/ios async-own-queue speak": "the audio queue starts synthesis and settles delegate callbacks, only the foreground state read runs on main",
  "goat-native-controls/ios async-own-queue stop": "the audio queue invalidates pending starts, removes the input tap and stops the engine and synthesizer",
  "goat-native-controls/ios async-main presentVideo": MAIN_UI,
  "goat-native-controls/ios async-main presentFile": MAIN_UI,
  "goat-native-controls/ios async-main presentFiles": MAIN_UI,
  "goat-native-controls/ios sync isFilePreviewFinished": "reads one field under a lock that is held only to read or write it",
  "goat-native-controls/ios async-main updateFile": MAIN_UI,
  "goat-native-controls/ios async-main shareFileFromSource": MAIN_UI,
  "goat-native-controls/ios async-main captureAsync":
    "UIImagePickerController presentation; the access prompt answers off main and the JPEG is written off main",
  "goat-native-controls/ios async-main dismissVideo": MAIN_UI,
  "goat-native-controls/ios async-main releaseVideoAudioSession": "AVAudioSession deactivation, only when inline playback left it active",
  "goat-native-controls/ios async-main dismissFile": MAIN_UI,
  "goat-native-controls/ios async-main applyShowcaseOrientation": SHOWCASE,
  "goat-native-controls/ios async-main getInterfaceOrientation": MAIN_UI,
  "goat-native-controls/ios async-main isProtectedDataAvailable": MAIN_UI,
  "goat-native-controls/ios sync getShowcasePairingUrl": SHOWCASE,
  "goat-native-controls/ios sync getShowcaseScene": SHOWCASE,
  "goat-native-controls/ios sync getShowcaseTheme": SHOWCASE,
  "goat-native-controls/ios sync getShowcaseOrientation": SHOWCASE,
  "goat-native-controls/ios sync prepareShowcaseCapture": SHOWCASE,
  "goat-native-controls/ios async-concurrent markShowcaseReady": SHOWCASE,
  "goat-native-controls/ios sync isLowPowerModeEnabled": "reads ProcessInfo.processInfo.isLowPowerModeEnabled, constant time with no I/O",
  "goat-native-controls/ios sync getQuiesceMarksMs": "returns static [10000, 30000] quiesce mark constants, constant time",
  // GoatPenShell (mobile Pen L1-E): the Go-free network signals moved out of GoatPen, unchanged in how they run.
  ...reviewedApprovalSigning(),
  "goat-native-controls/ios sync lanCandidates": "one dictionary read under queue.sync on the LAN discovery queue, whose items are short in-memory NWBrowser updates; start() only posts a browse window (as GoatPen's lanCandidates did)",
  "goat-native-controls/ios async-own-queue lanDiscoveryStatus": "the shell's own serial queue reads LAN discovery's in-memory state",
  "goat-native-controls/ios async-own-queue networkPathSummary": "the shell's own serial queue reads the last path summary under a lock held only to read it",
  "goat-native-controls/ios async-own-queue localTailnet": "the shell's own serial queue walks getifaddrs once (no network I/O)",
  "goat-native-controls/ios async-own-queue cachedNodeHints": "the shell's own serial queue reads the Rust hint store's snapshot for one node, waiting at most 300 ms (LOAD_WAIT) for its first file load, never on the JS thread; no network I/O, never claims",
  "goat-native-controls/android sync lanCandidates": "reads LAN discovery's published snapshot (a volatile field) and posts a browse window to the discovery thread, no I/O (as GoatPen's lanCandidates did)",
  "goat-native-controls/android async-own-queue lanDiscoveryStatus": "the shell's own single-thread scope reads LAN discovery's published snapshot",
  "goat-native-controls/android async-own-queue networkPathSummary": "the shell's own single-thread scope reads the last path summary under a monitor held only to read it",
  "goat-native-controls/android async-own-queue localTailnet": "the shell's own single-thread scope enumerates NetworkInterface addresses once (no network I/O)",
  "goat-native-controls/android async-own-queue cachedNodeHints": "the shell's own single-thread scope reads the Rust hint store's snapshot for one node, waiting at most 300 ms (LOAD_WAIT) for its first file load, never on the JS thread; no network I/O, never claims",
  "goat-native-controls/ios async-own-queue getInstalledWidgetKinds": "queries WidgetCenter.shared.getCurrentConfigurations asynchronously on widgetPresenceQueue",
  "goat-native-controls/ios async-own-queue hasInstalledWidget": "queries WidgetCenter.shared.getCurrentConfigurations asynchronously on widgetPresenceQueue",
  ...reviewedPenTransport("android"),
  ...reviewedPenTransport("ios"),
  ...reviewedServiceGroups("android"),
  ...reviewedServiceGroups("ios"),
  "goat-pen-rs/android sync offerClientWsZstd": Z1_OFFER,
  "goat-pen-rs/android sync decodeClientWsZstd": Z1_DECODE,
  "goat-pen-rs/android sync attachSocket": `${CLIENT_CORE_SOCKETS}: the first call builds the per-socket table; builds the socket's engine and starts its bridge worker`,
  "goat-pen-rs/android sync detachSocket": `${CLIENT_CORE_SOCKETS}: the flush and close run on the bridge worker`,
  "goat-pen-rs/android sync routeSubscription": CLIENT_CORE_SOCKETS,
  "goat-pen-rs/android sync unrouteSubscription": CLIENT_CORE_SOCKETS,
  "goat-pen-rs/android sync stats": `${GOAT_PEN_RS_STATS}; per socket: the socket's engine is looked up in a locked map first`,
  "goat-pen-rs/android sync attachBoard": `${BOARD_FULL_PATCH}; the first call builds the handle`,
  "goat-pen-rs/android sync applyBoard": BOARD_BRIDGE,
  "goat-pen-rs/android sync drainBoard": BOARD_FULL_PATCH,
  "goat-pen-rs/android sync markBoardRead": BOARD_BRIDGE,
  "goat-pen-rs/android sync detachBoard": BOARD_BRIDGE,
  "goat-pen-rs/ios sync offerClientWsZstd": Z1_OFFER,
  "goat-pen-rs/ios sync decodeClientWsZstd": Z1_DECODE,
  "goat-pen-rs/ios sync attachSocket": `${CLIENT_CORE_SOCKETS}: the first call builds the per-socket table; builds the socket's engine and subscribes its bridge`,
  "goat-pen-rs/ios sync detachSocket": `${CLIENT_CORE_SOCKETS}: the flush and close run on the bridge queue`,
  "goat-pen-rs/ios sync routeSubscription": CLIENT_CORE_SOCKETS,
  "goat-pen-rs/ios sync unrouteSubscription": CLIENT_CORE_SOCKETS,
  "goat-pen-rs/ios sync stats": `${GOAT_PEN_RS_STATS}; per socket: the socket's engine is looked up in a locked map first`,
  "goat-pen-rs/ios sync attachBoard": `${BOARD_FULL_PATCH}; the first call builds the handle`,
  "goat-pen-rs/ios sync applyBoard": BOARD_BRIDGE,
  "goat-pen-rs/ios sync drainBoard": BOARD_FULL_PATCH,
  "goat-pen-rs/ios sync markBoardRead": BOARD_BRIDGE,
  "goat-pen-rs/ios sync detachBoard": BOARD_BRIDGE,
  "goat-pen-rs/android async-own-queue start": `${CONVERSATION_CACHE}: builds the host (directory and its protection class; no SQLite file is opened) and registers it with NativeSuspension`,
  "goat-pen-rs/android async-own-queue loadBaseline": `${CONVERSATION_CACHE}: one read transaction of one scope`,
  "goat-pen-rs/android async-own-queue saveBaseline": `${CONVERSATION_CACHE}: one bounded write transaction (8 MiB, p99 <= 20 ms; another process's lock waits at most the 2 s retry budget, and a background drain cancels it)`,
  "goat-pen-rs/android async-own-queue removeScopes": `${CONVERSATION_CACHE}: one write transaction per 512 scopes`,
  "goat-pen-rs/android async-own-queue listScopes": `${CONVERSATION_CACHE}: one read transaction of the scope keys`,
  "goat-pen-rs/android async-own-queue clear": `${CONVERSATION_CACHE}: one write transaction per 512 scopes, or, when not started this launch, deletes the three database files without opening SQLite`,
  "goat-pen-rs/android async-own-queue status": `${CONVERSATION_CACHE}: reads the cache's counters under its state lock`,
  "goat-pen-rs/android async-own-queue trimMemory": `${CONVERSATION_CACHE}: drops idle read connections and trims the WAL / SQLite page cache when opened; no-op when not started`,
  "goat-pen-rs/android async-own-queue getKv": `${CONVERSATION_CACHE}: one read transaction of one KV entry (defers cleanly if locked/draining)`,
  "goat-pen-rs/android async-own-queue getKvBatch": `${CONVERSATION_CACHE}: one read transaction for a bounded batch of KV keys (max 1024)`,
  "goat-pen-rs/android async-own-queue listKvPrefix": `${CONVERSATION_CACHE}: one read transaction for a bounded page of KV keys (limit clamped to 1024)`,
  "goat-pen-rs/android async-own-queue putKv": `${CONVERSATION_CACHE}: one bounded KV write transaction (skips identical rows for 0 WAL frames; defers on background drain)`,
  "goat-pen-rs/android async-own-queue deleteKv": `${CONVERSATION_CACHE}: one KV delete transaction (defers on background drain)`,
  "goat-pen-rs/android async-own-queue pruneExpiredKv": `${CONVERSATION_CACHE}: one indexed delete transaction of expired KV rows (defers on background drain)`,
  "goat-pen-rs/android async-own-queue clearKvPrefix": `${CONVERSATION_CACHE}: one range delete transaction of KV rows under prefix (defers on background drain)`,
  "goat-pen-rs/android async-own-queue clearAllKv": `${CONVERSATION_CACHE}: one delete transaction clearing kv_entries (defers on background drain)`,
  "goat-pen-rs/android async-own-queue upsertShellCards": `${CONVERSATION_CACHE}: one bounded write transaction upserting shell_cards rows and updating FTS/counts (defers on background drain)`,
  "goat-pen-rs/android async-own-queue deleteShellCards": `${CONVERSATION_CACHE}: one bounded write transaction deleting shell_cards keys and updating FTS/counts (defers on background drain)`,
  "goat-pen-rs/android async-own-queue syncShellDelta": `${CONVERSATION_CACHE}: one atomic write transaction applying shell card upserts/deletes and KV mutations (defers on background drain)`,
  "goat-pen-rs/android async-own-queue clearShellMachine": `${CONVERSATION_CACHE}: one write transaction deleting one machine's shell_cards rows and counts (defers on background drain)`,
  "goat-pen-rs/android async-own-queue clearAllShellCards": `${CONVERSATION_CACHE}: one write transaction clearing shell_cards and counts (defers on background drain)`,
  "goat-pen-rs/android async-own-queue queryShellCards": `${CONVERSATION_CACHE}: one read transaction running an indexed/FTS5 cursor-paged query (limit clamped to 256)`,
  "goat-pen-rs/android async-own-queue getShellCards": `${CONVERSATION_CACHE}: one read transaction fetching up to 512 shell_cards rows by primary key`,
  "goat-pen-rs/android async-own-queue shellSummary": `${CONVERSATION_CACHE}: one O(machines) read transaction over shell_machine_counts`,
  "goat-pen-rs/ios async-own-queue start": `${CONVERSATION_CACHE}: builds the host (directory and its protection class; no SQLite file is opened) and registers it with NativeSuspension`,
  "goat-pen-rs/ios async-own-queue loadBaseline": `${CONVERSATION_CACHE}: one read transaction of one scope`,
  "goat-pen-rs/ios async-own-queue saveBaseline": `${CONVERSATION_CACHE}: one bounded write transaction (8 MiB, p99 <= 20 ms; another process's lock waits at most the 2 s retry budget, and a background drain cancels it)`,
  "goat-pen-rs/ios async-own-queue removeScopes": `${CONVERSATION_CACHE}: one write transaction per 512 scopes`,
  "goat-pen-rs/ios async-own-queue listScopes": `${CONVERSATION_CACHE}: one read transaction of the scope keys`,
  "goat-pen-rs/ios async-own-queue clear": `${CONVERSATION_CACHE}: one write transaction per 512 scopes, or, when not started this launch, deletes the three database files without opening SQLite`,
  "goat-pen-rs/ios async-own-queue status": `${CONVERSATION_CACHE}: reads the cache's counters under its state lock`,
  "goat-pen-rs/ios async-own-queue trimMemory": `${CONVERSATION_CACHE}: drops idle read connections and trims the WAL / SQLite page cache when opened; no-op when not started`,
  "goat-pen-rs/ios async-own-queue getKv": `${CONVERSATION_CACHE}: one read transaction of one KV entry (defers cleanly if locked/draining)`,
  "goat-pen-rs/ios async-own-queue getKvBatch": `${CONVERSATION_CACHE}: one read transaction for a bounded batch of KV keys (max 1024)`,
  "goat-pen-rs/ios async-own-queue listKvPrefix": `${CONVERSATION_CACHE}: one read transaction for a bounded page of KV keys (limit clamped to 1024)`,
  "goat-pen-rs/ios async-own-queue putKv": `${CONVERSATION_CACHE}: one bounded KV write transaction (skips identical rows for 0 WAL frames; defers on background drain)`,
  "goat-pen-rs/ios async-own-queue deleteKv": `${CONVERSATION_CACHE}: one KV delete transaction (defers on background drain)`,
  "goat-pen-rs/ios async-own-queue pruneExpiredKv": `${CONVERSATION_CACHE}: one indexed delete transaction of expired KV rows (defers on background drain)`,
  "goat-pen-rs/ios async-own-queue clearKvPrefix": `${CONVERSATION_CACHE}: one range delete transaction of KV rows under prefix (defers on background drain)`,
  "goat-pen-rs/ios async-own-queue clearAllKv": `${CONVERSATION_CACHE}: one delete transaction clearing kv_entries (defers on background drain)`,
  "goat-pen-rs/ios async-own-queue upsertShellCards": `${CONVERSATION_CACHE}: one bounded write transaction upserting shell_cards rows and updating FTS/counts (defers on background drain)`,
  "goat-pen-rs/ios async-own-queue deleteShellCards": `${CONVERSATION_CACHE}: one bounded write transaction deleting shell_cards keys and updating FTS/counts (defers on background drain)`,
  "goat-pen-rs/ios async-own-queue syncShellDelta": `${CONVERSATION_CACHE}: one atomic write transaction applying shell card upserts/deletes and KV mutations (defers on background drain)`,
  "goat-pen-rs/ios async-own-queue clearShellMachine": `${CONVERSATION_CACHE}: one write transaction deleting one machine's shell_cards rows and counts (defers on background drain)`,
  "goat-pen-rs/ios async-own-queue clearAllShellCards": `${CONVERSATION_CACHE}: one write transaction clearing shell_cards and counts (defers on background drain)`,
  "goat-pen-rs/ios async-own-queue queryShellCards": `${CONVERSATION_CACHE}: one read transaction running an indexed/FTS5 cursor-paged query (limit clamped to 256)`,
  "goat-pen-rs/ios async-own-queue getShellCards": `${CONVERSATION_CACHE}: one read transaction fetching up to 512 shell_cards rows by primary key`,
  "goat-pen-rs/ios async-own-queue shellSummary": `${CONVERSATION_CACHE}: one O(machines) read transaction over shell_machine_counts`,
  "goat-watch-bridge/ios async-own-queue getSessionState": "reads WCSession companion state on dedicated serial watchQueue",
  "goat-watch-bridge/ios async-own-queue updateApplicationContext": "enforces <=4096 byte cap and updates WCSession applicationContext on dedicated serial watchQueue",
  "goat-watch-bridge/ios async-own-queue acknowledgeApprovalReply": "settles pending WCSession sendMessage replyHandler on dedicated serial watchQueue",
  "goat-review-diff/android view-async-main scrollToFile": VIEW_MAIN,
  "goat-review-diff/android view-async-main scrollToTop": VIEW_MAIN,
  "goat-review-diff/android view-async-main setRowsJson": "decodes on payloadDecodeExecutor, applies on main",
  "goat-review-diff/android view-async-main setTokensJson": "decodes on payloadDecodeExecutor, applies on main",
  "goat-review-diff/android view-async-main setTokensPatchJson": "decodes on payloadDecodeExecutor, applies on main",
  "goat-review-diff/ios view-async-main scrollToFile": VIEW_MAIN,
  "goat-review-diff/ios view-async-main scrollToTop": VIEW_MAIN,
  "goat-review-diff/ios view-async-main setRowsJson": "decodes on payloadDecodeQueue, applies on main",
  "goat-review-diff/ios view-async-main setTokensJson": "decodes on payloadDecodeQueue, applies on main",
  "goat-review-diff/ios view-async-main setTokensPatchJson": "decodes on payloadDecodeQueue, applies on main",
  "goat-thread-feed/android view-async-main scrollToRow": VIEW_MAIN,
  "goat-thread-feed/ios view-async-main scrollToRow": VIEW_MAIN,
  "goat-terminal/android view-async-main writeOutput": `${KNOWN_P2}: feeds output to the terminal and redraws on main; a large burst is one pass`,
  "goat-terminal/android view-async-main flushComposition":
    "commits and clears the in-memory Android InputConnection composing span on main, constant time with zero I/O or blocking locks",
  "goat-terminal/ios view-async-main writeOutput": `${KNOWN_P2}: feeds output to the terminal and redraws on main; a large burst is one pass`,
  "goat-terminal/ios view-async-main flushComposition":
    "flushes and resets the in-memory iOS UIKit inputField/TerminalTextInputMirror composition buffer on main, constant time with zero I/O or blocking locks",
  "goat-thread-feed/android sync isBackendAvailable": "reads AtomicReference in FeedReducerRegistry, non-blocking constant time",
  "goat-thread-feed/ios sync isBackendAvailable": "reads registered factory pointer under NSLock in FeedReducerRegistry, non-blocking constant time",
  "goat-thread-feed/android view-async-main applyRowBatch":
    "reduces structured batch or legacy JSON off-main in Rust on the single-thread decoder executor, applies precomputed Rust view commands on main with zero DiffUtil",
  "goat-thread-feed/android view-async-main prepareForHistory":
    "reads the first visible RecyclerView holder's row ID and top in dp, disarms paging and unpins with at most one scroll event",
  "goat-thread-feed/android view-async-main scrollToBottom": "reads the list's scroll range and calls scrollToPositionWithOffset once, constant time",
  "goat-thread-feed/android view-async-main evaluateInWebView":
    "looks up the row's pooled WebView and hands the script to WebView.evaluateJavascript, which runs it asynchronously and answers through its callback",
  "goat-thread-feed/ios view-async-main applyRowBatch":
    "reduces structured batch or legacy JSON off-main in Rust on decodeQueue, applies precomputed Rust view commands to the diffable snapshot on main",
  "goat-thread-feed/ios view-async-main prepareForHistory":
    "sorts only visible collection view index paths to find the anchor ID and top, disarms paging and unpins with at most one scroll event",
  "goat-thread-feed/ios view-async-main scrollToBottom": "one layoutIfNeeded of the collection view (visible cells only) and one setContentOffset",
  "goat-thread-feed/ios view-async-main evaluateInWebView":
    "looks up the row's pooled WKWebView and hands the script to evaluateJavaScript, which runs it asynchronously and answers through its completion handler",
  "goat-widget-expiry/android sync schedule": `${KNOWN_P2}: SharedPreferences.apply and AlarmManager binder calls on the JS thread, per usage snapshot`,
  "goat-widget-expiry/android async-own-queue hasInstalledWidgets": "queries AppWidgetManager.getAppWidgetIds on moduleScope single-thread executor",
};

/** Calls that park a thread until something else happens. */
const BLOCKING_PRIMITIVES = [
  /DispatchQueue\.main\.sync\b/,
  /\brunBlocking\b/,
  /\bThread\.sleep\(/,
  /\busleep\(/,
  /\bDispatchSemaphore\b/,
  /\.waitUntilFinished\b/,
  /\bCountDownLatch\b/,
  /\.await\(/,
];

/** Files that lex and expand code on the JS thread (lib/highlights.ts), and the bound each keeps to. */
const HIGHLIGHT_CALLERS: Readonly<Record<string, { readonly bound: string | null; readonly why: string }>> = {
  "src/lib/highlights.ts": { bound: null, why: "defines them" },
  "src/features/files/sourceHighlightingState.ts": {
    bound: "MAX_SOURCE_HIGHLIGHT_CHARACTERS",
    why: "an opened file past the limit stays plain",
  },
  "src/features/threads/markdownCodeHighlightState.ts": {
    bound: "MAX_CHAT_HIGHLIGHT_CHARACTERS",
    why: "inline code in the feed past the limit stays plain",
  },
  "src/features/threads/ReplCodeText.tsx": {
    bound: "MAX_CHAT_HIGHLIGHT_CHARACTERS",
    why: "a tool command past the limit stays plain",
  },
  "src/features/diffs/nativeReviewDiffHighlighter.ts": {
    bound: "NATIVE_REVIEW_DIFF_VISIBLE_MAX_ROWS",
    why: "lexes the source natively and expands visible rows only",
  },
  "src/features/review/highlightReviewSelectedLines.ts": {
    bound: "MAX_CHAT_HIGHLIGHT_CHARACTERS",
    why: "a review selection past the limit stays plain",
  },
};
const HIGHLIGHT_CALL = /\b(?:highlightCode|highlightCommand|tokenizeCode)\(/;
interface NativeEntry {
  readonly key: string;
  readonly file: string;
  readonly line: number;
  /** The entry's closure takes the Promise (checked for every `HANDOFF` entry). */
  readonly takesPromise: boolean;
}

const SOURCE = /\.(?:swift|kt|mm|m|cpp)$/;
const SKIP_DIR = new Set(["Vendor", "tests", "test", "ios-tests", "node_modules", "build", "go"]);

function nativeSources(root: string): string[] {
  const out: string[] = [];
  const walk = (dir: string) => {
    for (const entry of NodeFS.readdirSync(dir, { withFileTypes: true })) {
      if (entry.isDirectory()) {
        if (!SKIP_DIR.has(entry.name)) walk(NodePath.join(dir, entry.name));
      } else if (SOURCE.test(entry.name)) out.push(NodePath.join(dir, entry.name));
    }
  };
  walk(root);
  return out.sort();
}

/** [start, end) offsets of every View(...) { ... } definition block. */
function viewBlocks(source: string): Array<readonly [number, number]> {
  const blocks: Array<readonly [number, number]> = [];
  for (const match of source.matchAll(/\bView\([A-Za-z0-9_.:]+\)\s*\{/g)) {
    let depth = 0;
    for (let at = match.index + match[0].length - 1; at < source.length; at++) {
      const char = source[at];
      if (char === "{") depth++;
      else if (char === "}" && --depth === 0) {
        blocks.push([match.index, at + 1]);
        break;
      }
    }
  }
  return blocks;
}

const lineOf = (source: string, offset: number) => source.slice(0, offset).split("\n").length;

function nativeEntries(file: string, label: string): NativeEntry[] {
  const source = NodeFS.readFileSync(file, "utf8");
  const views = viewBlocks(source);
  const inView = (offset: number) => views.some(([start, end]) => offset > start && offset < end);
  const starts = [...source.matchAll(/\b(?:Static)?(AsyncFunction|Function)\("([A-Za-z0-9_]+)"\)|@JS(?:\([^)]*\))?\s+(?:@MainActor\s+)?func\s+([A-Za-z0-9_]+)\(([^)]*)\)([^{]*)\{/g)];
  return starts.map((match, index) => {
    const block = source.slice(match.index, starts[index + 1]?.index ?? source.length);
    let kind: string;
    let name: string;
    if (match[3] !== undefined) {
      name = match[3];
      const isAsync = /\basync\b/.test(match[5] ?? "");
      kind = !isAsync ? "sync" : /@MainActor/.test(match[0]) ? "async-main" : "async-concurrent";
    } else {
      name = match[2]!;
      if (match[1] === "Function") kind = "sync";
      else if (inView(match.index)) kind = "view-async-main";
      else {
        const queue = /\}\s*\.runOnQueue\(([^)]*)\)/.exec(block)?.[1]?.trim();
        kind = queue === undefined ? "async-shared-queue" : /^(\.main|Queues\.MAIN)$/.test(queue) ? "async-main" : "async-own-queue";
      }
    }
    const takesPromise = /\bPromise\b/.test(block.split("\n")[0] ?? "");
    return { key: `${label} ${kind} ${name}`, file, line: lineOf(source, match.index), takesPromise };
  });
}

function moduleSources() {
  return nativeSources(MODULES_ROOT).map((file) => {
    const relative = NodePath.relative(MODULES_ROOT, file);
    const moduleName = relative.split(NodePath.sep)[0]!;
    const platform = relative.split(NodePath.sep).includes("ios") ? "ios" : "android";
    return { file, relative, moduleName, platform };
  });
}

function appSources(dir: string): string[] {
  const out: string[] = [];
  for (const entry of NodeFS.readdirSync(dir, { withFileTypes: true })) {
    const path = NodePath.join(dir, entry.name);
    if (entry.isDirectory()) out.push(...appSources(path));
    else if (/\.tsx?$/.test(entry.name) && !/\.test(?:-support)?\.tsx?$|\.testing\.tsx?$/.test(entry.name)) out.push(path);
  }
  return out;
}

describe("mobile freeze guard", () => {
  it("every native entry point is reviewed for the thread it runs on", () => {
    const found = moduleSources()
      .flatMap((source) => nativeEntries(source.file, `${source.moduleName}/${source.platform}`));
    expect(found.length).toBeGreaterThan(40);
    const unreviewed = found
      .filter((entry) => REVIEWED_NATIVE_ENTRIES[entry.key] === undefined)
      .map((entry) => `${entry.key} (${NodePath.relative(MODULES_ROOT, entry.file)}:${entry.line})`);
    expect(unreviewed, "Add each to REVIEWED_NATIVE_ENTRIES with why it cannot stall its thread; blocking work belongs on the module's own queue").toEqual([]);
    const keys = new Set(found.map((entry) => entry.key));
    expect(Object.keys(REVIEWED_NATIVE_ENTRIES).filter((key) => !keys.has(key))).toEqual([]);
    const handOffWithoutPromise = found
      .filter((entry) => REVIEWED_NATIVE_ENTRIES[entry.key]?.startsWith(HANDOFF) && !entry.takesPromise)
      .map((entry) => `${entry.key} (${NodePath.relative(MODULES_ROOT, entry.file)}:${entry.line})`);
    expect(handOffWithoutPromise, "a hand-off entry gives its Promise to another queue, so its closure takes one").toEqual([]);
  });

  it("a native entry on Expo's shared queue is a known, recorded exception", () => {
    const shared = Object.entries(REVIEWED_NATIVE_ENTRIES).filter(([key]) => key.includes(" async-shared-queue "));
    expect(shared.filter(([, why]) => !why.startsWith(KNOWN_P2) && !why.startsWith(HANDOFF)).map(([key]) => key)).toEqual([]);
  });

  it("no module source parks a thread on purpose", () => {
    const hits = moduleSources().flatMap((source) =>
      NodeFS.readFileSync(source.file, "utf8")
        .split("\n")
        .flatMap((line, index) =>
          BLOCKING_PRIMITIVES.some((pattern) => pattern.test(line)) ? [`${source.relative}:${index + 1}`] : [],
        ),
    );
    expect(hits).toEqual([]);
  });

  it("every caller that highlights code on the JS thread is listed with its bound", () => {
    const callers = appSources(NodePath.join(MOBILE_ROOT, "src"))
      .filter((file) => HIGHLIGHT_CALL.test(NodeFS.readFileSync(file, "utf8")))
      .map((file) => NodePath.relative(MOBILE_ROOT, file).split(NodePath.sep).join("/"))
      .sort();
    expect(callers).toEqual(Object.keys(HIGHLIGHT_CALLERS).sort());
    for (const [file, { bound }] of Object.entries(HIGHLIGHT_CALLERS)) {
      if (bound !== null) expect(NodeFS.readFileSync(NodePath.join(MOBILE_ROOT, file), "utf8"), file).toContain(bound);
    }
  });
});
