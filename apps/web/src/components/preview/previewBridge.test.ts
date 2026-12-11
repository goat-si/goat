// The bridge seam's capture-result unwrap: v1's decode (PreviewCaptureFailure for v1 reasons) plus GOAT 2's rule that a
// failure v1's schema cannot decode (the desktop's "redaction-refused") still rejects instead of passing for an artifact.
import { PreviewCaptureFailure } from "@goat2/contracts";
import { expect, it } from "vitest";

import { unwrapPreviewCaptureResult } from "./previewBridge";
import { projectDesktopState } from "./usePreviewBridge";

it("treats missing capture and responsiveness signals as unknown", () => {
  const state = { webContentsId: 42, navStatus: { kind: "Idle" }, canGoBack: false, canGoForward: false,
    zoomFactor: 1, pictureInPicture: false, colorScheme: "system", audioMuted: false, audible: false,
    controller: "none", updatedAt: "2026-12-02T00:00:00.000Z" } as Parameters<typeof projectDesktopState>[0];
  expect(projectDesktopState(state)).toMatchObject({ captureKnown: false, responsivenessKnown: false, capturing: false, unresponsive: false });
  expect(projectDesktopState({ ...state, capturing: true, unresponsive: true })).toMatchObject({ captureKnown: true, responsivenessKnown: true, capturing: true, unresponsive: true });
  expect(projectDesktopState({ ...state, downloading: true })).toMatchObject({ downloading: true });
  expect(projectDesktopState({ ...state, slowLoading: true })).toMatchObject({ slowLoading: true });
});

it("throws v1's PreviewCaptureFailure for a v1 reason", () => {
  expect(() =>
    unwrapPreviewCaptureResult({ _tag: "PreviewCaptureFailure", reason: "capture-timeout", stage: "screenshot" }),
  ).toThrow(PreviewCaptureFailure);
});

it("rejects GOAT 2's redaction-refused with the desktop's message", () => {
  expect(() =>
    unwrapPreviewCaptureResult({ _tag: "PreviewCaptureFailure", reason: "redaction-refused", stage: "screenshot" }),
  ).toThrow("The page could not be checked for passwords and other secrets, so no screenshot was taken.");
});

it("passes an artifact and a void start through", () => {
  const artifact = { id: "a", tabId: "t", path: "/p.png", mimeType: "image/png" as const, sizeBytes: 1, createdAt: "now" };
  expect(unwrapPreviewCaptureResult(artifact)).toBe(artifact);
  expect(unwrapPreviewCaptureResult<void>(undefined)).toBeUndefined();
});
