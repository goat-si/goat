// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { EnvironmentId } from "@goat2/contracts";
import { dismissContextMenu, isContextMenuOpen, showContextMenuFallback } from "../../contextMenuFallback.ts";
import { appAtomRegistry } from "../../rpc/atomRegistry.ts";
import { activeTimelineThreadAtom, installTimelineThreadScope } from "../../timeline/hostItems.ts";
import { TimelineThreadContext, TimelineWorkspaceContext } from "../../timeline/threadContext.ts";
import { toastManager } from "../ui/toast.tsx";
import { ChatMarkdownDirectMedia } from "./ChatMarkdownMedia.tsx";
import { ExpandedImageDialog } from "./ExpandedImageDialog.tsx";
import type { ExpandedImagePreview } from "./ExpandedImagePreview.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup: (() => void) | null = null;

function mount(node: React.ReactElement): HTMLDivElement {
  cleanup?.();
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root: Root = createRoot(container);
  act(() => {
    root.render(node);
  });
  cleanup = () => {
    act(() => {
      root.unmount();
    });
    container.remove();
    cleanup = null;
  };
  return container;
}

describe("ExpandedImageDialog (S1 lightbox, zoom, gallery, actions)", () => {
  const originalClipboard = navigator.clipboard;
  const originalClipboardItem = (globalThis as { ClipboardItem?: unknown }).ClipboardItem;
  const originalShare = navigator.share;

  beforeEach(() => {
    vi.restoreAllMocks();
  });

  afterEach(() => {
    dismissContextMenu(false);
    cleanup?.();
    Object.defineProperty(navigator, "clipboard", { value: originalClipboard, configurable: true });
    Object.defineProperty(globalThis, "ClipboardItem", { value: originalClipboardItem, configurable: true });
    Object.defineProperty(navigator, "share", { value: originalShare, configurable: true });
  });

  it("supports zoom in/out/reset buttons, keyboard +/-/0, natural dimensions, and filmstrip selection", () => {
    const onClose = vi.fn();
    const preview: ExpandedImagePreview = {
      images: [
        { src: "https://example.com/1.png", name: "first.png" },
        { src: "https://example.com/2.png", name: "second.png" },
        { src: "https://example.com/3.png", name: "third.png" },
      ],
      index: 0,
    };
    mount(createElement(ExpandedImageDialog, { preview, onClose }));

    const dialog = document.querySelector("[data-expanded-image-dialog]");
    expect(dialog).not.toBeNull();
    expect(dialog?.querySelector("[data-expanded-image-counter]")?.textContent).toBe("1 / 3");

    const img = dialog?.querySelector<HTMLImageElement>("[data-zoomable-image] img");
    expect(img).not.toBeNull();
    Object.defineProperty(img!, "naturalWidth", { value: 1440, configurable: true });
    Object.defineProperty(img!, "naturalHeight", { value: 900, configurable: true });
    act(() => {
      img!.dispatchEvent(new Event("load"));
    });
    expect(dialog?.querySelector("[data-expanded-image-dimensions]")?.textContent).toBe("1440 × 900");

    // Zoom in via button and keyboard, then reset with 0
    const zoomInBtn = dialog?.querySelector<HTMLButtonElement>('button[aria-label="Zoom in"]');
    const zoomLabel = () => dialog?.querySelector("[data-expanded-image-zoom-label]")?.textContent;
    expect(zoomLabel()).toBe("Fit");

    act(() => zoomInBtn?.click());
    expect(zoomLabel()).toBe("150%");

    act(() => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "+", bubbles: true }));
    });
    expect(zoomLabel()).toBe("225%");

    act(() => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "0", bubbles: true }));
    });
    expect(zoomLabel()).toBe("Fit");

    // Filmstrip jumps directly to third image
    const tabs = dialog?.querySelectorAll<HTMLButtonElement>('[data-expanded-image-strip] [role="tab"]');
    expect(tabs?.length).toBe(3);
    act(() => tabs?.[2]?.click());
    expect(dialog?.querySelector("[data-expanded-image-counter]")?.textContent).toBe("3 / 3");
    expect(dialog?.textContent).toContain("third.png");
  });

  it("ignores backdrop clicks that started inside the image (drag safety) and closes on pure backdrop click", () => {
    const onClose = vi.fn();
    const preview: ExpandedImagePreview = {
      images: [{ src: "https://example.com/1.png", name: "one.png" }],
      index: 0,
    };
    mount(createElement(ExpandedImageDialog, { preview, onClose }));

    const backdrop = document.querySelector<HTMLDivElement>("[data-expanded-image-dialog]");
    const imgRegion = document.querySelector<HTMLDivElement>("[data-zoomable-image]");
    expect(backdrop).not.toBeNull();
    expect(imgRegion).not.toBeNull();

    // Drag starts inside image and ends on backdrop -> must NOT close
    act(() => {
      imgRegion!.dispatchEvent(new Event("pointerdown", { bubbles: true }));
      backdrop!.dispatchEvent(new Event("pointerup", { bubbles: true }));
      backdrop!.dispatchEvent(new MouseEvent("click", { bubbles: true }));
    });
    expect(onClose).not.toHaveBeenCalled();

    // Pure click starting and ending on backdrop -> closes
    act(() => {
      backdrop!.dispatchEvent(new Event("pointerdown", { bubbles: true }));
      backdrop!.dispatchEvent(new Event("pointerup", { bubbles: true }));
      backdrop!.dispatchEvent(new MouseEvent("click", { bubbles: true }));
    });
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("exposes Copy image, Save, and Share buttons and invokes clipboard/share APIs", async () => {
    const add = vi.spyOn(toastManager, "add");
    const writeMock = vi.fn().mockResolvedValue(undefined);
    const shareMock = vi.fn().mockResolvedValue(undefined);
    class FakeClipboardItem {
      readonly items: Record<string, unknown>;
      constructor(items: Record<string, unknown>) {
        this.items = items;
      }
    }
    Object.defineProperty(navigator, "clipboard", {
      value: { write: writeMock },
      configurable: true,
    });
    Object.defineProperty(globalThis, "ClipboardItem", {
      value: FakeClipboardItem,
      configurable: true,
    });
    Object.defineProperty(navigator, "share", {
      value: shareMock,
      configurable: true,
    });

    const preview: ExpandedImagePreview = {
      images: [
        {
          src: "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=",
          name: "pixel.png",
        },
      ],
      index: 0,
    };
    mount(createElement(ExpandedImageDialog, { preview, onClose: vi.fn() }));

    const copyBtn = document.querySelector<HTMLButtonElement>("[data-expanded-image-copy]");
    const saveBtn = document.querySelector<HTMLButtonElement>("[data-expanded-image-save]");
    const shareBtn = document.querySelector<HTMLButtonElement>("[data-expanded-image-share]");
    expect(copyBtn).not.toBeNull();
    expect(saveBtn).not.toBeNull();
    expect(shareBtn).not.toBeNull();

    await act(async () => {
      copyBtn!.click();
      await Promise.resolve();
    });
    expect(writeMock).toHaveBeenCalledTimes(1);
    const status = () => document.querySelector('[data-expanded-image-dialog] [role="status"]')?.textContent;
    expect(status()).toBe("Image copied");
    await act(async () => copyBtn!.click());
    expect(status()?.trim()).toBe("Image copied");
    expect(add).not.toHaveBeenCalled();
    writeMock.mockRejectedValueOnce(new Error("Denied"));
    await act(async () => copyBtn!.click());
    expect(status()).toBe("");
    expect(add).toHaveBeenCalledWith({ type: "error", title: "Could not copy image", description: "Denied" });

    await act(async () => {
      shareBtn!.click();
      await Promise.resolve();
    });
    expect(shareMock).toHaveBeenCalledTimes(1);

    const pending = Promise.withResolvers<void>();
    writeMock.mockReturnValueOnce(pending.promise);
    act(() => copyBtn!.click());
    cleanup?.();
    await act(async () => pending.resolve());
    expect(add).toHaveBeenLastCalledWith({ type: "success", title: "Image copied" });
  });

  it("collects all markdown images in a message gallery when expanding one image", () => {
    const onExpand = vi.fn();
    mount(
      createElement(
        "div",
        { className: "chat-markdown" },
        createElement(ChatMarkdownDirectMedia, {
          environmentId: EnvironmentId.make("goat2-local"),
          uri: "https://example.com/a.png",
          kind: "image",
          alt: "Alpha",
          copyMarkdown: "![Alpha](https://example.com/a.png)",
          standalone: true,
          onImageExpand: onExpand,
        }),
        createElement(ChatMarkdownDirectMedia, {
          environmentId: EnvironmentId.make("goat2-local"),
          uri: "https://example.com/b.png",
          kind: "image",
          alt: "Beta",
          copyMarkdown: "![Beta](https://example.com/b.png)",
          standalone: true,
          onImageExpand: onExpand,
        }),
      ),
    );

    const buttons = document.querySelectorAll<HTMLButtonElement>("[data-markdown-image-expand]");
    expect(buttons.length).toBe(2);
    act(() => buttons[1]?.click());

    expect(onExpand).toHaveBeenCalledTimes(1);
    const expanded = onExpand.mock.calls[0]?.[0] as ExpandedImagePreview;
    expect(expanded.index).toBe(1);
    expect(expanded.images.map((item) => item.name)).toEqual(["Alpha", "Beta"]);
  });

  it("navigates gallery with horizontal touch swipe at 1x zoom", () => {
    const preview: ExpandedImagePreview = {
      images: [
        { src: "https://example.com/1.png", name: "one.png" },
        { src: "https://example.com/2.png", name: "two.png" },
      ],
      index: 0,
    };
    mount(createElement(ExpandedImageDialog, { preview, onClose: vi.fn() }));

    const stage = document.querySelector("[data-expanded-image-stage]");
    expect(stage).not.toBeNull();
    const startEvt = new Event("touchstart", { bubbles: true });
    Object.defineProperty(startEvt, "touches", { value: [{ clientX: 260, clientY: 200 }] });
    const endEvt = new Event("touchend", { bubbles: true });
    Object.defineProperty(endEvt, "changedTouches", { value: [{ clientX: 160, clientY: 205 }] });

    act(() => {
      stage!.dispatchEvent(startEvt);
      stage!.dispatchEvent(endEvt);
    });
    expect(document.querySelector("[data-expanded-image-counter]")?.textContent).toBe("2 / 2");
  });

  it("yields Escape and Arrow keys to an open MediaActions context menu without closing the lightbox", async () => {
    const onClose = vi.fn();
    const preview: ExpandedImagePreview = {
      images: [
        { src: "https://example.com/1.png", name: "one.png" },
        { src: "https://example.com/2.png", name: "two.png" },
      ],
      index: 0,
    };
    mount(createElement(ExpandedImageDialog, { preview, onClose }));

    const menuPromise = showContextMenuFallback([{ id: "copy", label: "Copy image" }], { x: 20, y: 20 });
    expect(isContextMenuOpen()).toBe(true);

    // ArrowRight while context menu is open must not step the gallery.
    act(() => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true, cancelable: true }));
    });
    expect(document.querySelector("[data-expanded-image-counter]")?.textContent).toBe("1 / 2");

    // Escape dismisses the context menu, NOT the lightbox.
    act(() => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    });
    await expect(menuPromise).resolves.toBeNull();
    expect(isContextMenuOpen()).toBe(false);
    expect(onClose).not.toHaveBeenCalled();

    // A second Escape now closes the lightbox.
    act(() => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    });
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("zooms by a single step (no double-zoom) when + or - is pressed while ZoomableImage has focus", () => {
    const preview: ExpandedImagePreview = {
      images: [{ src: "https://example.com/1.png", name: "one.png" }],
      index: 0,
    };
    mount(createElement(ExpandedImageDialog, { preview, onClose: vi.fn() }));

    const zoomRegion = document.querySelector<HTMLDivElement>("[data-zoomable-image]");
    expect(zoomRegion).not.toBeNull();
    act(() => {
      zoomRegion!.focus();
    });

    const zoomLabel = () => document.querySelector("[data-expanded-image-zoom-label]")?.textContent;
    expect(zoomLabel()).toBe("Fit");

    act(() => {
      zoomRegion!.dispatchEvent(new KeyboardEvent("keydown", { key: "+", bubbles: true, cancelable: true }));
    });
    expect(zoomLabel()).toBe("150%");

    // IME composing keydown must be ignored.
    act(() => {
      zoomRegion!.dispatchEvent(
        new KeyboardEvent("keydown", { key: "+", bubbles: true, cancelable: true, isComposing: true }),
      );
    });
    expect(zoomLabel()).toBe("150%");

    act(() => {
      zoomRegion!.dispatchEvent(new KeyboardEvent("keydown", { key: "-", bubbles: true, cancelable: true }));
    });
    expect(zoomLabel()).toBe("Fit");
  });

  it("scopes activeTimelineThreadAtom to the owning timeline thread without clobbering cwd", () => {
    // Simulate a second mounted timeline (e.g. AgentTranscript) overwriting the global atom last.
    const stopOther = installTimelineThreadScope("thr_subagent_b", "/tmp/subagent");
    try {
      const preview: ExpandedImagePreview = {
        images: [{ src: "https://example.com/1.png", name: "one.png" }],
        index: 0,
      };
      mount(
        createElement(
          TimelineThreadContext.Provider,
          { value: "thr_main_a" },
          createElement(
            TimelineWorkspaceContext.Provider,
            { value: "/workspace/main" },
            createElement(ExpandedImageDialog, { preview, onClose: vi.fn() }),
          ),
        ),
      );
      expect(appAtomRegistry.get(activeTimelineThreadAtom)).toEqual({
        threadId: "thr_main_a",
        cwd: "/workspace/main",
      });
    } finally {
      cleanup?.();
      stopOther();
    }
  });
});
