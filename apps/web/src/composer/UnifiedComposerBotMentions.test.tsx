// @vitest-environment jsdom
import { act, createElement, useRef, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { DEFAULT_FAKE_COMPUTER_USE_TARGETS } from "../host/composerCatalogRpc.ts";
import {
  ComposerPromptEditor,
  type ComposerEditorHandle,
} from "./ComposerPromptEditor.tsx";
import { ComposerTriggerMenu } from "./ComposerTriggerMenu.tsx";
import { V1ThreadComposer } from "./V1ThreadComposer.tsx";
import { useComposerTriggers } from "./useComposerTriggers.ts";
import {
  __resetComposerTriggerCachesForTests,
  type WorkspacePathSearchPort,
} from "./useComposerTriggerSources.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let hostEl: HTMLDivElement;
let root: Root;

function clearPortalRoot(): void {
  document.querySelectorAll("body > [data-v1-portal]").forEach((el) => el.remove());
}

beforeEach(() => {
  window.localStorage.clear();
  __resetComposerTriggerCachesForTests();
  clearPortalRoot();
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
  hostEl = document.createElement("div");
  document.body.appendChild(hostEl);
  root = createRoot(hostEl);
});

afterEach(() => {
  act(() => root.unmount());
  hostEl.remove();
  clearPortalRoot();
  vi.useRealTimers();
  vi.restoreAllMocks();
});

function typeText(handle: ComposerEditorHandle | null, text: string): void {
  if (!handle) throw new Error("Editor handle missing");
  act(() => {
    handle.insertText(text);
  });
}

function createPathPort(): WorkspacePathSearchPort {
  return {
    async search() {
      return { entries: [], truncated: false };
    },
  };
}

describe("bot chat @ mention thread tags", () => {
  it("offers active peer bots in bot chat @ mentions and inserts inline thread-tag chips", async () => {
    let editorHandle: ComposerEditorHandle | null = null;
    let latestValue = "";
    const pathPort = createPathPort();

    function BotMentionHarness() {
      const [value, setValue] = useState("");
      const ref = useRef<ComposerEditorHandle | null>(null);
      const triggers = useComposerTriggers({
        cwd: "/repo",
        threadId: "thr-goat",
        mentionBots: [
          { botId: "shuffle", threadId: "thr-shuffle", name: "셔플", purpose: "Summarizes notes" },
          { botId: "researcher", threadId: "thr-research", name: "Researcher", purpose: "Checks sources" },
        ],
        sideChatAvailable: false,
        canFork: false,
        editorRef: ref,
        pathSearchPort: pathPort,
        composerSkillsOverride: [],
        computerUseTargetsOverride: DEFAULT_FAKE_COMPUTER_USE_TARGETS,
      });

      return createElement(V1ThreadComposer, {
        runtimeMode: "full-access",
        onRuntimeModeChange: null,
        picker: createElement("div"),
        send: createElement("button", { type: "button" }, "Send"),
        triggerMenu: createElement(ComposerTriggerMenu, {
          open: triggers.open,
          triggerKind: triggers.trigger?.kind ?? null,
          items: triggers.items,
          highlightedIndex: triggers.highlightedIndex,
          isLoading: triggers.isLoading,
          emptyMessage: triggers.emptyMessage,
          onHighlightIndex: triggers.setHighlightedIndex,
          onSelect: triggers.selectItem,
          onDismiss: triggers.dismiss,
        }),
        input: createElement(ComposerPromptEditor, {
          ref: (inst) => {
            ref.current = inst;
            editorHandle = inst;
          },
          value,
          placeholder: "Message GOAT",
          onChange: (next) => {
            latestValue = next;
            setValue(next);
          },
          onSubmit: () => {},
          onTriggerEvent: triggers.onTriggerEvent,
          onEditorKeyDown: triggers.onEditorKeyDown,
        }),
      });
    }

    act(() => root.render(createElement(BotMentionHarness)));
    typeText(editorHandle, "@셔");
    const options = Array.from(
      document.querySelectorAll<HTMLElement>('[data-composer-trigger-menu="true"] [role="option"]'),
    );
    expect(options[0]?.dataset.composerItemId).toBe("bot:shuffle");
    await act(async () => {
      options[0]!.click();
      await Promise.resolve();
    });
    expect(latestValue).toBe("[Thread: 셔플](thread:thr-shuffle) ");
    expect(editorHandle!.getContextRecords()).toEqual([
      { kind: "thread", mentionId: "thread_1", threadId: "thr-shuffle", title: "셔플" },
    ]);
    expect(hostEl.querySelector('[data-composer-thread-chip="true"]')).not.toBeNull();
  });
});
