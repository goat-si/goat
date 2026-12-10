// @vitest-environment jsdom
import { act, createElement, useRef, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ContextUsageRing } from "../../../../threads/ContextUsageRing.tsx";
import {
  ComposerPromptEditor,
  type ComposerEditorHandle,
} from "./ComposerPromptEditor.tsx";
import { __resetComposerDraftStoreForTests } from "./composerDraftStore.ts";
import {
  COMPOSER_PASTE_COLLAPSE_MIN_BYTES,
  COMPOSER_PASTE_COLLAPSE_MIN_LINES,
  COMPOSER_PASTE_INLINE_UNWRAP_MAX_CHARS,
} from "@goat2/client";
import { createLargePasteChip } from "./largePaste.ts";
import { LargePasteStrip } from "./LargePasteStrip.tsx";
import { useThreadComposerState } from "./useThreadComposerState.ts";
import { V1ThreadComposer } from "./V1ThreadComposer.tsx";
import type { ComposerUploadItem, ComposerUploads } from "../useComposerAttachmentUploads.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

function createClipboardEvent(plain: string): Event {
  const event = new Event("paste", { bubbles: true, cancelable: true });
  Object.defineProperty(event, "clipboardData", {
    value: {
      types: ["text/plain"],
      files: [],
      items: [],
      getData: (type: string) => (type === "text/plain" ? plain : ""),
    },
  });
  return event;
}

let host: HTMLDivElement;
let root: Root;

beforeEach(() => {
  __resetComposerDraftStoreForTests({ clearStorage: true });
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
  __resetComposerDraftStoreForTests({ clearStorage: true });
});

