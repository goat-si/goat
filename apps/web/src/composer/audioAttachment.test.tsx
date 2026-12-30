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

function makeAudioItem(overrides?: Partial<ComposerUploadItem>): ComposerUploadItem {
  return {
    id: "aud-1",
    type: "file",
    name: "memo.wav",
    mimeType: "audio/wav",
    sizeBytes: 1024 * 64,
    status: "uploaded" as unknown as ComposerUploadItem["status"],
    retryable: false,
    ...overrides,
  };
}

describe("ComposerAttachmentStrip audio delivery hints", () => {
  it("does not misclassify go.mod with audio/x-mod as an audio attachment", () => {
    act(() =>
      root.render(
        createElement(ComposerAttachmentStrip, {
          items: [makeAudioItem({ id: "go-mod", name: "go.mod", mimeType: "audio/x-mod" })],
          onRemove: vi.fn(),
          audioInput: null,
          showAudioDeliveryHint: true,
        }),
      ),
    );
    const row = host.querySelector('[data-composer-attachment="go-mod"]');
    expect(row?.getAttribute("data-audio-delivery")).toBeNull();
    expect(host.querySelector('[data-audio-path-only-badge="true"]')).toBeNull();
  });
});

describe("ComposerPromptEditor audio paste", () => {
  it("attaches a pasted Finder audio file without inserting its filename into the prompt", () => {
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

    const audioFile = new File([new Uint8Array([0x52, 0x49, 0x46, 0x46])], "memo.wav", {
      type: "audio/wav",
    });
    const pasteEvent = new Event("paste", { bubbles: true, cancelable: true }) as ClipboardEvent;
    Object.defineProperty(pasteEvent, "clipboardData", {
      value: {
        files: [audioFile],
        items: [],
        getData: (format: string) => (format === "text/plain" ? "memo.wav" : ""),
      },
    });
    act(() => {
      editable?.dispatchEvent(pasteEvent);
    });
    expect(pasteEvent.defaultPrevented).toBe(true);
    expect(onPasteFiles).toHaveBeenCalledWith([audioFile]);
    expect(onChange).not.toHaveBeenCalled();
  });
});
