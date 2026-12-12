// @vitest-environment jsdom
import { act, createElement, useRef, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ComposerPromptEditor, type ComposerEditorHandle } from "./ComposerPromptEditor.tsx";
import { V1ThreadComposer } from "./V1ThreadComposer.tsx";
import {
  ComposerStashBadge,
  ComposerStashButton,
  ComposerStashMenu,
} from "./ComposerStashControls.tsx";
import { useThreadComposerState } from "./useThreadComposerState.ts";
import {
  __resetComposerDraftStoreForTests,
  getComposerDraft,
} from "./composerDraftStore.ts";
import { __resetPromptHistoryForTests } from "./composerPromptHistory.ts";
import { __resetPromptStashForTests, usePromptStashStore } from "./promptStashStore.ts";
import { COMPOSER_PASTE_COLLAPSE_MIN_BYTES } from "@goat2/client";
import { DESKTOP_PASTE_AS_TEXT_EVENT } from "./largePaste.ts";
import { createMainComposerHandle } from "../composerHandleContext.ts";
import { draftWithInsert } from "../threads/mainComposer.ts";
import { readDomShortcutContext, resolveDailyShortcut } from "../ui-state/shortcuts.ts";
import {
  __resetKeybindingsForTests,
  upsertLocalKeybindingRule,
} from "../keybindingsStore.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let host: HTMLDivElement;
let root: Root;

function createClipboardEvent(opts: {
  plain?: string;
  html?: string;
  files?: File[];
  items?: Array<{ kind: string; getAsFile: () => File; webkitGetAsEntry: () => { isDirectory: boolean } }>;
}): ClipboardEvent {
  const event = new Event("paste", { bubbles: true, cancelable: true }) as ClipboardEvent;
  const clipboardData = {
    getData: (type: string) => {
      if (type === "text/plain") return opts.plain ?? "";
      if (type === "text/html") return opts.html ?? "";
      return "";
    },
    files: opts.files ?? [],
    items: opts.items ?? [],
    types: [
      ...(opts.plain !== undefined ? ["text/plain"] : []),
      ...(opts.html !== undefined ? ["text/html"] : []),
    ],
  };
  Object.defineProperty(event, "clipboardData", { value: clipboardData });
  return event;
}

beforeEach(() => {
  window.localStorage.clear();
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
  __resetComposerDraftStoreForTests();
  __resetPromptHistoryForTests();
  __resetPromptStashForTests();
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
  vi.restoreAllMocks();
});

