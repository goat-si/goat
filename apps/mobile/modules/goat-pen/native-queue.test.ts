import { readFileSync } from "node:fs";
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
  "allowedRelays",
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

describe("GoatPen native calls stay off Expo's shared AsyncFunction queue", () => {
  const platforms = [
    { name: "iOS", functions: asyncFunctions(read("./ios/GoatPenModule.swift")), offQueue: swiftRunsOffExpoQueue },
    {
      name: "Android",
      functions: asyncFunctions(read("./android/src/main/java/expo/modules/goatpen/GoatPenModule.kt")),
      offQueue: kotlinRunsOffExpoQueue,
    },
  ];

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
  }
});
