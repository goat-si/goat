// @vitest-environment jsdom
import { act, createElement, useRef, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { HostClient } from "../host/client.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { DEFAULT_FAKE_COMPOSER_SKILLS, DEFAULT_FAKE_COMPUTER_USE_TARGETS, type ComposerSkillEntry } from "@goat2/client";
import {
  ComposerPromptEditor,
  ENTER_PICK_SUBMIT_GUARD_MS,
  type ComposerEditorHandle,
} from "./ComposerPromptEditor.tsx";
import { ComposerTriggerMenu } from "./ComposerTriggerMenu.tsx";
import { V1ThreadComposer } from "./V1ThreadComposer.tsx";
import { useComposerTriggers, type UseComposerTriggersInput } from "./useComposerTriggers.ts";
import {
  __resetComposerTriggerCachesForTests,
  type WorkspacePathSearchPort,
} from "./useComposerTriggerSources.ts";
import { COMPOSER_CHIP_EXTENSIONS, createAppChipAttrs } from "./composerChipNodes.tsx";
import { parseMarkdownToTiptapContent, serializeComposerDoc } from "./composerMarkdown.ts";
import { Editor } from "@tiptap/core";
import StarterKit from "@tiptap/starter-kit";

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

function setText(handle: ComposerEditorHandle | null, text: string): void {
  if (!handle) throw new Error("Editor handle missing");
  act(() => {
    handle.setValue(text, { focus: false });
  });
}

function createFakeHostClient(): { client: HostClient; fakeHost: FakeHost } {
  const fakeHost = new FakeHost(
    { threads: {}, bots: [], projects: [] } as unknown as ConstructorParameters<typeof FakeHost>[0],
    { now: () => "2026-12-01T12:00:00Z" },
  );
  const client = new HostClient(fakeHost, {
    outbox: memoryStorage(),
    cache: null,
    demo: "test",
  });
  return { client, fakeHost };
}

function createPathPort(): WorkspacePathSearchPort {
  const entries = [
    { path: "src/gd.rs", kind: "file" as const },
    { path: "src/App.tsx", kind: "file" as const },
    { path: "src/cxcHelper.ts", kind: "file" as const },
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

function mentionMenu(triggers: ReturnType<typeof useComposerTriggers>) {
  return createElement(ComposerTriggerMenu, {
    open: triggers.open,
    triggerKind: triggers.trigger?.kind ?? null,
    items: triggers.items,
    highlightedIndex: triggers.highlightedIndex,
    isLoading: triggers.isLoading,
    emptyMessage: triggers.emptyMessage,
    onHighlightIndex: triggers.setHighlightedIndex,
    onSelect: triggers.selectItem,
    onDismiss: triggers.dismiss,
  });
}

function catalogSources() {
  return {
    pathSearchPort: createPathPort(),
    composerSkillsOverride: DEFAULT_FAKE_COMPOSER_SKILLS,
    computerUseTargetsOverride: DEFAULT_FAKE_COMPUTER_USE_TARGETS,
  };
}

type MentionSources = Omit<UseComposerTriggersInput, "cwd" | "editorRef">;

function mountMentions(
  sources: MentionSources,
  options: {
    client?: HostClient;
    enterSubmissions?: string[];
    trackChanges?: boolean;
    settingsClicks?: Array<string | undefined>;
  } = {},
) {
  let editorHandle: ComposerEditorHandle | null = null;
  let latestValue = "";

  function Harness({ inputs }: { inputs: MentionSources }) {
    const [value, setValue] = useState("");
    const ref = useRef<ComposerEditorHandle | null>(null);
    const { settingsClicks } = options;
    const triggers = useComposerTriggers({
      cwd: "/repo",
      ...inputs,
      editorRef: ref,
      ...(settingsClicks ? {
        onOpenComputerUseSettings: (action?: string) => settingsClicks.push(action),
      } : {}),
    });
    return createElement(V1ThreadComposer, {
      runtimeMode: "full-access",
      onRuntimeModeChange: null,
      picker: createElement("div"),
      send: createElement("button", { type: "button" }, "Send"),
      triggerMenu: mentionMenu(triggers),
      input: createElement(ComposerPromptEditor, {
        ref: (inst) => {
          ref.current = inst;
          editorHandle = inst;
        },
        value,
        placeholder: "Ask anything",
        ...(options.enterSubmissions ? { sendShortcut: "enter" as const, richTextEnabled: true } : {}),
        onChange: options.trackChanges === false ? setValue : (next: string) => {
          latestValue = next;
          setValue(next);
        },
        onSubmit: () => options.enterSubmissions?.push(latestValue),
        onTriggerEvent: triggers.onTriggerEvent,
        onEditorKeyDown: triggers.onEditorKeyDown,
      }),
    });
  }

  function render(inputs: MentionSources) {
    const children = createElement(Harness, { inputs });
    const { client } = options;
    act(() => root.render(client ? createElement(HostProvider, {
      value: { client, now: () => new Date(), desktop: false, build: null },
      children,
    }) : children));
  }

  render(sources);
  return {
    get value() { return latestValue; },
    type: (text: string) => typeText(editorHandle, text),
    replace(text: string) {
      setText(editorHandle, "");
      typeText(editorHandle, text);
    },
    switchDriver: (providerDriver: string) => render({ ...sources, providerDriver }),
  };
}

function mentionOptions() {
  return Array.from(document.querySelectorAll<HTMLElement>('[data-composer-trigger-menu="true"] [role="option"]'));
}

function clickOption(option: HTMLElement) {
  return act(async () => {
    option.click();
    await Promise.resolve();
  });
}

describe("GOAT 2 Unified $ / @ Composer Screen Integration (G37 + D-2026-12-01-Q)", () => {
  it.each([false, true])("suppresses popup while typing unfinished code (rich=%s)", (richTextEnabled) => {
    let editorHandle: ComposerEditorHandle | null = null;
    function Harness() {
      const [value, setValue] = useState("");
      const ref = useRef<ComposerEditorHandle | null>(null);
      const triggers = useComposerTriggers({ cwd: "/repo", threadId: "code", sideChatAvailable: false, canFork: false, editorRef: ref });
      return createElement(V1ThreadComposer, {
        runtimeMode: "full-access",
        onRuntimeModeChange: null,
        picker: createElement("div"),
        send: createElement("button"),
        triggerMenu: mentionMenu(triggers),
        input: createElement(ComposerPromptEditor, {
          ref: (instance) => { ref.current = instance; editorHandle = instance; },
          value, placeholder: "Ask anything", richTextEnabled, onChange: setValue, onSubmit: () => {},
          onTriggerEvent: triggers.onTriggerEvent, onEditorKeyDown: triggers.onEditorKeyDown,
        }),
      });
    }
    act(() => root.render(createElement(Harness)));
    const menu = () => document.querySelector('[data-composer-trigger-menu="true"]');
    function typeAfter(prefix: string, trigger: string) {
      setText(editorHandle, "");
      typeText(editorHandle, prefix);
      typeText(editorHandle, trigger);
      return menu();
    }
    for (const trigger of ["@", "$", "#", "/"]) {
      expect(typeAfter("", trigger), `outside ${trigger}`).not.toBeNull();
      for (const prefix of [
        "`code ", "```\ncode ", "> ```\n> code ", "- ```\n  code ",
        "- ```\n  code\n\n  ", "> - ```\n>   code\n>   ", "- > ```\n  > code\n  > ",
      ]) {
        expect(typeAfter(prefix, trigger), `${prefix}${trigger}`).toBeNull();
      }
      for (const prefix of ["`code` ", "\\`text ", "```\ncode\n```\n", "`unfinished\n\nprose ", "```\n`\n```\nprose "]) {
        setText(editorHandle, prefix);
        typeText(editorHandle, trigger);
        expect(menu(), `${prefix}${trigger}`).not.toBeNull();
      }
      for (const prefix of [
        "- ```\n  code\nprose ", "> - ```\n>   code\n> prose ",
        "- > ```\n  > code\nprose ", "- - ```\n    code\n  prose ",
      ]) {
        expect(typeAfter(prefix, trigger), prefix).not.toBeNull();
      }
    }
  });

  it("sends the current text when Enter follows a trigger query change before the menu rerenders", () => {
    let editorHandle: ComposerEditorHandle | null = null;
    const submitted: string[] = [];

    function Harness() {
      const [value, setValue] = useState("");
      const ref = useRef<ComposerEditorHandle | null>(null);
      const triggers = useComposerTriggers({
        cwd: "/repo", threadId: "t-race", sideChatAvailable: false, canFork: false,
        editorRef: ref,
        composerSkillsOverride: DEFAULT_FAKE_COMPOSER_SKILLS as ReadonlyArray<ComposerSkillEntry>,
      });
      return createElement(ComposerPromptEditor, {
        ref: (instance) => { ref.current = instance; editorHandle = instance; },
        value, placeholder: "Ask anything", sendShortcut: "enter", richTextEnabled: true,
        onChange: setValue,
        onSubmit: () => submitted.push(ref.current?.getValue() ?? ""),
        onTriggerEvent: triggers.onTriggerEvent, onEditorKeyDown: triggers.onEditorKeyDown,
      });
    }

    act(() => root.render(createElement(Harness)));
    typeText(editorHandle, "$cxc");
    const textbox = hostEl.querySelector<HTMLElement>('[role="textbox"]')!;
    act(() => {
      editorHandle!.insertText("-unmatched-query");
      textbox.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
    });
    expect(submitted).toEqual(["$cxc-unmatched-query"]);
  });

  it("$cxc -> cxc-loop · Antigravity (ungated by driver), shadowed hint, @cx -> Skills chip, @vsc -> VS Code app chip, @pr 123 -> nested Chrome window, @ㅁㅁ -> 메모", async () => {
    const submitted: string[] = [];
    const composer = mountMentions({
      threadId: "t-1",
      sideChatAvailable: true,
      canFork: true,
      // Prove catalog skills are NOT gated by BUILTIN_SKILL_PROVIDER_DRIVERS
      providerDriver: "muse",
      ...catalogSources(),
    }, { enterSubmissions: submitted });
    const textbox = hostEl.querySelector<HTMLElement>('[role="textbox"]')!;

    // 1. $cxc -> cxc-loop with Antigravity badge (even under non-builtin providerDriver "muse")
    composer.type("$cxc");
    const cxcMenu = document.querySelector<HTMLElement>('[data-composer-trigger-menu="true"]');
    expect(cxcMenu).not.toBeNull();
    const firstSkill = cxcMenu!.querySelector<HTMLElement>('[role="option"]');
    expect(firstSkill?.dataset.composerItemId).toBe("skill:catalog:antigravity:cxc-loop");
    expect(
      firstSkill?.querySelector('[data-skill-source-badge="antigravity"]')?.textContent,
    ).toContain("Antigravity");

    // Accept with Enter -> inserts $cxc-loop chip
    await act(async () => {
      textbox.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
      await Promise.resolve();
    });
    expect(composer.value).toBe("$cxc-loop ");
    expect(hostEl.querySelector('[data-composer-chip="skill"]')).not.toBeNull();
    expect(submitted).toEqual([]);

    // 2. $aside -> shows Codex badge and "also in Claude" shadowed hint
    composer.replace("$aside");
    const asideOption = document.querySelector<HTMLElement>(
      '[data-composer-item-id="skill:catalog:codex:aside-jun"]',
    );
    expect(asideOption).not.toBeNull();
    expect(asideOption?.querySelector('[data-skill-source-badge="codex"]')?.textContent).toContain(
      "Codex",
    );
    expect(asideOption?.textContent).toContain("also in Claude");

    // 3. @cx -> unified @ includes Skills section and inserts the exact same $cxc-loop chip!
    composer.replace("@cx");
    const atCxMenu = document.querySelector<HTMLElement>('[data-composer-trigger-menu="true"]');
    expect(atCxMenu?.querySelector('[data-composer-trigger-group="Skills"]')).not.toBeNull();
    const atCxcOpt = atCxMenu?.querySelector<HTMLElement>(
      '[data-composer-item-id="skill:catalog:antigravity:cxc-loop"]',
    );
    expect(atCxcOpt).not.toBeNull();
    await clickOption(atCxcOpt!);
    expect(composer.value).toBe("$cxc-loop ");
    expect(hostEl.querySelector('[data-composer-chip="skill"]')).not.toBeNull();

    // 4. @vsc -> Visual Studio Code (running green dot + Always allowed pill) beats VSCodium
    composer.replace("@vsc");
    const vscOptions = mentionOptions();
    expect(vscOptions[0]?.dataset.composerItemId).toBe("app:com.microsoft.VSCode");
    expect(vscOptions[0]?.querySelector('[data-app-running="true"]')).not.toBeNull();
    expect(vscOptions[0]?.querySelector('[data-app-always-allowed="true"]')?.textContent).toContain(
      "Always allowed",
    );
    expect(vscOptions.some((o) => o.dataset.composerItemId === "app:com.vscodium")).toBe(true);
    await clickOption(vscOptions[0]!);
    expect(composer.value).toBe("[@Visual Studio Code](app:com.microsoft.VSCode) ");
    expect(hostEl.querySelector('[data-composer-chip="app"]')).not.toBeNull();

    // 5. @pr 123 -> Chrome window "PR #123: Unified composer mentions" nests under Chrome
    composer.replace("@pr 123");
    const prWindowOpt = document.querySelector<HTMLElement>(
      '[data-composer-item-id="window:com.google.Chrome:w-chr-123"]',
    );
    expect(prWindowOpt).not.toBeNull();
    expect(prWindowOpt?.dataset.windowNested).toBe("true");
    await clickOption(prWindowOpt!);
    expect(composer.value).toBe(
      "[@Google Chrome · PR #123: Unified composer mentions](app:com.google.Chrome:w-chr-123) ",
    );

    // 6. @ㅁㅁ -> 메모 (Notes) via Hangul Choseong initials
    composer.replace("@ㅁㅁ");
    const notesOpt = document.querySelector<HTMLElement>(
      '[data-composer-item-id="app:com.apple.Notes"]',
    );
    expect(notesOpt).not.toBeNull();
    expect(notesOpt?.textContent).toContain("메모");
    await clickOption(notesOpt!);
    expect(composer.value).toBe("[@메모](app:com.apple.Notes) ");
  });

  it("enforces trigger boundaries (a@b.com, $5 rejected; (@vsc, ($cxc accepted), 500ms Enter-pick guard, 150ms IME grace, and Option+Arrow section jump", async () => {
    vi.useFakeTimers();
    vi.setSystemTime(Date.parse("2026-12-01T12:00:00Z"));
    const submitted: string[] = [];
    const composer = mountMentions({
      threadId: "t-1", sideChatAvailable: true, canFork: true, ...catalogSources(),
    }, { enterSubmissions: submitted });
    const textbox = hostEl.querySelector<HTMLElement>('[role="textbox"]')!;
    function pressEnter(init: KeyboardEventInit = {}) {
      const event = new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true, ...init });
      act(() => {
        textbox.dispatchEvent(event);
      });
    }

    // Reject a@b.com and $5
    composer.type("email a@b.com costs $5");
    expect(document.querySelector('[data-composer-trigger-menu="true"]')).toBeNull();

    // Accept (@vsc and ($cxc
    composer.replace("($cxc");
    expect(document.querySelector('[data-composer-trigger-menu="true"]')).not.toBeNull();

    // Enter-pick accepts $cxc-loop and starts the one-frame submit guard
    pressEnter();
    expect(composer.value).toBe("($cxc-loop ");
    expect(submitted).toEqual([]);

    // An Enter in the same frame MUST NOT submit (one-frame guard active)
    vi.advanceTimersByTime(4);
    pressEnter();
    expect(submitted).toEqual([]);

    // Shift+Enter inside the guard is NOT blocked by the submit guard (TipTap HardBreak inserts newline)
    pressEnter({ shiftKey: true });
    expect(composer.value).toBe("($cxc-loop \n");
    expect(submitted).toEqual([]);

    // Pressing Enter after the guard expires (the next frame) submits cleanly
    vi.advanceTimersByTime(ENTER_PICK_SUBMIT_GUARD_MS);
    pressEnter();
    expect(submitted).toEqual(["($cxc-loop \n"]);

    // Active IME composition (isComposing / keyCode 229) blocks Enter without submitting or splitting paragraphs.
    const draftBeforeImeEnter = composer.value;
    pressEnter({ isComposing: true });
    expect(submitted.length).toBe(1);
    expect(composer.value).toBe(draftBeforeImeEnter);

    pressEnter({ keyCode: 229 });
    expect(submitted.length).toBe(1);
    expect(composer.value).toBe(draftBeforeImeEnter);

    // Post-compositionend non-composing Enter (e.g. macOS Korean Hangul IME) MUST submit on the very first Enter
    // even within 50ms of compositionend (no 150ms swallow!).
    act(() => {
      textbox.dispatchEvent(new Event("compositionend", { bubbles: true }));
    });
    vi.advanceTimersByTime(50);
    pressEnter();
    expect(submitted.length).toBe(2);

    // Option+ArrowDown jumps across sections
    composer.replace("@cxc");
    await act(async () => {
      vi.advanceTimersByTime(100);
      await Promise.resolve();
    });
    const groups = Array.from(
      document.querySelectorAll<HTMLElement>('[data-composer-trigger-menu="true"] [data-composer-trigger-group]'),
    );
    expect(groups.length).toBeGreaterThanOrEqual(2);
    act(() => {
      textbox.dispatchEvent(
        new KeyboardEvent("keydown", { key: "ArrowDown", altKey: true, bubbles: true, cancelable: true }),
      );
    });
    const highlighted = document.querySelector<HTMLElement>(
      '[data-composer-trigger-menu="true"] [aria-selected="true"]',
    );
    expect(highlighted?.dataset.composerItemKind).toBe("path");
  });

  it("bare @ never calls listComputerUseTargets, category click inserts @app:, and unavailable CUA notice links to Settings", async () => {
    const { client, fakeHost } = createFakeHostClient();
    // The host's zero-prompt list_desktop_apps answer while permissions are missing (typed reason, no apps).
    fakeHost.enableDesktopAppsScene({
      platform: "macos",
      computerUseEnabled: true,
      windowTitlesAvailable: false,
      unavailableReason: "permissions_needed",
      apps: [],
    });

    const cuaSpy = vi.spyOn(client, "listComputerUseTargets");
    const settingsClicks: Array<string | undefined> = [];
    const composer = mountMentions({
      threadId: "t-1",
      sideChatAvailable: false,
      canFork: false,
    }, { client, settingsClicks });

    // 1. Bare `@`: shows Capabilities + Categories rows and MUST NOT call listComputerUseTargets
    composer.type("@");
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(cuaSpy).not.toHaveBeenCalled();
    expect(
      document.querySelector('[data-composer-trigger-group="Capabilities"]'),
    ).not.toBeNull();
    expect(
      document.querySelector('[data-composer-item-id="capability_browser"]'),
    ).not.toBeNull();
    expect(
      document.querySelector('[data-composer-item-id="capability_computer-use"]'),
    ).not.toBeNull();
    const appCategory = document.querySelector<HTMLElement>('[data-composer-item-id="category:app"]');
    expect(appCategory).not.toBeNull();

    // 2. Clicking Apps category inserts `@app:` without space, triggers CUA fetch, and shows unavailable notice row
    await act(async () => {
      appCategory!.click();
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(composer.value).toBe("@app:");
    expect(cuaSpy).toHaveBeenCalledTimes(1);

    const noticeRow = document.querySelector<HTMLElement>('[data-composer-cua-notice="true"]');
    expect(noticeRow).not.toBeNull();
    expect(noticeRow?.textContent).toContain("Computer use needs Accessibility and Screen Recording permission");
    expect(noticeRow?.querySelector('[data-cua-settings-link="true"]')?.textContent).toContain(
      "Settings",
    );

    // 3. Clicking notice row navigates to Computer Use settings
    act(() => {
      noticeRow!.click();
    });
    expect(settingsClicks).toEqual(["permissions_needed"]);
  });

  it("P1-2 regression: older host without the desktopApps capability sends no list_desktop_apps and shows no spurious unavailable notice", async () => {
    const { client, fakeHost } = createFakeHostClient();
    fakeHost.setComposerSkills(null);
    fakeHost.disableDesktopAppsScene();

    const cuaSpy = vi.spyOn(client, "listComputerUseTargets");
    const composer = mountMentions({
      threadId: "t-1", sideChatAvailable: false, canFork: false,
    }, { client, trackChanges: false });

    composer.type("@vsc");
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });

    // The host_status.desktopApps switch kept the unknown list_desktop_apps frame off an older host.
    expect(cuaSpy).not.toHaveBeenCalled();
    expect(document.querySelector('[data-composer-cua-notice="true"]')).toBeNull();
  });

  it("round-trips composer-app chips (app only and app+window) through Markdown without goat-context://", () => {
    const appOnly = createAppChipAttrs("com.microsoft.VSCode", "Visual Studio Code");
    const appWin = createAppChipAttrs("com.google.Chrome", "Google Chrome", {
      windowId: "w-123",
      title: "PR #123",
    });
    const prompt = `Inspect ${appOnly.source} and ${appWin.source}`;
    expect(prompt).toBe(
      "Inspect [@Visual Studio Code](app:com.microsoft.VSCode) and [@Google Chrome · PR #123](app:com.google.Chrome:w-123)",
    );
    expect(prompt).not.toContain("goat-context://");

    const editor = new Editor({
      extensions: [StarterKit.configure({ link: false }), ...COMPOSER_CHIP_EXTENSIONS],
      content: parseMarkdownToTiptapContent(prompt, true, { parseChips: true }),
    });
    const chipTypes: string[] = [];
    editor.state.doc.descendants((node) => {
      if (node.type.name === "composer-app") chipTypes.push(node.type.name);
      return true;
    });
    expect(chipTypes).toEqual(["composer-app", "composer-app"]);
    expect(serializeComposerDoc(editor.state.doc, true)).toBe(prompt);
    editor.destroy();
  });

  it("multi-harness $: empty $ shows collapsed Other harnesses headers expanding inline without closing, $lop/$aside isolate active harness, and zero Zone-1 matches highlight Other harnesses", async () => {
    const multiHarnessSkills: ReadonlyArray<ComposerSkillEntry> = [
      {
        name: "workspace-lint",
        displayName: "Workspace Lint",
        description: "Run repo typecheck",
        source: "workspace",
        path: "/repo/.agents/skills/workspace-lint/SKILL.md",
      },
      {
        name: "cxc-loop",
        displayName: "cxc-loop",
        description: "Antigravity HOTL completion loop",
        source: "antigravity",
        path: "/home/.antigravity/skills/cxc-loop/SKILL.md",
        contentHash: "hash-ag-cxc",
      },
      {
        name: "cxc-loop",
        displayName: "cxc-loop",
        description: "Codex codexclaw loop",
        source: "codex",
        path: "/home/.codex/plugins/codexclaw/skills/cxc-loop/SKILL.md",
        contentHash: "hash-codex-cxc",
        pluginName: "codexclaw",
        aliases: ["loop", "codexclaw:cxc-loop"],
      },
      {
        name: "aside-jun",
        displayName: "aside-jun",
        description: "Aside browser for Antigravity",
        source: "antigravity",
        path: "/home/.antigravity/skills/aside-jun/SKILL.md",
        contentHash: "hash-ag-aside",
      },
      {
        name: "aside-jun",
        displayName: "aside-jun",
        description: "Aside browser for Codex",
        source: "codex",
        path: "/home/.codex/skills/aside-jun/SKILL.md",
        contentHash: "hash-codex-aside",
      },
      {
        name: "wrangler",
        displayName: "wrangler",
        description: "Cloudflare Workers CLI",
        source: "codex",
        path: "/home/.codex/skills/wrangler/SKILL.md",
      },
      {
        name: "claude-review",
        displayName: "Claude Review",
        description: "Architecture review",
        source: "claude",
        path: "/home/.claude/skills/claude-review/SKILL.md",
      },
      {
        name: "goat-discipline",
        displayName: "Development discipline",
        description: "GOAT development discipline",
        source: "builtIn",
        path: "goat:builtin/goat-discipline",
      },
    ];

    const composer = mountMentions({
      threadId: "t-multi",
      sideChatAvailable: false,
      canFork: false,
      providerDriver: "antigravity",
      composerSkillsOverride: multiHarnessSkills,
    });

    // 1. Empty `$`: Zone 1 sections -> collapsed Other harnesses headers (Codex, Claude)
    composer.type("$");
    const groups = Array.from(
      document.querySelectorAll<HTMLElement>('[data-composer-trigger-menu="true"] [data-composer-trigger-group]'),
    ).map((el) => el.dataset.composerTriggerGroup);
    expect(groups).toEqual(["Global & Workspace", "Antigravity", "Built-in", "Other harnesses"]);

    const codexGroupBtn = document.querySelector<HTMLElement>('[data-skill-harness-group="codex"]');
    expect(codexGroupBtn).not.toBeNull();
    expect(codexGroupBtn?.getAttribute("aria-expanded")).toBe("false");
    expect(codexGroupBtn?.textContent).toContain("Codex");
    expect(codexGroupBtn?.textContent).toContain("(3)");
    expect(document.querySelector('[data-composer-item-id="skill:catalog:codex:wrangler"]')).toBeNull();

    // Clicking Codex header expands it inline WITHOUT closing the menu!
    act(() => codexGroupBtn!.click());
    expect(document.querySelector('[data-composer-trigger-menu="true"]')).not.toBeNull();
    expect(
      document.querySelector('[data-skill-harness-group="codex"]')?.getAttribute("aria-expanded"),
    ).toBe("true");
    const wranglerExpanded = document.querySelector<HTMLElement>(
      '[data-composer-item-id="skill:catalog:codex:wrangler"]',
    );
    expect(wranglerExpanded).not.toBeNull();
    expect(wranglerExpanded?.dataset.skillZone).toBe("other");

    // 2. `$lop` on Antigravity: cxc-loop (Antigravity) #1, Development discipline #2, Codex cxc-loop in Other harnesses
    composer.replace("$lop");
    const lopOptions = mentionOptions();
    expect(lopOptions.map((o) => [o.dataset.composerItemId, o.dataset.skillZone])).toEqual([
      ["skill:catalog:antigravity:cxc-loop", "available"],
      ["skill:builtin:goat-discipline", "available"],
      ["skill:catalog:codex:cxc-loop", "other"],
    ]);

    // 3. `$wrangler` on Antigravity (zero Zone-1 matches): Codex wrangler is index 0 and highlighted by default!
    composer.replace("$wrangler");
    const wranglerOpt = document.querySelector<HTMLElement>(
      '[data-composer-trigger-menu="true"] [role="option"]',
    );
    expect(wranglerOpt?.dataset.composerItemId).toBe("skill:catalog:codex:wrangler");
    expect(wranglerOpt?.getAttribute("aria-selected")).toBe("true");
    expect(wranglerOpt?.dataset.skillZone).toBe("other");
    act(() => wranglerOpt!.click());
    expect(composer.value).toBe("$wrangler ");

    // 4. Switch driver to Codex -> `$aside` puts Codex aside-jun #1 in Zone 1 and Antigravity aside-jun in Other harnesses
    composer.switchDriver("codex");
    composer.replace("$aside");
    const codexAsideOptions = mentionOptions();
    expect(codexAsideOptions.map((o) => [o.dataset.composerItemId, o.dataset.skillZone])).toEqual([
      ["skill:catalog:codex:aside-jun", "available"],
      ["skill:catalog:antigravity:aside-jun", "other"],
    ]);
  });

  it("supports @Browser and @Computer capability mentions (bare @, @bro, @cua, @capability:) and inserts inline capability chips", async () => {
    const composer = mountMentions({
      threadId: "t-cap", sideChatAvailable: false, canFork: false, ...catalogSources(),
    });

    // 1. `@bro` ranks Browser capability #1 and inserts `[@Browser](capability:browser)` chip
    composer.type("@bro");
    const broOptions = mentionOptions();
    expect(broOptions[0]?.dataset.composerItemId).toBe("capability_browser");
    expect(broOptions[0]?.dataset.composerItemKind).toBe("capability");
    await clickOption(broOptions[0]!);
    expect(composer.value).toBe("[@Browser](capability:browser) ");
    const browserChipEl = hostEl.querySelector<HTMLElement>(
      '[data-composer-capability-chip="true"][data-capability-id="capability_browser"]',
    );
    expect(browserChipEl).not.toBeNull();
    expect(browserChipEl?.textContent).toBe("Browser");

    // 2. `@cua` ranks Computer capability #1 and inserts `[@Computer](capability:computer-use)` chip
    composer.type("@cua");
    const cuaOptions = mentionOptions();
    expect(cuaOptions[0]?.dataset.composerItemId).toBe("capability_computer-use");
    await clickOption(cuaOptions[0]!);
    expect(composer.value).toBe("[@Browser](capability:browser) [@Computer](capability:computer-use) ");
    const computerChipEl = hostEl.querySelector<HTMLElement>(
      '[data-composer-capability-chip="true"][data-capability-id="capability_computer-use"]',
    );
    expect(computerChipEl).not.toBeNull();
    expect(computerChipEl?.textContent).toBe("Computer");
  });
});