describe("ComposerPromptEditor + V1ThreadComposer (TipTap rich composer integration)", () => {
  it("uses the configured interface font for the editor", () => {
    act(() => root.render(createElement(ComposerPromptEditor, {
      value: "", placeholder: "Message", onChange: () => {}, onSubmit: () => {},
    })));
    expect(host.querySelector('[data-composer-editor-container]')?.getAttribute("style"))
      .toContain("font-family: var(--font-sans)");
  });
  it("attaches a pasted file without inserting its ephemeral path", () => {
    const files = vi.fn();
    const changes = vi.fn();
    act(() => root.render(createElement(ComposerPromptEditor, { value: "", placeholder: "Message", onChange: changes, onSubmit: () => {}, onPasteFiles: files })));
    const file = new File(["x"], "file.png", {type: "image/png"});
    const paste = createClipboardEvent({ plain: "/var/folders/ab/cd/T/TemporaryItems/NSIRD_x/file.png", files: [file] });
    act(() => host.querySelector('[contenteditable="true"]')!.dispatchEvent(paste));
    expect(paste.defaultPrevented).toBe(true);
    expect(files).toHaveBeenCalledWith([file]);
    expect(changes).not.toHaveBeenCalled();
  });
  it("keeps ephemeral path text that does not name the pasted file", () => {
    const files = vi.fn();
    act(() => root.render(createElement(ComposerPromptEditor, { value: "", placeholder: "Message", onChange: () => {}, onSubmit: () => {}, onPasteFiles: files })));
    const file = new File(["x"], "file.png", {type: "image/png"});
    const paste = createClipboardEvent({ plain: "/var/folders/ab/cd/T/TemporaryItems/NSIRD_x/other.png", files: [file] });
    act(() => host.querySelector('[contenteditable="true"]')!.dispatchEvent(paste));
    expect(files).not.toHaveBeenCalled();
  });
  it("stacks pasted thread links as removable thread chips that send as thread references", async () => {
    let handle: ComposerEditorHandle | null = null;
    const records: unknown[] = [];
    function Harness() {
      const [value, setValue] = useState("");
      return createElement(ComposerPromptEditor, {
        ref: (instance) => { handle = instance; }, value, placeholder: "Message",
        onChange: setValue, onSubmit: () => {},
        onContextRecordsChange: (next) => records.push(next),
      });
    }
    act(() => root.render(createElement(Harness)));
    const editor = host.querySelector('[contenteditable="true"]')!;
    const paste = createClipboardEvent({
      plain: "[Fix login](goat-thread://v1/thr_a)\n[Thread: Wave F](thread:node-cc05:thr_b)\n",
    });
    await act(async () => editor.dispatchEvent(paste));
    expect(paste.defaultPrevented).toBe(true);
    expect(handle!.getValue()).toBe("[Thread: Fix login](thread:thr_a) [Thread: Wave F](thread:node-cc05:thr_b) ");
    const chips = host.querySelectorAll('[data-composer-chip="thread"]');
    expect(Array.from(chips, (chip) => chip.textContent)).toEqual(["Fix login", "Wave F· node-cc05"]);
    expect(host.textContent).not.toContain("goat-thread://");
    // One click on the chip's × removes it.
    const remove = chips[0]!.querySelector<HTMLButtonElement>("[data-composer-thread-remove]")!;
    expect(remove.getAttribute("aria-label")).toBe("Remove Fix login");
    await act(async () => remove.click());
    expect(host.querySelectorAll('[data-composer-chip="thread"]')).toHaveLength(1);
    expect(handle!.getValue()).not.toContain("thr_a");
    // Cmd/Ctrl+Shift+V keeps a link as text.
    act(() => window.dispatchEvent(new Event(DESKTOP_PASTE_AS_TEXT_EVENT)));
    const plain = createClipboardEvent({ plain: "goat-thread://v1/thr_c" });
    await act(async () => editor.dispatchEvent(plain));
    expect(host.querySelectorAll('[data-composer-chip="thread"]')).toHaveLength(1);
  });
  // #5665: "Copy > Thread link" now writes a link a person can open outside GOAT (the desktop channel scheme, or this
  // page's origin in a browser); pasted back into a composer it is the same thread chip.
  it("turns a copied desktop or same-origin thread link into a thread chip", async () => {
    let handle: ComposerEditorHandle | null = null;
    function Harness() {
      const [value, setValue] = useState("");
      return createElement(ComposerPromptEditor, { ref: (instance) => { handle = instance; }, value, placeholder: "Message", onChange: setValue, onSubmit: () => {} });
    }
    act(() => root.render(createElement(Harness)));
    const editor = host.querySelector('[contenteditable="true"]')!;
    const paste = createClipboardEvent({
      plain: `[Fix login](goat2-nightly://threads/thr_a)\n[Wave F](goat2-nightly://threads/thr_b?machine=node-cc05)\n[Web](${window.location.origin}/threads/thr_c)\n`,
    });
    await act(async () => editor.dispatchEvent(paste));
    expect(paste.defaultPrevented).toBe(true);
    expect(handle!.getValue()).toBe("[Thread: Fix login](thread:thr_a) [Thread: Wave F](thread:node-cc05:thr_b) [Thread: Web](thread:thr_c) ");
    expect(host.textContent).not.toContain("://threads/");
  });

  it("inserts voice text at the current selection without replacing surrounding edits", () => {
    let handle: ComposerEditorHandle | null = null;
    function Harness() {
      const [value, setValue] = useState("hello world");
      return createElement(ComposerPromptEditor, {
        ref: (instance) => { handle = instance; }, value, placeholder: "Message",
        onChange: setValue, onSubmit: () => {},
      });
    }
    act(() => root.render(createElement(Harness)));
    const textbox = host.querySelector<HTMLElement>('[role="textbox"]')!;
    const text = textbox.querySelector("p")!.firstChild!;
    act(() => {
      textbox.focus();
      const range = document.createRange();
      range.setStart(text, 6); range.setEnd(text, 11);
      const selection = window.getSelection()!;
      selection.removeAllRanges(); selection.addRange(range);
      document.dispatchEvent(new Event("selectionchange"));
    });
    act(() => handle!.insertTextAtCursor("GOAT"));
    expect(handle!.getValue()).toBe("hello GOAT");
    act(() => handle!.insertTextAtCursor("!"));
    expect(handle!.getValue()).toBe("hello GOAT!");
  });
  it("routes pasted folders and mixed files even when Finder supplies a folder name as text", () => {
    const folders = vi.fn();
    const files = vi.fn();
    act(() => root.render(createElement(ComposerPromptEditor, {
      value: "", placeholder: "Message", onChange: () => {}, onSubmit: () => {},
      onPasteFolders: folders, onPasteFiles: files,
    })));
    const editor = host.querySelector('[contenteditable="true"]')!;
    const folder = new File([], "folder");
    const file = new File(["x"], "file.txt");
    const folderItem = { kind: "file", getAsFile: () => folder, webkitGetAsEntry: () => ({ isDirectory: true }) };
    const fileItem = { kind: "file", getAsFile: () => file, webkitGetAsEntry: () => ({ isDirectory: false }) };
    const folderEvent = createClipboardEvent({ plain: "folder", files: [folder], items: [folderItem] });
    act(() => editor.dispatchEvent(folderEvent));
    expect(folderEvent.defaultPrevented).toBe(true);
    expect(folders).toHaveBeenCalledWith([folder]);
    expect(files).not.toHaveBeenCalled();
    const mixedEvent = createClipboardEvent({ plain: "folder", files: [folder, file], items: [folderItem, fileItem] });
    act(() => editor.dispatchEvent(mixedEvent));
    expect(mixedEvent.defaultPrevented).toBe(true);
    expect(files).toHaveBeenCalledWith([file]);
    expect(folders).toHaveBeenCalledTimes(2);
  });
  it("renders accessible TipTap textbox with placeholder, Enter submit, Shift+Enter newline, and IME guard", () => {
    const submitted: string[] = [];
    const changes: string[] = [];
    let handle: ComposerEditorHandle | null = null;

    function Harness() {
      const [value, setValue] = useState("");
      const ref = useRef<ComposerEditorHandle | null>(null);
      return createElement(ComposerPromptEditor, {
        ref: (instance) => {
          ref.current = instance;
          handle = instance;
        },
        value,
        placeholder: "Ask anything. @ files, $ skills, / commands",
        sendShortcut: "enter",
        richTextEnabled: true,
        onChange: (next) => {
          changes.push(next);
          setValue(next);
        },
        onSubmit: () => submitted.push(ref.current?.getValue() ?? value),
      });
    }

    act(() => root.render(createElement(Harness)));

    const textbox = host.querySelector<HTMLElement>('[role="textbox"][aria-label="Message"]');
    expect(textbox).not.toBeNull();
    expect(textbox?.getAttribute("aria-multiline")).toBe("true");
    expect(textbox?.getAttribute("aria-placeholder")).toBe("Ask anything. @ files, $ skills, / commands");
    expect(host.querySelector('[data-composer-placeholder="true"]')?.textContent).toBe(
      "Ask anything. @ files, $ skills, / commands",
    );

    // Type via imperative setValue and verify placeholder disappears
    act(() => handle!.setValue("Hello **world**"));
    expect(handle!.getValue()).toBe("Hello **world**");
    expect(textbox?.querySelector("strong")?.textContent).toBe("world");
    expect(host.querySelector('[data-composer-placeholder="true"]')).toBeNull();

    // IME composition Enter MUST NOT submit
    act(() => {
      const imeEvent = new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true, isComposing: true });
      textbox!.dispatchEvent(imeEvent);
    });
    expect(submitted).toEqual([]);

    // keyCode 229 Enter MUST NOT submit
    act(() => {
      const ime229 = new KeyboardEvent("keydown", { key: "Enter", keyCode: 229, bubbles: true, cancelable: true });
      textbox!.dispatchEvent(ime229);
    });
    expect(submitted).toEqual([]);

    // Reset clean value, then verify Shift+Enter inserts a newline without submitting
    act(() => handle!.setValue("Hello **world**", { focus: "end" }));
    act(() => {
      const shiftEnter = new KeyboardEvent("keydown", { key: "Enter", shiftKey: true, bubbles: true, cancelable: true });
      textbox!.dispatchEvent(shiftEnter);
    });
    expect(submitted).toEqual([]);
    expect(handle!.getValue()).toBe("Hello **world**\n");

    // Plain Enter submits the current editor content
    act(() => {
      const enter = new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true });
      textbox!.dispatchEvent(enter);
    });
    expect(submitted).toEqual(["Hello **world**\n"]);
    expect(changes).toContain("Hello **world**");
  });

  it("integrates draft persistence across thread switch & reload, send failure restore, ArrowUp/Down history, and Prompt Stash", () => {
    let failNextSend = false;
    const sentPayloads: string[] = [];
    let currentHandle: ComposerEditorHandle | null = null;
    let switchThread!: (id: string | null) => void;

    function ThreadComposerHarness({ initialThread }: { initialThread: string | null }) {
      const [threadId, setThreadId] = useState<string | null>(initialThread);
      switchThread = setThreadId;
      const editorRef = useRef<ComposerEditorHandle | null>(null);
      const state = useThreadComposerState({
        threadId,
        editorRef,
      });

      const handleSubmit = () => {
        const snapshot = state.snapshotForSend();
        const payload = state.buildSubmitPayload(snapshot.text).trim();
        if (!payload) return;
        if (failNextSend) {
          state.restoreAfterFailedSend(snapshot);
          return;
        }
        sentPayloads.push(payload);
        state.recordSent(payload);
        state.clearAfterSend(snapshot.text, snapshot.largePastes);
      };

      return createElement(V1ThreadComposer, {
        runtimeMode: "full-access",
        onRuntimeModeChange: () => {},
        picker: createElement("span", { "data-test-picker": "true" }, "Model"),
        send: createElement(
          "button",
          { type: "button", "data-test-send": "true", onClick: handleSubmit },
          "Send",
        ),
        stashBadge:
          state.stashEntries.length > 0
            ? createElement(ComposerStashBadge, {
                count: state.stashEntries.length,
                menuOpen: state.stashMenuOpen,
                onToggleMenu: () => state.setStashMenuOpen((o) => !o),
              })
            : null,
        stashMenu: state.stashMenuOpen
          ? createElement(ComposerStashMenu, {
              entries: state.stashEntries,
              shortcutLabel: state.stashShortcutLabel,
              onRestore: state.restoreStashEntry,
              onDelete: state.deleteStashEntry,
              onClose: () => state.setStashMenuOpen(false),
            })
          : null,
        footerExtra: createElement(ComposerStashButton, {
          disabled: !state.hasContent,
          shortcutLabel: state.stashShortcutLabel,
          onStash: () => void state.stashCurrentDraft(),
        }),
        input: createElement(ComposerPromptEditor, {
          ref: (instance) => {
            editorRef.current = instance;
            currentHandle = instance;
          },
          value: state.draft,
          placeholder: "Ask anything. @ files, $ skills, / commands",
          sendShortcut: "enter",
          richTextEnabled: true,
          largePastes: state.largePastes,
          onChange: state.setDraft,
          onSubmit: handleSubmit,
          onHistoryNavigate: state.navigateHistory,
          onStash: state.stashCurrentDraft,
          onLargePaste: state.handleLargePaste,
          onRemoveLargePaste: state.removeLargePaste,
          onExpandLargePaste: state.expandLargePaste,
        }),
      });
    }

    act(() => root.render(createElement(ThreadComposerHarness, { initialThread: "thread-A" })));

    // S24 + attachment button is live (no longer data-planned), no provider quota ring
    expect(host.querySelector('[data-planned="attachments"]')).toBeNull();
    expect(host.querySelector('[data-composer-attach="true"] button[aria-label="Attach files"]')).not.toBeNull();
    expect(host.querySelector('[data-provider-quota-ring]')).toBeNull();

    // 1. Draft persistence across thread switch
    act(() => currentHandle!.setValue("Draft in A"));
    act(() => switchThread("thread-B"));
    expect(currentHandle!.getValue()).toBe("");
    act(() => currentHandle!.setValue("Draft in B"));
    act(() => switchThread("thread-A"));
    expect(currentHandle!.getValue()).toBe("Draft in A");

    // 2. Send success clears persisted draft and records history
    const textbox = () => host.querySelector<HTMLElement>('[role="textbox"][aria-label="Message"]')!;
    act(() => {
      textbox().dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
    });
    expect(sentPayloads).toEqual(["Draft in A"]);
    expect(currentHandle!.getValue()).toBe("");

    // Send a second prompt
    act(() => currentHandle!.setValue("Second prompt in A"));
    act(() => {
      textbox().dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
    });
    expect(sentPayloads).toEqual(["Draft in A", "Second prompt in A"]);

    // 3. ArrowUp on a non-empty draft does NOT hijack; ArrowUp on empty composer recalls sent history, ArrowDown returns to empty
    act(() => currentHandle!.setValue("Unsent work", { focus: "start" }));
    act(() => {
      textbox().dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowUp", bubbles: true, cancelable: true }));
    });
    expect(currentHandle!.getValue()).toBe("Unsent work");

    act(() => currentHandle!.setValue("", { focus: "start" }));
    act(() => {
      textbox().dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowUp", bubbles: true, cancelable: true }));
    });
    expect(currentHandle!.getValue()).toBe("Second prompt in A");
    act(() => {
      textbox().dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowUp", bubbles: true, cancelable: true }));
    });
    expect(currentHandle!.getValue()).toBe("Draft in A");
    act(() => {
      textbox().dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true, cancelable: true }));
    });
    expect(currentHandle!.getValue()).toBe("Second prompt in A");
    act(() => {
      textbox().dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true, cancelable: true }));
    });
    expect(currentHandle!.getValue()).toBe("");

    // 4. Prompt Stash via Mod+S (Ctrl+S in jsdom non-mac) — Alt+S does NOT hijack
    act(() => currentHandle!.setValue("Unsent work"));
    act(() => {
      textbox().dispatchEvent(new KeyboardEvent("keydown", { key: "s", altKey: true, bubbles: true, cancelable: true }));
    });
    expect(currentHandle!.getValue()).toBe("Unsent work");
    act(() => {
      textbox().dispatchEvent(new KeyboardEvent("keydown", { key: "s", ctrlKey: true, bubbles: true, cancelable: true }));
    });
    expect(currentHandle!.getValue()).toBe("");
    const badge = host.querySelector<HTMLButtonElement>('[data-prompt-stash-badge="true"]');
    expect(badge).not.toBeNull();
    expect(badge?.textContent).toContain("1");

    // Open stash menu via Mod+S on empty composer, then press Enter while focus is in composer -> restores!
    act(() => {
      textbox().dispatchEvent(new KeyboardEvent("keydown", { key: "s", ctrlKey: true, bubbles: true, cancelable: true }));
    });
    expect(host.querySelector('[data-prompt-stash-menu="true"]')).not.toBeNull();
    act(() => {
      textbox().dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
    });
    expect(currentHandle!.getValue()).toBe("Unsent work");
    expect(host.querySelector('[data-prompt-stash-badge="true"]')).toBeNull();

    // Stash again via footer button, open menu, press Enter on Delete button -> does NOT restore!
    const stashBtn = host.querySelector<HTMLButtonElement>('[data-composer-stash-button="true"]');
    expect(stashBtn?.disabled).toBe(false);
    act(() => stashBtn!.click());
    expect(currentHandle!.getValue()).toBe("");
    act(() => host.querySelector<HTMLButtonElement>('[data-prompt-stash-badge="true"]')!.click());
    const deleteBtn = host.querySelector<HTMLButtonElement>('button[aria-label="Delete stashed prompt"]');
    expect(deleteBtn).not.toBeNull();
    act(() => {
      deleteBtn!.focus();
      deleteBtn!.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
    });
    // Capture-phase Enter must NOT have restored the prompt into the composer
    expect(currentHandle!.getValue()).toBe("");
    act(() => deleteBtn!.click());
    expect(host.querySelector('[data-prompt-stash-badge="true"]')).toBeNull();

    // 5. Large paste (>= 32KB) auto-collapses into pill, expands on send, restores on failed send!
    const huge1 = "A".repeat(COMPOSER_PASTE_COLLAPSE_MIN_BYTES + 100);
    const huge2 = "B".repeat(COMPOSER_PASTE_COLLAPSE_MIN_BYTES + 200);
    act(() => currentHandle!.setValue("Check logs:"));
    act(() => {
      textbox().dispatchEvent(createClipboardEvent({ plain: huge1 }));
      textbox().dispatchEvent(createClipboardEvent({ plain: huge2 }));
    });
    // Editor DOM stays small (does NOT contain 32KB raw dump)
    expect(currentHandle!.getValue()).toBe("Check logs:");
    expect(host.querySelectorAll("[data-large-paste-chip]")).toHaveLength(2);

    // Failed send preserves BOTH text and collapsed large paste chips
    failNextSend = true;
    act(() => {
      textbox().dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
    });
    expect(currentHandle!.getValue()).toBe("Check logs:");
    expect(host.querySelectorAll("[data-large-paste-chip]")).toHaveLength(2);

    // Successful send expands both large paste chips in exact insertion order and clears them
    failNextSend = false;
    act(() => {
      textbox().dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
    });
    expect(sentPayloads.at(-1)).toBe(`Check logs:\n\n${huge1}\n\n${huge2}`);
    expect(currentHandle!.getValue()).toBe("");
    expect(host.querySelectorAll("[data-large-paste-chip]")).toHaveLength(0);
  });

  it("handles Cmd/Ctrl+Shift+V paste-as-plain-text (strips HTML, bypasses auto-collapse) and delegates pasted files", () => {
    const pastedFiles: File[][] = [];
    const collapsedPastes: string[] = [];
    let handle: ComposerEditorHandle | null = null;

    function PasteHarness() {
      const [value, setValue] = useState("");
      return createElement(ComposerPromptEditor, {
        ref: (instance) => {
          handle = instance;
        },
        value,
        placeholder: "Paste here",
        richTextEnabled: true,
        onChange: setValue,
        onSubmit: () => {},
        onLargePaste: (text) => collapsedPastes.push(text),
        onPasteFiles: (files) => pastedFiles.push([...files]),
      });
    }

    act(() => root.render(createElement(PasteHarness)));
    const textbox = host.querySelector<HTMLElement>('[role="textbox"][aria-label="Message"]')!;

    // Arm paste-as-plain-text via desktop event (same path as Cmd/Ctrl+Shift+V) and paste rich HTML
    act(() => {
      window.dispatchEvent(new Event(DESKTOP_PASTE_AS_TEXT_EVENT));
      textbox.dispatchEvent(
        createClipboardEvent({
          plain: "Plain text only",
          html: "<strong>Bold HTML</strong> <em>Italic</em>",
        }),
      );
    });
    expect(handle!.getValue()).toBe("Plain text only");
    expect(textbox.querySelector("strong")).toBeNull();
    expect(collapsedPastes).toEqual([]);

    // Pasting a file delegates to onPasteFiles (S24 attachment paste intact)
    const file = new File(["png-bytes"], "screenshot.png", { type: "image/png" });
    act(() => {
      textbox.dispatchEvent(createClipboardEvent({ plain: "", files: [file] }));
    });
    expect(pastedFiles).toHaveLength(1);
    expect(pastedFiles[0]?.[0]?.name).toBe("screenshot.png");

    // Pasting an image with accompanying filename plainText still delegates to onPasteFiles (v1 composerAttachmentFiles.ts:204-262)
    const finderImg = new File(["png-bytes"], "finder.png", { type: "image/png" });
    act(() => {
      textbox.dispatchEvent(createClipboardEvent({ plain: "finder.png", files: [finderImg] }));
    });
    expect(pastedFiles).toHaveLength(2);
    expect(pastedFiles[1]?.[0]?.name).toBe("finder.png");

    // Rich-text copy from Word/Pages/Excel puts prose text alongside a bitmap in files: MUST NOT swallow text
    const wordImg = new File(["png-bytes"], "image.png", { type: "image/png" });
    const wordEvent = createClipboardEvent({
      plain: "Hello from Word",
      html: "<p>Hello from Word</p>",
      files: [wordImg],
    });
    act(() => {
      textbox.dispatchEvent(wordEvent);
    });
    expect(pastedFiles).toHaveLength(2);
    expect(handle!.getValue()).toContain("Hello from Word");

    // Copy Image from browser (only-image HTML + URL plainText): attaches image and swallows URL text
    const browserImg = new File(["png-bytes"], "photo.png", { type: "image/png" });
    const onlyImgEvent = createClipboardEvent({
      plain: "https://example.com/photo.png",
      html: '<img src="https://example.com/photo.png" />',
      files: [browserImg],
    });
    act(() => {
      textbox.dispatchEvent(onlyImgEvent);
    });
    expect(onlyImgEvent.defaultPrevented).toBe(true);
    expect(pastedFiles).toHaveLength(3);
    expect(pastedFiles[2]?.[0]?.name).toBe("photo.png");

    // Web copy with both text and <img> (image-and-text): attaches image beside text without swallowing text
    const webImg = new File(["png-bytes"], "chart.png", { type: "image/png" });
    const mixedEvent = createClipboardEvent({
      plain: "Quarterly results",
      html: '<p>Quarterly results</p><img src="https://example.com/chart.png" />',
      files: [webImg],
    });
    act(() => {
      textbox.dispatchEvent(mixedEvent);
    });
    expect(pastedFiles).toHaveLength(4);
    expect(pastedFiles[3]?.[0]?.name).toBe("chart.png");
    expect(handle!.getValue()).toContain("Quarterly results");
  });

  it("integrates quote-reply (ComposerHandleContext) and global shortcut guards (Escape stop-turn & Cmd+B bold)", () => {
    let draftValue = "";
    let handle: ComposerEditorHandle | null = null;

    function QuoteHarness() {
      const [value, setValue] = useState("");
      draftValue = value;
      return createElement(
        "div",
        { "data-chat-column": "" },
        createElement(ComposerPromptEditor, {
          ref: (instance) => {
            handle = instance;
          },
          value,
          placeholder: "Message",
          richTextEnabled: true,
          onChange: setValue,
          onSubmit: () => {},
        }),
      );
    }

    act(() => root.render(createElement(QuoteHarness)));
    const textbox = host.querySelector<HTMLElement>('[role="textbox"][aria-label="Message"]')!;

    // Wire ComposerHandleContext like ThreadMode does
    const mainHandle = createMainComposerHandle({
      blocked: null,
      send: async () => true,
      getDraft: () => draftValue,
      focusAtEnd: () => handle?.focusAtEnd(),
      insert: (text) => handle?.setValue(draftWithInsert(draftValue, text), { focus: "end" }),
    });

    act(() => {
      expect(mainHandle.replyToResponse({ text: "Architecture decision\nLine 2" })).toBe(true);
    });
    expect(handle!.getValue()).toBe("> Architecture decision\n> Line 2\n\n");
    expect(textbox.querySelector("blockquote")).not.toBeNull();

    // Shortcut guard check: Escape stop-turn allowed from TipTap main composer; Cmd+B yields to rich-text bold!
    const ctx = readDomShortcutContext(
      { target: textbox },
      { confirmDialogActive: false, canStopTurn: true, platform: "MacIntel", doc: document },
    );
    expect(ctx.inContentEditable).toBe(true);
    expect(ctx.inNonComposerInput).toBe(false);
    expect(
      resolveDailyShortcut(
        { key: "Escape", metaKey: false, ctrlKey: false, altKey: false, shiftKey: false },
        ctx,
      ),
    ).toEqual({ type: "stop_turn" });
    expect(
      resolveDailyShortcut(
        { key: "b", code: "KeyB", metaKey: true, ctrlKey: false, altKey: false, shiftKey: false },
        ctx,
      ),
    ).toBeNull();
  });

  it("sets aria-disabled=true when disabled (P1-1), skips plain Enter in codeBlock/listItem (P2-7), clears draft even after unmount & never clobbers edits on failed send (P1-3), and keeps active draft intact when stash swap fails (P1-5)", () => {
    const submitted: string[] = [];
    let handle: ComposerEditorHandle | null = null;
    let stateApi!: ReturnType<typeof useThreadComposerState>;
    let setDisabledExternal!: (v: boolean) => void;

    function RegressionHarness() {
      const [disabled, setDisabled] = useState(true);
      setDisabledExternal = setDisabled;
      const editorRef = useRef<ComposerEditorHandle | null>(null);
      const state = useThreadComposerState({ threadId: "t-reg", editorRef });
      stateApi = state;
      return createElement(ComposerPromptEditor, {
        ref: (instance) => {
          editorRef.current = instance;
          handle = instance;
        },
        value: state.draft,
        placeholder: "Choose an option above",
        disabled,
        sendShortcut: "enter",
        richTextEnabled: true,
        largePastes: state.largePastes,
        onChange: state.setDraft,
        onSubmit: () => submitted.push(state.draft),
      });
    }

    act(() => root.render(createElement(RegressionHarness)));
    const textbox = host.querySelector<HTMLElement>('[role="textbox"][aria-label="Message"]')!;

    // P1-1: aria-disabled="true" present when disabled and removed when enabled
    expect(textbox.getAttribute("aria-disabled")).toBe("true");
    expect(textbox.getAttribute("aria-readonly")).toBe("true");
    act(() => setDisabledExternal(false));
    expect(textbox.getAttribute("aria-disabled")).toBeNull();

    // P2-7: plain Enter inside a codeBlock does NOT submit; Ctrl+Enter still submits
    act(() => handle!.setValue("```ts\nconst a = 1;\n```", { focus: "end" }));
    act(() => {
      textbox.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
    });
    expect(submitted).toEqual([]);
    act(() => {
      textbox.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", ctrlKey: true, bubbles: true, cancelable: true }));
    });
    expect(submitted).toHaveLength(1);

    // P1-5: failed stash swap (QuotaExceededError) leaves active draft AND stashed entry intact
    usePromptStashStore.getState().stashPrompt({ prompt: "saved stash", id: "s-keep" });
    act(() => handle!.setValue("precious active draft"));
    const setItemSpy = vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => {
      throw new DOMException("Quota exceeded", "QuotaExceededError");
    });
    act(() => stateApi.restoreStashEntry(usePromptStashStore.getState().entries[0]!));
    expect(handle!.getValue()).toBe("precious active draft");
    expect(usePromptStashStore.getState().entries.some((e) => e.id === "s-keep")).toBe(true);
    setItemSpy.mockRestore();

    // P1-3: restoreAfterFailedSend never clobbers newer in-flight user edits
    const sentSnap = stateApi.snapshotForSend();
    act(() => handle!.setValue("user typed newer edit while sending"));
    act(() => stateApi.restoreAfterFailedSend(sentSnap));
    expect(handle!.getValue()).toBe("user typed newer edit while sending");

    // P1-3: clearAfterSend clears persisted draft in store even after component unmounts
    const clearFn = stateApi.clearAfterSend;
    const textBeforeUnmount = handle!.getValue();
    act(() => root.unmount());
    clearFn(textBeforeUnmount, []);
    expect(getComposerDraft("t-reg").text).toBe("");
    // Re-create root for afterEach cleanup
    root = createRoot(host);
  });

  it("emits alternateModifier on Mod+Enter (enter mode) and Mod+Shift+Enter (mod-enter mode) while running, preserving IME guards", () => {
    const submissions: Array<{ text: string; alternate: boolean }> = [];
    let handle: ComposerEditorHandle | null = null;
    let setShortcut!: (next: "enter" | "mod-enter") => void;

    function AlternateHarness() {
      const [value, setValue] = useState("follow up");
      const [shortcut, updateShortcut] = useState<"enter" | "mod-enter">("enter");
      setShortcut = updateShortcut;
      const ref = useRef<ComposerEditorHandle | null>(null);
      return createElement(ComposerPromptEditor, {
        ref: (inst) => {
          ref.current = inst;
          handle = inst;
        },
        value,
        placeholder: "Ask anything",
        isRunning: true,
        sendShortcut: shortcut,
        onChange: setValue,
        onSubmit: (opts) =>
          submissions.push({
            text: ref.current?.getValue() ?? value,
            alternate: opts?.alternateModifier === true,
          }),
      });
    }

    act(() => root.render(createElement(AlternateHarness)));
    const textbox = host.querySelector<HTMLElement>('[role="textbox"][aria-label="Message"]')!;
    expect(handle).not.toBeNull();

    // sendShortcut = "enter": plain Enter -> alternate=false; Ctrl+Enter (non-mac jsdom) -> alternate=true
    act(() => {
      textbox.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
    });
    act(() => {
      textbox.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", ctrlKey: true, bubbles: true, cancelable: true }));
    });
    // IME composition must block Ctrl+Enter too
    act(() => {
      textbox.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", ctrlKey: true, isComposing: true, bubbles: true, cancelable: true }));
      textbox.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", ctrlKey: true, keyCode: 229, bubbles: true, cancelable: true }));
    });
    expect(submissions).toEqual([
      { text: "follow up", alternate: false },
      { text: "follow up", alternate: true },
    ]);

    // Switch to sendShortcut = "mod-enter": Ctrl+Enter -> alternate=false; Ctrl+Shift+Enter -> alternate=true
    act(() => {
      handle!.setValue("follow up");
      setShortcut("mod-enter");
    });
    act(() => {
      textbox.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", ctrlKey: true, bubbles: true, cancelable: true }));
    });
    act(() => {
      textbox.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", ctrlKey: true, shiftKey: true, bubbles: true, cancelable: true }));
    });
    // IME must block Ctrl+Shift+Enter too
    act(() => {
      textbox.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", ctrlKey: true, shiftKey: true, isComposing: true, bubbles: true, cancelable: true }));
    });
    expect(submissions).toEqual([
      { text: "follow up", alternate: false },
      { text: "follow up", alternate: true },
      { text: "follow up", alternate: false },
      { text: "follow up", alternate: true },
    ]);
  });

  it("submits on the very first Enter after Korean compositionend and during rapid pre-render typing without breaking active IME composition", () => {
    vi.useFakeTimers();
    try {
      const sentPayloads: string[] = [];
      let handle: ComposerEditorHandle | null = null;
      let setShortcut!: (next: "enter" | "mod-enter" | "mod-enter-multiline") => void;

      function FirstEnterHarness() {
        const [shortcut, updateShortcut] = useState<"enter" | "mod-enter" | "mod-enter-multiline">("enter");
        setShortcut = updateShortcut;
        const editorRef = useRef<ComposerEditorHandle | null>(null);
        const state = useThreadComposerState({
          threadId: "t-ime-enter",
          editorRef,
        });

        const handleSubmit = () => {
          const snapshot = state.snapshotForSend();
          const payload = state.buildSubmitPayload(snapshot.text).trim();
          if (!payload) return;
          sentPayloads.push(payload);
          state.recordSent(payload);
          state.clearAfterSend(snapshot.text, snapshot.largePastes);
        };

        return createElement(ComposerPromptEditor, {
          ref: (instance) => {
            editorRef.current = instance;
            handle = instance;
          },
          value: state.draft,
          placeholder: "Ask anything",
          sendShortcut: shortcut,
          richTextEnabled: true,
          largePastes: state.largePastes,
          onChange: state.setDraft,
          onSubmit: handleSubmit,
        });
      }

      act(() => root.render(createElement(FirstEnterHarness)));
      const textbox = host.querySelector<HTMLElement>('[role="textbox"][aria-label="Message"]')!;
      expect(handle).not.toBeNull();

      // 1. Active composition (isComposing: true, keyCode: 229, or ProseMirror view.composing via compositionstart)
      // MUST NOT submit OR split the paragraph
      act(() => handle!.setValue("테스트"));
      act(() => {
        textbox.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", isComposing: true, bubbles: true, cancelable: true }));
        textbox.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", keyCode: 229, bubbles: true, cancelable: true }));
        textbox.dispatchEvent(new Event("compositionstart", { bubbles: true }));
        textbox.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", isComposing: true, keyCode: 229, bubbles: true, cancelable: true }));
      });
      expect(sentPayloads).toEqual([]);
      expect(handle!.getValue()).toBe("테스트");

      // 2. Korean compositionend immediately followed (0ms) by non-composing Enter MUST submit on the FIRST Enter
      act(() => {
        textbox.dispatchEvent(new Event("compositionend", { bubbles: true }));
        textbox.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", isComposing: false, keyCode: 13, bubbles: true, cancelable: true }));
      });
      expect(sentPayloads).toEqual(["테스트"]);
      expect(handle!.getValue()).toBe("");

      // 3. Korean compositionend followed 50ms later by non-composing Enter MUST submit on the FIRST Enter
      act(() => handle!.setValue("안녕하세요"));
      act(() => {
        textbox.dispatchEvent(new Event("compositionend", { bubbles: true }));
      });
      vi.advanceTimersByTime(50);
      act(() => {
        textbox.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", isComposing: false, keyCode: 13, bubbles: true, cancelable: true }));
      });
      expect(sentPayloads).toEqual(["테스트", "안녕하세요"]);
      expect(handle!.getValue()).toBe("");

      // 4. Rapid typing -> Enter BEFORE React re-renders (same synchronous turn) MUST submit full latest text on the FIRST Enter
      act(() => {
        handle!.insertText("빠른입력");
        textbox.dispatchEvent(new Event("compositionend", { bubbles: true }));
        textbox.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", isComposing: false, keyCode: 13, bubbles: true, cancelable: true }));
      });
      expect(sentPayloads).toEqual(["테스트", "안녕하세요", "빠른입력"]);
      expect(handle!.getValue()).toBe("");

      // 5. Partial rendered draft + synchronous final syllable + Enter BEFORE React re-render submits complete text
      act(() => handle!.setValue("안녕 "));
      act(() => {
        handle!.insertText("하세요");
        textbox.dispatchEvent(new Event("compositionend", { bubbles: true }));
        textbox.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", isComposing: false, keyCode: 13, bubbles: true, cancelable: true }));
      });
      expect(sentPayloads).toEqual(["테스트", "안녕하세요", "빠른입력", "안녕 하세요"]);
      expect(handle!.getValue()).toBe("");

      // 6. English typing + Enter submits on the FIRST Enter, and Shift+Enter / Alt+Enter insert newlines
      act(() => {
        handle!.insertText("hello world");
        textbox.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
      });
      expect(sentPayloads).toEqual(["테스트", "안녕하세요", "빠른입력", "안녕 하세요", "hello world"]);
      expect(handle!.getValue()).toBe("");

      act(() => handle!.setValue("line 1"));
      act(() => {
        textbox.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", shiftKey: true, bubbles: true, cancelable: true }));
      });
      expect(sentPayloads).toHaveLength(5);
      expect(handle!.getValue()).toBe("line 1\n");

      act(() => {
        textbox.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", altKey: true, bubbles: true, cancelable: true }));
      });
      expect(sentPayloads).toHaveLength(5);

      // 7. mod-enter-multiline: single-line Enter submits, multiline Enter inserts newline and Ctrl+Enter submits
      act(() => {
        setShortcut("mod-enter-multiline");
        handle!.setValue("single line");
      });
      act(() => {
        textbox.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
      });
      expect(sentPayloads.at(-1)).toBe("single line");

      act(() => handle!.setValue("first\nsecond"));
      act(() => {
        textbox.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
      });
      expect(sentPayloads).toHaveLength(6);
      act(() => {
        textbox.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", ctrlKey: true, bubbles: true, cancelable: true }));
      });
      expect(sentPayloads).toHaveLength(7);
    } finally {
      vi.useRealTimers();
    }
  });

  it("honors custom composer.stash rebinds and unassigns at runtime and in stashShortcutLabel", () => {
    __resetKeybindingsForTests();
    let stateApi!: ReturnType<typeof useThreadComposerState>;
    const stashed: string[] = [];

    function StashRebindHarness() {
      const ref = useRef<ComposerEditorHandle | null>(null);
      const state = useThreadComposerState({
        threadId: "t-stash-rebind",
        historyScopeKey: "scope-stash-rebind",
        editorRef: ref,
      } as unknown as Parameters<typeof useThreadComposerState>[0]);
      stateApi = state;
      return createElement(ComposerPromptEditor, {
        ref,
        value: state.draft,
        placeholder: "Ask anything",
        onChange: state.setDraft,
        onSubmit: () => {},
        onStash: () => {
          stashed.push(state.draft);
          return state.stashCurrentDraft();
        },
      });
    }

    act(() => root.render(createElement(StashRebindHarness)));
    const textbox = host.querySelector<HTMLElement>('[role="textbox"][aria-label="Message"]')!;
    try {
      // Rebind composer.stash from mod+s to mod+alt+s -> old Ctrl+S stops triggering, new Ctrl+Alt+S triggers.
      act(() => {
        upsertLocalKeybindingRule({
          command: "composer.stash",
          key: "mod+alt+s",
          when: "!terminalFocus",
          replace: { command: "composer.stash", key: "mod+s", when: "!terminalFocus" },
        });
      });
      expect(stateApi.stashShortcutLabel).toBe("Ctrl+Alt+S");
      act(() => stateApi.setDraft("keep draft"));
      act(() => {
        textbox.dispatchEvent(new KeyboardEvent("keydown", { key: "s", code: "KeyS", ctrlKey: true, bubbles: true, cancelable: true }));
      });
      expect(stashed).toHaveLength(0);
      act(() => {
        textbox.dispatchEvent(
          new KeyboardEvent("keydown", { key: "s", code: "KeyS", ctrlKey: true, altKey: true, bubbles: true, cancelable: true }),
        );
      });
      expect(stashed).toHaveLength(1);

      // Unassign composer.stash -> label clears and neither default nor previous custom chord fires.
      act(() => {
        upsertLocalKeybindingRule({
          command: "composer.stash",
          key: "mod+s",
          when: "false",
          replace: { command: "composer.stash", key: "mod+alt+s", when: "!terminalFocus" },
        });
      });
      expect(stateApi.stashShortcutLabel).toBe("");
      act(() => stateApi.setDraft("still editable"));
      act(() => {
        textbox.dispatchEvent(new KeyboardEvent("keydown", { key: "s", code: "KeyS", ctrlKey: true, bubbles: true, cancelable: true }));
        textbox.dispatchEvent(
          new KeyboardEvent("keydown", { key: "s", code: "KeyS", ctrlKey: true, altKey: true, bubbles: true, cancelable: true }),
        );
      });
      expect(stashed).toHaveLength(1);
    } finally {
      __resetKeybindingsForTests();
    }
  });
});
