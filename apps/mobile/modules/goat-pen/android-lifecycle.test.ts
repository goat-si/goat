import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vite-plus/test";

import { DIRECT_SOCKET_BACKGROUND_CLOSE_MS } from "../../src/connection/mobile-socket-governor";

// Mirrors one-hop-demand-loop.ts; read from source so this test does not load the connection runtime.
const MOBILE_BACKGROUND_PEER_RELEASE_MS = Number(
  /export const MOBILE_BACKGROUND_PEER_RELEASE_MS = ([0-9_]+);/
    .exec(read("../../src/connection/one-hop-demand-loop.ts"))![1]!
    .replaceAll("_", ""),
);

// The Android lifecycle wiring of the Pen network signals that plain JVM tests cannot reach (LanDiscoveryCoreTest and
// BackgroundQuiesceTest cover the logic): React Native pauses JS timers with the host, so the native background marks
// must match the JS release deadlines, and module startup must not run Go or disk work on the creating thread. Since
// mobile Pen L1-E the Go-free shell (goat-native-controls PenShell and GoatPenShellModule) owns LAN discovery, the
// network path and the marks; GoatPen forwards their legacy events and makes no Go call when Expo creates it.
const KOTLIN = "./android/src/main/java/expo/modules/goatpen/";
const SHELL = "../goat-native-controls/android/src/main/java/expo/modules/goatnativecontrols/";

function read(relative: string): string {
  return readFileSync(fileURLToPath(new URL(relative, import.meta.url)), "utf8");
}

/** The body of a DSL block such as `OnCreate {`, by brace matching. */
function block(source: string, opener: string): string {
  const start = source.indexOf(opener);
  expect(start, opener).toBeGreaterThanOrEqual(0);
  let depth = 0;
  for (let index = source.indexOf("{", start); index < source.length; index += 1) {
    if (source[index] === "{") depth += 1;
    if (source[index] === "}" && --depth === 0) return source.slice(source.indexOf("{", start) + 1, index);
  }
  throw new Error("unbalanced " + opener);
}

describe("GoatPen Android lifecycle", () => {
  const module = read(KOTLIN + "GoatPenModule.kt");
  const shell = read(SHELL + "PenShell.kt");
  const shellModule = read(SHELL + "GoatPenShellModule.kt");

  it("marks the background at the JS release deadlines", () => {
    const quiesce = read("../goat-native-controls/android/src/main/java/expo/modules/goatnativecontrols/BackgroundQuiesce.kt");
    const constant = (name: string) =>
      Number(new RegExp("const val " + name + " = ([0-9_]+)L").exec(quiesce)![1]!.replaceAll("_", ""));
    expect(constant("PEER_RELEASE_MS")).toBe(MOBILE_BACKGROUND_PEER_RELEASE_MS);
    expect(constant("DIRECT_CLOSE_MS")).toBe(DIRECT_SOCKET_BACKGROUND_CLOSE_MS);
  });

  it("arms the marks and pauses LAN discovery on host pause, and undoes both on resume", () => {
    // One scheduler and one browser per process, driven by the shell module only.
    expect(block(shellModule, "OnActivityEntersBackground {")).toContain("PenShell.background()");
    expect(block(shellModule, "OnActivityEntersForeground {")).toContain("PenShell.foreground()");
    const background = block(shell, "fun background() {");
    expect(background).toContain("quiesce.background()");
    expect(background).toContain("lan?.pause()");
    const foreground = block(shell, "fun foreground() {");
    expect(foreground).toContain("quiesce.foreground()");
    expect(foreground).toContain("lan?.resume()");
    expect(module).not.toContain("OnActivityEntersBackground");
    expect(module).not.toContain("BackgroundQuiesce(");
    // The shell's own events for new JS, GoatPen's legacy names (forwarded from the shell) for older JS.
    expect(shellModule).toMatch(/Events\([^)]*"onPenShellBackgroundQuiesce"/);
    expect(module).toMatch(/Events\([^)]*"onBackgroundQuiesce"/);
    expect(module).toMatch(/Events\([^)]*"onLanCandidateResolved"/);
    expect(block(module, "OnCreate {")).toContain("PenShell.quiesceEvents.add");
  });

  it("runs shell startup off the creating thread, makes no Go call at module creation and never stops the shared shell", () => {
    const start = block(shell, "fun start(context: Context) {");
    const task = block(start, "lifecycle.execute {");
    expect(task).toContain("discovery.startIfUsedBefore()");
    expect(task).toContain("monitor.start {");
    expect(shell).toMatch(/private val lifecycle = Executors\.newSingleThreadExecutor/);
    // Expo creates GoatPen on every launch: its OnCreate subscribes to the shell and touches no Go.
    const create = block(module, "OnCreate {");
    expect(create).toContain("PenShell.start(it)");
    expect(create).not.toMatch(/Penbridge|Mobile\.|installDirectAddrOwner|GoatPenDirectHints/);
    for (const source of [module, shellModule]) {
      const destroy = block(source, "OnDestroy {");
      expect(destroy).not.toMatch(/(?:lan|discovery|networkPath|monitor|PenShell)\??\.stop\(\)/);
      expect(destroy).toMatch(/pathEvents\.remove\(path\)[^]*lanEvents\.remove\(lan\)[^]*quiesceEvents\.remove\(quiesce\)/);
    }
  });

  it("feeds network changes to LAN discovery and reports its status off Expo's queue", () => {
    expect(block(shell, "monitor.start {")).toContain("discovery.networkChanged(summary)");
    expect(block(module, 'AsyncFunction("lanDiscoveryStatus")')).toContain("offModuleQueue(promise");
    expect(shellModule).toMatch(/AsyncFunction\("lanDiscoveryStatus"\)[^\n]*\.runOnQueue\(shellScope\)/);
  });

  it("reads LAN discovery's preferences and NsdManager on the discovery thread only", () => {
    const discovery = read(SHELL + "PenLanDiscovery.kt");
    expect(discovery).toMatch(/private val prefs by lazy \{ app\.getSharedPreferences/);
    expect(discovery).toMatch(/private val nsd by lazy \{/);
    expect(discovery.match(/getSharedPreferences/g)).toHaveLength(1);
    // Dials read a published snapshot: nothing waits for the discovery thread.
    expect(discovery).toMatch(/fun candidates\(nodeId: String\): String = published\.candidates\(nodeId\)/);
    expect(discovery).not.toMatch(/\.get\(|submit\(/);
  });

  it("leaves process lifecycle ownership to the shared native controls", () => {
    expect(module).not.toContain("ProcessLifecycleOwner");
    expect(read("./android/build.gradle")).not.toContain("androidx.lifecycle:lifecycle-process");
    expect(read("./android/build.gradle")).toContain("implementation project(':goat-native-controls')");
  });
});
