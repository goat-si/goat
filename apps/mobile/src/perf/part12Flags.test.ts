import { describe, expect, it, vi } from "vite-plus/test";

vi.mock("react-native", () => ({
  AppState: { currentState: "active", addEventListener: () => ({ remove: () => {} }) },
}));

import { createMemoryKvBackend } from "../persistence/hot-shell-store";
import {
  clearPart12Overrides,
  killPart12Flags,
  loadPart12Launch,
  part12FlagValues,
  readPart12Record,
  restorePart12Flags,
  setPart12FlagOverride,
  setPart12TraceAtLaunch,
  type Part12LaunchGuard,
} from "./part12Flags";

const SAFE = {
  "mobile.clientCore": "rn",
  "mobile.feedThread": "rn",
  "mobile.feedBot": "rn",
  "mobile.conversationCache": "off",
};

/** Part 12 Cut R4: every flag on with no override. */
const DEFAULTS = {
  "mobile.clientCore": "rust",
  "mobile.feedThread": "native",
  "mobile.feedBot": "native",
  "mobile.conversationCache": "on",
};

/** Settings -> Labs with every switch turned off: each flag stored on its safe value. */
function allOff(kv: ReturnType<typeof createMemoryKvBackend>) {
  for (const [name, value] of Object.entries(SAFE)) expect(setPart12FlagOverride(name, value, kv)).toBe(true);
}

/** A launch guard whose healthy moment the test chooses; launches that never call heal() stay pending. */
function guard(foreground = true) {
  const healers: Array<() => void> = [];
  const value: Part12LaunchGuard = { foreground, whenHealthy: (callback) => healers.push(callback) };
  return { value, heal: () => healers.splice(0).forEach((callback) => callback()) };
}

