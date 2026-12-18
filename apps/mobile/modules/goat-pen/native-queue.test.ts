import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vite-plus/test";

// Expo runs an AsyncFunction that has no queue of its own on "expo.modules.AsyncFunctionQueue": one serial queue on iOS
// (expo-modules-core AsyncFunctionDefinition.swift) and one thread on Android (AppContext.kt), shared by EVERY Expo
// module: SecureStore, SQLite, expo-network, FileSystem, Haptics. A GoatPen body that waits there in Go (a relay
// tunnel's WebSocket close handshake in EvictTunnelSessions after a background stay, a lock a dial holds) holds all of
// them, and the app froze on every foreground resume until a machine connected. So every GoatPen AsyncFunction runs on
// the module's own I/O queue unless it is listed here: calls that never wait (no network, no lock a dial holds) and
// must keep their order with the calls around them (cancelOpen after openSocket registered its op, sleep-ingress
// state in the order JS sent it).
const MAY_RUN_ON_EXPO_QUEUE = new Set([
  "socketPath",
  "newIdentity",
  "noisePubFromKey",
  "signPubFromKey",
  "cancelOpen",
  "encodeSilentBadgeSync",
  "decodeSilentBadgeSync",
  "createSleepIngress",
  "restoreSleepIngress",
  "addSleepIngressTrustedSender",
  "setSleepIngressRequireAuth",
  "enqueueSleepIngressEnvelope",
  "openSleepIngressEnvelope",
  "drainSleepIngress",
  "sleepIngressAckVersion",
  "exportSleepIngressState",
  "setSleepIngressLeaseDuration",
  "releaseSleepIngressLease",
  "sealSleepEnvelope",
  "sealSleepEnvelopeSigned",
  "stopSleepIngress",
]);

// Called on every foreground resume or network change (platform.ts, penHttpTunnel.ts, directReRace.ts) or on account
// changes: they must never be allowed back onto Expo's queue.
const RESUME_PATH = [
  "evictPenTunnelSessions",
  "updateAccountRoomNetworkState",
  "networkPathSummary",
  "localTailnet",
  "forgetRelayWinners",
  "subscribeAccountRoom",
  "stopAccountRoom",
  "accountRoomSnapshot",
];

function read(relative: string): string {
  return readFileSync(fileURLToPath(new URL(relative, import.meta.url)), "utf8");
}

/** Each AsyncFunction's source, from its name up to the next AsyncFunction or OnDestroy. */
function asyncFunctions(source: string): Map<string, string> {
  const out = new Map<string, string>();
  const starts = [...source.matchAll(/AsyncFunction\("([A-Za-z0-9]+)"\)/g)];
  for (const [index, match] of starts.entries()) {
    const next = starts[index + 1]?.index;
    let block = source.slice(match.index, next ?? source.length);
    const destroy = block.indexOf("OnDestroy");
    if (destroy >= 0) block = block.slice(0, destroy);
    out.set(match[1]!, block);
  }
  return out;
}

/** The closure's parameter list: up to Swift's `in` or Kotlin's `->`. */
function signature(block: string): string {
  const end = block.search(/\sin\n|->/);
  return end < 0 ? block : block.slice(0, end);
}

function swiftRunsOffExpoQueue(block: string): boolean {
  if (/\}\.runOnQueue\(self\.ioQueue\)/.test(block)) return true;
  return /promise: Promise/.test(signature(block)) && /\b(self\.ioQueue|sendQueue)\.async\b/.test(block);
}