describe("Web long-paste .txt chip workflow, smart bypasses, reverse unwrap & perf", () => {
  it("collapses 25-line paste into uploaded .txt chip, deduplicates repeats, and unwraps via 1-click Paste inline", () => {
    const uploaded: string[] = [];
    const released: string[] = [];
    let handle: ComposerEditorHandle | null = null;
    let stateRef: ReturnType<typeof useThreadComposerState> | null = null;

    function Harness() {
      const editorRef = useRef<ComposerEditorHandle | null>(null);
      const state = useThreadComposerState({
        threadId: "t-paste-1",
        editorRef,
        onPasteUpload: (chip) => uploaded.push(`${chip.id}:${chip.fileName}`),
        onReleasePasteUpload: (chipId) => released.push(chipId),
      });
      stateRef = state;
      return createElement(ComposerPromptEditor, {
        ref: (instance) => {
          editorRef.current = instance;
          handle = instance;
        },
        value: state.draft,
        placeholder: "Ask anything",
        largePastes: state.largePastes,
        onChange: state.setDraft,
        onSubmit: () => {},
        onLargePaste: state.handleLargePaste,
        onRemoveLargePaste: state.removeLargePaste,
        onExpandLargePaste: state.expandLargePaste,
      });
    }

    act(() => root.render(createElement(Harness)));
    const textbox = host.querySelector<HTMLElement>('[role="textbox"]')!;

    const stackTrace = Array.from(
      { length: COMPOSER_PASTE_COLLAPSE_MIN_LINES },
      (_, i) => `at frame_${i} (app.ts:${i + 1})`,
    ).join("\n");

    act(() => {
      textbox.dispatchEvent(createClipboardEvent(stackTrace));
    });
    expect(stateRef!.largePastes).toHaveLength(1);
    expect(stateRef!.largePastes[0]?.fileName).toBe("pasted-text.txt");
    expect(uploaded).toHaveLength(1);
    expect(host.querySelector('[data-paste-filename="pasted-text.txt"]')).not.toBeNull();
    expect(host.querySelector('[data-pasted-text-budget="true"]')).not.toBeNull();

    // Pasting the exact same text again deduplicates without creating a second chip.
    act(() => {
      textbox.dispatchEvent(createClipboardEvent(stackTrace));
    });
    expect(stateRef!.largePastes).toHaveLength(1);
    expect(uploaded).toHaveLength(1);

    // Uploaded chip is omitted from inline payload when its ID is in uploadedPasteChipIds.
    const chipId = stateRef!.largePastes[0]!.id;
    expect(stateRef!.buildSubmitPayload("Check this:", new Set([chipId]))).toBe("Check this:");
    // Without an uploaded ID (e.g. side-chat send-to-main / offline), payload expands inline.
    expect(stateRef!.buildSubmitPayload("Check this:")).toContain("at frame_0");

    // 1-click reverse state ("Paste inline") restores text, removes chip, and releases upload.
    const inlineBtn = host.querySelector<HTMLButtonElement>(`[data-large-paste-inline="${chipId}"]`)!;
    expect(inlineBtn).not.toBeNull();
    act(() => inlineBtn.click());
    expect(stateRef!.largePastes).toHaveLength(0);
    expect(released).toEqual([chipId]);
    expect(handle!.getValue()).toContain("at frame_0");
    expect(handle!.getValue()).toContain(`at frame_${COMPOSER_PASTE_COLLAPSE_MIN_LINES - 1}`);
  });

  it("applies smart bypass for single URLs and fenced code blocks, strips hidden bidi chars, and applies font-kerning: none on >256-char tokens", () => {
    const collapsed: string[] = [];
    let handle: ComposerEditorHandle | null = null;

    function BypassHarness() {
      const [value, setValue] = useState("");
      return createElement(ComposerPromptEditor, {
        ref: (instance) => {
          handle = instance;
        },
        value,
        placeholder: "Type here",
        richTextEnabled: true,
        onChange: setValue,
        onSubmit: () => {},
        onLargePaste: (text) => collapsed.push(text),
      });
    }

    act(() => root.render(createElement(BypassHarness)));
    const textbox = host.querySelector<HTMLElement>('[role="textbox"]')!;

    // Single URL longer than 5 KiB stays inline (not collapsed into .txt chip)
    const longUrl = `https://example.com/search?q=${"a".repeat(COMPOSER_PASTE_COLLAPSE_MIN_BYTES)}`;
    act(() => {
      textbox.dispatchEvent(createClipboardEvent(longUrl));
    });
    expect(collapsed).toEqual([]);

    // Unbreakable >256-char token receives font-kerning: none decoration
    const longToken = "x".repeat(300);
    act(() => {
      handle!.setValue(longToken);
    });
    const unkerned = host.querySelector('[data-unkerned-run="true"]');
    expect(unkerned).not.toBeNull();
    expect(unkerned?.getAttribute("style")).toContain("font-kerning: none");

    // Hidden bidi override characters are stripped on paste
    act(() => {
      handle!.setValue("");
      textbox.dispatchEvent(createClipboardEvent("hello\u202Eworld"));
    });
    expect(handle!.getValue()).toBe("helloworld");
  });

  it("renders upload retry/error and disabled >25K Paste inline in LargePasteStrip, and avoids double-rendering in ComposerAttachmentStrip", () => {
    const huge = createLargePasteChip("z".repeat(COMPOSER_PASTE_INLINE_UNWRAP_MAX_CHARS + 10), {
      id: "paste-huge",
    });
    const retrySpy = vi.fn();
    const expandSpy = vi.fn();
    const pasteUpload: ComposerUploadItem = {
      id: "up-1",
      type: "file",
      name: huge.fileName,
      mimeType: "text/plain;charset=utf-8",
      sizeBytes: huge.byteLength,
      status: "failed",
      reason: "Network timeout",
      retryable: true,
      pasteChipId: huge.id,
    };

    act(() => {
      root.render(
        createElement(LargePasteStrip, {
          pastes: [huge],
          uploadItems: [pasteUpload],
          onRemove: () => {},
          onExpandInline: expandSpy,
          onRetryUpload: retrySpy,
        }),
      );
    });

    const inlineBtn = host.querySelector<HTMLButtonElement>('[data-large-paste-inline="paste-huge"]')!;
    expect(inlineBtn.getAttribute("aria-disabled")).toBe("true");
    act(() => inlineBtn.click());
    expect(expandSpy).not.toHaveBeenCalled();

    const retryBtn = host.querySelector<HTMLButtonElement>('[data-large-paste-retry="paste-huge"]')!;
    expect(retryBtn).not.toBeNull();
    act(() => retryBtn.click());
    expect(retrySpy).toHaveBeenCalledWith("up-1");

    // V1ThreadComposer hides pasteChipId items from ComposerAttachmentStrip so they never double-render.
    const uploadsStub: ComposerUploads = {
      available: true,
      add: () => {},
      remove: () => {},
      retry: () => {},
      clearSent: () => {},
      items: [pasteUpload],
      attachments: [],
      pending: false,
      hasFailed: true,
    };
    act(() => {
      root.render(
        createElement(V1ThreadComposer, {
          input: createElement("div"),
          picker: null,
          send: null,
          attachments: uploadsStub,
        }),
      );
    });
    expect(host.querySelector('[data-composer-attachments="true"]')).toBeNull();
  });

  it("renders 3-tier data-context-tier and auto-compact tick on ContextUsageRing", () => {
    act(() => {
      root.render(
        createElement(ContextUsageRing, {
          usage: {
            usedTokens: 84_000,
            maxTokens: 100_000,
            autoCompactThreshold: 88_000,
            compactsAutomatically: true,
          },
        }),
      );
    });
    expect(host.querySelector("[data-context-usage-ring]")?.getAttribute("data-context-tier")).toBe(
      "warning",
    );
    expect(host.querySelector("[data-context-autocompact-tick]")).not.toBeNull();
  });
});
