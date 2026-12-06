// @vitest-environment jsdom
import { act, createElement, useRef, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { GlobalSkillEntry, ServerProviderEntry, ThreadCard } from "@goat2/contracts-rs";
import { openGoat2BrowserTab, useGoat2BrowserTabsStore } from "../../previewStateStore.ts";
import { rightPanelThreadRef } from "../rightPanel/V1ThreadRightPanel.tsx";
import { ComposerPromptEditor, type ComposerEditorHandle } from "./ComposerPromptEditor.tsx";
import { ComposerStashMenu } from "./ComposerStashControls.tsx";
import { ComposerTriggerMenu } from "./ComposerTriggerMenu.tsx";
import { V1ThreadComposer } from "./V1ThreadComposer.tsx";
import { useComposerTriggers } from "./useComposerTriggers.ts";
import {
  __resetComposerTriggerCachesForTests,
  PULL_REQUESTS_UNCONNECTED_MESSAGE,
  useComposerTriggerSources,
  type WorkspacePathSearchPort,
} from "./useComposerTriggerSources.ts";
import { HostProvider } from "../../../../host/HostProvider.tsx";
import type { HostClient } from "../../../../host/client.ts";
import { readDomShortcutContext, resolveDailyShortcut } from "../../../../ui-state/shortcuts.ts";
import { ModelChip } from "../../../../providers/ModelChip.tsx";
import { DEFAULT_CLIENT_SETTINGS } from "@goat/contracts";
import { __setClientSettingsForTests, updateClientSettings } from "../../hooks/useSettings.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let host: HTMLDivElement;
let root: Root;

function clearPortalRoot(): void {
  document.querySelectorAll("body > [data-v1-portal]").forEach((el) => el.remove());
}

beforeEach(() => {
  window.localStorage.clear();
  __resetComposerTriggerCachesForTests();
  useGoat2BrowserTabsStore.setState({ byThreadKey: {} });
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
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
  clearPortalRoot();
  vi.restoreAllMocks();
});

const SAMPLE_PROVIDERS = [
  {
    instanceId: "codex",
    driver: "codex",
    displayName: "Codex",
    enabled: true,
    probe: {
      status: "ready",
      models: [
        { slug: "gpt-5.4", name: "GPT-5.4", shortName: "GPT-5.4", isCustom: false, isLegacy: false, capabilities: null },
      ],
    },
  },
] as unknown as ServerProviderEntry[];

it.each([
  ["no_repository", "No supported Git remote found for this repository.", false],
  ["authentication_required", "Sign in to your Git host to search pull requests.", false],
  ["forbidden", "You don't have access to search pull requests in this repository.", false],
  ["not_available", "Pull request search isn't available for this repository.", false],
  ["rate_limited", "Pull request search is rate limited. Try again in a moment.", false],
  ["payload_too_large", "Too many pull requests to list. Type a title or number to narrow the search.", false],
  ["transport", "Couldn't reach the repository host to search pull requests.", true],
])("shows the %s PR search state with retry", async (reason, text, silentRetry) => {
  vi.useFakeTimers();
  const port = { listPullRequests: vi.fn(async () => { throw Object.assign(new Error("fixture"), { reason }); }), getPullRequest: vi.fn() };
  function Harness() {
    const source = useComposerTriggerSources({ trigger: { kind: "pull-request", query: "search", rangeStart: 0, rangeEnd: 7, pmFrom: 0, pmTo: 7, hasTrailingSpace: false }, cwd: "/repo", threadId: null, sideChatAvailable: false, canFork: false, pullRequestPort: port });
    return createElement(ComposerTriggerMenu, { open: true, triggerKind: "pull-request", items: source.items, highlightedIndex: -1, isLoading: source.isLoading, emptyMessage: source.emptyMessage, errorText: source.errorText, onRetrySearch: source.onRetrySearch, onHighlightIndex: () => {}, onSelect: () => {}, onDismiss: () => {} });
  }
  try {
    act(() => root.render(createElement(Harness)));
    expect(document.body.textContent).not.toContain("Searching pull requests");
    await act(async () => vi.advanceTimersByTimeAsync(silentRetry ? 450 : 180));
    expect(document.body.textContent).toContain(text);
    expect(document.querySelector('[data-testid="composer-search-retry-button"]')).not.toBeNull();
    expect(port.listPullRequests).toHaveBeenCalledTimes(silentRetry ? 2 : 1);
  } finally { vi.useRealTimers(); }
});

const SAMPLE_CARDS = {
  "t-active": {
    id: "t-active",
    kind: "user",
    title: "Active thread",
    updatedAt: "2026-11-30T10:00:00Z",
    engine: { cwd: "/repo" },
  },
  "t-other": {
    id: "t-other",
    kind: "user",
    title: "Auth refactor",
    updatedAt: "2026-11-30T09:00:00Z",
    engine: { cwd: "/repo" },
  },
} as unknown as Record<string, ThreadCard>;

const SAMPLE_GLOBAL_SKILLS: GlobalSkillEntry[] = [
  {
    name: "goat:review-pr",
    path: "/skills/review-pr",
    scope: "goat",
    enabled: true,
    displayName: "Review PR",
    description: "Review pull request diffs",
  },
  {
    name: "goat:hidden-skill",
    path: "/skills/hidden-skill",
    scope: "goat",
    enabled: true,
    displayName: "Hidden Skill",
    description: "Disabled via settings",
  },
];

function createStubPathPort(): WorkspacePathSearchPort {
  const entries = [
    { path: "src/App.tsx", kind: "file" as const },
    { path: "src/components", kind: "directory" as const },
    { path: "README.md", kind: "file" as const },
  ];
  return {
    async search({ query }) {
      const q = query.trim().toLowerCase();
      return {
        entries: q ? entries.filter((e) => e.path.toLowerCase().includes(q)) : entries,
        truncated: false,
      };
    },
  };
}

/** Types text into the TipTap editor via ProseMirror transaction so onUpdate fires identically to live typing. */
function typeIntoComposer(handle: ComposerEditorHandle | null, text: string): void {
  if (!handle) throw new Error("Editor handle missing");
  // insertText uses editor.commands.insertContent which emits onUpdate (docChanged=true)
  act(() => {
    handle.insertText(text);
  });
}

describe("ComposerTriggerMenu + ComposerPromptEditor (W5-S2 integration)", () => {
  it.each(["Enter", "Tab", "Click"] as const)("inserts each picker chip via %s without submitting", async (method) => {
    openGoat2BrowserTab(rightPanelThreadRef("t-active"), "tab-1", "https://docs.example.com/guide");
    useGoat2BrowserTabsStore.setState((state) => {
      const key = Object.keys(state.byThreadKey)[0]!;
      const current = state.byThreadKey[key]!;
      return { byThreadKey: { ...state.byThreadKey, [key]: { ...current, tabs: { ...current.tabs, "tab-1": { tabId: "tab-1", url: "https://docs.example.com/guide", title: "Docs Guide", favicon: null } } } } };
    });
    let handle: ComposerEditorHandle | null = null;
    let triggers!: ReturnType<typeof useComposerTriggers>;
    let value = "";
    const submit = vi.fn();
    const pathPort = createStubPathPort();
    const providerSkills = [{ name: "cxc-loop", path: "/repo/cxc-loop/SKILL.md", enabled: true }];
    const catalogSkills = [{ name: "catalog-skill", source: "workspace" as const, path: "/repo/catalog-skill" }];
    const pullRequests = [{ number: 123, title: "Fix picker", url: "https://github.com/org/repo/pull/123" }];
    function Harness() {
      const [text, setText] = useState("");
      const ref = useRef<ComposerEditorHandle | null>(null);
      triggers = useComposerTriggers({ cwd: "/repo", threadId: "t-active", providers: SAMPLE_PROVIDERS, sideChatAvailable: true, canFork: true, editorRef: ref, pathSearchPort: pathPort, cardsOverride: SAMPLE_CARDS, providerDriver: "codex", providerSkills, composerSkillsOverride: catalogSkills, pullRequests });
      return createElement("div", null,
        createElement(ComposerTriggerMenu, { open: triggers.open, triggerKind: triggers.trigger?.kind ?? null, items: triggers.items, highlightedIndex: triggers.highlightedIndex, isLoading: triggers.isLoading, emptyMessage: triggers.emptyMessage, onHighlightIndex: triggers.setHighlightedIndex, onSelect: triggers.selectItem, onDismiss: triggers.dismiss }),
        createElement(ComposerPromptEditor, { ref: (instance) => { ref.current = instance; handle = instance; }, value: text, placeholder: "Message", sendShortcut: "enter", onChange: (next) => { value = next; setText(next); }, onSubmit: submit, onTriggerEvent: triggers.onTriggerEvent, onEditorKeyDown: triggers.onEditorKeyDown }));
    }
    await act(async () => root.render(createElement(Harness)));
    const textbox = host.querySelector<HTMLElement>('[role="textbox"]')!;
    const cases = [
      ["$cxc-loop", "skill", "cxc-loop", "skill", "$cxc-loop"],
      ["$catalog-skill", "skill", "catalog-skill", "skill", "$catalog-skill"],
      ["@App", "path", "src/App.tsx", "mention", "[App.tsx](src/App.tsx)"],
      ["@Docs", "tab", "tab-1", "tab", "[Docs Guide](https://docs.example.com/guide)"],
      ["#123", "pull-request", "123", "tab", "[#123 Fix picker](https://github.com/org/repo/pull/123)"],
      ["@Auth", "thread", "t-other", "thread", "[Thread: Auth refactor](thread:t-other)"],
      ["@gpt", "model", "gpt-5.4", "model", "model:codex/gpt-5.4"],
    ] as const;
    for (const [query, kind, identifier, chip, expected] of cases) {
      act(() => handle!.setValue(""));
      typeIntoComposer(handle, query);
      await act(async () => { await new Promise((resolve) => setTimeout(resolve, 180)); });
      const index = triggers.items.findIndex((item) => item.kind === kind && JSON.stringify(item).includes(identifier));
      expect(index, `${query}: ${JSON.stringify(triggers.items)}`).toBeGreaterThanOrEqual(0);
      act(() => triggers.setHighlightedIndex(index));
      if (method === "Click") {
        const item = triggers.items[index]!;
        const option = document.querySelector<HTMLElement>(`[data-composer-item-id="${item.id}"]`)!;
        expect(option).not.toBeNull();
        await act(async () => option.click());
      } else {
        const event = new KeyboardEvent("keydown", { key: method, bubbles: true, cancelable: true });
        await act(async () => textbox.dispatchEvent(event));
        expect(event.defaultPrevented).toBe(true);
      }
      expect(host.querySelector(`[data-composer-chip="${chip}"]`), query).not.toBeNull();
      expect(value).toBe(`${expected} `);
      expect(value).not.toContain("goat-context://");
      expect(submit).not.toHaveBeenCalled();
    }
    vi.useRealTimers();
  });
  it("portals floating menu into [data-v1][data-v1-portal], prioritizes Arrow/Tab/Enter/Escape over history & send, and inserts readable chips", async () => {
    vi.useFakeTimers();
    const submitted: string[] = [];
    const historyCalls: string[] = [];
    let latestValue = "";
    let editorHandle: ComposerEditorHandle | null = null;

    // Seed an open browser tab for thread t-active
    openGoat2BrowserTab(rightPanelThreadRef("t-active"), "tab-1", "https://docs.example.com/guide");
    useGoat2BrowserTabsStore.setState((state) => {
      const key = Object.keys(state.byThreadKey)[0]!;
      const cur = state.byThreadKey[key]!;
      return {
        byThreadKey: {
          ...state.byThreadKey,
          [key]: {
            ...cur,
            tabs: {
              ...cur.tabs,
              "tab-1": { tabId: "tab-1", url: "https://docs.example.com/guide", title: "Docs Guide", favicon: null },
            },
          },
        },
      };
    });

    const pathPort = createStubPathPort();

    function Harness() {
      const [value, setValue] = useState("");
      const ref = useRef<ComposerEditorHandle | null>(null);
      const triggers = useComposerTriggers({
        cwd: "/repo",
        threadId: "t-active",
        providers: SAMPLE_PROVIDERS,
        sideChatAvailable: true,
        canFork: true,
        editorRef: ref,
        pathSearchPort: pathPort,
        cardsOverride: SAMPLE_CARDS,
        globalSkillsOverride: SAMPLE_GLOBAL_SKILLS,
        disabledGlobalSkillsOverride: ["goat:hidden-skill"],
        disabledBuiltInSkillsOverride: ["goat-docs"],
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
          placeholder: "Ask anything",
          sendShortcut: "enter",
          richTextEnabled: true,
          onChange: (next) => {
            latestValue = next;
            setValue(next);
          },
          onSubmit: () => submitted.push(latestValue),
          onHistoryNavigate: (dir) => {
            historyCalls.push(dir);
            return true;
          },
          onTriggerEvent: triggers.onTriggerEvent,
          onEditorKeyDown: triggers.onEditorKeyDown,
        }),
      });
    }

    act(() => root.render(createElement(Harness)));

    const textbox = host.querySelector<HTMLElement>('[role="textbox"][aria-label="Message"]')!;
    expect(textbox).not.toBeNull();

    // 1. Type `@App` -> opens floating menu portaled into [data-v1][data-v1-portal]
    typeIntoComposer(editorHandle, "Check @App");
    await act(async () => {
      vi.advanceTimersByTime(100);
      await Promise.resolve();
    });

    const menu = document.querySelector<HTMLElement>('[data-composer-trigger-menu="true"]');
    expect(menu).not.toBeNull();
    expect(menu?.closest("[data-v1][data-v1-portal]")).not.toBeNull();
    expect(menu?.querySelector('[role="listbox"]')).not.toBeNull();
    expect(menu?.querySelector('[data-composer-trigger-group="Files & folders"]')).not.toBeNull();

    // Verify Escape stops propagation & shortcuts.ts sees hasOverlay=true (does NOT stop running turn)
    const shortcutCtx = readDomShortcutContext({ target: textbox }, { confirmDialogActive: false, canStopTurn: true });
    expect(shortcutCtx.hasOverlay).toBe(true);
    expect(
      resolveDailyShortcut(
        { key: "Escape", metaKey: false, ctrlKey: false, altKey: false, shiftKey: false },
        shortcutCtx,
      ),
    ).toBeNull();

    // ArrowDown/ArrowUp must move highlight WITHOUT triggering prompt history! (`@App` also
    // matches the @Computer capability by description, so step down and back to App.tsx.)
    act(() => {
      textbox.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true, cancelable: true }));
    });
    act(() => {
      textbox.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowUp", bubbles: true, cancelable: true }));
    });
    expect(historyCalls).toEqual([]);

    // Enter must accept the highlighted item WITHOUT calling onSubmit!
    await act(async () => {
      textbox.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
      await Promise.resolve();
    });
    expect(submitted).toEqual([]);
    expect(latestValue).toBe("Check [App.tsx](src/App.tsx) ");
    expect(latestValue).not.toContain("goat-context://");
    expect(host.querySelector('[data-composer-chip="mention"]')).not.toBeNull();
    expect(document.querySelector('[data-composer-trigger-menu="true"]')).toBeNull();

    // 2. Type `$` -> lists live global skill (filtered by disabledGlobalSkills) + message-invocable built-in skill
    typeIntoComposer(editorHandle, "$");
    const skillMenu = document.querySelector<HTMLElement>('[data-composer-trigger-menu="true"]');
    expect(skillMenu).not.toBeNull();
    const skillOptions = Array.from(skillMenu!.querySelectorAll<HTMLElement>('[role="option"]'));
    expect(skillOptions.map((o) => o.dataset.composerItemId)).toEqual([
      "skill:global:goat:review-pr",
      "skill:builtin:goat-discipline",
    ]);

    // ArrowDown to goat-discipline, press Tab to accept
    act(() => {
      textbox.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true, cancelable: true }));
    });
    expect(skillOptions[1]?.getAttribute("aria-selected")).toBe("true");
    await act(async () => {
      textbox.dispatchEvent(new KeyboardEvent("keydown", { key: "Tab", bubbles: true, cancelable: true }));
      await Promise.resolve();
    });
    expect(latestValue).toBe("Check [App.tsx](src/App.tsx) $goat-discipline ");
    expect(host.querySelector('[data-composer-chip="skill"]')).not.toBeNull();
    expect(host.querySelector('[data-composer-skill-chip="true"] svg')).not.toBeNull();

    // 3. Type `@gp` -> lists Models section (>= 2 chars), select via mouse click
    typeIntoComposer(editorHandle, "@gp");
    await act(async () => {
      vi.advanceTimersByTime(100);
      await Promise.resolve();
    });
    const modelOption = document.querySelector<HTMLElement>('[data-composer-item-id="model:codex/gpt-5.4"]');
    expect(modelOption).not.toBeNull();
    await act(async () => {
      modelOption!.click();
      await Promise.resolve();
    });
    expect(latestValue).toBe("Check [App.tsx](src/App.tsx) $goat-discipline model:codex/gpt-5.4 ");
    expect(host.querySelector('[data-composer-chip="model"]')).not.toBeNull();

    // 4. Type `@Docs` -> open browser tab chip (readable Markdown, zero goat-context://)
    typeIntoComposer(editorHandle, "@Docs");
    await act(async () => {
      vi.advanceTimersByTime(100);
      await Promise.resolve();
    });
    const tabOption = document.querySelector<HTMLElement>('[data-composer-item-id="tab:tab-1"]');
    expect(tabOption).not.toBeNull();
    await act(async () => {
      tabOption!.click();
      await Promise.resolve();
    });
    expect(latestValue).toContain("[Docs Guide](https://docs.example.com/guide)");
    expect(latestValue).not.toContain("goat-context://");
    expect(host.querySelector('[data-composer-chip="tab"]')).not.toBeNull();

    // 5. Type `@Auth` -> thread chip (readable Markdown, zero goat-context://)
    typeIntoComposer(editorHandle, "@Auth");
    await act(async () => {
      vi.advanceTimersByTime(100);
      await Promise.resolve();
    });
    const threadOption = document.querySelector<HTMLElement>('[data-composer-item-id="thread:t-other"]');
    expect(threadOption).not.toBeNull();
    await act(async () => {
      threadOption!.click();
      await Promise.resolve();
    });
    expect(latestValue).toContain("[Thread: Auth refactor](thread:t-other)");
    expect(latestValue).not.toContain("goat-context://");
    expect(host.querySelector('[data-composer-chip="thread"]')).not.toBeNull();

    // 6. Type `#` -> honest empty state, Escape dismisses cleanly without stopping turn
    typeIntoComposer(editorHandle, "#");
    const prMenu = document.querySelector<HTMLElement>('[data-composer-trigger-menu="true"]');
    expect(prMenu).not.toBeNull();
    expect(prMenu?.textContent).toContain(PULL_REQUESTS_UNCONNECTED_MESSAGE);

    const escEvent = new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true });
    act(() => {
      textbox.dispatchEvent(escEvent);
    });
    expect(escEvent.defaultPrevented).toBe(true);
    expect(document.querySelector('[data-composer-trigger-menu="true"]')).toBeNull();

    vi.useRealTimers();
  });

  it("wires /side handoff, /model picker trigger (opening ModelChip), and /fork invocation", async () => {
    const forkCalls: number[] = [];
    let editorHandle: ComposerEditorHandle | null = null;
    let latestValue = "";

    function SlashHarness() {
      const [value, setValue] = useState("");
      const [modelNonce, setModelNonce] = useState(0);
      const ref = useRef<ComposerEditorHandle | null>(null);
      const triggers = useComposerTriggers({
        cwd: "/repo",
        threadId: "t-active",
        providers: SAMPLE_PROVIDERS,
        sideChatAvailable: true,
        canFork: true,
        editorRef: ref,
        onOpenModelPicker: () => setModelNonce((n) => n + 1),
        onForkThread: () => forkCalls.push(1),
      });

      return createElement(V1ThreadComposer, {
        runtimeMode: "full-access",
        onRuntimeModeChange: null,
        picker: createElement(ModelChip, {
          selection: { instanceId: "codex", model: "gpt-5.4" },
          onChange: () => {},
          label: "Active thread",
          openRequestNonce: modelNonce,
        }),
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
          placeholder: "Ask anything",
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

    act(() => root.render(createElement(SlashHarness)));

    // 1. `/side` inserts `"/side "` and keeps focus for P3-T side-chat submission
    typeIntoComposer(editorHandle, "/si");
    const sideOpt = document.querySelector<HTMLElement>('[data-composer-item-id="slash:side"]');
    expect(sideOpt).not.toBeNull();
    act(() => sideOpt!.click());
    expect(latestValue).toBe("/side ");

    // Reset and test `/model` -> clears trigger and opens ModelChip picker
    act(() => editorHandle!.setValue(""));
    expect(document.querySelector('[data-model-panel]')).toBeNull();
    typeIntoComposer(editorHandle, "/mod");
    const modelOpt = document.querySelector<HTMLElement>('[data-composer-item-id="slash:model"]');
    expect(modelOpt).not.toBeNull();
    act(() => modelOpt!.click());
    expect(latestValue).toBe("");
    expect(document.querySelector('[data-model-panel]')).not.toBeNull();

    // Close model picker and test `/fork` -> clears trigger and invokes onForkThread
    act(() => {
      document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    });
    expect(document.querySelector('[data-model-panel]')).toBeNull();

    typeIntoComposer(editorHandle, "/fo");
    const forkOpt = document.querySelector<HTMLElement>('[data-composer-item-id="slash:fork"]');
    expect(forkOpt).not.toBeNull();
    act(() => forkOpt!.click());
    expect(latestValue).toBe("");
    expect(forkCalls).toEqual([1]);

    // Round-trip restore (simulating thread switch / draft restore / stash restore)
    // Ordinary HTTP(S) links stay editable text on re-hydration (P1-1), while mention/skill/model/thread restore as chips.
    const savedDraft = "Inspect [App.tsx](src/App.tsx) $goat:review-pr model:codex/gpt-5.4 [Docs](https://example.com) [Thread: Auth](thread:t-other)";
    await act(async () => {
      editorHandle!.setValue(savedDraft);
      await Promise.resolve();
    });
    expect(host.querySelector('[data-composer-chip="mention"]')).not.toBeNull();
    expect(host.querySelector('[data-composer-chip="skill"]')).not.toBeNull();
    expect(host.querySelector('[data-composer-chip="model"]')).not.toBeNull();
    expect(host.querySelector('[data-composer-chip="tab"]')).toBeNull();
    expect(host.querySelector('[data-composer-chip="thread"]')).not.toBeNull();
    expect(editorHandle!.getValue()).toBe(savedDraft);
    expect(editorHandle!.getValue()).not.toContain("goat-context://");
  });

  it("P1-2: ArrowDown/Enter accepts trigger item and does NOT restore a stashed prompt when ComposerStashMenu is mounted", async () => {
    const restoredStashes: string[] = [];
    let latestValue = "";
    let editorHandle: ComposerEditorHandle | null = null;

    const stashedEntries = [
      { id: "stash-1", createdAt: "2026-11-30T10:00:00Z", prompt: "Old stashed prompt", largePastes: [] },
      { id: "stash-2", createdAt: "2026-11-30T10:01:00Z", prompt: "Second stashed prompt", largePastes: [] },
    ];

    function StashCollisionHarness() {
      const [value, setValue] = useState("");
      const ref = useRef<ComposerEditorHandle | null>(null);
      const triggers = useComposerTriggers({
        cwd: "/repo",
        threadId: "t-active",
        providers: SAMPLE_PROVIDERS,
        sideChatAvailable: true,
        canFork: true,
        editorRef: ref,
        globalSkillsOverride: SAMPLE_GLOBAL_SKILLS,
        disabledGlobalSkillsOverride: ["goat:hidden-skill"],
        disabledBuiltInSkillsOverride: ["goat-docs"],
      });

      return createElement(V1ThreadComposer, {
        runtimeMode: "full-access",
        onRuntimeModeChange: null,
        picker: createElement("div"),
        send: createElement("button", { type: "button" }, "Send"),
        // Keep stashMenu mounted simultaneously to verify capture-phase guard in ComposerStashControls.tsx
        stashMenu: createElement(ComposerStashMenu, {
          entries: stashedEntries,
          shortcutLabel: "⌘S",
          onRestore: (entry) => restoredStashes.push(entry.id),
          onDelete: () => {},
          onClose: () => {},
        }),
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
          placeholder: "Ask anything",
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

    act(() => root.render(createElement(StashCollisionHarness)));
    const textbox = host.querySelector<HTMLElement>('[role="textbox"][aria-label="Message"]')!;

    // Open `$` trigger menu while stash menu is mounted
    typeIntoComposer(editorHandle, "$");
    expect(document.querySelector('[data-composer-trigger-menu="true"]')).not.toBeNull();
    expect(host.querySelector('[data-prompt-stash-menu="true"]')).not.toBeNull();

    // ArrowDown moves trigger highlight to second skill (`goat-discipline`) and Enter accepts it WITHOUT restoring stash
    act(() => {
      textbox.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true, cancelable: true }));
    });
    await act(async () => {
      textbox.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
      await Promise.resolve();
    });

    expect(restoredStashes).toEqual([]);
    expect(latestValue).toBe("$goat-discipline ");
    expect(host.querySelector('[data-composer-chip="skill"]')).not.toBeNull();
  });

  it("P1-3: failed rescanGlobalSkills does not poison globalSkillsCache and next trigger open recovers immediately", async () => {
    let callCount = 0;
    const rescanGlobalSkills = vi.fn(async () => {
      callCount += 1;
      if (callCount === 1) {
        return { ok: false as const, error: { code: "unavailable", reason: "not_connected", message: "offline", retryable: true } };
      }
      return {
        ok: true as const,
        value: {
          globalSkills: {
            globalSkillsDir: "/skills",
            skills: [
              {
                name: "goat:recovered-skill",
                path: "/skills/recovered-skill",
                scope: "goat",
                enabled: true,
                displayName: "Recovered Skill",
                description: "Loaded after reconnect",
              },
            ],
          },
        },
      };
    });

    const stableSnapshot = { connection: "open", everConnected: true, state: { cards: {} } };
    const fakeClient = {
      getSnapshot: () => stableSnapshot,
      subscribe: () => () => {},
      watchSettings: (cb: (s: null) => void) => {
        cb(null);
        return () => {};
      },
      rescanGlobalSkills,
      setDocumentHidden: () => {},
    } as unknown as HostClient;

    let latestItems: ReadonlyArray<{ id: string }> = [];

    function SkillsCacheHarness({ active }: { readonly active: boolean }) {
      const result = useComposerTriggerSources({
        trigger: active ? { kind: "skill", query: "", rangeStart: 0, rangeEnd: 1 } : null,
        cwd: null,
        threadId: null,
        sideChatAvailable: false,
        canFork: false,
      });
      latestItems = result.items;
      return null;
    }

    // First `$` open: rescan fails -> must NOT cache empty failure
    await act(async () => {
      root.render(
        createElement(
          HostProvider,
          { value: { client: fakeClient, now: () => new Date(), desktop: false, build: null } },
          createElement(SkillsCacheHarness, { active: true }),
        ),
      );
      await Promise.resolve();
    });
    expect(rescanGlobalSkills).toHaveBeenCalledTimes(1);
    expect(latestItems.some((i) => i.id === "skill:global:goat:recovered-skill")).toBe(false);

    // Close trigger
    act(() => {
      root.render(
        createElement(
          HostProvider,
          { value: { client: fakeClient, now: () => new Date(), desktop: false, build: null } },
          createElement(SkillsCacheHarness, { active: false }),
        ),
      );
    });

    // Reopen `$` immediately -> retries rescan and populates recovered skill!
    await act(async () => {
      root.render(
        createElement(
          HostProvider,
          { value: { client: fakeClient, now: () => new Date(), desktop: false, build: null } },
          createElement(SkillsCacheHarness, { active: true }),
        ),
      );
      await Promise.resolve();
    });
    expect(rescanGlobalSkills).toHaveBeenCalledTimes(2);
    expect(latestItems.some((i) => i.id === "skill:global:goat:recovered-skill")).toBe(true);
  });

  it("reads ClientSettings.showSkillsInSlashMenu live for / menu while $ always shows skills", async () => {
    using _restoreSettings = __setClientSettingsForTests({
      ...DEFAULT_CLIENT_SETTINGS,
      showSkillsInSlashMenu: true,
    });

    const rescanGlobalSkills = vi.fn(async () => ({
      ok: true,
      value: {
        globalSkills: {
          skills: [
            {
              name: "goat:review-pr",
              path: "/skills/review-pr",
              scope: "goat",
              enabled: true,
              displayName: "Review PR",
              description: "Review pull request diffs",
            },
          ],
        },
      },
    }));
    const emptySnap = { state: { cards: {} } };
    const fakeClient = {
      rescanGlobalSkills,
      watchSettings: () => () => {},
      subscribe: () => () => {},
      getSnapshot: () => emptySnap,
      setDocumentHidden: () => {},
    } as unknown as HostClient;

    let editorHandle: ComposerEditorHandle | null = null;
    let latestValue = "";

    function SettingsSlashHarness() {
      const [value, setValue] = useState("");
      const ref = useRef<ComposerEditorHandle | null>(null);
      const triggers = useComposerTriggers({
        cwd: "/repo",
        threadId: "t-active",
        providers: SAMPLE_PROVIDERS,
        sideChatAvailable: true,
        canFork: true,
        editorRef: ref,
        disabledGlobalSkillsOverride: [],
        disabledBuiltInSkillsOverride: ["goat-docs"],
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
          placeholder: "Ask anything",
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

    act(() =>
      root.render(
        createElement(
          HostProvider,
          { value: { client: fakeClient, now: () => new Date(), desktop: false, build: null } },
          createElement(SettingsSlashHarness),
        ),
      ),
    );

    // 1. With showSkillsInSlashMenu = true, `/` fetches global skills and shows commands + skills
    await act(async () => {
      editorHandle!.insertText("/");
      await Promise.resolve();
    });
    expect(rescanGlobalSkills).toHaveBeenCalledTimes(1);
    const optionsWhenEnabled = Array.from(
      document.querySelectorAll<HTMLElement>('[data-composer-trigger-menu="true"] [role="option"]'),
    ).map((el) => el.dataset.composerItemId);
    expect(optionsWhenEnabled).toEqual([
      "slash:side",
      "slash:model",
      "slash:fork",
      "slash:status",
      "skill:global:goat:review-pr",
      "skill:builtin:goat-discipline",
    ]);
    expect(optionsWhenEnabled).not.toContain("slash:plan");
    expect(optionsWhenEnabled).not.toContain("slash:default");

    // Selecting a skill from `/` inserts `$goat:review-pr ` chip cleanly
    const reviewSkillOpt = document.querySelector<HTMLElement>('[data-composer-item-id="skill:global:goat:review-pr"]');
    expect(reviewSkillOpt).not.toBeNull();
    act(() => reviewSkillOpt!.click());
    expect(latestValue).toBe("$goat:review-pr ");

    // 2. Toggle showSkillsInSlashMenu -> false: `/` shows ONLY commands
    await act(async () => {
      await updateClientSettings({ showSkillsInSlashMenu: false });
      editorHandle!.setValue("");
    });
    await act(async () => {
      editorHandle!.insertText("/");
      await Promise.resolve();
    });
    const optionsWhenDisabled = Array.from(
      document.querySelectorAll<HTMLElement>('[data-composer-trigger-menu="true"] [role="option"]'),
    ).map((el) => el.dataset.composerItemId);
    expect(optionsWhenDisabled).toEqual(["slash:side", "slash:model", "slash:fork", "slash:status"]);
    expect(optionsWhenDisabled).not.toContain("slash:plan");
    expect(optionsWhenDisabled).not.toContain("slash:default");

    // 3. `$` STILL shows skills when showSkillsInSlashMenu is false
    act(() => editorHandle!.setValue(""));
    await act(async () => {
      editorHandle!.insertText("$");
      await Promise.resolve();
    });
    const dollarOptions = Array.from(
      document.querySelectorAll<HTMLElement>('[data-composer-trigger-menu="true"] [role="option"]'),
    ).map((el) => el.dataset.composerItemId);
    expect(dollarOptions).toEqual(["skill:global:goat:review-pr", "skill:builtin:goat-discipline"]);
  });

  it("renders a single contiguous 'Global skills' group before 'Built-in skills' on /s with zero duplicate React keys", async () => {
    using _restoreSettings = __setClientSettingsForTests({
      ...DEFAULT_CLIENT_SETTINGS,
      showSkillsInSlashMenu: true,
    });
    const errorSpy = vi.spyOn(console, "error").mockImplementation(() => {});
    const mixedGlobals: GlobalSkillEntry[] = [
      {
        name: "goat:style-lint",
        path: "/skills/style-lint",
        scope: "goat",
        enabled: true,
        displayName: "Style Lint",
        description: "Check formatting",
      },
      {
        name: "goat:deploy-app",
        path: "/skills/deploy-app",
        scope: "goat",
        enabled: true,
        displayName: "Deploy App",
        description: "Run deploy",
      },
    ];
    let editorHandle: ComposerEditorHandle | null = null;

    function SlashPrefixHarness() {
      const [value, setValue] = useState("");
      const ref = useRef<ComposerEditorHandle | null>(null);
      const triggers = useComposerTriggers({
        cwd: "/repo",
        threadId: "t-active",
        providers: SAMPLE_PROVIDERS,
        sideChatAvailable: true,
        canFork: true,
        editorRef: ref,
        globalSkillsOverride: mixedGlobals,
        disabledGlobalSkillsOverride: [],
        disabledBuiltInSkillsOverride: [],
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
          placeholder: "Ask anything",
          onChange: setValue,
          onSubmit: () => {},
          onTriggerEvent: triggers.onTriggerEvent,
          onEditorKeyDown: triggers.onEditorKeyDown,
        }),
      });
    }

    act(() => root.render(createElement(SlashPrefixHarness)));
    await act(async () => {
      editorHandle!.insertText("/s");
      await Promise.resolve();
    });

    const groups = Array.from(
      document.querySelectorAll<HTMLElement>('[data-composer-trigger-menu="true"] [data-composer-trigger-group]'),
    ).map((el) => el.dataset.composerTriggerGroup);
    expect(groups).toEqual(["Commands", "Global skills", "Built-in skills"]);

    const optionIds = Array.from(
      document.querySelectorAll<HTMLElement>('[data-composer-trigger-menu="true"] [role="option"]'),
    ).map((el) => el.dataset.composerItemId);
    expect(optionIds).toEqual([
      "slash:side",
      "slash:status",
      "skill:global:goat:style-lint",
      "skill:global:goat:deploy-app",
      "skill:builtin:goat-docs",
      "skill:builtin:goat-discipline",
    ]);

    const duplicateKeyErrors = errorSpy.mock.calls.filter((args) =>
      args.some((arg) => typeof arg === "string" && arg.includes("same key")),
    );
    expect(duplicateKeyErrors).toEqual([]);
  });

  it("renders Other harnesses top divider, muted zone='other' rows, and expandable skill-harness-group headers", () => {
    const selected: string[] = [];
    act(() =>
      root.render(
        createElement(ComposerTriggerMenu, {
          open: true,
          triggerKind: "skill",
          highlightedIndex: 0,
          isLoading: false,
          emptyMessage: "No skills",
          onHighlightIndex: () => {},
          onSelect: (item) => selected.push(item.id),
          onDismiss: () => {},
          items: [
            {
              id: "skill:catalog:antigravity:cxc-loop",
              kind: "skill",
              category: "Skills",
              name: "cxc-loop",
              displayName: "cxc-loop",
              sourceKind: "personal",
              catalogSource: "antigravity",
              zone: "available",
              label: "cxc-loop",
              description: "HOTL loop",
            },
            {
              id: "skill-harness-group:codex",
              kind: "skill-harness-group",
              category: "Other harnesses",
              harness: "codex",
              count: 18,
              expanded: true,
              label: "Codex",
              description: "18 skills",
            },
            {
              id: "skill:catalog:codex:cxc-loop",
              kind: "skill",
              category: "Other harnesses",
              name: "cxc-loop",
              displayName: "cxc-loop",
              sourceKind: "personal",
              catalogSource: "codex",
              zone: "other",
              label: "cxc-loop",
              description: "Codex loop",
            },
          ],
        }),
      ),
    );

    const otherGroup = document
      .querySelector('[data-composer-trigger-group="Other harnesses"]')
      ?.closest('[role="group"]');
    expect(otherGroup?.className).toContain("border-t");

    const codexToggle = document.querySelector<HTMLElement>('[data-skill-harness-group="codex"]');
    expect(codexToggle?.getAttribute("aria-expanded")).toBe("true");
    expect(codexToggle?.textContent).toContain("Codex");
    expect(codexToggle?.textContent).toContain("(18)");
    act(() => codexToggle!.click());
    expect(selected).toEqual(["skill-harness-group:codex"]);

    const otherSkillRow = document.querySelector<HTMLElement>(
      '[data-composer-item-id="skill:catalog:codex:cxc-loop"]',
    );
    expect(otherSkillRow?.dataset.skillZone).toBe("other");
    expect(otherSkillRow?.className).toContain("opacity-80");
  });
});
