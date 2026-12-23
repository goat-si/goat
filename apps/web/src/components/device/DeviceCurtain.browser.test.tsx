// Real Chromium, light and dark: a held back picture reads as a calm status, and snapshot mode offers live video.
import "../../app.css";
import "../../index.css";
import "../../lift-entry.css";
import { DeviceHostId, DeviceId, EnvironmentId } from "@goat2/contracts";
import { Atom } from "effect/reactivity";
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { page } from "vitest/browser";

import { AppAtomRegistryProvider } from "../../rpc/atomRegistry";
import { setWebLocaleForTest } from "../../i18n/index";
import type { DeviceStreamState } from "./deviceStreamSession";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const mock = vi.hoisted(() => ({ session: null as unknown }));
vi.mock("./deviceStreamSession", async (importOriginal) => ({
  ...(await importOriginal<typeof import("./deviceStreamSession")>()),
  deviceStreamSessionAtom: () => Atom.make(() => mock.session),
}));
vi.mock("~/state/device", async (importOriginal) => ({
  ...(await importOriginal<typeof import("~/state/device")>()),
  useDeviceHubAccess: () => ({ httpBase: "http://h", wsBase: "ws://h", query: {}, credentials: false }),
}));

const { V1Boundary } = await import("../../V1Boundary");
const { DeviceStreamView } = await import("./DeviceStreamView");
const { IDLE_DEVICE_STREAM_STATE } = await import("./deviceStreamSession");

function phoneScreen(): HTMLCanvasElement {
  const canvas = document.createElement("canvas");
  canvas.width = 834;
  canvas.height = 1194;
  canvas.style.cssText = "display:block;width:100%;height:100%";
  const ctx = canvas.getContext("2d");
  if (!ctx) throw new Error("no 2d context");
  ctx.fillStyle = "#26364f";
  ctx.fillRect(0, 0, 834, 1194);
  ctx.fillStyle = "#ffffff";
  for (let i = 0; i < 20; i++) ctx.fillRect(110 + (i % 4) * 170, 170 + Math.floor(i / 4) * 180, 100, 100);
  return canvas;
}

async function show(theme: "light" | "dark", locale: "en" | "ko", state: Partial<DeviceStreamState>) {
  await page.viewport(620, 720);
  document.documentElement.classList.toggle("dark", theme === "dark");
  document.documentElement.style.colorScheme = theme;
  document.documentElement.lang = locale;
  setWebLocaleForTest(locale);
  mock.session = {
    stream: { start() {}, stop() {}, setMjpegImage() {}, sendTouch() {}, sendKey() {}, sendText() {} },
    canvas: phoneScreen(),
    setFrameListener() {},
    setDirectFrameSink() {},
    setControlRejectedListener() {},
    markPhoneUnavailable() {},
    reconnect() {},
    retryLiveVideo() {},
    state: { ...IDLE_DEVICE_STREAM_STATE, input: { connected: true }, ...state },
  };
  const host = document.createElement("div");
  host.className = "bg-background";
  host.style.cssText = "width:620px;height:720px";
  document.body.replaceChildren(host);
  const root = createRoot(host);
  await act(async () =>
    root.render(
      createElement(
        AppAtomRegistryProvider,
        null,
        createElement(
          V1Boundary,
          { style: { width: "100%", height: "100%", display: "flex", flexDirection: "column" } },
          createElement(DeviceStreamView, {
            environmentId: EnvironmentId.make("goat2-local"),
            platform: "ios",
            physical: true,
            deviceId: DeviceId.make("PREVIEW"),
            deviceName: "iPad",
            hostId: DeviceHostId.make("local"),
            visible: true,
          }),
        ),
      ),
    ),
  );
  return { host, close: () => act(async () => root.unmount()) };
}

for (const theme of ["light", "dark"] as const) {
  it(theme + ": a held back picture is a calm status that fits its panel", async () => {
    for (const locale of ["en", "ko"] as const) {
      const view = await show(theme, locale, { status: "connecting", curtain: "lock_unknown" });
      const curtain = view.host.querySelector<HTMLElement>("[data-device-curtain]");
      expect(curtain?.closest('[role="status"]')).not.toBeNull();
      // It covers the whole picture, and its text stays inside.
      const cover = curtain!.closest('[role="status"]')!.getBoundingClientRect();
      const panel = view.host.getBoundingClientRect();
      expect(cover.width).toBeCloseTo(panel.width, 0);
      expect(cover.height).toBeCloseTo(panel.height, 0);
      expect(curtain!.scrollWidth).toBeLessThanOrEqual(curtain!.clientWidth);
      if (locale === "ko") {
        for (const line of curtain!.querySelectorAll("p")) expect(getComputedStyle(line).wordBreak).toBe("keep-all");
      }
      await page.screenshot({ path: "__screenshots__/device-curtain-" + locale + "-" + theme + ".png" });
      await view.close();
    }
  });

  it(theme + ": snapshot mode keeps its badge on one line with the live video action", async () => {
    const view = await show(theme, "en", {
      status: "streaming",
      hasFrame: true,
      snapshotFallback: true,
      screen: { width: 834, height: 1194, orientation: "portrait" },
    });
    const badge = view.host.querySelector<HTMLElement>("[data-device-snapshot-fallback] span");
    expect(badge?.textContent).toContain("Try live video");
    const box = badge!.getBoundingClientRect();
    const panel = view.host.getBoundingClientRect();
    expect(box.height).toBeLessThan(40);
    expect(getComputedStyle(badge!.querySelector("button")!).fontSize).toBe(getComputedStyle(badge!).fontSize);
    expect(panel.right - box.right).toBeLessThan(24);
    expect(box.top - panel.top).toBeLessThan(24);
    await page.screenshot({ path: "__screenshots__/device-snapshot-mode-" + theme + ".png" });
    await view.close();
  });
}