function kotlinRunsOffExpoQueue(block: string): boolean {
  return (
    /promise: Promise/.test(signature(block)) &&
    /offModuleQueue\(promise|ioExecutor\.execute|sendExec\.execute/.test(block)
  );
}

// Closing a socket or pairing stream, stopping an account room or sleep ingress and cancelling an open wait on Go
// (network, goroutines). Under the module lock they hold every call that takes it, on Expo's queue too, and OnDestroy.
const WAITS_ON_GO = /\.(close|stop|cancel)\(/;

/** The bodies of Kotlin's `synchronized(lock) { ... }` blocks (braces matched). */
function kotlinLockedRegions(source: string): string[] {
  const out: string[] = [];
  for (const match of source.matchAll(/synchronized\(lock\)\s*\{/g)) {
    let depth = 1;
    let at = (match.index ?? 0) + match[0].length;
    const from = at;
    while (depth > 0 && at < source.length) {
      if (source[at] === "{") depth += 1;
      else if (source[at] === "}") depth -= 1;
      at += 1;
    }
    out.push(source.slice(from, at - 1));
  }
  return out;
}

/** What Swift runs between each `lock.lock()` and the next `lock.unlock()`. */
function swiftLockedRegions(source: string): string[] {
  const out: string[] = [];
  for (const match of source.matchAll(/lock\.lock\(\)/g)) {
    const from = (match.index ?? 0) + match[0].length;
    const to = source.indexOf("lock.unlock()", from);
    out.push(source.slice(from, to < 0 ? source.length : to));
  }
  return out;
}

describe("GoatPen native calls stay off Expo's shared AsyncFunction queue", () => {
  const swift = read("./ios/GoatPenModule.swift");
  const kotlin = read("./android/src/main/java/expo/modules/goatpen/GoatPenModule.kt");
  const platforms = [
    { name: "iOS", functions: asyncFunctions(swift), offQueue: swiftRunsOffExpoQueue, locked: swiftLockedRegions(swift) },
    {
      name: "Android",
      functions: asyncFunctions(kotlin),
      offQueue: kotlinRunsOffExpoQueue,
      locked: kotlinLockedRegions(kotlin),
    },
  ];

  it("iOS: the module's I/O queue is concurrent, so one waiting Go call does not hold the others", () => {
    expect(swift).toMatch(/private let ioQueue = DispatchQueue\([^)]*attributes: \.concurrent\)/);
  });

  for (const platform of platforms) {
    it(`${platform.name}: every function that can wait runs on the module's I/O queue`, () => {
      expect(platform.functions.size).toBeGreaterThan(40);
      const onExpoQueue = [...platform.functions]
        .filter(([name, block]) => !MAY_RUN_ON_EXPO_QUEUE.has(name) && !platform.offQueue(block))
        .map(([name]) => name);
      expect(onExpoQueue).toEqual([]);
    });

    it(`${platform.name}: the foreground-resume calls are never on the allowlist`, () => {
      for (const name of RESUME_PATH) {
        expect(platform.functions.has(name), name).toBe(true);
        expect(MAY_RUN_ON_EXPO_QUEUE.has(name), name).toBe(false);
        expect(platform.offQueue(platform.functions.get(name)!), name).toBe(true);
      }
    });

    it(`${platform.name}: nothing closes, stops or cancels while holding the module lock`, () => {
      expect(platform.locked.length).toBeGreaterThan(20);
      expect(platform.locked.filter((region) => WAITS_ON_GO.test(region)).map((region) => region.trim())).toEqual([]);
    });
  }
});

describe("native foreground relay startup", () => {
  const android = "./android/src/main/java/expo/modules/goatpen/";
  const subscriber = read("./ios/GoatPenStartupSubscriber.swift");
  const activity = read(android + "GoatPenStartupPackage.kt");

  it("includes both launch hooks in Expo's resolved input to the native package generators", async () => {
    // Resolve Expo's own pinned autolinker. The Android package is discovered separately from modules.
    const app = createRequire(import.meta.url);
    const expo = createRequire(app.resolve("expo/package.json"));
    const { queryAutolinkingModulesFromProjectAsync } = expo("expo-modules-autolinking/exports");
    const root = fileURLToPath(new URL("../../", import.meta.url));
    for (const platform of ["apple", "android"]) {
      const modules = await queryAutolinkingModulesFromProjectAsync(root, { platform });
      expect(modules).toContainEqual(expect.objectContaining({
        packageName: "@goat/mobile-pen-native",
        ...(platform === "apple"
          ? { appDelegateSubscribers: expect.arrayContaining(["GoatPenStartupSubscriber"]) }
          : { projects: expect.arrayContaining([expect.objectContaining({
              packages: expect.arrayContaining(["expo.modules.goatpen.GoatPenStartupPackage"]),
            })]) }),
      }));
    }
  });

  it("uses the pre-React subscriber and defers a silent iOS launch", () => {
    expect(JSON.parse(read("./expo-module.config.json")).apple.appDelegateSubscribers).toContain("GoatPenStartupSubscriber");
    expect(subscriber).toMatch(/willFinishLaunchingWithOptions[^]*applicationState != \.background \{ schedule\(\) \}/);
    expect(subscriber).toMatch(/applicationWillEnterForeground[^]*schedule\(\)/);
    expect(subscriber).toContain("DispatchQueue.global(qos: .utility).async(execute: work)");
  });

  it("is autolinkable on Android and schedules from the listener's onCreate, never from activity construction", () => {
    expect(activity).toContain("import expo.modules.core.interfaces.Package");
    // Expo calls createReactActivityLifecycleListeners inside MainActivity.<init>(), before attachBaseContext: any call
    // on activityContext there throws a NullPointerException (goat2-android-v0.1.0-beta.20261218.1 crashed on launch).
    const create = /override fun createReactActivityLifecycleListeners\(activityContext: Context\)[^=]*=\s*([^\n]*)/.exec(activity);
    expect(create?.[1]).toBe("listOf(PenRelayPreloadListener(penRelayStartup))");
    const code = activity.replace(/\/\*[^]*?\*\/|\/\/.*$/gm, "");
    expect(code.match(/activityContext/g)).toHaveLength(1);
    expect(code).toMatch(/class PenRelayPreloadListener[^]*override fun onCreate\(activity: Activity, savedInstanceState: Bundle\?\) \{\s*val app = activity\.applicationContext\s*startup\.schedule \{ work ->[^]*thread\([^]*shouldPreloadGoRelays\(linkedMetaData\(app\)\)[^]*work\(\)/);
    expect(activity).not.toContain("createApplicationLifecycleListeners");
  });

  it("installs a lazy owner before Go uses hints and leaves file opening to first use", () => {
    const swift = read("./ios/GoatPenModule.swift");
    const kotlin = read(android + "GoatPenModule.kt");
    // Expo creates GoatPen on every launch: module creation makes no Go call (mobile Pen L1-E). The owner is installed
    // right before the first Go hint use: each dial's node and the forget/clear exports.
    for (const source of [swift, kotlin]) {
      // Code only: the comments there explain where the install moved.
      const create = /OnCreate \{([^]*?)\n {4}\}/.exec(source)![1]!.replace(/\/\/.*$/gm, "");
      expect(create).not.toMatch(/Penbridge|GoatPenDirectHints|installDirectAddrOwner|ensureDirectAddrOwner/);
    }
    expect(swift).toMatch(/private func node\([^]*?ensureDirectAddrOwner\(\)[^]*?PenbridgeNodeWithDirectHints/);
    expect(swift).toMatch(/private func ensureDirectAddrOwner\(\) \{\s*GoatPenDirectHints\.installOnce\(\)/);
    expect(kotlin).toMatch(/fun target\([^]*?installDirectAddrOwner\(\)[^]*?Penbridge\.nodeWithDirectHints/);
    expect(kotlin).toMatch(/private fun installDirectAddrOwner\(\) \{\s*val context = checkNotNull\(appContext\.reactContext\)/);
    for (const name of ["forgetDirectAddrs", "clearDirectAddrs", "forgetDirectAddrsStoredBefore"]) {
      expect(asyncFunctions(kotlin).get(name)).toContain("installDirectAddrOwner()");
      expect(asyncFunctions(swift).get(name)).toContain("self.ensureDirectAddrOwner()");
    }
    for (const adapter of [read("./ios/GoatPenDirectHints.swift"), read(android + "GoatPenDirectHints.kt")]) {
      expect(adapter).toMatch(/[sS]etDirectAddrOwner/);
      expect(adapter).toContain("resolveForGo()");
      expect(adapter).not.toMatch(/[sS]etDirectAddrCacheFile/);
      expect(adapter).toContain("installOnce");
    }
  });

  it("shares one pure list loader per platform and keeps the peek memory-only", () => {
    for (const [hook, module] of [
      [subscriber, read("./ios/GoatPenModule.swift")],
      [activity, read(android + "GoatPenModule.kt")],
    ] as const) {
      expect(hook).toContain("penRelayStartup.peek()");
      expect(hook).not.toMatch(/GoatPenModule|DirectAddr|Discovery|Keychain|Preferences|openSocket|GoatPenRs/);
      expect(module).toMatch(/Function\("peekAllowedRelays"\)[^\n]*peekPenRelays\(\)/);
      expect(asyncFunctions(module).get("allowedRelays")).toContain("penRelayStartup.read()");
    }
  });

  it("never preloads Go's list at launch: every build links the Rust library (mobile Pen L3-A)", () => {
    expect(subscriber).toMatch(/private func schedule\(\) \{\s*guard PenRelayStartup\.shouldPreloadGoRelays\(Bundle\.main\.infoDictionary\) else \{ return \}/);
    expect(read("./ios/PenRelayStartup.swift")).toMatch(/static func shouldPreloadGoRelays\(_ info: \[String: Any\]\?\) -> Bool \{\s*false\s*\}/);
    expect(activity).toMatch(/thread\([^]*?if \(!shouldPreloadGoRelays\(linkedMetaData\(app\)\)\) return@thread[^]*?work\(\)/);
    expect(activity).toMatch(/fun shouldPreloadGoRelays\(linkedMetaData: String\?\): Boolean = false/);
    expect(activity).toContain('RS_LINKED_META_DATA = "si.goat.pen.rs_linked"');
    const plugin = read("../../plugins/withGoatPenRs.cjs");
    expect(plugin).toContain('INFO_PLIST_LINKED_KEY = "GoatPenRsLinked"');
    expect(plugin).toContain('MANIFEST_LINKED_KEY = "si.goat.pen.rs_linked"');
  });
});
