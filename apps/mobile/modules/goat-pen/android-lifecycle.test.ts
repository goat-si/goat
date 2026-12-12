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

// The Android lifecycle wiring of GoatPen that plain JVM tests cannot reach (LanDiscoveryCoreTest and
// BackgroundQuiesceTest cover the logic): React Native pauses JS timers with the host, so the native background marks
// must match the JS release deadlines, and module startup must not run Go or disk work on the creating thread.
const KOTLIN = "./android/src/main/java/expo/modules/goatpen/";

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

  it("marks the background at the JS release deadlines", () => {
    const quiesce = read(KOTLIN + "BackgroundQuiesce.kt");
    const constant = (name: string) =>
      Number(new RegExp("const val " + name + " = ([0-9_]+)L").exec(quiesce)![1]!.replaceAll("_", ""));
    expect(constant("PEER_RELEASE_MS")).toBe(MOBILE_BACKGROUND_PEER_RELEASE_MS);
    expect(constant("DIRECT_CLOSE_MS")).toBe(DIRECT_SOCKET_BACKGROUND_CLOSE_MS);
  });

  it("arms the marks and pauses LAN discovery on host pause, and undoes both on resume", () => {
    expect(module).toMatch(/Events\([^)]*"onBackgroundQuiesce"/);
    expect(module).toMatch(/Events\([^)]*"onLanCandidateResolved"/);
    const background = block(module, "OnActivityEntersBackground {");
    expect(background).toContain("backgroundQuiesce.background()");
    expect(background).toContain("lanDiscovery?.pause()");
    const foreground = block(module, "OnActivityEntersForeground {");
    expect(foreground).toContain("backgroundQuiesce.foreground()");
    expect(foreground).toContain("lanDiscovery?.resume()");
    expect(block(module, "OnDestroy {")).toContain("backgroundQuiesce.destroy()");
  });

  it("runs module startup off the creating thread and stops discovery only after it", () => {
    const create = block(module, "OnCreate {");
    // Everything OnCreate does sits inside the one lifecycle task.
    expect(create.trim().startsWith("lifecycleExecutor.execute {")).toBe(true);
    expect(create.trim().endsWith("}")).toBe(true);
    expect(module).toContain("private val lifecycleExecutor = Executors.newSingleThreadExecutor()");
    const destroy = block(module, "OnDestroy {");
    const teardown = block(destroy, "lifecycleExecutor.execute {");
    expect(teardown).toContain("lanDiscovery?.stop()");
    expect(teardown).toContain("networkPath?.stop()");
    expect(destroy.indexOf("lifecycleExecutor.execute {")).toBeLessThan(destroy.indexOf("lifecycleExecutor.shutdown()"));
  });

  it("feeds network changes to LAN discovery and reports its status off Expo's queue", () => {
    expect(block(module, "networkPath?.start {")).toContain("lanDiscovery?.networkChanged(summary)");
    expect(block(module, 'AsyncFunction("lanDiscoveryStatus")')).toContain("offModuleQueue(promise");
  });

  it("reads LAN discovery's preferences and NsdManager on the discovery thread only", () => {
    const discovery = read(KOTLIN + "PenLanDiscovery.kt");
    expect(discovery).toMatch(/private val prefs by lazy \{ app\.getSharedPreferences/);
    expect(discovery).toMatch(/private val nsd by lazy \{/);
    expect(discovery.match(/getSharedPreferences/g)).toHaveLength(1);
    // Dials read a published snapshot: nothing waits for the discovery thread.
    expect(discovery).toMatch(/fun candidates\(nodeId: String\): String = published\.candidates\(nodeId\)/);
    expect(discovery).not.toMatch(/\.get\(|submit\(/);
  });

  it("feeds the process lifecycle to NativeSuspension from the main thread and stops on destroy (P12-15)", () => {
    const observer = block(module, "private val suspensionObserver = LifecycleEventObserver { _, event ->");
    expect(observer).toContain("Lifecycle.Event.ON_START -> NativeSuspension.shared.willEnterForeground()");
    expect(observer).toContain("Lifecycle.Event.ON_RESUME -> NativeSuspension.shared.didBecomeActive()");
    expect(observer).toContain("Lifecycle.Event.ON_PAUSE -> NativeSuspension.shared.willResignActive()");
    expect(observer).toContain("Lifecycle.Event.ON_STOP -> NativeSuspension.shared.didEnterBackground()");
    // Observers are added on the main thread, never after OnDestroy, and removed by it.
    expect(block(module, "OnCreate {")).toContain(
      "mainHandler.post { if (!isDestroyed()) ProcessLifecycleOwner.get().lifecycle.addObserver(suspensionObserver) }",
    );
    expect(block(module, "OnDestroy {")).toContain(
      "mainHandler.post { ProcessLifecycleOwner.get().lifecycle.removeObserver(suspensionObserver) }",
    );
    // The hooks only record the state; participants run on NativeSuspension's own thread, each call guarded so a
    // participant that throws never stops it.
    const suspension = read(KOTLIN + "NativeSuspension.kt");
    expect(block(suspension, "private fun dispatch(")).toContain(
      "executor.execute { current.forEach { participant -> guarded(what) { call(participant) } } }",
    );
    // A participant is caught up inside register, before it can run any work.
    expect(block(suspension, "fun register(participant: SuspensionParticipant)")).toContain(
      'AppLifecycleState.BACKGROUND -> guarded("didEnterBackground") { participant.didEnterBackground() }',
    );
    // The same lifecycle-process version the app already resolves through goat-agent-notifications.
    const dependency = "androidx.lifecycle:lifecycle-process:2.9.3";
    expect(read("./android/build.gradle")).toContain(dependency);
    expect(read("../goat-agent-notifications/android/build.gradle")).toContain(dependency);
  });
});
