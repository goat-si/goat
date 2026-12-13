// @vitest-environment jsdom
import { act, createElement, useRef } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { Editor } from "@tiptap/core";
import StarterKit from "@tiptap/starter-kit";
import type { ComposerContextRecord } from "@goat2/contracts-rs";
import { HostClient } from "../host/client.ts";
import { HostCapabilityFeed } from "../host/computerUsePermissions.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { memoryStorage, Outbox } from "../host/outbox.ts";
import type { ClientFrame, HostFrame } from "../host/wire.ts";
import {
  COMPOSER_CHIP_EXTENSIONS,
  createAppChipAttrs,
  createMentionChipAttrs,
  createModelChipAttrs,
  createSkillChipAttrs,
  createTabChipAttrs,
  createThreadChipAttrs,
} from "./composerChipNodes.tsx";
import {
  areContextRecordsEqual,
  extractContextRecordsFromMarkdown,
  extractContextRecordsFromTipTapDoc,
  MAX_COMPOSER_CONTEXT_RECORDS,
  MAX_CONTEXT_LABEL_CHARS,
  mergeContextRecords,
  pruneStaleTabContextRecords,
  sanitizeContextRecord,
} from "./composerContextRecords.ts";
import {
  __resetComposerDraftStoreForTests,
  COMPOSER_DRAFTS_STORAGE_KEY,
  composerDraftKeyForThread,
  getComposerDraft,
  setComposerDraft,
  setComposerDraftChips,
  setComposerDraftText,
} from "./composerDraftStore.ts";
import { parseMarkdownToTiptapContent, serializeComposerDoc } from "./composerMarkdown.ts";
import { ComposerPromptEditor, type ComposerEditorHandle } from "./ComposerPromptEditor.tsx";
import { useThreadComposerState, type ThreadComposerState } from "./useThreadComposerState.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

function createChipEditor(
  markdown: string,
  options?: { readonly richText?: boolean; readonly tabRecords?: ReadonlyArray<ComposerContextRecord> },
): Editor {
  const richText = options?.richText ?? true;
  return new Editor({
    extensions: [
      StarterKit.configure({
        link: false,
        underline: false,
        dropcursor: false,
        gapcursor: false,
        trailingNode: false,
      }),
      ...COMPOSER_CHIP_EXTENSIONS,
    ],
    content: parseMarkdownToTiptapContent(markdown, richText, {
      parseChips: true,
      ...(options?.tabRecords ? { tabRecords: options.tabRecords } : {}),
    }),
  });
}

