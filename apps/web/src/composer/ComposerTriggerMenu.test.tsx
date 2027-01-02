// @vitest-environment jsdom
import { createTestDom, installComposerMedia } from "../test/virtualListLayout.ts";
import { act, createElement, useRef, useState, type ReactNode } from "react";
import type { Root } from "react-dom/client";
import { beforeAll, afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { GlobalSkillEntry, ServerProviderEntry, ThreadCard } from "@goat2/contracts-rs";
import { openGoat2BrowserTab, useGoat2BrowserTabsStore } from "../previewStateStore.ts";
import { rightPanelThreadRef } from "../rightPanel/V1ThreadRightPanel.tsx";
import {
  ComposerPromptEditor,
  type ComposerEditorHandle,
  type ComposerPromptEditorProps,
} from "./ComposerPromptEditor.tsx";
import { ComposerStashMenu } from "./ComposerStashControls.tsx";
import { pinnedSkillStore, setShowPinnedSkillChips } from "./pinnedSkills.ts";
import { ComposerTriggerMenu } from "./ComposerTriggerMenu.tsx";
import { V1ThreadComposer } from "./V1ThreadComposer.tsx";
import { useComposerTriggers, type UseComposerTriggersInput } from "./useComposerTriggers.ts";
import {
  __resetComposerTriggerCachesForTests,
  PULL_REQUESTS_UNCONNECTED_MESSAGE,
  useComposerTriggerSources,
  type WorkspacePathSearchPort,
} from "./useComposerTriggerSources.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import type { HostClient } from "../host/client.ts";
import { readDomShortcutContext, resolveDailyShortcut } from "../ui-state/shortcuts.ts";
import { ModelChip } from "../providers/ModelChip.tsx";
import { DEFAULT_CLIENT_SETTINGS } from "@goat2/contracts";
import { __setClientSettingsForTests, updateClientSettings } from "../hooks/useSettings.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let host: HTMLDivElement;
let root: Root;
const dom = createTestDom();

function clearPortalRoot(): void {
  document.querySelectorAll("body > [data-v1-portal]").forEach((el) => el.remove());
}

beforeEach(() => {
  window.localStorage.clear();
  window.dispatchEvent(new StorageEvent("storage", { key: "goat2.composer.pinnedSkills.v1", newValue: null }));
  window.dispatchEvent(new StorageEvent("storage", { key: "goat2.composer.showPinnedSkillChips.v1", newValue: null }));
  __resetComposerTriggerCachesForTests();
  useGoat2BrowserTabsStore.setState({ byThreadKey: {} });
  clearPortalRoot();
  installComposerMedia();
  ({ host, root } = dom.mount());
});

afterEach(() => {
  dom.cleanup();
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
    const source = useComposerTriggerSources({ trigger: { kind: "pull-request", query: "search", rangeStart: 0, rangeEnd: 7, pmFrom: 0, pmTo: 7, hasTrailingSpace: false } as Parameters<typeof useComposerTriggerSources>[0]["trigger"], cwd: "/repo", threadId: null, sideChatAvailable: false, canFork: false, pullRequestPort: port });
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

function globalSkill(slug: string, displayName: string, description: string): GlobalSkillEntry {
  return {
    name: `goat:${slug}`,
    path: `/skills/${slug}`,
    scope: "goat",
    enabled: true,
    displayName,
    description,
  };
}

const SAMPLE_GLOBAL_SKILLS: GlobalSkillEntry[] = [
  globalSkill("review-pr", "Review PR", "Review pull request diffs"),
  globalSkill("hidden-skill", "Hidden Skill", "Disabled via settings"),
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

interface TriggerSetup {
  sources: Partial<UseComposerTriggersInput>;
  editor?: Partial<Pick<ComposerPromptEditorProps,
    "sendShortcut" | "richTextEnabled" | "onSubmit" | "onHistoryNavigate"
  >>;
  onChange?: (next: string) => void;
  picker?: ReactNode;
  stashMenu?: ReactNode;
}

function withClient(client: HostClient, children: ReactNode) {
  return <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>{children}</HostProvider>;
}

function mountTriggerComposer(configure: (nonce: number, openPicker: () => void) => TriggerSetup, client?: HostClient) {
  let handle: ComposerEditorHandle | null = null;

  function Harness() {
    const [value, setValue] = useState("");
    const [nonce, setNonce] = useState(0);
    const ref = useRef<ComposerEditorHandle | null>(null);
    const setup = configure(nonce, () => setNonce((n) => n + 1));
    const triggers = useComposerTriggers({
      cwd: "/repo",
      threadId: "t-active",
      providers: SAMPLE_PROVIDERS,
      sideChatAvailable: true,
      canFork: true,
      editorRef: ref,
      ...setup.sources,
    });
    const { onChange } = setup;
    return (
      <V1ThreadComposer
        runtimeMode="full-access"
        onRuntimeModeChange={null}
        editorRef={ref}
        pinnedSkills={triggers.pinnedSkills}
        picker={setup.picker ?? <div />}
        send={<button type="button">Send</button>}
        {...(setup.stashMenu ? { stashMenu: setup.stashMenu } : {})}
        triggerMenu={
          <ComposerTriggerMenu
            open={triggers.open}
            triggerKind={triggers.trigger?.kind ?? null}
            items={triggers.items}
            highlightedIndex={triggers.highlightedIndex}
            isLoading={triggers.isLoading}
            emptyMessage={triggers.emptyMessage}
            onHighlightIndex={triggers.setHighlightedIndex}
            onSelect={triggers.selectItem}
            onDismiss={triggers.dismiss}
          />
        }
        input={
          <ComposerPromptEditor
            ref={(inst) => {
              ref.current = inst;
              handle = inst;
            }}
            value={value}
            placeholder="Ask anything"
            onChange={onChange ? (next) => {
              onChange(next);
              setValue(next);
            } : setValue}
            onSubmit={() => {}}
            onTriggerEvent={triggers.onTriggerEvent}
            onEditorKeyDown={triggers.onEditorKeyDown}
            {...setup.editor}
          />
        }
      />
    );
  }

  act(() => root.render(client ? withClient(client, <Harness />) : <Harness />));
  function editor() {
    if (!handle) throw new Error("Editor handle missing");
    return handle;
  }
  return {
    editor,
    // Use a ProseMirror transaction so onUpdate fires identically to live typing.
    type(text: string) {
      act(() => editor().insertText(text));
    },
    typeAndSettle(text: string) {
      return act(async () => {
        editor().insertText(text);
        await Promise.resolve();
      });
    },
  };
}

function moveHighlight(textbox: HTMLElement, key: "ArrowDown" | "ArrowUp") {
  act(() => {
    textbox.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }));
  });
}

function acceptHighlight(textbox: HTMLElement, key: "Enter" | "Tab") {
  return act(async () => {
    textbox.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }));
    await Promise.resolve();
  });
}

