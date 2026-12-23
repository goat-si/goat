// @vitest-environment jsdom
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { browserMemoryToneStore } from "./browserMemoryPressure";
import { browserWarmLimits, localMemoryTone, watchdogMemoryTone } from "./browserWarmSet";

type HostStatus = Parameters<typeof localMemoryTone>[0];

const hostMemory = (level: string): HostStatus => ({ pressure: { reasons: [{ signal: "memory", level }] } });

function fakeHostClient() {
  const watchers = new Set<(status: HostStatus) => void>();
  return {
    watchHostStatus: (cb: (status: HostStatus) => void) => {
      watchers.add(cb);
      return () => void watchers.delete(cb);
    },
    push: (status: HostStatus) => watchers.forEach((cb) => cb(status)),
    watchers,
  };
}

/** The desktop RPC bridge: events are pushed by hand, and the status call settles with `status`. */
function fakeDesktop(status: Promise<unknown> = Promise.resolve({ severity: "normal" })) {
  const listeners = new Set<(payload: unknown) => void>();
  const call = vi.fn((_method: string) => status);
  window.goat2Desktop = {
    platform: "darwin",
    revealWindow: async () => undefined,
    setNotificationBadge: async () => undefined,
    rpc: {
      call: <T = unknown>(method: string) => call(method) as Promise<T>,
      isConnected: () => true,
      subscribe: (topic, listener) => {
        expect(topic).toBe("memory:watchdog");
        listeners.add(listener);
        return () => void listeners.delete(listener);
      },
    },
  };
  return { call, listeners, watchdog: (severity: string) => listeners.forEach((listener) => listener({ severity, reason: "test" })) };
}

const stops: Array<() => void> = [];
function follow(client: Parameters<typeof browserMemoryToneStore>[0]) {
  const store = browserMemoryToneStore(client);
  const caps: number[] = [];
  stops.push(store.subscribe(() => caps.push(browserWarmLimits(store.getSnapshot()).softCap)));
  return { caps, cap: () => browserWarmLimits(store.getSnapshot()).softCap };
}
const settle = () => new Promise<void>((resolve) => queueMicrotask(() => queueMicrotask(resolve)));

beforeEach(() => {
  delete window.goat2Desktop;
});
afterEach(() => {
  for (const stop of stops.splice(0)) stop();
  delete window.goat2Desktop;
});

it("takes the warm limit from 3 to 1 to 0 and back to 3 with the desktop watchdog's level", async () => {
  const { watchdog, call } = fakeDesktop();
  const { caps, cap } = follow(fakeHostClient());
  await settle();
  expect(call).toHaveBeenCalledWith("memory.watchdogStatus");
  expect(cap()).toBe(3);
  watchdog("warning");
  watchdog("warning");
  watchdog("critical");
  watchdog("unknown level");
  watchdog("normal");
  expect(caps).toEqual([1, 0, 3]);
});

it("follows the watchdog without a host client too", async () => {
  const { watchdog, listeners } = fakeDesktop();
  const { caps } = follow(null);
  await settle();
  watchdog("critical");
  watchdog("normal");
  expect(caps).toEqual([0, 3]);
  for (const stop of stops.splice(0)) stop();
  expect(listeners.size).toBe(0);
});

it("keeps the worse of the host's and the watchdog's level", async () => {
  const { watchdog } = fakeDesktop();
  const host = fakeHostClient();
  const { caps } = follow(host);
  await settle();
  host.push(hostMemory("elevated"));
  watchdog("critical");
  watchdog("normal");
  host.push(hostMemory("ok"));
  expect(caps).toEqual([1, 0, 1, 3]);
});

it("asks for the level when it starts under pressure, and an event that came first wins", async () => {
  fakeDesktop(Promise.resolve({ severity: "critical", enabled: true }));
  const late = follow(fakeHostClient());
  await settle();
  expect(late.cap()).toBe(0);

  let answer: (status: unknown) => void = () => undefined;
  const { watchdog } = fakeDesktop(new Promise((resolve) => (answer = resolve)));
  const raced = follow(fakeHostClient());
  watchdog("normal");
  answer({ severity: "critical", enabled: true });
  await settle();
  expect(raced.cap()).toBe(3);
});

it("keeps working when the status call fails, and in a browser without the desktop bridge", async () => {
  const { watchdog } = fakeDesktop(Promise.reject(new Error("rpc_unavailable")));
  const { cap } = follow(fakeHostClient());
  await settle();
  watchdog("warning");
  expect(cap()).toBe(1);

  delete window.goat2Desktop;
  const host = fakeHostClient();
  const web = follow(host);
  host.push(hostMemory("critical"));
  expect(web.cap()).toBe(0);
});

it("tells every subscriber of one client, over one subscription", () => {
  const { listeners, watchdog } = fakeDesktop();
  const client = fakeHostClient();
  const first = follow(client);
  const second = follow(client);
  watchdog("warning");
  expect([first.caps, second.caps]).toEqual([[1], [1]]);
  expect([listeners.size, client.watchers.size]).toEqual([1, 1]);
});

it("reads only known watchdog levels", () => {
  expect(["normal", "warning", "critical"].map((severity) => watchdogMemoryTone({ severity }))).toEqual([null, "elevated", "critical"]);
  expect([null, undefined, {}, { severity: 3 }].map(watchdogMemoryTone)).toEqual([undefined, undefined, undefined, undefined]);
});
