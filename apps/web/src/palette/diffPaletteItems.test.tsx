// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ScopedThreadRef } from "@goat2/contracts";
import { diffPaletteItems } from "./diffPaletteItems.tsx";
import { snapShotPaletteItems } from "./snapShotPaletteItems.tsx";
import { useRightPanelStore } from "../rightPanelStore.ts";
import { SnapShotAttachmentDetails } from "../components/chat/SnapShotAttachmentDetails.tsx";

let root: Root | null = null;
let container: HTMLDivElement | null = null;

afterEach(() => {
  if (root) {
    act(() => root!.unmount());
    root = null;
  }
  if (container) {
    container.remove();
    container = null;
  }
  delete (window as unknown as Record<string, unknown>).goat2Desktop;
  vi.restoreAllMocks();
});

describe("Part 6 palette items and SnapShot attachment details", () => {
  it("diffPaletteItems opens right panel diff tab for active thread", async () => {
    expect(diffPaletteItems(null)).toEqual([]);
    const ref = { environmentId: "local", threadId: "thr_diff_1" } as unknown as ScopedThreadRef;
    const items = diffPaletteItems(ref);
    expect(items).toHaveLength(1);
    expect(items[0]?.value).toBe("action:open-inline-diff");
    const openSpy = vi.spyOn(useRightPanelStore.getState(), "open").mockImplementation(() => undefined);
    await items[0]!.run();
    expect(openSpy).toHaveBeenCalledWith(ref, "diff");
  });

  it("snapShotPaletteItems exposes Point and Ask on macOS desktop bridge", () => {
    expect(snapShotPaletteItems()).toEqual([]);
    (window as unknown as Record<string, unknown>).goat2Desktop = {
      platform: "darwin",
      captureMacSnapShot: vi.fn(async () => ({ ok: false, code: "CANCELLED", message: "cancelled" })),
    };
    const items = snapShotPaletteItems();
    expect(items).toHaveLength(1);
    expect(items[0]?.value).toBe("action:point-and-ask-snapshot");
  });

  it("SnapShotAttachmentDetails renders monochrome app/window metadata and copy feedback", async () => {
    const onCopySnapshot = vi.fn(async () => undefined);
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
    act(() => {
      root!.render(
        createElement(SnapShotAttachmentDetails, {
          source: {
            kind: "snap-shot",
            capturedAt: "2026-12-13T00:00:00Z",
            appName: "Safari",
            windowTitle: "Docs",
          },
          onCopySnapshot,
        }),
      );
    });
    expect(container.textContent).toContain("Safari");
    expect(container.textContent).toContain("Docs");
    const copyBtn = container.querySelector<HTMLButtonElement>('[data-snapshot-copy-button="true"]');
    expect(copyBtn).not.toBeNull();
    await act(async () => {
      copyBtn!.click();
      await Promise.resolve();
    });
    expect(onCopySnapshot).toHaveBeenCalledTimes(1);
    expect(copyBtn!.textContent).toBe("Copied");
  });
});