function menuOptionIds() {
  return Array.from(
    document.querySelectorAll<HTMLElement>('[data-composer-trigger-menu="true"] [role="option"]'),
  ).map((el) => el.dataset.composerItemId);
}

beforeAll(() => import("../providers/deferredModelPicker.ts").then((m) => m.ModelPicker.preload())); // The picker panel is its own chunk, loaded first.
describe("ComposerTriggerMenu + ComposerPromptEditor (W5-S2 integration)", () => {
  it("portals floating menu into [data-v1][data-v1-portal], prioritizes Arrow/Tab/Enter/Escape over history & send, and inserts readable chips", async () => {
    vi.useFakeTimers();
    const submitted: string[] = [];
    const historyCalls: string[] = [];
    let latestValue = "";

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
    const composer = mountTriggerComposer(() => ({
      sources: {
        pathSearchPort: pathPort,
        cardsOverride: SAMPLE_CARDS,
        globalSkillsOverride: SAMPLE_GLOBAL_SKILLS,
        disabledGlobalSkillsOverride: ["goat:hidden-skill"],
        disabledBuiltInSkillsOverride: ["goat-docs"],
      },
      onChange: (next) => { latestValue = next; },
      editor: {
        sendShortcut: "enter",
        richTextEnabled: true,
        onSubmit: () => submitted.push(latestValue),
        onHistoryNavigate: (dir) => {
          historyCalls.push(dir);
          return true;
        },
      },
    }));

    const textbox = host.querySelector<HTMLElement>('[role="textbox"][aria-label="Message"]')!;
    expect(textbox).not.toBeNull();

    // 1. Type `@App` -> opens floating menu portaled into [data-v1][data-v1-portal]
    composer.type("Check @App");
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
    moveHighlight(textbox, "ArrowDown");
    moveHighlight(textbox, "ArrowUp");
    expect(historyCalls).toEqual([]);

    // Enter must accept the highlighted item WITHOUT calling onSubmit!
    await acceptHighlight(textbox, "Enter");
    expect(submitted).toEqual([]);
    expect(latestValue).toBe("Check [App.tsx](src/App.tsx) ");
    expect(latestValue).not.toContain("goat-context://");
    expect(host.querySelector('[data-composer-chip="mention"]')).not.toBeNull();
    expect(document.querySelector('[data-composer-trigger-menu="true"]')).toBeNull();

    // 2. Type `$` -> lists live global skill (filtered by disabledGlobalSkills) + message-invocable built-in skill
    composer.type("$");
    const skillMenu = document.querySelector<HTMLElement>('[data-composer-trigger-menu="true"]');
    expect(skillMenu).not.toBeNull();
    const skillOptions = Array.from(skillMenu!.querySelectorAll<HTMLElement>('[role="option"]'));
    expect(skillOptions.map((o) => o.dataset.composerItemId)).toEqual([
      "skill:global:goat:review-pr",
      "skill:builtin:goat-discipline",
    ]);

    // ArrowDown to goat-discipline, press Tab to accept
    moveHighlight(textbox, "ArrowDown");
    expect(skillOptions[1]?.getAttribute("aria-selected")).toBe("true");
    await acceptHighlight(textbox, "Tab");
    expect(latestValue).toBe("Check [App.tsx](src/App.tsx) $goat-discipline ");
    expect(host.querySelector('[data-composer-chip="skill"]')).not.toBeNull();
    expect(host.querySelector('[data-composer-skill-chip="true"] svg')).not.toBeNull();

    async function chooseMention(text: string, id: string) {
      composer.type(text);
      await act(async () => {
        vi.advanceTimersByTime(100);
        await Promise.resolve();
      });
      const option = document.querySelector<HTMLElement>(`[data-composer-item-id="${id}"]`);
      expect(option).not.toBeNull();
      await act(async () => {
        option!.click();
        await Promise.resolve();
      });
    }

    // 3. Type `@gp` -> lists Models section (>= 2 chars), select via mouse click
    await chooseMention("@gp", "model:codex/gpt-5.4");
    expect(latestValue).toBe("Check [App.tsx](src/App.tsx) $goat-discipline model:codex/gpt-5.4 ");
    expect(host.querySelector('[data-composer-chip="model"]')).not.toBeNull();

    // 4. Type `@Docs` -> open browser tab chip (readable Markdown, zero goat-context://)
    await chooseMention("@Docs", "tab:tab-1");
    expect(latestValue).toContain("[Docs Guide](https://docs.example.com/guide)");
    expect(latestValue).not.toContain("goat-context://");
    expect(host.querySelector('[data-composer-chip="tab"]')).not.toBeNull();

    // 5. Type `@Auth` -> thread chip (readable Markdown, zero goat-context://)
    await chooseMention("@Auth", "thread:t-other");
    expect(latestValue).toContain("[Thread: Auth refactor](thread:t-other)");
    expect(latestValue).not.toContain("goat-context://");
    expect(host.querySelector('[data-composer-chip="thread"]')).not.toBeNull();

    // 6. Type `#` -> honest empty state, Escape dismisses cleanly without stopping turn
    composer.type("#");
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
    let latestValue = "";

    const composer = mountTriggerComposer((nonce, openPicker) => ({
      sources: { onOpenModelPicker: openPicker, onForkThread: () => forkCalls.push(1) },
      onChange: (next) => { latestValue = next; },
      picker: (
        <ModelChip
          selection={{ instanceId: "codex", model: "gpt-5.4" }}
          onChange={() => {}}
          label="Active thread"
          openRequestNonce={nonce}
        />
      ),
    }));

    function chooseCommand(text: string, command: string) {
      composer.type(text);
      const option = document.querySelector<HTMLElement>(`[data-composer-item-id="slash:${command}"]`);
      expect(option).not.toBeNull();
      act(() => option!.click());
    }

    // 1. `/side` inserts `"/side "` and keeps focus for P3-T side-chat submission
    chooseCommand("/si", "side");
    expect(latestValue).toBe("/side ");

    // Reset and test `/model` -> clears trigger and opens ModelChip picker
    act(() => composer.editor().setValue(""));
    expect(document.querySelector('[data-model-panel]')).toBeNull();
    chooseCommand("/mod", "model");
    expect(latestValue).toBe("");
    expect(document.querySelector('[data-model-panel]')).not.toBeNull();

    // Close model picker and test `/fork` -> clears trigger and invokes onForkThread
    act(() => {
      document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    });
    expect(document.querySelector('[data-model-panel]')).toBeNull();

    chooseCommand("/fo", "fork");
    expect(latestValue).toBe("");
    expect(forkCalls).toEqual([1]);

    // Round-trip restore (simulating thread switch / draft restore / stash restore)
    // Ordinary HTTP(S) links stay editable text on re-hydration (P1-1), while mention/skill/model/thread restore as chips.
    const savedDraft = "Inspect [App.tsx](src/App.tsx) $goat:review-pr model:codex/gpt-5.4 [Docs](https://example.com) [Thread: Auth](thread:t-other)";
    await act(async () => {
      composer.editor().setValue(savedDraft);
      await Promise.resolve();
    });
    expect(host.querySelector('[data-composer-chip="mention"]')).not.toBeNull();
    expect(host.querySelector('[data-composer-chip="skill"]')).not.toBeNull();
    expect(host.querySelector('[data-composer-chip="model"]')).not.toBeNull();
    expect(host.querySelector('[data-composer-chip="tab"]')).toBeNull();
    expect(host.querySelector('[data-composer-chip="thread"]')).not.toBeNull();
    expect(composer.editor().getValue()).toBe(savedDraft);
    expect(composer.editor().getValue()).not.toContain("goat-context://");
  });

  it("P1-2: ArrowDown/Enter accepts trigger item and does NOT restore a stashed prompt when ComposerStashMenu is mounted", async () => {
    const restoredStashes: string[] = [];
    let latestValue = "";

    const stashedEntries = [
      { id: "stash-1", createdAt: "2026-11-30T10:00:00Z", prompt: "Old stashed prompt", largePastes: [] },
      { id: "stash-2", createdAt: "2026-11-30T10:01:00Z", prompt: "Second stashed prompt", largePastes: [] },
    ];

    const composer = mountTriggerComposer(() => ({
      sources: {
        globalSkillsOverride: SAMPLE_GLOBAL_SKILLS,
        disabledGlobalSkillsOverride: ["goat:hidden-skill"],
        disabledBuiltInSkillsOverride: ["goat-docs"],
      },
      onChange: (next) => { latestValue = next; },
      // Mount both menus to verify the stash capture-phase guard.
      stashMenu: (
        <ComposerStashMenu
          entries={stashedEntries}
          shortcutLabel="⌘S"
          onRestore={(entry) => restoredStashes.push(entry.id)}
          onDelete={() => {}}
          onClose={() => {}}
        />
      ),
    }));
    const textbox = host.querySelector<HTMLElement>('[role="textbox"][aria-label="Message"]')!;

    // Open `$` trigger menu while stash menu is mounted
    composer.type("$");
    expect(document.querySelector('[data-composer-trigger-menu="true"]')).not.toBeNull();
    expect(host.querySelector('[data-prompt-stash-menu="true"]')).not.toBeNull();

    // ArrowDown moves trigger highlight to second skill (`goat-discipline`) and Enter accepts it WITHOUT restoring stash
    moveHighlight(textbox, "ArrowDown");
    await acceptHighlight(textbox, "Enter");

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
              globalSkill("recovered-skill", "Recovered Skill", "Loaded after reconnect"),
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
      root.render(withClient(fakeClient, <SkillsCacheHarness active={true} />));
      await Promise.resolve();
    });
    expect(rescanGlobalSkills).toHaveBeenCalledTimes(1);
    expect(latestItems.some((i) => i.id === "skill:global:goat:recovered-skill")).toBe(false);

    // Close trigger
    act(() => {
      root.render(withClient(fakeClient, <SkillsCacheHarness active={false} />));
    });

    // Reopen `$` immediately -> retries rescan and populates recovered skill!
    await act(async () => {
      root.render(withClient(fakeClient, <SkillsCacheHarness active={true} />));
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
            globalSkill("review-pr", "Review PR", "Review pull request diffs"),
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

    let latestValue = "";

    const composer = mountTriggerComposer(() => ({
      sources: { disabledGlobalSkillsOverride: [], disabledBuiltInSkillsOverride: ["goat-docs"] },
      onChange: (next) => { latestValue = next; },
    }), fakeClient);

    // 1. With showSkillsInSlashMenu = true, `/` fetches global skills and shows commands + skills
    await composer.typeAndSettle("/");
    expect(rescanGlobalSkills).toHaveBeenCalledTimes(1);
    const optionsWhenEnabled = menuOptionIds();
    expect(optionsWhenEnabled).toEqual([
      "slash:side",
      "slash:model",
      "slash:fork",
      "slash:status",
      "slash:secret",
      "skill:global:goat:review-pr",
      "skill:builtin:goat-discipline",
    ]);
    for (const hidden of ["slash:plan", "slash:default"]) expect(optionsWhenEnabled).not.toContain(hidden);

    // Selecting a skill from `/` inserts `$goat:review-pr ` chip cleanly
    const reviewSkillOpt = document.querySelector<HTMLElement>('[data-composer-item-id="skill:global:goat:review-pr"]');
    expect(reviewSkillOpt).not.toBeNull();
    act(() => reviewSkillOpt!.click());
    expect(latestValue).toBe("$goat:review-pr ");

    // 2. Toggle showSkillsInSlashMenu -> false: `/` shows ONLY commands
    await act(async () => {
      await updateClientSettings({ showSkillsInSlashMenu: false });
      composer.editor().setValue("");
    });
    await composer.typeAndSettle("/");
    const optionsWhenDisabled = menuOptionIds();
    expect(optionsWhenDisabled).toEqual(["slash:side", "slash:model", "slash:fork", "slash:status", "slash:secret"]);
    for (const hidden of ["slash:plan", "slash:default"]) expect(optionsWhenDisabled).not.toContain(hidden);

    // 3. `$` STILL shows skills when showSkillsInSlashMenu is false
    act(() => composer.editor().setValue(""));
    await composer.typeAndSettle("$");
    const dollarOptions = menuOptionIds();
    expect(dollarOptions).toEqual(["skill:global:goat:review-pr", "skill:builtin:goat-discipline"]);
  });

  it("renders a single contiguous 'Global skills' group before 'Built-in skills' on /s with zero duplicate React keys", async () => {
    using _restoreSettings = __setClientSettingsForTests({
      ...DEFAULT_CLIENT_SETTINGS,
      showSkillsInSlashMenu: true,
    });
    const errorSpy = vi.spyOn(console, "error").mockImplementation(() => {});
    const mixedGlobals: GlobalSkillEntry[] = [
      globalSkill("style-lint", "Style Lint", "Check formatting"),
      globalSkill("deploy-app", "Deploy App", "Run deploy"),
    ];

    const composer = mountTriggerComposer(() => ({
      sources: {
        globalSkillsOverride: mixedGlobals,
        disabledGlobalSkillsOverride: [],
        disabledBuiltInSkillsOverride: [],
      },
    }));
    await composer.typeAndSettle("/s");

    const groups = Array.from(
      document.querySelectorAll<HTMLElement>('[data-composer-trigger-menu="true"] [data-composer-trigger-group]'),
    ).map((el) => el.dataset.composerTriggerGroup);
    expect(groups).toEqual(["Commands", "Global skills", "Built-in skills"]);

    const optionIds = menuOptionIds();
    expect(optionIds).toEqual([
      "slash:side",
      "slash:status",
      "slash:secret",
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

  it("pins skills in / with an accessible button, toggles active composer chips, and respects the hide setting", async () => {
    let latestValue = "";
    const composer = mountTriggerComposer(() => ({
      sources: {
        globalSkillsOverride: [globalSkill("review-pr", "Review PR", "Review diffs")],
        disabledGlobalSkillsOverride: [],
        disabledBuiltInSkillsOverride: [],
      },
      onChange: (next) => { latestValue = next; },
    }));

    composer.type("/");
    const pinBtn = document.querySelector<HTMLButtonElement>('button[data-skill-pin="skill:global:goat:review-pr"]');
    expect([pinBtn?.tagName, pinBtn?.getAttribute("aria-pressed"), pinBtn?.getAttribute("aria-label")]).toEqual(["BUTTON", "false", "Pin Review PR"]);

    act(() => pinBtn!.click());
    expect(latestValue).toBe("/");
    expect(document.querySelector('[data-composer-trigger-group="Pinned"]')).not.toBeNull();
    expect(document.querySelector('[data-composer-pinned-hint]')).not.toBeNull();
    expect(pinnedSkillStore.get().map((p) => p.name)).toEqual(["goat:review-pr"]);
    expect(document.querySelector<HTMLButtonElement>('button[data-skill-pin="skill:global:goat:review-pr"]')?.getAttribute("aria-pressed")).toBe("true");

    act(() => composer.editor().setValue("check this"));
    const chip = () => host.querySelector<HTMLButtonElement>('button[data-pinned-skill="goat:review-pr"]');
    expect(chip()?.getAttribute("aria-pressed")).toBe("false");

    await act(async () => { chip()!.click(); await Promise.resolve(); });
    expect(latestValue).toContain("$goat:review-pr");
    expect(host.querySelector('[data-composer-skill-chip="true"]')).not.toBeNull();
    expect(chip()?.getAttribute("aria-pressed")).toBe("true");

    await act(async () => { chip()!.click(); await Promise.resolve(); });
    expect(latestValue).toBe("check this");
    expect(host.querySelector('[data-composer-skill-chip="true"]')).toBeNull();
    expect(chip()?.getAttribute("aria-pressed")).toBe("false");

    // Formatting marks splitting a longer skill token must not trigger a false active match; split exact token removes cleanly.
    act(() => composer.editor().setValue("run $goat:review-pr**-deep** now"));
    expect(chip()?.getAttribute("aria-pressed")).toBe("false");
    act(() => composer.editor().setValue("run $goat:**review-pr** now"));
    expect(chip()?.getAttribute("aria-pressed")).toBe("true");
    await act(async () => { chip()!.click(); await Promise.resolve(); });
    expect(latestValue).toBe("run now");

    act(() => setShowPinnedSkillChips(false));
    expect(host.querySelector('[data-pinned-skills]')).toBeNull();
    act(() => composer.editor().setValue(""));
    composer.type("/");
    expect(document.querySelector('[data-composer-trigger-group="Pinned"]')).not.toBeNull();
    expect(document.querySelector('[data-composer-pinned-hint]')).toBeNull();
  });
});
