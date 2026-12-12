import { beforeEach, expect, it, vi } from "vite-plus/test";

const native = vi.hoisted(() => ({
  module: null as { captureAsync: () => Promise<unknown> } | null,
}));
vi.mock("expo", () => ({ requireOptionalNativeModule: () => native.module }));

import { captureIosCameraPhoto } from "./GoatCameraCapture";

beforeEach(() => {
  native.module = null;
});

it("an app built before the camera presenter existed reports no camera", async () => {
  await expect(captureIosCameraPhoto()).resolves.toEqual({ status: "unavailable" });
});

it("passes a captured shot and each settled outcome through", async () => {
  const record = { status: "captured", uri: "file:///caches/GoatCameraCapture/a.jpg", width: 3024, height: 4032 };
  native.module = { captureAsync: async () => record };
  await expect(captureIosCameraPhoto()).resolves.toEqual(record);
  for (const status of ["canceled", "busy", "denied", "unavailable"]) {
    native.module = { captureAsync: async () => ({ status }) };
    await expect(captureIosCameraPhoto()).resolves.toEqual({ status });
  }
});

it("turns a rejection or an unreadable answer into a failure the composer can show", async () => {
  native.module = { captureAsync: () => Promise.reject(new Error("The camera stopped.")) };
  await expect(captureIosCameraPhoto()).resolves.toEqual({
    status: "failed",
    message: "The camera stopped.",
  });
  native.module = { captureAsync: async () => ({ status: "captured" }) };
  await expect(captureIosCameraPhoto()).resolves.toEqual({
    status: "failed",
    message: "Could not open the camera.",
  });
  native.module = { captureAsync: async () => ({ status: "failed", message: "The photo could not be saved." }) };
  await expect(captureIosCameraPhoto()).resolves.toEqual({
    status: "failed",
    message: "The photo could not be saved.",
  });
});