describe("composerContextRecords (S4-03)", () => {
  it("retains side-chat chip metadata across unmount and keeps sessions separate", async () => {
    const skill = createSkillChipAttrs("cxc-loop");
    const drafts: Record<string, string> = { "side-a": "$cxc-loop", "side-b": "$cxc-loop" };
    function Harness({ threadId }: { threadId: string }) {
      const editorRef = useRef<ComposerEditorHandle | null>(null);
      const state = useThreadComposerState({ threadId, editorRef, sideChatDraft: { draft: drafts[threadId]!, setDraft: (update) => { drafts[threadId] = typeof update === "function" ? update(drafts[threadId]!) : update; } } });
      return createElement(ComposerPromptEditor, { ref: editorRef, value: state.draft, draftIdentity: threadId, draftChips: state.draftChips, onDraftChipsChange: state.setDraftChips, placeholder: "Message", onChange: state.setDraft, onSubmit: () => {} });
    }
    root = createRoot(hostEl);
    await act(async () => root?.render(createElement(Harness, { threadId: "side-a" })));
    const { setSideChatDraftChips } = await import("../sideChat/sideChatDrafts.ts");
    await act(async () => setSideChatDraftChips("side-a", drafts["side-a"]!, { pullRequestChips: [], skillChips: [skill] }));
    await act(async () => root?.render(createElement(Harness, { threadId: "side-b" })));
    expect(hostEl.querySelectorAll('[data-composer-skill-chip="true"]')).toHaveLength(0);
    await act(async () => root?.render(createElement(Harness, { threadId: "side-a" })));
    expect(hostEl.querySelectorAll('[data-composer-skill-chip="true"]')).toHaveLength(1);
  });
  it("does not leak chip identity between drafts with the same text", async () => {
    const skill = createSkillChipAttrs("cxc-loop");
    setComposerDraft("identity-a", { text: "$cxc-loop" });
    setComposerDraftChips("identity-a", { pullRequestChips: [], skillChips: [skill] });
    setComposerDraft("identity-b", { text: "$cxc-loop" });
    function Harness({ threadId }: { threadId: string }) {
      const editorRef = useRef<ComposerEditorHandle | null>(null);
      const state = useThreadComposerState({ threadId, editorRef });
      return createElement(ComposerPromptEditor, { ref: editorRef, value: state.draft, draftIdentity: threadId, draftChips: state.draftChips, onDraftChipsChange: state.setDraftChips, placeholder: "Message", onChange: state.setDraft, onSubmit: () => {} });
    }
    root = createRoot(hostEl);
    await act(async () => root?.render(createElement(Harness, { threadId: "identity-a" })));
    expect(hostEl.querySelectorAll('[data-composer-skill-chip="true"]')).toHaveLength(1);
    await act(async () => root?.render(createElement(Harness, { threadId: "identity-b" })));
    expect(hostEl.querySelectorAll('[data-composer-skill-chip="true"]')).toHaveLength(0);
    await act(async () => root?.render(createElement(Harness, { threadId: "identity-a" })));
    expect(hostEl.querySelectorAll('[data-composer-skill-chip="true"]')).toHaveLength(1);
  });
  it("restores preserved chips across thread switches and editor setValue", async () => {
    const pr = createTabChipAttrs("pr-12", "#12 Fix", "https://github.com/acme/repo/pull/12", { isPullRequest: true });
    const skill = createSkillChipAttrs("cxc-loop");
    const tab: ComposerContextRecord = { kind: "tab", mentionId: "tab_1", tabId: "tab-1", title: "Docs", url: "https://example.com" };
    const markdown = `${pr.source} ${skill.source} [Docs](https://example.com) [Google](https://google.com) $unknown`;
    setComposerDraft("chips-a", { text: markdown, contextRecords: [tab] });
    setComposerDraftChips("chips-a", { pullRequestChips: [pr], skillChips: [skill] });
    __resetComposerDraftStoreForTests();
    let handle: ComposerEditorHandle | null = null;
    function Harness({ threadId }: { threadId: string }) {
      const editorRef = useRef<ComposerEditorHandle | null>(null);
      const state = useThreadComposerState({ threadId, editorRef });
      return createElement(ComposerPromptEditor, { ref: (value) => { editorRef.current = value; handle = value; }, value: state.draft, placeholder: "Message", contextRecords: state.contextRecords, onContextRecordsChange: state.setContextRecords, draftChips: state.draftChips, onDraftChipsChange: state.setDraftChips, onChange: state.setDraft, onSubmit: () => {} });
    }
    root = createRoot(hostEl);
    const assertChips = () => {
      expect(hostEl.querySelectorAll('[data-composer-skill-chip="true"]')).toHaveLength(1);
      expect(hostEl.querySelectorAll('[data-composer-tab-chip="true"]')).toHaveLength(2);
      expect(handle!.getValue()).toBe(markdown);
    };
    await act(async () => root?.render(createElement(Harness, { threadId: "chips-a" })));
    assertChips();
    await act(async () => handle!.setValue(markdown));
    assertChips();
    await act(async () => root?.render(createElement(Harness, { threadId: "chips-b" })));
    await act(async () => root?.render(createElement(Harness, { threadId: "chips-a" })));
    assertChips();
    expect(handle!.getContextRecords()).toEqual([tab]);
  });
  it("rehydrates only explicitly preserved PR and skill chips beside a saved tab", () => {
    const pr = createTabChipAttrs("pr-12", "#12 Fix", "https://github.com/acme/repo/pull/12", { isPullRequest: true });
    const skill = createSkillChipAttrs("cxc-loop");
    const markdown = `${pr.source} [Docs](https://example.com) ${skill.source} [Google](https://google.com) $unknown`;
    const content = parseMarkdownToTiptapContent(markdown, true, {
      parseChips: true,
      tabRecords: [{ kind: "tab", mentionId: "tab_1", tabId: "tab-1", title: "Docs", url: "https://example.com" }],
      pullRequestChips: [pr], skillChips: [skill],
    } as Parameters<typeof parseMarkdownToTiptapContent>[2]);
    const editor = new Editor({ extensions: [StarterKit.configure({ link: false, underline: false, dropcursor: false, gapcursor: false, trailingNode: false }), ...COMPOSER_CHIP_EXTENSIONS], content });
    const types: string[] = [];
    editor.state.doc.descendants((node) => { types.push(node.type.name); });
    expect(types.filter((type) => type === "composer-tab")).toHaveLength(2);
    expect(types.filter((type) => type === "composer-skill")).toHaveLength(1);
    expect(serializeComposerDoc(editor.state.doc, true)).toBe(markdown);
    editor.destroy();
  });
  let hostEl: HTMLDivElement;
  let root: Root | null = null;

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
    hostEl = document.createElement("div");
    document.body.appendChild(hostEl);
  });

  afterEach(() => {
    if (root) {
      act(() => {
        root?.unmount();
      });
      root = null;
    }
    hostEl.remove();
  });

  it("extracts @tab, @app, @window, and @thread chips while excluding PR chips and non-context chips", () => {
    const editor = createChipEditor("");
    const tabAttrs = createTabChipAttrs("tab-42", "GOAT Docs", "https://goat.example.com/docs?q=1");
    const prFlagAttrs = createTabChipAttrs("gh-99", "#99 Fix bug", "https://github.com/org/repo/pull/99", {
      isPullRequest: true,
    });
    const prPrefixAttrs = createTabChipAttrs("pr-123", "#123 Release", "https://github.com/org/repo/pull/123");
    const appAttrs = createAppChipAttrs("com.apple.Safari", "Safari");
    const windowAttrs = createAppChipAttrs("com.microsoft.VSCode", "VS Code", {
      windowId: "win-7",
      title: "composerContextRecords.ts",
    });
    const threadAttrs = createThreadChipAttrs("thread-abc", "Design Review");
    const fileAttrs = createMentionChipAttrs("apps/web/src/App.tsx", "file");
    const skillAttrs = createSkillChipAttrs("goat:review");
    const modelAttrs = createModelChipAttrs("codex", "gpt-6.1-sol");

    editor.commands.setContent({
      type: "doc",
      content: [
        {
          type: "paragraph",
          content: [
            { type: "text", text: "Inspect " },
            { type: "composer-tab", attrs: tabAttrs },
            { type: "text", text: " " },
            { type: "composer-tab", attrs: prFlagAttrs },
            { type: "text", text: " " },
            { type: "composer-tab", attrs: prPrefixAttrs },
            { type: "text", text: " " },
            { type: "composer-app", attrs: appAttrs },
            { type: "text", text: " " },
            { type: "composer-app", attrs: windowAttrs },
            { type: "text", text: " " },
            { type: "composer-thread", attrs: threadAttrs },
            { type: "text", text: " " },
            { type: "composer-mention", attrs: fileAttrs },
            { type: "text", text: " " },
            { type: "composer-skill", attrs: skillAttrs },
            { type: "text", text: " " },
            { type: "composer-model", attrs: modelAttrs },
          ],
        },
      ],
    });

    const records = extractContextRecordsFromTipTapDoc(editor.state.doc);
    expect(records).toEqual([
      {
        kind: "tab",
        mentionId: "tab_1",
        tabId: "tab-42",
        title: "GOAT Docs",
        url: "https://goat.example.com/docs?q=1",
      },
      {
        kind: "app",
        mentionId: "app_1",
        appBundleId: "com.apple.Safari",
        name: "Safari",
      },
      {
        kind: "window",
        mentionId: "window_1",
        appBundleId: "com.microsoft.VSCode",
        windowId: "win-7",
        appName: "VS Code",
        windowTitle: "composerContextRecords.ts",
      },
      {
        kind: "thread",
        mentionId: "thread_1",
        threadId: "thread-abc",
        title: "Design Review",
      },
    ]);

    editor.destroy();
  });

  it("deduplicates repeated mentions, caps at 32 records, strips control chars, and truncates labels to 200 code points", () => {
    const longEmojiTitle = `${"🔥".repeat(150)}${"a".repeat(100)}\u0007\n\tExtra`;
    const nodes: Array<{ readonly type: string; readonly attrs: Record<string, unknown> }> = [
      // Duplicate target should only appear once with tab_1.
      {
        type: "composer-tab",
        attrs: createTabChipAttrs("tab-dup", longEmojiTitle, "https://example.com/long") as unknown as Record<string, unknown>,
      },
      {
        type: "composer-tab",
        attrs: createTabChipAttrs("tab-dup", "Repeated Tab", "https://example.com/long") as unknown as Record<string, unknown>,
      },
    ];
    for (let i = 0; i < 40; i += 1) {
      nodes.push({
        type: "composer-thread",
        attrs: createThreadChipAttrs(`thread-${i}`, `Thread ${i}`) as unknown as Record<string, unknown>,
      });
    }

    const records = extractContextRecordsFromTipTapDoc({
      type: "doc",
      content: [{ type: "paragraph", content: nodes }],
    });

    expect(records).toHaveLength(MAX_COMPOSER_CONTEXT_RECORDS);
    const first = records[0];
    expect(first?.kind).toBe("tab");
    if (first?.kind === "tab") {
      expect(first.mentionId).toBe("tab_1");
      expect(first.tabId).toBe("tab-dup");
      expect(Array.from(first.title ?? "").length).toBe(MAX_CONTEXT_LABEL_CHARS);
      expect(first.title?.includes("\u0007")).toBe(false);
      expect(first.title?.includes("\n")).toBe(false);
    }
    const second = records[1];
    expect(second).toEqual({
      kind: "thread",
      mentionId: "thread_1",
      threadId: "thread-0",
      title: "Thread 0",
    });
  });

  it("extracts from Markdown outside fenced/inline code blocks and merges without conflicting mentionIds", () => {
    const sidecarTab: ComposerContextRecord = {
      kind: "tab",
      mentionId: "tab_7",
      tabId: "tab-live-7",
      title: "Billing Dashboard",
      url: "https://app.example.com/billing",
    };
    const markdown = [
      "Check [Billing Dashboard](https://app.example.com/billing)",
      "and [Unrelated](https://example.com/other)",
      "and [@Safari](app:com.apple.Safari)",
      "and [@Figma · Home](app:com.figma.Desktop:win-42)",
      "and [Thread: Q4 Plan](thread:t-q4)",
      "and inline `[@Ignored](app:com.ignored.App)`",
      "```md",
      "[Thread: In Code](thread:t-code)",
      "[@InCode](app:com.code.App)",
      "```",
    ].join("\n");

    const extracted = extractContextRecordsFromMarkdown(markdown, [sidecarTab]);
    expect(extracted).toEqual([
      sidecarTab,
      { kind: "app", mentionId: "app_1", appBundleId: "com.apple.Safari", name: "Safari" },
      {
        kind: "window",
        mentionId: "window_1",
        appBundleId: "com.figma.Desktop",
        windowId: "win-42",
        appName: "Figma",
        windowTitle: "Home",
      },
      { kind: "thread", mentionId: "thread_1", threadId: "t-q4", title: "Q4 Plan" },
    ]);

    // Merging conflicting mentionIds preserves primary and reassigns fallback cleanly.
    const merged = mergeContextRecords(
      [{ kind: "app", mentionId: "app_1", appBundleId: "com.apple.Safari", name: "Safari" }],
      [
        { kind: "app", mentionId: "app_1", appBundleId: "com.apple.Notes", name: "Notes" },
        { kind: "app", mentionId: "app_99", appBundleId: "com.apple.Safari", name: "Safari Dup" },
      ],
    );
    expect(merged).toEqual([
      { kind: "app", mentionId: "app_1", appBundleId: "com.apple.Safari", name: "Safari" },
      { kind: "app", mentionId: "app_2", appBundleId: "com.apple.Notes", name: "Notes" },
    ]);
  });

  it("rehydrates saved @tab chips in parseMarkdownToTiptapContent and prunes stale removed tabs", () => {
    const savedTabs: ComposerContextRecord[] = [
      {
        kind: "tab",
        mentionId: "tab_1",
        tabId: "tab-900",
        title: "API Spec",
        url: "https://docs.example.com/api",
      },
    ];

    // With tabRecords, [API Spec](https://docs.example.com/api) rehydrates as a composer-tab node with tabId.
    const editor = createChipEditor("Review [API Spec](https://docs.example.com/api) and [Plain](https://plain.example.com)", {
      tabRecords: savedTabs,
    });
    expect(extractContextRecordsFromTipTapDoc(editor.state.doc)).toEqual(savedTabs);
    expect(serializeComposerDoc(editor.state.doc, true)).toBe(
      "Review [API Spec](https://docs.example.com/api) and [Plain](https://plain.example.com)",
    );
    editor.destroy();

    // Without tabRecords, ordinary HTTP(S) links remain editable plain text (unchanged behavior).
    const plainEditor = createChipEditor("Review [API Spec](https://docs.example.com/api)");
    expect(extractContextRecordsFromTipTapDoc(plainEditor.state.doc)).toEqual([]);
    plainEditor.destroy();

    // Deleting the tab link from text prunes the stale tab sidecar record.
    expect(pruneStaleTabContextRecords("Review something else", savedTabs)).toEqual([]);
    expect(
      pruneStaleTabContextRecords("Review [API Spec](https://docs.example.com/api)", savedTabs),
    ).toEqual(savedTabs);
  });

  it("preserves @tab contextRecords across composerDraftStore, thread switching, and prunes deleted tabs before submit", () => {
    // Legacy draft without contextRecords stays 100% compatible.
    window.localStorage.setItem(
      COMPOSER_DRAFTS_STORAGE_KEY,
      JSON.stringify({
        version: 1,
        byKey: {
          "t-legacy": { text: "Legacy draft", largePastes: [], updatedAt: 1000 },
        },
      }),
    );
    __resetComposerDraftStoreForTests();
    expect(getComposerDraft("t-legacy").text).toBe("Legacy draft");
    expect(getComposerDraft("t-legacy").contextRecords).toBeUndefined();

    const keyA = composerDraftKeyForThread("t-thread-a");
    const savedTab: ComposerContextRecord = {
      kind: "tab",
      mentionId: "tab_1",
      tabId: "tab-55",
      title: "Metrics",
      url: "https://metrics.example.com/live",
    };
    setComposerDraft(keyA, {
      text: "Check [Metrics](https://metrics.example.com/live) ",
      contextRecords: [savedTab],
    });
    expect(getComposerDraft(keyA).contextRecords).toEqual([savedTab]);

    // Mount live composer switching t-thread-a -> t-thread-b -> t-thread-a.
    let latestState: ThreadComposerState | null = null;
    let latestEditor: ComposerEditorHandle | null = null;
    function Harness({ threadId }: { readonly threadId: string }) {
      const editorRef = useRef<ComposerEditorHandle | null>(null);
      const state = useThreadComposerState({ threadId, editorRef });
      latestState = state;
      latestEditor = editorRef.current;
      return createElement(ComposerPromptEditor, {
        ref: (handle: ComposerEditorHandle | null) => {
          editorRef.current = handle;
          latestEditor = handle;
        },
        value: state.draft,
        placeholder: "Message",
        contextRecords: state.contextRecords,
        onContextRecordsChange: state.setContextRecords,
        onChange: state.setDraft,
        onSubmit: () => {},
      });
    }

    root = createRoot(hostEl);
    act(() => {
      root?.render(createElement(Harness, { threadId: "t-thread-a" }));
    });
    expect((latestEditor as ComposerEditorHandle | null)?.getContextRecords()).toEqual([savedTab]);

    // Switch to another thread with empty draft, then switch back to t-thread-a.
    act(() => {
      root?.render(createElement(Harness, { threadId: "t-thread-b" }));
    });
    expect((latestState as ThreadComposerState | null)?.snapshotForSend().contextRecords).toEqual([]);

    act(() => {
      root?.render(createElement(Harness, { threadId: "t-thread-a" }));
    });
    const snapshot = (latestState as ThreadComposerState | null)?.snapshotForSend();
    expect(snapshot?.contextRecords).toEqual([savedTab]);
    expect((latestEditor as ComposerEditorHandle | null)?.getContextRecords()).toEqual([savedTab]);

    // Editing away the tab link prunes the stale tab record so it never leaks on submit.
    act(() => {
      setComposerDraftText(keyA, "Check without tab");
    });
    expect(getComposerDraft(keyA).contextRecords).toBeUndefined();
    expect((latestState as ThreadComposerState | null)?.snapshotForSend().contextRecords).toEqual([]);

    // Restore after failed send brings back text + contextRecords; clearAfterSend wipes them.
    act(() => {
      latestState?.clearAfterSend("Check without tab");
      latestState?.restoreAfterFailedSend({
        text: "Check [Metrics](https://metrics.example.com/live)",
        largePastes: [],
        contextRecords: [savedTab],
      });
    });
    expect(getComposerDraft(keyA).contextRecords).toEqual([savedTab]);

    act(() => {
      latestState?.clearAfterSend("Check [Metrics](https://metrics.example.com/live)");
    });
    expect(getComposerDraft(keyA).text).toBe("");
    expect(getComposerDraft(keyA).contextRecords).toBeUndefined();
  });

  it("forwards contextRecords through Outbox, HostClient, and FakeHost (and omits when empty)", async () => {
    const sentFrames: ClientFrame[] = [];
    let seq = 0;
    const outbox = new Outbox(memoryStorage(), () => `id-${++seq}`);
    const records: ComposerContextRecord[] = [
      {
        kind: "tab",
        mentionId: "tab_1",
        tabId: "tab-77",
        title: "Docs",
        url: "https://docs.example.com",
      },
      {
        kind: "app",
        mentionId: "app_1",
        appBundleId: "com.apple.Safari",
        name: "Safari",
      },
    ];

    outbox.add({ threadId: "t-1" }, "Hello with context", "followup", undefined, records);
    outbox.add({ threadId: "t-1" }, "Plain hello", "followup");
    outbox.flush((target) => target.threadId ?? null, (frame) => sentFrames.push(frame));

    expect(sentFrames).toHaveLength(2);
    const withContext = sentFrames[0];
    const withoutContext = sentFrames[1];
    expect(withContext?.type).toBe("send_input");
    if (withContext?.type === "send_input") {
      expect(withContext.contextRecords).toEqual(records);
    }
    expect(withoutContext?.type).toBe("send_input");
    if (withoutContext?.type === "send_input") {
      expect("contextRecords" in withoutContext).toBe(false);
    }

    // End-to-end through HostClient + FakeHost for both send_input and start_thread.
    const fakeHost = new FakeHost(demoWorld(), { latency: 0, startDelayMs: 0 });
    const client = new HostClient(fakeHost, { outbox: memoryStorage(), cache: null, demo: "test" });
    await new Promise((resolve) => setTimeout(resolve, 25));

    const targetThreadId = Object.keys(fakeHost.world.threads)[0];
    expect(targetThreadId).toBeDefined();
    if (targetThreadId) {
      client.sendMessage({ threadId: targetThreadId }, "Inspect [Docs](https://docs.example.com)", "followup", undefined, records);
      await new Promise((resolve) => setTimeout(resolve, 25));
      const threadLines = fakeHost.world.threads[targetThreadId]?.lines ?? [];
      const accepted = threadLines.find(
        (line) => line.type === "input.accepted" && line.text === "Inspect [Docs](https://docs.example.com)",
      );
      expect(accepted?.type).toBe("input.accepted");
      if (accepted?.type === "input.accepted") {
        expect(accepted.contextRecords).toEqual(records);
      }
    }

    const startResult = await client.command({
      type: "start_thread",
      kind: "user",
      title: "With context",
      modelSelection: { instanceId: "codex", model: "gpt-6.1-sol" },
      text: "Start with [Docs](https://docs.example.com)",
      contextRecords: records,
    });
    expect(startResult.ok).toBe(true);
    const createdId = startResult.value?.threadId;
    expect(createdId).toBeDefined();
    if (createdId) {
      const createdLines = fakeHost.world.threads[createdId]?.lines ?? [];
      const accepted = createdLines.find((line) => line.type === "input.accepted");
      expect(accepted?.type).toBe("input.accepted");
      if (accepted?.type === "input.accepted") {
        expect(accepted.contextRecords).toEqual(records);
      }
    }

    fakeHost.close();
  });

  it("carries MachineRef on remote @thread records, keeps same-id local and remote threads distinct, and tracks remoteThreadContext capability", () => {
    const localAttrs = createThreadChipAttrs("t-shared", "Local Deploy");
    const remoteAttrs = createThreadChipAttrs("t-shared", "Remote Deploy", {
      nodeId: "mac-studio-1",
      name: "Mac Studio",
    });
    expect(remoteAttrs.host).toBe("mac-studio-1");
    expect(remoteAttrs.machineName).toBe("Mac Studio");
    expect(remoteAttrs.source).toBe("[Thread: Remote Deploy](thread:mac-studio-1:t-shared)");

    const extracted = extractContextRecordsFromTipTapDoc({
      type: "doc",
      content: [
        {
          type: "paragraph",
          content: [
            { type: "composer-thread", attrs: localAttrs },
            { type: "text", text: " vs " },
            { type: "composer-thread", attrs: remoteAttrs },
          ],
        },
      ],
    });
    expect(extracted).toEqual([
      { kind: "thread", mentionId: "thread_1", threadId: "t-shared", title: "Local Deploy" },
      {
        kind: "thread",
        mentionId: "thread_2",
        threadId: "t-shared",
        title: "Remote Deploy",
        machine: { nodeId: "mac-studio-1", name: "Mac Studio" },
      },
    ]);

    // Markdown rehydration preserves machineName from saved contextRecords and keeps local vs remote distinct.
    const markdown = `${localAttrs.source} vs ${remoteAttrs.source}`;
    const rehydrated = createChipEditor(markdown, { tabRecords: extracted });
    expect(extractContextRecordsFromTipTapDoc(rehydrated.state.doc)).toEqual(extracted);
    rehydrated.destroy();

    expect(extractContextRecordsFromMarkdown(markdown, extracted)).toEqual(extracted);
    expect(
      areContextRecordsEqual(extracted, [
        { kind: "thread", mentionId: "thread_1", threadId: "t-shared", title: "Local Deploy" },
        {
          kind: "thread",
          mentionId: "thread_2",
          threadId: "t-shared",
          title: "Remote Deploy",
          machine: { nodeId: "mac-mini-2", name: "Mac Mini" },
        },
      ]),
    ).toBe(false);
    expect(sanitizeContextRecord(extracted[1])).toEqual(extracted[1]);

    // HostCapabilityFeed tracks host_status.remoteThreadContext (absent on old hosts -> false).
    const seenCap: Array<boolean | null> = [];
    const feed = new HostCapabilityFeed(() => {}, () => "sub-rtc");
    feed.onOpen();
    const stop = feed.watch((enabled) => seenCap.push(enabled), "remoteThreadContext");
    feed.onFrame({ type: "host_status", subId: "sub-rtc" } as HostFrame);
    feed.onFrame({ type: "host_status", subId: "sub-rtc", remoteThreadContext: true } as HostFrame);
    feed.onClosed();
    expect(seenCap).toEqual([null, false, true, null]);
    stop();
  });

  it("preserves host and machineName across HTML copy/paste and async contextRecords hydration", () => {
    const attrs = createThreadChipAttrs("thr-copy", "Probe Air Copy", {
      nodeId: "dev-air-copy",
      name: "macbookair",
    });
    const editor = new Editor({
      extensions: [StarterKit, ...COMPOSER_CHIP_EXTENSIONS],
      content: {
        type: "doc",
        content: [{ type: "paragraph", content: [{ type: "composer-thread", attrs }] }],
      },
    });
    const html = editor.getHTML();
    editor.destroy();

    const pasted = new Editor({
      extensions: [StarterKit, ...COMPOSER_CHIP_EXTENSIONS],
      content: html,
    });
    expect(extractContextRecordsFromTipTapDoc(pasted.state.doc)).toEqual([
      {
        kind: "thread",
        mentionId: "thread_1",
        threadId: "thr-copy",
        title: "Probe Air Copy",
        machine: { nodeId: "dev-air-copy", name: "macbookair" },
      },
    ]);
    pasted.destroy();

    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);
    let handle: ComposerEditorHandle | null = null;
    const markdown = "[Thread: Probe Air Copy](thread:dev-air-copy:thr-copy)";
    act(() => {
      root.render(
        createElement(ComposerPromptEditor, {
          ref: (inst) => {
            handle = inst;
          },
          value: markdown,
          placeholder: "Message",
          onChange: () => {},
          onSubmit: () => {},
        }),
      );
    });
    expect(handle!.getContextRecords()).toEqual([
      {
        kind: "thread",
        mentionId: "thread_1",
        threadId: "thr-copy",
        title: "Probe Air Copy",
        machine: { nodeId: "dev-air-copy", name: "dev-air-copy" },
      },
    ]);
    act(() => {
      root.render(
        createElement(ComposerPromptEditor, {
          ref: (inst) => {
            handle = inst;
          },
          value: markdown,
          placeholder: "Message",
          contextRecords: [
            {
              kind: "thread",
              mentionId: "thread_1",
              threadId: "thr-copy",
              title: "Probe Air Copy",
              machine: { nodeId: "dev-air-copy", name: "macbookair" },
            },
          ],
          onChange: () => {},
          onSubmit: () => {},
        }),
      );
    });
    expect(handle!.getContextRecords()).toEqual([
      {
        kind: "thread",
        mentionId: "thread_1",
        threadId: "thr-copy",
        title: "Probe Air Copy",
        machine: { nodeId: "dev-air-copy", name: "macbookair" },
      },
    ]);

    // Stale saved thread record (no chip in text) must NOT trigger setContent re-parse or trigger resets while typing.
    let resetCount = 0;
    let currentValue = "hello world";
    const rerenderPlain = () => {
      root.render(
        createElement(ComposerPromptEditor, {
          ref: (inst) => {
            handle = inst;
          },
          value: currentValue,
          placeholder: "Message",
          contextRecords: [
            {
              kind: "thread",
              mentionId: "thread_1",
              threadId: "thr-stale",
              title: "Deleted Remote Chip",
              machine: { nodeId: "dev-air-copy", name: "macbookair" },
            },
          ],
          onChange: (next) => {
            currentValue = next;
          },
          onTriggerEvent: (evt) => {
            if (evt.type === "reset") resetCount += 1;
          },
          onSubmit: () => {},
        }),
      );
    };
    act(rerenderPlain);
    const resetsAfterHydrate = resetCount;
    act(() => {
      handle!.insertText("!");
    });
    act(rerenderPlain);
    expect(currentValue).toBe("hello world!");
    expect(resetCount).toBe(resetsAfterHydrate);

    act(() => root.unmount());
    host.remove();
  });

  it("preserves and deduplicates structured bot context records when merging", () => {
    const merged = mergeContextRecords(
      [
        { kind: "bot", mentionId: "bot_1", botId: "shuffle", name: "셔플" },
        { kind: "bot", mentionId: "bot_2", botId: "shuffle", name: "셔플" },
        { kind: "bot", mentionId: "bot_3", botId: "researcher", name: "Researcher" },
      ],
      [],
    );
    expect(merged).toEqual([
      { kind: "bot", mentionId: "bot_1", botId: "shuffle", name: "셔플" },
      { kind: "bot", mentionId: "bot_3", botId: "researcher", name: "Researcher" },
    ]);
  });
});
