// @vitest-environment jsdom
// The stage's cua.yield (Part 15 P15-4): each surface kind writes its host command in the same task as the person's
// event, routes to the surface's own machine or device host, and never marks the surface held before the host grants it.
import { afterEach, expect, it, vi } from "vitest";
import { cuaReleaseBrowserLease, cuaYield, type CuaYieldClient } from "./cuaYield.ts";
import { releaseDesktopThread, useDesktopHolds } from "./desktopHolds.ts";
import { reloadPersonHoldsForTests, usePersonHeldBrowserTabs } from "../browser/personHold.ts";
import { stopDeviceTarget } from "./surfaceStopControls.ts";
import type { PreviewCard } from "./PreviewSessionStack.tsx";

afterEach(() => {
  for (const threadId of Object.keys(useDesktopHolds.getState().held)) releaseDesktopThread(threadId, null, () => {});
  reloadPersonHoldsForTests();
});

const desktop: PreviewCard = { id: "d", threadId: "thread", target: "Notes", thread: "T", status: "working", kind: "desktop" };
const browser: PreviewCard = { id: "b", threadId: "thread", target: "example.com", thread: "T", status: "working", kind: "browser", tabId: "tab-1" };
const runtimeBrowser: PreviewCard = {
  ...browser,
  runtimeTabId: JSON.stringify(["goat2-local", "thread", null, "tab-1"]),
};
const studio = { nodeId: "node-studio", name: "Studio" };

function client(answer: unknown = { ok: true }) {
  const take = vi.fn((_input: unknown) => Promise.resolve(answer));
  const release = vi.fn((_input: unknown) => Promise.resolve({ ok: true }));
  return { take, release, value: { liveViewTakeControl: take, liveViewReleaseControl: release } as CuaYieldClient };
}

it("takes the desktop lease in the caller's task and marks the hold only after the host granted it", async () => {
  const { take, value } = client();
  const errors: unknown[] = [];
  const pending = cuaYield(desktop, value, (error) => errors.push(error));
  expect(take).toHaveBeenCalledWith({ threadId: "thread", surface: "desktop" });
  expect(useDesktopHolds.getState().held.thread).toBeUndefined();
  await expect(pending).resolves.toBe(true);
  expect(useDesktopHolds.getState().held.thread).toBe(true);
  expect(errors).toEqual([]);
});

it("routes a remote thread's desktop yield to that machine", async () => {
  const { take, value } = client();
  await cuaYield({ ...desktop, threadId: "node-studio:thread", machine: studio }, value, () => {});
  expect(take).toHaveBeenCalledWith({ threadId: "node-studio:thread", surface: "desktop", machine: studio });
});

it("never reads a refused desktop yield as held", async () => {
  const { value } = client({ ok: false, error: { message: "not allowed" } });
  const errors: unknown[] = [];
  await expect(cuaYield(desktop, value, (error) => errors.push(error))).resolves.toBe(false);
  expect(useDesktopHolds.getState().held.thread).toBeUndefined();
  expect(errors).toEqual(["not allowed"]);
});

it("takes the browser tab's lease on its machine and marks nothing held locally, granted or refused", async () => {
  const granted = client();
  await expect(cuaYield({ ...browser, machine: studio }, granted.value, () => {})).resolves.toBe(true);
  expect(granted.take).toHaveBeenCalledWith({ threadId: "thread", surface: "browser", tabId: "tab-1", machine: studio });
  const refused = client({ ok: false, error: { reason: "user_in_control" } });
  await expect(cuaYield(browser, refused.value, () => {})).resolves.toBe(false);
  expect(usePersonHeldBrowserTabs.getState().explicitTakeovers).toEqual({});
});

it("addresses the desktop browser host by the card's scoped runtime tab id", async () => {
  const { take, release, value } = client();
  await expect(cuaYield(runtimeBrowser, value, () => {})).resolves.toBe(true);
  expect(take).toHaveBeenCalledWith({ threadId: "thread", surface: "browser", tabId: runtimeBrowser.runtimeTabId });
  cuaReleaseBrowserLease(runtimeBrowser, value, () => {});
  expect(release).toHaveBeenCalledWith({ threadId: "thread", surface: "browser", tabId: runtimeBrowser.runtimeTabId });
});

it("releases the browser lease the stage took", () => {
  const { release, value } = client();
  cuaReleaseBrowserLease(browser, value, () => {});
  expect(release).toHaveBeenCalledWith({ threadId: "thread", surface: "browser", tabId: "tab-1" });
  cuaReleaseBrowserLease(desktop, value, () => {});
  expect(release).toHaveBeenCalledTimes(1);
});

it("pauses a device on its own device host", async () => {
  const pauseDevice = vi.fn(() => Promise.resolve({ ok: true }));
  const phone: PreviewCard = { id: "p", threadId: "thread", target: "iPhone", thread: "T", status: "working", kind: "device", deviceId: "UDID", deviceHostId: "studio-host", devicePlatform: "ios", devicePhysical: true };
  await expect(cuaYield(phone, null, () => {}, { pauseDevice })).resolves.toBe(true);
  expect(pauseDevice).toHaveBeenCalledWith({ deviceId: "UDID", hostId: "studio-host", platform: "ios", physical: true });
});

it("pauses a remote device host's physical iPhone through the hub with its host, a local one through the physical-iOS service", () => {
  const pausePhysicalIos = vi.fn(() => Promise.resolve({}));
  const pauseDevice = vi.fn(() => Promise.resolve({}));
  stopDeviceTarget({ deviceId: "UDID", hostId: "studio-host", platform: "ios", physical: true }, { pausePhysicalIos, pauseDevice } as never);
  expect(pauseDevice).toHaveBeenCalledWith({ deviceId: "UDID", hostId: "studio-host" }, expect.anything());
  expect(pausePhysicalIos).not.toHaveBeenCalled();
  stopDeviceTarget({ deviceId: "UDID", hostId: "local", platform: "ios", physical: true }, { pausePhysicalIos, pauseDevice } as never);
  expect(pausePhysicalIos).toHaveBeenCalledWith({ udid: "UDID" }, expect.anything());
});
