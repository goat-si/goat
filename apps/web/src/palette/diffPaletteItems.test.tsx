// @vitest-environment jsdom
import { afterEach, expect, it, vi } from "vitest";
import { copyMessageSnapshot } from "../components/chat/copySnapshot.ts";

afterEach(() => { vi.unstubAllGlobals(); });

it("copies the snapshot app, window and selected text together", async () => {
  const writeText = vi.fn(async () => undefined);
  vi.stubGlobal("navigator", { clipboard: { writeText } });
  await copyMessageSnapshot(
    {
      type: "image",
      id: "img_1",
      name: "snapshot.png",
      mimeType: "image/png",
      sizeBytes: 128,
      source: {
        kind: "snap-shot",
        capturedAt: "2026-12-13T00:00:00Z",
        appName: "Safari",
        windowTitle: "Docs",
        accessibleText: "Selected heading",
      },
    },
    { environmentId: "local", messageId: "m1" },
  );
  expect(writeText).toHaveBeenCalledWith("Safari — Docs — Selected heading");
});