describe("Part 12 flags", () => {
  it("run every flag on its Cut R4 default with no record, a corrupt record or unknown values", () => {
    const kv = createMemoryKvBackend();
    expect(loadPart12Launch(kv, guard().value)).toEqual({ flags: DEFAULTS, source: "defaults", trace: false });
    // A default launch differs from the safe values, so the crash-loop guard counts it.
    expect(readPart12Record(kv).pendingLaunches).toBe(1);
    for (const raw of [
      "{",
      "[]",
      "null",
      JSON.stringify({
        overrides: {
          "mobile.clientCore": "swift",
          "mobile.unknown": "on",
          "mobile.fastWorkspaceNavigation": "on",
          "mobile.conversationPreparation": "on",
          "mobile.botStructuralTimeline": "structural",
          "mobile.incrementalChildIndex": "incremental",
        },
        pendingLaunches: -3,
        killed: "maybe",
      }),
    ]) {
      kv.setStringSync("goat.mobile.part12.v1", raw);
      expect(loadPart12Launch(kv, null)).toEqual({ flags: DEFAULTS, source: "defaults", trace: false });
    }
  });

  it("apply overrides at the next launch, never to the running one", () => {
    const kv = createMemoryKvBackend();
    const running = loadPart12Launch(kv, null);
    expect(setPart12FlagOverride("mobile.feedThread", "rn", kv)).toBe(true);
    expect(setPart12FlagOverride("mobile.feedThread", "fast", kv)).toBe(false);
    expect(setPart12FlagOverride("mobile.unknown", "on", kv)).toBe(false);
    expect(running.flags["mobile.feedThread"]).toBe("native");
    const next = loadPart12Launch(kv, null);
    expect(next.source).toBe("overrides");
    expect(next.flags).toEqual({ ...DEFAULTS, "mobile.feedThread": "rn" });
    setPart12FlagOverride("mobile.feedThread", null, kv);
    expect(loadPart12Launch(kv, null)).toMatchObject({ flags: DEFAULTS, source: "defaults" });
    // An override equal to the default runs like no override at all.
    setPart12FlagOverride("mobile.clientCore", "rust", kv);
    expect(loadPart12Launch(kv, null)).toMatchObject({ flags: DEFAULTS, source: "defaults" });
  });

  it("kill switch forces safe values until restored, keeping the overrides", () => {
    const kv = createMemoryKvBackend();
    setPart12FlagOverride("mobile.clientCore", "rust", kv);
    killPart12Flags(kv);
    expect(loadPart12Launch(kv, guard().value)).toEqual({ flags: SAFE, source: "manual", trace: false });
    restorePart12Flags(kv);
    expect(loadPart12Launch(kv, null).flags["mobile.clientCore"]).toBe("rust");
  });

  it("reverts to safe values after two launches in a row never proved healthy, clearing the streak", () => {
    const kv = createMemoryKvBackend();
    allOff(kv);
    setPart12FlagOverride("mobile.conversationCache", "on", kv);
    expect(loadPart12Launch(kv, guard().value).flags["mobile.conversationCache"]).toBe("on");
    expect(loadPart12Launch(kv, guard().value).flags["mobile.conversationCache"]).toBe("on");
    expect(readPart12Record(kv).pendingLaunches).toBe(2);
    expect(loadPart12Launch(kv, guard().value)).toEqual({ flags: SAFE, source: "crash-loop", trace: false });
    expect(readPart12Record(kv)).toMatchObject({ killed: "crash-loop", pendingLaunches: 0 });
    // A crash loop stays killed across launches until someone restores it.
    expect(loadPart12Launch(kv, guard().value).source).toBe("crash-loop");
    restorePart12Flags(kv);
    expect(loadPart12Launch(kv, guard().value).source).toBe("overrides");
  });

  it("a fresh install on the Cut R4 defaults still falls back to safe values after two unhealthy launches", () => {
    const kv = createMemoryKvBackend();
    expect(loadPart12Launch(kv, guard().value).flags).toEqual(DEFAULTS);
    expect(loadPart12Launch(kv, guard().value).flags).toEqual(DEFAULTS);
    expect(loadPart12Launch(kv, guard().value)).toEqual({ flags: SAFE, source: "crash-loop", trace: false });
    expect(readPart12Record(kv)).toEqual({ overrides: {}, killed: "crash-loop", pendingLaunches: 0, trace: false });
    clearPart12Overrides(kv);
    expect(loadPart12Launch(kv, guard().value)).toEqual({ flags: DEFAULTS, source: "defaults", trace: false });
  });

  it("a healthy launch clears the streak and keeps flag changes made meanwhile", () => {
    const kv = createMemoryKvBackend();
    allOff(kv);
    setPart12FlagOverride("mobile.feedBot", "native", kv);
    loadPart12Launch(kv, guard().value);
    const second = guard();
    loadPart12Launch(kv, second.value);
    setPart12FlagOverride("mobile.clientCore", "rust", kv);
    second.heal();
    expect(readPart12Record(kv)).toMatchObject({
      pendingLaunches: 0,
      overrides: { ...SAFE, "mobile.feedBot": "native", "mobile.clientCore": "rust" },
    });
    expect(loadPart12Launch(kv, guard().value).source).toBe("overrides");
  });

  it("never counts background launches, safe launches or launches without a guard", () => {
    const kv = createMemoryKvBackend();
    allOff(kv);
    loadPart12Launch(kv, guard().value);
    expect(readPart12Record(kv).pendingLaunches).toBe(0);
    setPart12FlagOverride("mobile.clientCore", "rust", kv);
    for (let launch = 0; launch < 3; launch += 1) {
      loadPart12Launch(kv, guard(false).value);
      loadPart12Launch(kv, null);
    }
    expect(readPart12Record(kv).pendingLaunches).toBe(0);
    expect(loadPart12Launch(kv, guard().value).flags["mobile.clientCore"]).toBe("rust");
  });

  it("a foreground launch on safe values ends a pending streak", () => {
    const kv = createMemoryKvBackend();
    loadPart12Launch(kv, guard().value);
    expect(readPart12Record(kv).pendingLaunches).toBe(1);
    allOff(kv);
    loadPart12Launch(kv, guard(false).value);
    expect(readPart12Record(kv).pendingLaunches).toBe(1);
    loadPart12Launch(kv, guard().value);
    expect(readPart12Record(kv).pendingLaunches).toBe(0);
    // A later crash of another flag starts a new streak instead of completing the old one.
    setPart12FlagOverride("mobile.clientCore", "rust", kv);
    expect(loadPart12Launch(kv, guard().value).source).toBe("overrides");
    expect(loadPart12Launch(kv, guard().value).source).toBe("overrides");
  });

  it("persists the trace-at-launch switch", () => {
    const kv = createMemoryKvBackend();
    setPart12TraceAtLaunch(true, kv);
    expect(loadPart12Launch(kv, null).trace).toBe(true);
    setPart12TraceAtLaunch(false, kv);
    expect(loadPart12Launch(kv, null).trace).toBe(false);
  });

  it("runs safe values instead of failing the launch when storage fails", () => {
    const unreadable = { getStringSync: () => { throw new Error("SQLITE_IOERR"); }, setStringSync: () => {} };
    expect(loadPart12Launch(unreadable, guard().value)).toEqual({ flags: SAFE, source: "storage-error", trace: false });

    // Readable but not writable: an experimental launch that cannot be counted runs safe values.
    const kv = createMemoryKvBackend();
    setPart12FlagOverride("mobile.clientCore", "rust", kv);
    const readOnly = { getStringSync: kv.getStringSync, setStringSync: () => { throw new Error("SQLITE_FULL"); } };
    expect(loadPart12Launch(readOnly, guard().value)).toEqual({ flags: SAFE, source: "storage-error", trace: false });
    // Without a guard nothing is written, so the override applies.
    expect(loadPart12Launch(readOnly, null).flags["mobile.clientCore"]).toBe("rust");
  });

  it("a failed healthy acknowledgement does not throw and leaves the launch pending", () => {
    const kv = createMemoryKvBackend();
    setPart12FlagOverride("mobile.feedThread", "native", kv);
    let failWrites = false;
    const flaky = {
      getStringSync: kv.getStringSync,
      setStringSync: (key: string, value: string) => {
        if (failWrites) throw new Error("SQLITE_BUSY");
        kv.setStringSync(key, value);
      },
    };
    const launch = guard();
    loadPart12Launch(flaky, launch.value);
    failWrites = true;
    expect(() => launch.heal()).not.toThrow();
    expect(readPart12Record(kv).pendingLaunches).toBe(1);
  });

  it("names each flag's safe and experimental value", () => {
    expect(part12FlagValues("mobile.feedThread")).toEqual(["rn", "native"]);
    expect(part12FlagValues("mobile.conversationCache")).toEqual(["off", "on"]);
    for (const [name, safe] of Object.entries(SAFE)) {
      expect(part12FlagValues(name as keyof typeof SAFE)[0]).toBe(safe);
    }
  });

  it("reset (Settings -> Labs) restores the defaults, clearing every override, a crash-loop kill and the streak, keeping tracing", () => {
    const kv = createMemoryKvBackend();
    setPart12FlagOverride("mobile.feedThread", "rn", kv);
    setPart12FlagOverride("mobile.conversationCache", "off", kv);
    setPart12TraceAtLaunch(true, kv);
    // Two launches that never proved healthy: the third writes the crash-loop kill.
    loadPart12Launch(kv, guard().value);
    loadPart12Launch(kv, guard().value);
    expect(loadPart12Launch(kv, guard().value).source).toBe("crash-loop");
    expect(readPart12Record(kv).killed).toBe("crash-loop");

    clearPart12Overrides(kv);
    expect(readPart12Record(kv)).toEqual({ overrides: {}, killed: null, pendingLaunches: 0, trace: true });
    expect(loadPart12Launch(kv, guard().value)).toEqual({ flags: DEFAULTS, source: "defaults", trace: true });

    // A manual kill is lifted too, and an empty record stays empty.
    killPart12Flags(kv);
    clearPart12Overrides(kv);
    expect(readPart12Record(kv).killed).toBeNull();
  });
});
