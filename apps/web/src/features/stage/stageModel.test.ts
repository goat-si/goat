// Stage Mode pure logic (Part 15 P15-4): who owns a running device, the action timeline and keystroke chip from the
// host-sanitised screen receipts, AppLock's key and surface rules.
import type { LogLine, TurnItem } from "@goat2/contracts-rs";
import { describe, expect, it } from "vitest";
import {
  STAGE_SURFACE_SHARE,
  formatStageShortcut,
  pickStageSurface,
  stageActionRows,
  stageDeviceOwnership,
  stageKeyYields,
  stageKeystroke,
  stageSurfaceYields,
} from "./stageModel.ts";
import type { StageSurface } from "./stageTypes.ts";

const sim = { hostId: "local", id: "SIM-1", name: "iPhone 17", platform: "ios" as const, physical: false, booted: true };
const avd = { hostId: "local", id: "emulator-5554", name: "goat-dev", platform: "android" as const, physical: false, booted: true };

describe("stageDeviceOwnership mirrors the host's is_booted_by_goat", () => {
  it("calls a running simulator GOAT did not boot the person's", () => {
    expect(stageDeviceOwnership(sim, { bootedBy: [], bootingDevices: [] })).toBe("bootedByYou");
    expect(stageDeviceOwnership(sim, {})).toBe("bootedByYou");
  });
  it("gives no badge to a simulator GOAT booted, by id on the same host", () => {
    expect(stageDeviceOwnership(sim, { bootedBy: [{ hostId: "local", deviceId: "SIM-1", deviceName: "iPhone 17", threadId: "t" }] } as never)).toBeNull();
  });
  it("matches a GOAT-booted Android emulator by its AVD name when the serial changed, never a simulator by name", () => {
    const record = { hostId: "local", deviceId: "emulator-5556", deviceName: "goat-dev", threadId: "t" };
    expect(stageDeviceOwnership(avd, { bootedBy: [record] } as never)).toBeNull();
    const sameNameSim = { ...record, deviceId: "SIM-OTHER", deviceName: "iPhone 17" };
    expect(stageDeviceOwnership(sim, { bootedBy: [sameNameSim] } as never)).toBe("bootedByYou");
  });
  it("does not match a record of another host", () => {
    expect(stageDeviceOwnership(sim, { bootedBy: [{ hostId: "studio", deviceId: "SIM-1", deviceName: "iPhone 17", threadId: "t" }] } as never)).toBe("bootedByYou");
  });
  it("gives no badge while GOAT is booting the device or when it is not running", () => {
    expect(stageDeviceOwnership(sim, { bootingDevices: [{ ...sim, threadId: "t" }] } as never)).toBeNull();
    expect(stageDeviceOwnership({ ...sim, booted: false }, {})).toBeNull();
    expect(stageDeviceOwnership(undefined, {})).toBeNull();
  });
  it("calls a physical phone the person's own device", () => {
    expect(stageDeviceOwnership({ ...sim, physical: true }, { bootedBy: [] })).toBe("yourDevice");
  });
});

function screenRun(id: string, calls: ReadonlyArray<Record<string, unknown>>, runId = "run"): TurnItem {
  return { id, runId, status: "completed", type: "dynamic_tool", toolName: "goat_screen_run", outputMeta: { screenRun: { calls } } } as unknown as TurnItem;
}
const completed = (item: TurnItem): LogLine => ({ type: "item.completed", seq: 1, at: "2026-12-12T00:00:00Z", runId: "run", engineLocator: null, item }) as unknown as LogLine;
const call = (method: string, verb: string, extra: Record<string, unknown> = {}) => ({ method, verb, outcome: "confirmed", durationMs: 5, ...extra });

describe("stageActionRows", () => {
  it("lists every receipt of finished screen cells in order, with subject, press_key chord and failures", () => {
    const rows = stageActionRows([
      completed(screenRun("a", [call("click", "click", { subject: { kind: "app", label: "Notes" } }), call("press_key", "press key", { shortcut: "cmd+s" })])),
      completed(screenRun("b", [call("type_text", "type", { outcome: "refused", shortcut: "should not show" })])),
    ]);
    expect(rows.map((row) => [row.method, row.subject, row.shortcut, row.state])).toEqual([
      ["click", "Notes", null, "done"],
      ["press_key", null, "cmd+s", "done"],
      ["type_text", null, null, "failed"],
    ]);
  });
  it("ignores other tools and adds a running cell's receipts as running last", () => {
    const other = { id: "x", runId: "run", type: "dynamic_tool", toolName: "goat_thread_send", outputMeta: {} } as unknown as TurnItem;
    const rows = stageActionRows([completed(other)], { live: screenRun("live", [call("click", "click"), call("scroll", "scroll")]) });
    expect(rows.map((row) => [row.method, row.state])).toEqual([["click", "done"], ["scroll", "running"]]);
  });
  it("keeps the newest rows within the limit", () => {
    const many = Array.from({ length: 5 }, (_, i) => completed(screenRun("c" + i, [call("click", "click")])));
    expect(stageActionRows(many, {}, 3).map((row) => row.key)).toEqual(["run/c2/0", "run/c3/0", "run/c4/0"]);
  });
});

