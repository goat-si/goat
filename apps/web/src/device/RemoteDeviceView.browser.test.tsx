// Real Chromium, light and dark: the owner's remote Device tab keeps showing a phone's lock or
// protected screen (owner mandate 2026-12-16) with a small status pill, and the picture stays
// interactive so the person can unlock or log in. The frame is a drawn passcode screen.
import "../app.css";
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import type { MachineRef } from "@goat2/contracts-rs";
import { setWebLocaleForTest } from "../i18n/index";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const mockClient = vi.hoisted(() => ({ current: null as unknown }));
vi.mock("../host/HostProvider", () => ({ useOptionalHostClient: () => mockClient.current }));
vi.mock("../host/hostCapabilityHook", () => ({ useHostCapability: () => true }));

const { RemoteDeviceView } = await import("./RemoteDeviceView.tsx");

const studio: MachineRef = { nodeId: "mac-studio", name: "Mac Studio" };

/** A 390x844 passcode lock screen, as a JPEG data body (base64). */
function lockScreenJpeg(): string {
  const canvas = document.createElement("canvas");
  canvas.width = 390;
  canvas.height = 844;
  const ctx = canvas.getContext("2d");
  if (!ctx) throw new Error("no 2d context");
  const sky = ctx.createLinearGradient(0, 0, 0, 844);
  sky.addColorStop(0, "#1d2a44");
  sky.addColorStop(1, "#0b0f18");
  ctx.fillStyle = sky;
  ctx.fillRect(0, 0, 390, 844);
  ctx.fillStyle = "#ffffff";
  ctx.textAlign = "center";
  ctx.font = "600 22px -apple-system, system-ui, sans-serif";
  ctx.fillText("Enter Passcode", 195, 170);
  for (let i = 0; i < 6; i++) {
    ctx.beginPath();
    ctx.arc(120 + i * 30, 215, 7, 0, Math.PI * 2);
    ctx.strokeStyle = "#ffffff";
    ctx.lineWidth = 1.5;
    ctx.stroke();
  }
  const keys = ["1", "2", "3", "4", "5", "6", "7", "8", "9", "", "0", ""];
  ctx.font = "300 34px -apple-system, system-ui, sans-serif";
  keys.forEach((key, i) => {
    if (!key) return;
    const x = 95 + (i % 3) * 100;
    const y = 330 + Math.floor(i / 3) * 105;
    ctx.beginPath();
    ctx.arc(x, y, 38, 0, Math.PI * 2);
    ctx.fillStyle = "rgba(255,255,255,0.18)";
    ctx.fill();
    ctx.fillStyle = "#ffffff";
    ctx.fillText(key, x, y + 12);
  });
  return canvas.toDataURL("image/jpeg", 0.85).split(",")[1] ?? "";
}

for (const theme of ["light", "dark"] as const) {
  it(theme + ": a locked phone stays visible and controllable in the remote Device tab", async () => {
    await page.viewport(520, 900);
    document.documentElement.classList.toggle("dark", theme === "dark");
    document.documentElement.style.colorScheme = theme;
    setWebLocaleForTest("en");
    const dataBase64 = lockScreenJpeg();
    const command = vi.fn(async (body: { request: { kind: string } }) => {
      if (body.request.kind === "state") {
        return {
          ok: true,
          value: {
            deviceSettings: {
              hostStatus: "ready",
              devices: [{ id: "ios-1", hostId: "local", name: "Jun's iPhone", platform: "ios", physical: true, booted: true, version: "27.2" }],
              sessions: [{ threadId: "thr_1", hostId: "local", deviceId: "ios-1", platform: "ios" }],
            },
          },
        };
      }
      if (body.request.kind === "phoneFrame") {
        return {
          ok: true,
          value: {
            deviceSettings: {
              secureScreen: true,
              reason: "device_locked",
              frame: { mimeType: "image/jpeg", width: 390, height: 844, dataBase64 },
            },
          },
        };
      }
      return { ok: true, value: { deviceSettings: { accepted: true } } };
    });
    mockClient.current = { command };
    const host = document.createElement("div");
    host.style.cssText = "width:480px;display:flex;flex-direction:column;background:var(--goat2-canvas)";
    document.body.append(host);
    const root = createRoot(host);
    try {
      await act(async () => root.render(createElement(RemoteDeviceView, { machine: studio, threadId: "thr_1", visible: true })));
      // Settled: the picture has loaded, or a secure-screen element rendered in place of it.
      await expect
        .poll(() => {
          const picture = host.querySelector<HTMLImageElement>("[data-remote-device-screen] img");
          return picture ? picture.complete : host.querySelector("[data-remote-device-secure]") !== null;
        })
        .toBe(true);
      await page.screenshot({ element: host, path: "../../../../.vitest/remote-device-locked-" + theme + ".png" });

      const img = host.querySelector<HTMLImageElement>("[data-remote-device-screen] img");
      expect(img?.naturalWidth).toBe(390);
      expect(img?.getBoundingClientRect().height ?? 0).toBeGreaterThan(200);
      expect(host.querySelector("[data-remote-device-secure]")?.textContent).toContain("Protected screen");

      const screen = host.querySelector<HTMLElement>("[data-remote-device-screen]");
      if (!screen) throw new Error("missing interactive screen");
      const rect = screen.getBoundingClientRect();
      await act(async () => {
        for (const type of ["pointerdown", "pointerup"]) {
          screen.dispatchEvent(new PointerEvent(type, { bubbles: true, button: 0, clientX: rect.left + rect.width / 2, clientY: rect.top + rect.height / 2 }));
        }
      });
      await expect
        .poll(() => command.mock.calls.some(([body]) => (body as { request: { kind: string; input?: { type: string } } }).request.input?.type === "tap"))
        .toBe(true);
    } finally {
      act(() => root.unmount());
      host.remove();
      mockClient.current = null;
    }
  });
}
