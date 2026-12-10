import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createTerminalRuntimeStore, MANUAL_TITLES_KEY, type TerminalNeedsYouEvent } from "./terminalRuntime";

function memoryStorage() {
  const data = new Map<string, string>();
  return { getItem: (k: string) => data.get(k) ?? null, setItem: (k: string, v: string) => { data.set(k, v); }, data };
}

let now = 1_000_000;
let focused = false;
function makeStore(storage = memoryStorage()) {
  const store = createTerminalRuntimeStore({ now: () => now, focusedAndVisible: () => focused, storage });
  const events: TerminalNeedsYouEvent[] = [];
  store.onNeedsYou((event) => events.push(event));
  return { store, events, storage };
}

beforeEach(() => { now = 1_000_000; focused = false; vi.useFakeTimers(); });
afterEach(() => { vi.useRealTimers(); });

describe("terminal runtime store", () => {
  it("rebuilds cwd and title from a history replay but never raises Needs-you from it", () => {
    const { store, events } = makeStore();
    store.output("t", "1", "\x1b]7;file://box/home/me/repo\x07\x1b]2;build\x07\x1b]9;old alert\x07", true);
    const runtime = store.get("t", "1");
    expect(runtime.cwd.liveCwd).toBe("/home/me/repo");
    expect(runtime.oscTitle).toBe("build");
    expect(runtime.everLive).toBe(true);
    expect(runtime.lastActivityAt).toBe(now);
    now += 60_000;
    store.output("t", "1", "", true);
    expect(store.get("t", "1").lastActivityAt).toBe(now - 60_000);
    expect(events).toEqual([]);
    store.output("t", "1", "\x1b]9;fresh alert\x07", false);
    expect(events.map((e) => e.text)).toEqual(["fresh alert"]);
    expect(store.get("t", "1").needsYou?.reason).toBe("notify");
  });

  it("keeps liveCwd when a nested ssh shell reports another host", () => {
    const { store } = makeStore();
    store.output("t", "1", "\x1b]7;file://box/home/me\x07", false);
    store.output("t", "1", "\x1b]7;file://prod/var/www\x07", false);
    expect(store.get("t", "1").cwd).toMatchObject({ liveCwd: "/home/me", foreign: true });
  });

  it("times commands from shell-integration marks and escalates only long ones, with the exit code", () => {
    const { store, events } = makeStore();
    store.output("t", "1", "\x1b]133;C\x07", false);
    expect(store.get("t", "1").commandRunning).toBe(true);
    now += 5_000;
    store.output("t", "1", "\x1b]133;D;0\x07", false);
    expect(events).toEqual([]);
    store.output("t", "1", "\x1b]133;C\x07", false);
    now += 20_000;
    store.output("t", "1", "\x1b]133;D;3\x07", false);
    expect(events.map((e) => [e.reason, e.text])).toEqual([["command_failed", "3"]]);
    expect(store.get("t", "1").commandRunning).toBe(false);
  });

  it("raises waiting-for-input after 3s of quiet on a whitelisted prompt, and not while the pane is focused", () => {
    const { store, events } = makeStore();
    store.output("t", "1", "Overwrite config? [y/N] ", false);
    now += 3_000;
    vi.advanceTimersByTime(3_000);
    expect(events.map((e) => e.reason)).toEqual(["waiting_input"]);
    focused = true;
    store.output("t", "2", "Password:", false);
    now += 3_000;
    vi.advanceTimersByTime(3_000);
    expect(events).toHaveLength(1);
  });

  it("records exits, honours mute and clears the dot", () => {
    const { store, events } = makeStore();
    store.output("t", "1", "x", false);
    store.status("t", "1", "exited", { exitCode: 2, signal: null });
    expect(store.get("t", "1")).toMatchObject({ status: "exited", exitCode: 2 });
    store.setMuted("t", "1", true);
    store.output("t", "1", "\x1b]9;hi\x07", false);
    expect(events).toEqual([]);
    store.setMuted("t", "1", false);
    now += 1;
    store.output("t", "1", "\x1b]9;hi again\x07", false);
    expect(store.get("t", "1").needsYou).not.toBeNull();
    store.clearNeedsYou("t", "1");
    expect(store.get("t", "1").needsYou).toBeNull();
  });

  it("persists a sticky manual title and clears it on an empty rename", () => {
    const storage = memoryStorage();
    const first = makeStore(storage).store;
    first.setManualTitle("t", "1", "  api   server ");
    expect(JSON.parse(storage.data.get(MANUAL_TITLES_KEY) ?? "{}")).toEqual({ "t\n1": "api server" });
    const reloaded = makeStore(storage).store;
    expect(reloaded.get("t", "1").manualTitle).toBe("api server");
    reloaded.setManualTitle("t", "1", "");
    expect(reloaded.get("t", "1").manualTitle).toBeNull();
  });

  it("keeps a bounded output tail for attach-last-lines", () => {
    const { store } = makeStore();
    store.output("t", "1", "a".repeat(40_000) + "END", false);
    expect(store.tail("t", "1").length).toBe(32 * 1024);
    expect(store.tail("t", "1").endsWith("END")).toBe(true);
  });
});