describe("stageKeystroke", () => {
  const rows = (calls: ReadonlyArray<Record<string, unknown>>) => stageActionRows([completed(screenRun("k", calls))]);
  it("shows the newest press_key chord as keys and typing without its text", () => {
    expect(stageKeystroke(rows([call("click", "click"), call("press_key", "press key", { shortcut: "cmd+shift+s" })]))).toEqual({ kind: "shortcut", text: "⌘⇧S" });
    expect(stageKeystroke(rows([call("type_text", "type")]))).toEqual({ kind: "typing" });
  });
  it("shows nothing after a click, a failed key or no action", () => {
    expect(stageKeystroke(rows([call("press_key", "press key", { shortcut: "Enter" }), call("click", "click")]))).toBeNull();
    expect(stageKeystroke(rows([call("press_key", "press key", { shortcut: "Enter", outcome: "failed" })]))).toBeNull();
    expect(stageKeystroke([])).toBeNull();
  });
  it("formats named keys and arrows", () => {
    expect(formatStageShortcut("Return")).toBe("Enter");
    expect(formatStageShortcut("ctrl+Left")).toBe("⌃←");
    expect(formatStageShortcut("Tab")).toBe("Tab");
  });
});

describe("AppLock rules", () => {
  const key = (key: string, mods: Partial<Record<"metaKey" | "ctrlKey" | "altKey", boolean>> = {}) => ({ key, metaKey: false, ctrlKey: false, altKey: false, isComposing: false, ...mods });
  it("yields on printable, editing and IME keys", () => {
    for (const k of ["a", "Z", " ", "1", "Enter", "Backspace", "ArrowLeft", "Process"]) expect(stageKeyYields(key(k))).toBe(true);
    expect(stageKeyYields({ ...key("Unidentified"), isComposing: true })).toBe(true);
  });
  it("leaves app shortcuts, focus moves, Escape and lone modifiers alone", () => {
    expect(stageKeyYields(key("k", { metaKey: true }))).toBe(false);
    expect(stageKeyYields(key("c", { ctrlKey: true }))).toBe(false);
    expect(stageKeyYields(key("a", { altKey: true }))).toBe(false);
    for (const k of ["Tab", "Escape", "Shift", "Meta", "Control", "Alt", "F5"]) expect(stageKeyYields(key(k))).toBe(false);
  });
  const surface = (status: StageSurface["status"], yielded = false): StageSurface => ({ id: status, kind: "desktop", title: "Notes", status, yielded, yieldMode: "hold" });
  it("yields only a surface the agent drives, with AppLock on and no yield pending", () => {
    expect(stageSurfaceYields(surface("working"), true, false)).toBe(true);
    expect(stageSurfaceYields(surface("waiting"), true, false)).toBe(true);
    expect(stageSurfaceYields(surface("working"), false, false)).toBe(false);
    expect(stageSurfaceYields(surface("working"), true, true)).toBe(false);
    expect(stageSurfaceYields(surface("paused", true), true, false)).toBe(false);
    expect(stageSurfaceYields(surface("stopped"), true, false)).toBe(false);
    expect(stageSurfaceYields(null, true, false)).toBe(false);
  });
  it("never sends cua.yield for a co-driven physical phone: the host yields on the person's own touch", () => {
    expect(stageSurfaceYields({ ...surface("working"), kind: "device", yieldMode: "codrive" }, true, false)).toBe(false);
  });
  it("keeps the chosen surface, else shows the first one the agent works on", () => {
    const list = [surface("stopped"), surface("working"), surface("waiting")];
    expect(pickStageSurface(list, "waiting")?.id).toBe("waiting");
    expect(pickStageSurface(list, "gone")?.id).toBe("working");
    expect(pickStageSurface([surface("stopped")], null)?.id).toBe("stopped");
    expect(pickStageSurface([], null)).toBeNull();
  });
  it("keeps a surface the person picked, even stopped, and hands a stopped unpicked preference off to the agent's surface", () => {
    const list = [surface("stopped"), surface("working")];
    expect(pickStageSurface(list, "stopped")?.id).toBe("stopped");
    expect(pickStageSurface(list, "stopped", true)?.id).toBe("stopped");
    expect(pickStageSurface(list, "stopped", false)?.id).toBe("working");
    // A held (yielded) or lone stopped preference stays.
    expect(pickStageSurface([surface("stopped", true), surface("working")], "stopped", false)?.id).toBe("stopped");
    expect(pickStageSurface([surface("stopped"), surface("paused")], "stopped", false)?.id).toBe("stopped");
    expect(pickStageSurface([surface("paused"), surface("working")], "paused", false)?.id).toBe("paused");
  });
  it("splits the main well 38 / 62", () => {
    expect(STAGE_SURFACE_SHARE).toBe(0.62);
  });
});
