// The bridge seam's capture-result unwrap: v1's decode (PreviewCaptureFailure for v1 reasons) plus GOAT 2's rule that a
// failure v1's schema cannot decode (the desktop's "redaction-refused") still rejects instead of passing for an artifact.
import { PreviewCaptureFailure } from "@goat/contracts";
import { expect, it } from "vitest";

import { unwrapPreviewCaptureResult } from "./previewBridge";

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
