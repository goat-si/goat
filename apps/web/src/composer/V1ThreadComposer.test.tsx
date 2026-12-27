// @vitest-environment jsdom
import { Profiler, act, createElement, useRef, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { RuntimeMode } from "@goat2/contracts";
import type { ServerProviderEntry, ThreadCard } from "@goat2/contracts-rs";
import type { UsageSelection } from "../agents/usageSelection.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import type { HostClient } from "../host/client.ts";
import type { HostSnapshot } from "@goat2/client";
import { ComposerPromptEditor, type ComposerEditorHandle } from "./ComposerPromptEditor.tsx";
import { ComposerStashBadge } from "./ComposerStashControls.tsx";
import { V1ThreadComposer } from "./V1ThreadComposer.tsx";
import { useComposerTriggers } from "./useComposerTriggers.ts";
import { useThreadComposerState } from "./useThreadComposerState.ts";
import type { ComposerUploadItem, ComposerUploads } from "../useComposerAttachmentUploads.ts";
import { __resetComposerDraftStoreForTests } from "./composerDraftStore.ts";
import { __resetPromptHistoryForTests } from "./composerPromptHistory.ts";
import { __resetPromptStashForTests } from "./promptStashStore.ts";
import { __resetComposerStatusSheetForTests, openComposerStatusSheet } from "./composerStatusSheet.ts";
import { resolveProviderSupportedRuntimeModes } from "./providerExecutionModes.ts";
import { toastManager } from "../components/ui/toast";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let host: HTMLDivElement;
let root: Root;

beforeEach(() => {
  window.localStorage.clear();
  __resetComposerDraftStoreForTests();
  __resetPromptHistoryForTests();
  __resetPromptStashForTests();
  __resetComposerStatusSheetForTests();

  if (typeof window.matchMedia !== "function") {
    Object.defineProperty(window, "matchMedia", {
      writable: true,
      configurable: true,
      value: (query: string) => ({
        matches: false,
        media: query,
        onchange: null,
        addListener: () => {},
        removeListener: () => {},
        addEventListener: () => {},
        removeEventListener: () => {},
        dispatchEvent: () => false,
      }),
    });
  }

  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
  vi.restoreAllMocks();
});

describe("V1ThreadComposer v1 two-row layout with 1-line auto-growing editor & variant='bot'", () => {
  it("hides the attach control when showAttach is false", () => {
    act(() => root.render(createElement(V1ThreadComposer, {
      variant: "thread",
      showAttach: false,
      input: null,
      picker: null,
      send: createElement("button", { "data-test-send": "true" }, "Send"),
    })));
    expect(host.querySelector('[data-composer-attach="true"]')).toBeNull();
  });
  it.each(["thread", "bot"] as const)("places voice immediately before send for %s", (variant) => {
    act(() => root.render(createElement(V1ThreadComposer, {
      variant, input: null, picker: null,
      send: createElement("button", { "data-test-send": "true" }, "Send"),
      voice: { scopeKey: variant, onTranscript: vi.fn() },
    })));
    const voice = host.querySelector("[data-composer-voice-control]");
    const send = host.querySelector("[data-test-send]");
    expect(voice).not.toBeNull();
    expect(voice?.nextElementSibling).toBe(send);
  });
  it("hides the voice control by the same attribute the theme's toolbar slot targets", async () => {
    const { readFileSync } = await import("node:fs");
    const { resolve } = await import("node:path");
    const css = readFileSync(resolve(import.meta.dirname, "../lift-entry.css"), "utf8");
    const rule = /\[data-toolbar-hidden~="voice"\] \*\) (\[[^\],]+\])/.exec(css);
    act(() => root.render(createElement(V1ThreadComposer, {
      variant: "thread", input: null, picker: null, send: null,
      voice: { scopeKey: "thread", onTranscript: vi.fn() },
    })));
    expect(rule?.[1]).toBeDefined();
    expect(host.querySelector(rule?.[1] ?? "[data-missing]")).toBe(host.querySelector("[data-composer-voice-control]"));
  });
  it("reports unsupported file attachments on drop when an editor is present", () => {
    const toast = vi.spyOn(toastManager, "add").mockImplementation(() => "test");
    const uploads: ComposerUploads = { available: false, add: vi.fn(), remove: vi.fn(), retry: vi.fn(), clearSent: vi.fn(), items: [], attachments: [], pending: false, hasFailed: false };
    const editorRef = { current: { focusAtEnd: vi.fn(), insertChips: vi.fn() } as unknown as ComposerEditorHandle };
    act(() => root.render(createElement(V1ThreadComposer, { attachments: uploads, editorRef, input: null, picker: null, send: null })));
    const surface = host.querySelector('[data-chat-composer-surface="true"]')!;
    const file = new File(["x"], "file.txt");
    const event = new Event("drop", { bubbles: true, cancelable: true });
    Object.defineProperty(event, "dataTransfer", { value: { types: ["Files"], files: [file], items: [{ kind: "file", getAsFile: () => file, webkitGetAsEntry: () => ({ isDirectory: false }) }], dropEffect: "none" } });
    act(() => surface.dispatchEvent(event));
    expect(toast).toHaveBeenCalledWith(expect.objectContaining({ title: "This server does not support file attachments." }));
    expect(uploads.add).not.toHaveBeenCalled();
  });
  it("keeps v1 exact two-row structure at rest, 1-line editor growing up to max-h-52, exact controls order, and no stash button at rest", () => {
    const sent: string[] = [];
    let handle: ComposerEditorHandle | null = null;

    function Harness() {
      const editorRef = useRef<ComposerEditorHandle | null>(null);
      const state = useThreadComposerState({ threadId: "t-two-row-1", editorRef });

      const onSubmit = () => {
        const snap = state.snapshotForSend();
        const text = state.buildSubmitPayload(snap.text).trim();
        if (!text) return;
        sent.push(text);
        state.recordSent(text);
        state.clearAfterSend(snap.text, snap.largePastes);
      };

      return createElement(V1ThreadComposer, {
        variant: "thread",
        runtimeMode: "full-access",
        onRuntimeModeChange: () => {},
        stashBadge:
          state.stashEntries.length > 0
            ? createElement(ComposerStashBadge, {
                count: state.stashEntries.length,
                menuOpen: state.stashMenuOpen,
                onToggleMenu: () => state.setStashMenuOpen((open) => !open),
              })
            : null,
        picker: createElement(
          "span",
          { "data-test-picker-group": "true" },
          createElement("span", { "data-test-model-chip": "true" }, "ModelChip"),
          createElement("span", { "data-test-context-ring": "true" }, "ContextRing"),
        ),
        send: createElement("button", { type: "button", "data-test-send": "true", onClick: onSubmit }, "Send"),
        input: createElement(ComposerPromptEditor, {
          ref: (inst) => {
            editorRef.current = inst;
            handle = inst;
          },
          value: state.draft,
          placeholder: "Ask anything. @ files, $ skills, / commands",
          sendShortcut: "enter",
          richTextEnabled: true,
          onChange: state.setDraft,
          onSubmit,
          onStash: () => state.stashCurrentDraft(),
        }),
      });
    }

    act(() => root.render(createElement(Harness)));

    const composerRoot = host.querySelector<HTMLElement>("[data-goat2-composer]")!;
    const surface = host.querySelector<HTMLElement>('[data-chat-composer-surface="true"]')!;
    const body = host.querySelector<HTMLElement>('[data-chat-composer-body="true"]')!;
    const footer = host.querySelector<HTMLElement>('[data-chat-composer-footer="true"]')!;
    const textbox = host.querySelector<HTMLElement>('[role="textbox"][aria-label="Message"]')!;

    // 1. Exact v1 two-row structure at rest — NO single-row compact pill mode
    expect(composerRoot.getAttribute("data-composer-variant")).toBe("thread");
    expect(composerRoot.hasAttribute("data-composer-layout")).toBe(false);
    expect(surface.hasAttribute("data-composer-layout")).toBe(false);
    expect(host.querySelector("[data-chat-composer-layout-grid]")).toBeNull();
    expect(surface.className).toContain("rounded-[max(0px,calc(var(--radius-composer)-1px))]");
    expect(body.parentElement).toBe(surface);
    expect(footer.parentElement).toBe(surface);
    // Row 1 body precedes Row 2 footer in DOM order
    expect(Boolean(body.compareDocumentPosition(footer) & Node.DOCUMENT_POSITION_FOLLOWING)).toBe(true);

    // 2. Resting editor is 1-line tall (min-h-[22px] matching leading-[22px]) and grows up to max-h-52 with scroll
    expect(textbox.className).toContain("min-h-[22px]");
    expect(textbox.className).not.toContain("min-h-[44px]");
    expect(textbox.className).toContain("leading-[22px]");
    expect(textbox.className).toContain("max-h-52");
    expect(textbox.className).toContain("overflow-y-auto");

    // 3. Row 2 controls in v1's exact order:
    //    Left: + attach button (live, no data-planned), RuntimeMode (order-first)
    //    Spacer: -order-1 flex-1
    //    Right: ModelChip, ContextUsageRing, Send button
    expect(footer.querySelector('[data-planned="attachments"]')).toBeNull();
    const attach = footer.querySelector<HTMLElement>('[data-composer-attach="true"]')!;
    const controlsLeft = footer.querySelector<HTMLElement>('[data-chat-composer-controls="left"]')!;
    const modeBlock = controlsLeft.querySelector<HTMLElement>('[data-resting-block="mode"]')!;
    const spacer = controlsLeft.querySelector<HTMLElement>("[data-resting-controls-spacer]")!;
    const modelChip = controlsLeft.querySelector<HTMLElement>('[data-test-model-chip="true"]')!;
    const contextRing = controlsLeft.querySelector<HTMLElement>('[data-test-context-ring="true"]')!;
    const actionsRight = footer.querySelector<HTMLElement>('[data-chat-composer-actions="right"]')!;
    const sendBtn = actionsRight.querySelector<HTMLElement>('[data-test-send="true"]')!;

    expect(footer.children[0]).toBe(attach);
    expect(footer.children[1]).toBe(controlsLeft);
    expect(footer.children[2]).toBe(actionsRight);
    expect(modeBlock.className).toContain("order-first");
    expect(modeBlock.querySelector('[aria-label="Runtime mode"]')).not.toBeNull();
    expect(spacer.className).toContain("-order-1");
    expect(spacer.className).toContain("flex-1");
    expect(Boolean(modelChip.compareDocumentPosition(contextRing) & Node.DOCUMENT_POSITION_FOLLOWING)).toBe(true);
    expect(Boolean(contextRing.compareDocumentPosition(sendBtn) & Node.DOCUMENT_POSITION_FOLLOWING)).toBe(true);
    // No quota ring
    expect(composerRoot.querySelector("[data-provider-quota-ring]")).toBeNull();

    // 4. NO stash/bookmark footer button at rest, and NO stash badge until stashed entries > 0 (42a33f90694)
    expect(composerRoot.querySelector('[data-composer-stash-button="true"]')).toBeNull();
    expect(composerRoot.querySelector('[data-prompt-stash-badge="true"]')).toBeNull();

    // 5. Multiline growth via Shift+Enter & multiline setValue preserves TipTap DOM without remounting
    act(() => handle!.setValue("Line 1\nLine 2\nLine 3", { focus: "end" }));
    expect(host.querySelector<HTMLElement>('[role="textbox"][aria-label="Message"]')).toBe(textbox);
    expect(textbox.querySelectorAll("p").length).toBeGreaterThanOrEqual(3);

    // 6. Mod+S stashes the draft and ONLY then reveals the small stash badge
    act(() => {
      textbox.dispatchEvent(new KeyboardEvent("keydown", { key: "s", ctrlKey: true, bubbles: true, cancelable: true }));
    });
    expect(composerRoot.querySelector('[data-composer-stash-button="true"]')).toBeNull();
    expect(composerRoot.querySelector('[data-prompt-stash-badge="true"]')).not.toBeNull();
    expect(handle!.getValue()).toBe("");

    // 7. Typing + Enter sends and clears cleanly
    act(() => handle!.setValue("Ship two-row composer", { focus: "end" }));
    act(() => {
      textbox.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
    });
    expect(sent).toEqual(["Ship two-row composer"]);
    expect(handle!.getValue()).toBe("");
  });

  it("focuses the inline editor when clicking empty padding on the composer surface while ignoring interactive controls", () => {
    function FocusHarness() {
      const [value, setValue] = useState("");
      return createElement(V1ThreadComposer, {
        variant: "bot",
        drawer: createElement("div", { "data-chat-composer-top-drawer": "true" }, "Approval drawer"),
        picker: createElement("button", { type: "button", "data-test-picker-btn": "" }, "Model"),
        send: createElement("button", { type: "button", "data-test-send-btn": "" }, "Send"),
        input: createElement(ComposerPromptEditor, {
          value,
          placeholder: "Message GOAT",
          ariaLabel: "Message GOAT",
          onChange: setValue,
          onSubmit: () => {},
        }),
      });
    }

    act(() => root.render(createElement(FocusHarness)));

    const surface = host.querySelector<HTMLElement>('[data-chat-composer-surface="true"]')!;
    const body = host.querySelector<HTMLElement>('[data-chat-composer-body="true"]')!;
    const drawer = host.querySelector<HTMLElement>('[data-chat-composer-top-drawer="true"]')!;
    const editor = host.querySelector<HTMLElement>('[data-testid="composer-editor"]')!;
    const pickerBtn = host.querySelector<HTMLButtonElement>("[data-test-picker-btn]")!;

    expect(document.activeElement).not.toBe(editor);

    // Clicking empty padding on Row 1 body focuses TipTap editor
    act(() => {
      body.dispatchEvent(new MouseEvent("mousedown", { button: 0, bubbles: true, cancelable: true }));
    });
    expect(document.activeElement).toBe(editor);

    // Clicking an interactive button does NOT steal focus back to the editor
    act(() => {
      pickerBtn.focus();
      pickerBtn.dispatchEvent(new MouseEvent("mousedown", { button: 0, bubbles: true, cancelable: true }));
    });
    expect(document.activeElement).toBe(pickerBtn);

    // Clicking top drawer does NOT steal focus back to the editor
    act(() => {
      drawer.dispatchEvent(new MouseEvent("mousedown", { button: 0, bubbles: true, cancelable: true }));
    });
    expect(document.activeElement).toBe(pickerBtn);

    // Clicking outer surface padding focuses the editor again
    act(() => {
      surface.dispatchEvent(new MouseEvent("mousedown", { button: 0, bubbles: true, cancelable: true }));
    });
    expect(document.activeElement).toBe(editor);
  });

  it("renders variant='bot' in the same two-row layout without coding-only runtimeMode, with per-bot draftKey and CJK IME guard", () => {
    const sent: string[] = [];
    let handle: ComposerEditorHandle | null = null;
    let switchBot!: (botId: string) => void;

    function BotHarness() {
      const [botId, setBotId] = useState("main");
      switchBot = setBotId;
      const editorRef = useRef<ComposerEditorHandle | null>(null);
      const state = useThreadComposerState({
        threadId: null,
        draftKey: `bot:${botId}`,
        editorRef,
      });

      const onSubmit = () => {
        const snap = state.snapshotForSend();
        const text = state.buildSubmitPayload(snap.text).trim();
        if (!text) return;
        sent.push(`${botId}:${text}`);
        state.recordSent(text);
        state.clearAfterSend(snap.text, snap.largePastes);
      };

      return createElement(V1ThreadComposer, {
        variant: "bot",
        picker: createElement("span", { "data-bot-picker": "true" }, "BotModel"),
        send: createElement("button", { type: "button", "data-send": "", onClick: onSubmit }, "Send"),
        input: createElement(ComposerPromptEditor, {
          ref: (inst) => {
            editorRef.current = inst;
            handle = inst;
          },
          value: state.draft,
          placeholder: `Message ${botId}`,
          ariaLabel: `Message ${botId}`,
          sendShortcut: "enter",
          richTextEnabled: true,
          onChange: state.setDraft,
          onSubmit,
        }),
      });
    }

    act(() => root.render(createElement(BotHarness)));

    const composerRoot = host.querySelector<HTMLElement>("[data-goat2-composer]")!;
    const surface = host.querySelector<HTMLElement>('[data-chat-composer-surface="true"]')!;
    expect(composerRoot.getAttribute("data-composer-variant")).toBe("bot");
    expect(composerRoot.hasAttribute("data-composer-layout")).toBe(false);
    expect(surface.querySelector('[data-chat-composer-body="true"]')).not.toBeNull();
    expect(surface.querySelector('[data-chat-composer-footer="true"]')).not.toBeNull();
    // Coding-only runtime mode control MUST NOT render in bot variant
    expect(composerRoot.querySelector('[aria-label="Runtime mode"]')).toBeNull();
    expect(composerRoot.querySelector('[data-resting-block="mode"]')).toBeNull();
    // No quota ring, no stash footer button
    expect(composerRoot.querySelector("[data-provider-quota-ring]")).toBeNull();
    expect(composerRoot.querySelector('[data-composer-stash-button="true"]')).toBeNull();

    // Per-bot draft persistence across bot switches
    act(() => handle!.setValue("Draft for main bot"));
    act(() => switchBot("reviewer"));
    expect(handle!.getValue()).toBe("");
    act(() => handle!.setValue("Draft for reviewer"));
    act(() => switchBot("main"));
    expect(handle!.getValue()).toBe("Draft for main bot");

    // CJK IME guard (isComposing & keyCode === 229) blocks submit
    const textbox = host.querySelector<HTMLElement>('[role="textbox"][aria-label="Message main"]')!;
    act(() => {
      textbox.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", isComposing: true, bubbles: true, cancelable: true }));
      textbox.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", keyCode: 229, bubbles: true, cancelable: true }));
    });
    expect(sent).toEqual([]);

    // Normal Enter sends and clears
    act(() => {
      textbox.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
    });
    expect(sent).toEqual(["main:Draft for main bot"]);
    expect(handle!.getValue()).toBe("");
  });

  it("wires live attach picker, drag-and-drop, attachment previews, retry, and removal without data-planned", () => {
    const added: File[][] = [];
    const removed: string[] = [];
    const retried: string[] = [];

    let setAvailable!: (next: boolean) => void;

    function AttachHarness({ initialItems }: { readonly initialItems: ComposerUploadItem[] }) {
      const [items, setItems] = useState<ComposerUploadItem[]>(initialItems);
      const [available, setAvail] = useState(true);
      setAvailable = setAvail;
      const uploads: ComposerUploads = {
        available,
        add: (files) => {
          added.push(files);
        },
        remove: (id) => {
          removed.push(id);
          setItems((prev) => prev.filter((item) => item.id !== id));
        },
        retry: (id) => {
          retried.push(id);
        },
        clearSent: () => setItems([]),
        items,
        attachments: [],
        pending: items.some((item) => item.status === "uploading"),
        hasFailed: items.some((item) => item.status === "failed"),
      };
      return createElement(V1ThreadComposer, {
        variant: "thread",
        attachments: uploads,
        picker: createElement("span", null, "Model"),
        send: createElement("button", { type: "button" }, "Send"),
        input: createElement(ComposerPromptEditor, {
          value: "",
          placeholder: "Message",
          onChange: () => {},
          onSubmit: () => {},
        }),
      });
    }

    act(() =>
      root.render(
        createElement(AttachHarness, {
          initialItems: [
            {
              id: "img-1",
              type: "image",
              name: "shot.png",
              mimeType: "image/png",
              sizeBytes: 2048,
              previewUrl: "blob:https://localhost/shot",
              status: "uploading",
              progress: 0.45,
            },
            {
              id: "img-bad-url",
              type: "image",
              name: "unsafe.png",
              mimeType: "image/png",
              sizeBytes: 128,
              previewUrl: "javascript:alert(1)",
              status: "ready",
            },
            {
              id: "file-1",
              type: "file",
              name: "notes.txt",
              mimeType: "text/plain",
              sizeBytes: 1536,
              status: "failed",
              reason: "Upload failed",
              retryable: true,
            },
          ],
        }),
      ),
    );

    expect(host.querySelector('[data-planned="attachments"]')).toBeNull();
    const attachBtn = host.querySelector<HTMLButtonElement>('[data-composer-attach="true"] button[aria-label="Attach files"]')!;
    const fileInput = host.querySelector<HTMLInputElement>('[data-composer-attach="true"] input[type="file"]')!;
    expect(attachBtn).not.toBeNull();
    expect(fileInput).not.toBeNull();
    expect(fileInput.multiple).toBe(true);

    // Clicking + triggers the hidden file input
    const clickSpy = vi.spyOn(fileInput, "click");
    act(() => attachBtn.click());
    expect(clickSpy).toHaveBeenCalledOnce();

    // Selecting files calls uploads.add
    const picked = new File(["hello"], "picked.txt", { type: "text/plain" });
    Object.defineProperty(fileInput, "files", { configurable: true, value: [picked] });
    act(() => {
      fileInput.dispatchEvent(new Event("change", { bubbles: true }));
    });
    expect(added).toHaveLength(1);
    expect(added[0]?.[0]?.name).toBe("picked.txt");

    // Drag-and-drop highlights composer surface and adds dropped files
    const surface = host.querySelector<HTMLElement>('[data-chat-composer-surface="true"]')!;
    const dropped = new File(["img"], "drop.png", { type: "image/png" });
    const dt = { types: ["Files"], files: [dropped], dropEffect: "" };
    const dragOver = new Event("dragover", { bubbles: true, cancelable: true });
    Object.defineProperty(dragOver, "dataTransfer", { value: dt });
    act(() => {
      surface.dispatchEvent(dragOver);
    });
    expect(surface.getAttribute("data-drag-over")).toBe("true");
    const dropEvent = new Event("drop", { bubbles: true, cancelable: true });
    Object.defineProperty(dropEvent, "dataTransfer", { value: dt });
    act(() => {
      surface.dispatchEvent(dropEvent);
    });
    expect(surface.hasAttribute("data-drag-over")).toBe(false);
    expect(added).toHaveLength(2);
    expect(added[1]?.[0]?.name).toBe("drop.png");

    // Previews, sanitizeMediaUrl, progress, retry, and removal match v1 ComposerAttachmentStrip
    expect(host.querySelector('[data-composer-attachment="img-1"] img')?.getAttribute("src")).toBe("blob:https://localhost/shot");
    expect(host.querySelector('[data-composer-attachment="img-bad-url"] img')).toBeNull();
    expect(host.querySelector('[data-composer-attachment="img-1"]')?.textContent).toContain("45%");
    expect(host.querySelector('[data-composer-attachment="file-1"]')?.textContent).toContain("notes.txt");
    expect(host.querySelector('[data-composer-attachment="file-1"]')?.textContent).toContain("Upload failed");

    // Drag highlight clears if canAttach flips false mid-drag
    const dragOver2 = new Event("dragover", { bubbles: true, cancelable: true });
    Object.defineProperty(dragOver2, "dataTransfer", { value: dt });
    act(() => {
      surface.dispatchEvent(dragOver2);
    });
    expect(surface.getAttribute("data-drag-over")).toBe("true");
    act(() => setAvailable(false));
    expect(surface.hasAttribute("data-drag-over")).toBe(false);

    const retryBtn = host.querySelector<HTMLButtonElement>('button[aria-label="Retry upload for notes.txt"]')!;
    act(() => retryBtn.click());
    expect(retried).toEqual(["file-1"]);

    const removeBtn = host.querySelector<HTMLButtonElement>('button[aria-label="Remove shot.png"]')!;
    act(() => removeBtn.click());
    expect(removed).toEqual(["img-1"]);
    expect(host.querySelector('[data-composer-attachment="img-1"]')).toBeNull();
  });

  it("filters runtime mode dropdown options per provider driver while always preserving the thread's real active runtimeMode truthfully", () => {
    // Pure capability matrix checks (including fx full-access support in GOAT 2 & forward-compatible entry fields)
    expect(resolveProviderSupportedRuntimeModes({ providerDriver: "muse" })).toEqual([
      "approval-required",
      "full-access",
    ]);
    expect(resolveProviderSupportedRuntimeModes({ providerDriver: "grok" })).toEqual([
      "approval-required",
      "auto",
      "full-access",
    ]);
    expect(resolveProviderSupportedRuntimeModes({ providerDriver: "pi" })).toEqual([
      "approval-required",
      "auto-accept-edits",
      "full-access",
    ]);
    expect(resolveProviderSupportedRuntimeModes({ providerDriver: "cursorCloud" })).toEqual([
      "full-access",
    ]);
    expect(resolveProviderSupportedRuntimeModes({ providerDriver: "claudeCloud" })).toEqual([
      "approval-required",
    ]);
    expect(
      resolveProviderSupportedRuntimeModes({
        providerDriver: "fx",
        providerEntry: {
          driver: "fx",
          probe: { message: "This agent has no full-access mode." },
        } as unknown as ServerProviderEntry,
      }),
    ).toEqual(["approval-required", "auto", "full-access"]);
    expect(
      resolveProviderSupportedRuntimeModes({
        providerEntry: {
          driver: "codex",
          supportedRuntimeModes: ["approval-required", "auto"],
        } as unknown as ServerProviderEntry,
      }),
    ).toEqual(["approval-required", "auto"]);

    let renderSeq = 0;
    const renderModeDropdown = (props: {
      runtimeMode: string;
      providerDriver?: string;
      supportedRuntimeModes?: ReadonlyArray<RuntimeMode>;
    }) => {
      renderSeq += 1;
      act(() =>
        root.render(
          createElement(V1ThreadComposer, {
            key: `mode-case-${renderSeq}`,
            variant: "thread",
            runtimeMode: props.runtimeMode,
            onRuntimeModeChange: () => {},
            providerDriver: props.providerDriver,
            supportedRuntimeModes: props.supportedRuntimeModes,
            picker: createElement("span", null, "Model"),
            send: createElement("button", { type: "button" }, "Send"),
            input: createElement(ComposerPromptEditor, {
              value: "",
              placeholder: "Message",
              onChange: () => {},
              onSubmit: () => {},
            }),
          }),
        ),
      );
      const trigger = host.querySelector<HTMLButtonElement>('[aria-label="Runtime mode"]')!;
      expect(trigger).not.toBeNull();
      const triggerText = trigger.textContent?.trim() ?? "";
      const triggerClassName = trigger.className;
      act(() => trigger.click());
      const optionLabels = Array.from(document.querySelectorAll<HTMLElement>('[role="option"]')).map(
        (el) => el.querySelector("span")?.textContent?.trim() ?? el.textContent?.trim() ?? "",
      );
      return { triggerText, triggerClassName, optionLabels };
    };

    // muse in supported "full-access" -> only Supervised + Full access
    const muse = renderModeDropdown({ runtimeMode: "full-access", providerDriver: "muse" });
    expect(muse.triggerText).toBe("Full access");
    expect(muse.triggerClassName).toContain("text-(--fg-primary)");
    expect(muse.optionLabels).toEqual(["Supervised", "Full access"]);

    // grok in supported "auto" -> omits Auto-accept edits
    const grok = renderModeDropdown({ runtimeMode: "auto", providerDriver: "grok" });
    expect(grok.triggerText).toBe("Auto");
    expect(grok.optionLabels).toEqual(["Supervised", "Auto", "Full access"]);

    // pi in supported "auto-accept-edits" -> omits Auto
    const pi = renderModeDropdown({ runtimeMode: "auto-accept-edits", providerDriver: "pi" });
    expect(pi.triggerText).toBe("Auto-accept edits");
    expect(pi.optionLabels).toEqual(["Supervised", "Auto-accept edits", "Full access"]);
    const omo = renderModeDropdown({ runtimeMode: "auto-accept-edits", providerDriver: "omo" });
    expect(omo.optionLabels).toEqual(["Supervised", "Auto-accept edits", "Auto", "Full access"]);

    // cursorCloud in "full-access" -> only Full access
    const cursorCloud = renderModeDropdown({
      runtimeMode: "full-access",
      providerDriver: "cursorCloud",
    });
    expect(cursorCloud.triggerText).toBe("Full access");
    expect(cursorCloud.optionLabels).toEqual(["Full access"]);

    // P1 regression guard: when a thread is ALREADY running in "full-access" (or another mode outside
    // the provider's supported list, e.g. forked thread), NEVER disguise it as "Supervised" — display
    // the real active mode with its primary ink styling while restricting other choices to supported modes.
    const preservedFullAccess = renderModeDropdown({
      runtimeMode: "full-access",
      providerDriver: "codex",
      supportedRuntimeModes: ["approval-required", "auto"],
    });
    expect(preservedFullAccess.triggerText).toBe("Full access");
    expect(preservedFullAccess.triggerClassName).toContain("text-(--fg-primary)");
    expect(preservedFullAccess.optionLabels).toEqual(["Supervised", "Auto", "Full access"]);

    // muse thread inheriting "auto" keeps showing "Auto" rather than falsely showing "Supervised"
    const museInheritedAuto = renderModeDropdown({ runtimeMode: "auto", providerDriver: "muse" });
    expect(museInheritedAuto.triggerText).toBe("Auto");
    expect(museInheritedAuto.optionLabels).toEqual(["Supervised", "Auto", "Full access"]);
  });

  it("keeps composer usage chip silent below 80% or when stale, surfaces calm warning/exhausted chips at threshold, and routes click to model switch", () => {
    const makeUsage = (overrides: Partial<UsageSelection>): UsageSelection => ({
      state: "value",
      stale: false,
      checkedAt: "2026-12-01T12:00:00Z",
      label: "5-hour window",
      kind: "primary",
      remainingPercent: 50,
      low: false,
      exhausted: false,
      resetsAt: null,
      ...overrides,
    });

    const onSwitchModel = vi.fn();
    const modelChipClick = vi.fn();

    const renderWithUsage = (
      providerUsage: UsageSelection | null,
      opts?: { readonly includeSwitchHandler?: boolean; readonly dropTargetKey?: string },
    ) => {
      act(() =>
        root.render(
          createElement(V1ThreadComposer, {
            variant: "thread",
            dropTargetKey: opts?.dropTargetKey,
            runtimeMode: "full-access",
            onRuntimeModeChange: () => {},
            providerUsage,
            onSwitchModel: opts?.includeSwitchHandler === false ? undefined : onSwitchModel,
            picker: createElement(
              "span",
              { "data-model-chip": "true" },
              createElement(
                "button",
                { type: "button", onClick: modelChipClick },
                "GPT-5.4",
              ),
            ),
            send: createElement("button", { type: "button" }, "Send"),
            input: createElement(ComposerPromptEditor, {
              value: "",
              placeholder: "Message",
              onChange: () => {},
              onSubmit: () => {},
            }),
          }),
        ),
      );
    };

    // 0%, 50%, 79% used, and stale 95% used -> 100% silent
    for (const usage of [
      null,
      makeUsage({ remainingPercent: 100 }),
      makeUsage({ remainingPercent: 50 }),
      makeUsage({ remainingPercent: 21 }),
      makeUsage({ remainingPercent: 5, stale: true }),
    ]) {
      renderWithUsage(usage);
      expect(host.querySelector("[data-composer-usage-chip]")).toBeNull();
      expect(host.querySelector("[data-provider-quota-ring]")).toBeNull();
    }

    // 80% used (20% remaining) -> warning chip
    renderWithUsage(makeUsage({ remainingPercent: 20 }));
    const warnChip = host.querySelector<HTMLButtonElement>('[data-composer-usage-chip="warning"]');
    expect(warnChip).not.toBeNull();
    expect(warnChip?.textContent).toContain("80% quota");
    expect(warnChip?.getAttribute("title")).toBeNull();
    expect(warnChip?.getAttribute("aria-label")).toContain("80% used");
    expect(host.querySelector("[data-provider-quota-ring]")).toBeNull();
    // Quiet inline text inside the composer: no boxed border or tinted pill at rest, the dot carries the level.
    const warnClasses = warnChip?.className.split(/\s+/) ?? [];
    expect(warnClasses).not.toContain("border");
    expect(warnClasses).not.toContain("rounded-full");
    expect(warnClasses.some((name) => name.startsWith("bg-") || name.startsWith("border-"))).toBe(false);
    expect(warnChip?.querySelector("[data-composer-usage-dot]")?.className).toContain("bg-(--signal-warning)");

    act(() => warnChip!.click());
    expect(onSwitchModel).toHaveBeenCalledTimes(1);

    // 100% used -> exhausted chip
    renderWithUsage(makeUsage({ remainingPercent: 0 }), { includeSwitchHandler: false });
    const exhaustedByPercent = host.querySelector<HTMLButtonElement>(
      '[data-composer-usage-chip="exhausted"]',
    );
    expect(exhaustedByPercent).not.toBeNull();
    expect(exhaustedByPercent?.textContent).toContain("Quota reached");

    // Clicking without onSwitchModel falls back to clicking [data-model-chip] button
    act(() => exhaustedByPercent!.click());
    expect(modelChipClick).toHaveBeenCalledTimes(1);

    // exhausted: true even with nonzero remainingPercent -> exhausted chip
    renderWithUsage(makeUsage({ remainingPercent: 40, exhausted: true }), {
      dropTargetKey: "thread:t-status-1",
    });
    expect(host.querySelector('[data-composer-usage-chip="exhausted"]')).not.toBeNull();

    // Opening /status sheet for this composer's scopeKey mounts ComposerStatusSheet inside form
    act(() => {
      openComposerStatusSheet("thread:t-status-1", {
        providerModel: "Codex · gpt-5.4",
        machine: "Local host · connected",
        workspace: "/repo",
        contextUsage: "25% used (50k / 200k tokens)",
      });
    });
    expect(host.querySelector('[data-composer-status-sheet="true"]')).not.toBeNull();
  });

  it("does not re-render V1ThreadComposer or idle useComposerTriggers on 60fps HostSnapshot streaming deltas or unrelated card updates", () => {
    const listeners = new Set<() => void>();
    const makeCard = (id: string, model: string, excerpt: string): ThreadCard =>
      ({
        id,
        kind: "user",
        botId: null,
        title: `Thread ${id}`,
        projectId: "proj-1",
        parent: null,
        engine: {
          providerInstanceId: "codex",
          modelSelection: { instanceId: "codex", model },
          runtimeMode: "full-access",
          cwd: "/repo",
        },
        status: "running",
        needsYou: null,
        latestAnswerExcerpt: excerpt,
        archivedAt: null,
        updatedAt: "2026-12-01T12:00:00.000Z",
        appliedSeq: 1,
      }) as unknown as ThreadCard;

    let snapshot = {
      connection: "open",
      everConnected: true,
      fromCache: false,
      outbox: [],
      demo: null,
      state: {
        cards: {
          "t-active": makeCard("t-active", "gpt-5.4", "Initial"),
          "t-other": makeCard("t-other", "gpt-5.4", "Other initial"),
        },
        bots: {},
        threads: {
          "t-active": { streaming: { a1: "Hello" } },
        },
      },
    } as unknown as HostSnapshot;

    const emitSnapshot = (next: HostSnapshot) => {
      snapshot = next;
      for (const listener of [...listeners]) listener();
    };

    const fakeClient = {
      getSnapshot: () => snapshot,
      subscribe: (cb: () => void) => {
        listeners.add(cb);
        return () => {
          listeners.delete(cb);
        };
      },
      watchSettings: () => () => {},
      setDocumentHidden: () => {},
    } as unknown as HostClient;

    let composerRenders = 0;
    let triggerRenders = 0;

    function TriggerObserver() {
      triggerRenders += 1;
      const editorRef = useRef<ComposerEditorHandle | null>(null);
      useComposerTriggers({
        cwd: "/repo",
        threadId: "t-active",
        sideChatAvailable: false,
        canFork: false,
        editorRef,
      });
      return null;
    }

    const staticPicker = createElement("span", null, "Model");
    const staticSend = createElement("button", { type: "button" }, "Send");
    const staticInput = createElement(ComposerPromptEditor, {
      value: "",
      placeholder: "Message",
      onChange: () => {},
      onSubmit: () => {},
    });

    act(() =>
      root.render(
        createElement(
          HostProvider,
          { value: { client: fakeClient, now: () => new Date(), desktop: false, build: null } } as Parameters<typeof HostProvider>[0],
          createElement(TriggerObserver),
          createElement(
            Profiler,
            {
              id: "composer",
              onRender: () => {
                composerRenders += 1;
              },
            },
            createElement(V1ThreadComposer, {
              variant: "thread",
              dropTargetKey: "thread:t-active",
              runtimeMode: "full-access",
              onRuntimeModeChange: () => {},
              picker: staticPicker,
              send: staticSend,
              input: staticInput,
            }),
          ),
        ),
      ),
    );

    const initialComposerRenders = composerRenders;
    const initialTriggerRenders = triggerRenders;

    // 1. Simulate 20 separate 60fps streaming delta frames (new HostSnapshot + new state.threads each frame).
    for (let i = 0; i < 20; i += 1) {
      act(() => {
        emitSnapshot({
          ...snapshot,
          state: {
            ...snapshot.state,
            threads: {
              ...snapshot.state.threads,
              "t-active": { streaming: { a1: `Chunk ${i}` } } as never,
            },
          },
        });
      });
    }
    expect(composerRenders).toBe(initialComposerRenders);
    expect(triggerRenders).toBe(initialTriggerRenders);

    // 2. Simulate unrelated thread card update AND active thread excerpt/status churn (engine unchanged).
    act(() => {
      emitSnapshot({
        ...snapshot,
        state: {
          ...snapshot.state,
          cards: {
            "t-active": makeCard("t-active", "gpt-5.4", "Streaming excerpt changed"),
            "t-other": makeCard("t-other", "claude-sonnet-4-6", "Another thread moved"),
          },
        },
      });
    });
    expect(composerRenders).toBe(initialComposerRenders);
    expect(triggerRenders).toBe(initialTriggerRenders);

    // 3. When the active thread's modelSelection ACTUALLY changes, V1ThreadComposer updates.
    act(() => {
      emitSnapshot({
        ...snapshot,
        state: {
          ...snapshot.state,
          cards: {
            ...snapshot.state.cards,
            "t-active": makeCard("t-active", "gpt-6-luna", "Model switched"),
          },
        },
      });
    });
    expect(composerRenders).toBe(initialComposerRenders + 1);
    expect(triggerRenders).toBe(initialTriggerRenders);
  });

  it("expands @Browser / @Computer capability chips into <goat_context version=\"1\"> on submit and recalls editable chips on ArrowUp", async () => {
    const sent: string[] = [];
    let handle: ComposerEditorHandle | null = null;

    function CapabilitySubmitHarness() {
      const editorRef = useRef<ComposerEditorHandle | null>(null);
      const state = useThreadComposerState({ threadId: "t-cap-submit", editorRef });

      const onSubmit = () => {
        const snap = state.snapshotForSend();
        const text = state.buildSubmitPayload(snap.text).trim();
        if (!text) return;
        sent.push(text);
        state.recordSent(text);
        state.clearAfterSend(snap.text, snap.largePastes);
      };

      return createElement(V1ThreadComposer, {
        variant: "thread",
        runtimeMode: "full-access",
        onRuntimeModeChange: () => {},
        picker: createElement("span"),
        send: createElement("button", { type: "button", onClick: onSubmit }, "Send"),
        input: createElement(ComposerPromptEditor, {
          ref: (inst) => {
            editorRef.current = inst;
            handle = inst;
          },
          value: state.draft,
          placeholder: "Ask anything",
          sendShortcut: "enter",
          richTextEnabled: true,
          onChange: state.setDraft,
          onSubmit,
          onHistoryNavigate: state.navigateHistory,
        }),
      });
    }

    act(() => root.render(createElement(CapabilitySubmitHarness)));
    const textbox = host.querySelector<HTMLElement>('[role="textbox"]')!;

    await act(async () => {
      handle!.setValue("Open [@Browser](capability:browser) docs", { focus: "end" });
      await Promise.resolve();
    });
    const chip = host.querySelector('[data-composer-capability-chip="true"][data-capability-id="capability_browser"]');
    expect(chip).not.toBeNull();
    // The composer shows the capability as icon + label, without the '@' of a person or file mention.
    expect(chip!.textContent).toBe("Browser");
    expect(chip!.querySelector("svg")).not.toBeNull();

    await act(async () => {
      textbox.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
      await Promise.resolve();
    });
    expect(sent).toHaveLength(1);
    expect(sent[0]).toContain("Open [Capability: Browser; ref=capability_browser] docs");
    expect(sent[0]).toContain('<goat_context version="1">\n<context kind="capability" id="capability_browser">');
    expect(sent[0]).toContain("capability: browser");
    expect(handle!.getValue()).toBe("");

    // ArrowUp recalls clean editable capability markdown (not raw <goat_context> XML)
    await act(async () => {
      textbox.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowUp", bubbles: true, cancelable: true }));
      await Promise.resolve();
    });
    expect(handle!.getValue()).toBe("Open [@Browser](capability:browser) docs");
    expect(
      host.querySelector('[data-composer-capability-chip="true"][data-capability-id="capability_browser"]'),
    ).not.toBeNull();
  });
});
