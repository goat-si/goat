// @vitest-environment jsdom
// The subscribe function a row hands React is cached: the same one means React keeps its subscription, a new one means it
// subscribes again and reads the host again. So the cache may forget only what no row uses.
import { ProjectId } from "@goat2/contracts";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

const subscribers = vi.hoisted(() => ({ last: null as unknown }));
vi.mock("react", async (importOriginal) => {
  const actual = await importOriginal<typeof import("react")>();
  const useSyncExternalStore: typeof actual.useSyncExternalStore = (subscribe, ...rest) => {
    subscribers.last = subscribe;
    return actual.useSyncExternalStore(subscribe, ...rest);
  };
  return { ...actual, useSyncExternalStore };
});

import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { installForgePort, type ForgePort } from "../forge/forgePort";
import { noteIdleReclaimCandidate } from "../lib/idleMemoryReclaim";
import { installPalettePort, type PaletteHostPort } from "../palette/palettePort";
import { MAX_CACHED_PULL_REQUEST_SUBSCRIBERS as LIMIT, resetPullRequestObservationsForTests, useSharedPullRequestSummary } from "./pullRequests";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const stopped = vi.fn();
const read = vi.fn(async () => { throw new Error("offline"); });
const seen = new Map<number, unknown>();
let root: Root;

function Row({ number, live }: { readonly number: number; readonly live: boolean }) {
  useSharedPullRequestSummary(GOAT2_ENVIRONMENT_ID, { projectId: ProjectId.make("forge"), host: "github.com", repository: "goat-si/goat", number }, live);
  seen.set(number, subscribers.last);
  return null;
}
const show = (from: number, count: number, live = true) => act(async () => {
  root.render(<>{Array.from({ length: count }, (_, i) => <Row key={from + i} number={from + i} live={live} />)}</>);
});
/** Whether showing the row again hands React the function it got before. */
async function remembered(number: number, live = true): Promise<boolean> {
  const before = seen.get(number);
  await show(number, 1, live);
  return seen.get(number) === before;
}

beforeEach(() => {
  resetPullRequestObservationsForTests();
  installPalettePort({ cwd: "/repo" } as unknown as PaletteHostPort);
  installForgePort({
    isEnabled: () => true, getVersion: () => 1, subscribe: () => () => {}, getPullRequest: read, subscribePullRequest: () => stopped,
  } as unknown as ForgePort);
  root = createRoot(document.createElement("div"));
});
afterEach(async () => {
  await act(async () => root.unmount());
  installForgePort(null);
  installPalettePort(null);
  vi.clearAllMocks();
  seen.clear();
});

it("keeps every row on screen subscribed, however many there are, and forgets the oldest once they are gone", async () => {
  await show(1, LIMIT + 40);
  const first = new Map(seen);
  noteIdleReclaimCandidate("memory-watchdog");
  await show(1, LIMIT + 40);
  expect(seen).toEqual(first);
  expect(read).toHaveBeenCalledTimes(LIMIT + 40);
  expect(stopped).not.toHaveBeenCalled();
  // One new row alone: the others stop their watches, and the cache is over its limit no longer.
  await show(5000, 1);
  expect(stopped).toHaveBeenCalledTimes(LIMIT + 40);
  await show(5001, 1);
  expect(await remembered(LIMIT + 40)).toBe(true);
  expect(await remembered(1)).toBe(false);
});

it("forgets rows that are gone on a deep reclaim pass, watched or only read from the cache", async () => {
  for (const live of [true, false]) {
    for (const reason of ["window-hidden", "memory-watchdog"] as const) {
      await show(1, 2, live);
      await show(3, 1, live);
      noteIdleReclaimCandidate("thread-switch");
      expect(await remembered(1, live)).toBe(true);
      await show(3, 1, live);
      noteIdleReclaimCandidate(reason);
      expect(await remembered(3, live)).toBe(true);
      expect(await remembered(2, live)).toBe(false);
    }
  }
});
