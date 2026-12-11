// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ComposerAttachmentStrip } from "./ComposerAttachmentStrip.tsx";
import { ComposerPromptEditor } from "./ComposerPromptEditor.tsx";
import type { ComposerUploadItem } from "../useComposerAttachmentUploads.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let host: HTMLDivElement;
let root: Root;

beforeEach(() => {
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
  vi.restoreAllMocks();
});

const NATIVE_VIDEO = {
  maxBytes: 20 * 1024 * 1024,
  maxTotalBytes: 30 * 1024 * 1024,
  mimeTypes: ["video/mp4", "video/quicktime", "video/webm", "video/x-msvideo"],
} as const;

function makeVideoItem(overrides?: Partial<ComposerUploadItem>): ComposerUploadItem {
  return {
    id: "vid-1",
    type: "file",
    name: "demo.mp4",
    mimeType: "video/mp4",
    sizeBytes: 1024 * 1024,
    status: "uploaded" as unknown as ComposerUploadItem["status"],
    retryable: false,
    previewUrl: "blob:https://example.invalid/demo",
    ...overrides,
  };
}

describe("ComposerAttachmentStrip video delivery hints", () => {
  it("hides the path-only badge for a supported native video", () => {
    act(() =>
      root.render(
        createElement(ComposerAttachmentStrip, {
          items: [makeVideoItem()],
          onRemove: vi.fn(),
          videoInput: NATIVE_VIDEO,
          showVideoDeliveryHint: true,
        }),
      ),
    );
    const tile = host.querySelector('[data-composer-attachment="vid-1"]');
    expect(tile?.getAttribute("data-video-delivery")).toBe("native");
    expect(host.querySelector('[data-video-path-only-badge="true"]')).toBeNull();
  });

  it("shows a subtle path-only badge when the model lacks videoInput or the file exceeds the limit", () => {
    act(() =>
      root.render(
        createElement(ComposerAttachmentStrip, {
          items: [
            makeVideoItem({ id: "vid-model" }),
            makeVideoItem({
              id: "vid-big",
              sizeBytes: NATIVE_VIDEO.maxBytes + 1,
            }),
          ],
          onRemove: vi.fn(),
          videoInput: NATIVE_VIDEO,
          showVideoDeliveryHint: true,
        }),
      ),
    );
    expect(
      host.querySelector('[data-composer-attachment="vid-model"]')?.getAttribute("data-video-delivery"),
    ).toBe("native");
    expect(
      host.querySelector('[data-composer-attachment="vid-big"]')?.getAttribute("data-video-delivery"),
    ).toBe("path-only");
    expect(host.querySelectorAll('[data-video-path-only-badge="true"]').length).toBe(1);

    act(() =>
      root.render(
        createElement(ComposerAttachmentStrip, {
          items: [makeVideoItem({ id: "vid-no-cap" })],
          onRemove: vi.fn(),
          videoInput: null,
          showVideoDeliveryHint: true,
        }),
      ),
    );
    expect(
      host.querySelector('[data-composer-attachment="vid-no-cap"]')?.getAttribute("data-video-delivery"),
    ).toBe("path-only");
    expect(host.querySelector('[data-video-path-only-badge="true"]')).not.toBeNull();
  });
});

describe("ComposerPromptEditor video paste", () => {
  it("attaches a pasted Finder video file without inserting its filename into the prompt", () => {
    const onPasteFiles = vi.fn();
    const onChange = vi.fn();
    act(() =>
      root.render(
        createElement(ComposerPromptEditor, {
          value: "",
          onChange,
          onPasteFiles,
          onSubmit: vi.fn(),
        } as unknown as React.ComponentProps<typeof ComposerPromptEditor>),
      ),
    );
    const editable = host.querySelector('[contenteditable="true"]') as HTMLElement | null;
    expect(editable).not.toBeNull();

    const videoFile = new File([new Uint8Array([0, 0, 0, 20])], "clip.mp4", {
      type: "video/mp4",
    });
    const pasteEvent = new Event("paste", { bubbles: true, cancelable: true }) as ClipboardEvent;
    Object.defineProperty(pasteEvent, "clipboardData", {
      value: {
        files: [videoFile],
        items: [],
        getData: (format: string) => (format === "text/plain" ? "clip.mp4" : ""),
      },
    });

    act(() => {
      editable!.dispatchEvent(pasteEvent);
    });

    expect(pasteEvent.defaultPrevented).toBe(true);
    expect(onPasteFiles).toHaveBeenCalledTimes(1);
    expect(onPasteFiles).toHaveBeenCalledWith([videoFile]);
  });
});
