// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { Editor } from "@tiptap/core";
import StarterKit from "@tiptap/starter-kit";
import { TextSelection } from "@tiptap/pm/state";
import type { GlobalSkillEntry, ServerProviderEntry, ThreadCard } from "@goat2/contracts-rs";
import {
  COMPOSER_CHIP_EXTENSIONS,
  createMentionChipAttrs,
  createModelChipAttrs,
  createSkillChipAttrs,
  createTabChipAttrs,
  createThreadChipAttrs,
} from "./composerChipNodes.tsx";
import { parseMarkdownToTiptapContent, serializeComposerDoc } from "./composerMarkdown.ts";
import {
  createComposerTriggerMachine,
  detectComposerTriggerAtCursor,
  detectTriggerInEditorState,
  replaceTriggerRangeCleanly,
  routeTriggerMenuKeyDown,
} from "./composerTriggerEngine.ts";
import {
  __resetComposerTriggerCachesForTests,
  buildBrowserTabMentionItems,
  buildModelMentionItems,
  buildPullRequestItems,
  buildSkillTriggerItems,
  buildSlashCommandItems,
  buildSlashMenuItems,
  buildThreadMentionItems,
  createBfsWorkspacePathSearchPort,
} from "./useComposerTriggerSources.ts";

function createChipEditor(markdown: string, richText = true): Editor {
  return new Editor({
    extensions: [
      StarterKit.configure({
        link: false,
        underline: false,
        dropcursor: false,
        gapcursor: false,
        trailingNode: false,
        ...(richText
          ? {}
          : {
              bold: false,
              italic: false,
              strike: false,
              code: false,
              codeBlock: false,
              blockquote: false,
              bulletList: false,
              orderedList: false,
              listItem: false,
              heading: false,
              horizontalRule: false,
            }),
      }),
      ...COMPOSER_CHIP_EXTENSIONS,
    ],
    content: parseMarkdownToTiptapContent(markdown, richText, { parseChips: true }),
  });
}

beforeEach(() => {
  __resetComposerTriggerCachesForTests();
});

afterEach(() => {
  vi.restoreAllMocks();
});

describe("composerTriggerEngine — detection, guards, Escape-dismiss, and keyboard routing", () => {
  it("detects @, #, $, and / triggers while enforcing path and currency guards", () => {
    expect(detectComposerTriggerAtCursor("check @src/app", 14)).toEqual({
      kind: "path",
      query: "src/app",
      rangeStart: 6,
      rangeEnd: 14,
    });
    expect(detectComposerTriggerAtCursor("see #123", 8)).toEqual({
      kind: "pull-request",
      query: "123",
      rangeStart: 4,
      rangeEnd: 8,
    });
    expect(detectComposerTriggerAtCursor("run $goat:review", 16)).toEqual({
      kind: "skill",
      query: "goat:review",
      rangeStart: 4,
      rangeEnd: 16,
    });
    expect(detectComposerTriggerAtCursor("/model", 6)).toEqual({
      kind: "slash-command",
      query: "model",
      rangeStart: 0,
      rangeEnd: 6,
    });

    // Path guard: suppresses `/` inside paths (`foo/bar`, `/usr/bin`, caret before second slash)
    expect(detectComposerTriggerAtCursor("open foo/bar", 12)).toBeNull();
    expect(detectComposerTriggerAtCursor("/usr/bin", 8)).toBeNull();
    expect(detectComposerTriggerAtCursor("/usr/bin", 4)).toBeNull();

    // Currency guard: ignores `$5`, `$10k`, `$9.99`, `($5)`
    expect(detectComposerTriggerAtCursor("costs $5", 8)).toBeNull();
    expect(detectComposerTriggerAtCursor("budget $10k", 11)).toBeNull();
    expect(detectComposerTriggerAtCursor("price $9.99", 11)).toBeNull();
    expect(detectComposerTriggerAtCursor("about ($5)", 9)).toBeNull();
    // Empty `$` or non-currency `$g` still triggers skills
    expect(detectComposerTriggerAtCursor("$", 1)?.kind).toBe("skill");
    expect(detectComposerTriggerAtCursor("$g", 2)).toEqual({
      kind: "skill",
      query: "g",
      rangeStart: 0,
      rangeEnd: 2,
    });
  });

  it("enforces Escape-dismiss semantics (edits re-open only on new range; caret moves only close)", () => {
    const machine = createComposerTriggerMachine();
    const t1 = { kind: "path" as const, query: "sr", rangeStart: 0, rangeEnd: 3, pmFrom: 1, pmTo: 4, hasTrailingSpace: false };
    const t1Edit = { ...t1, query: "src", rangeEnd: 4, pmTo: 5 };
    const t2 = { kind: "path" as const, query: "a", rangeStart: 6, rangeEnd: 8, pmFrom: 7, pmTo: 9, hasTrailingSpace: false };

    // Typing opens
    expect(machine.onEdit(t1)).toEqual(t1);
    // Caret move inside same open trigger updates it
    expect(machine.onCaretMove(t1Edit)).toEqual(t1Edit);
    // Escape dismisses this range
    machine.dismiss(t1Edit);
    expect(machine.getActive()).toBeNull();
    // Continued typing in the SAME trigger range stays dismissed
    expect(machine.onEdit({ ...t1, query: "src/x", rangeEnd: 6, pmTo: 7 })).toBeNull();
    // Typing in a DIFFERENT trigger range clears dismissal and opens
    expect(machine.onEdit(t2)).toEqual(t2);
    // Caret moving away closes
    expect(machine.onCaretMove(null)).toBeNull();
    // Caret moving back into a trigger without editing MUST NOT open
    expect(machine.onCaretMove(t2)).toBeNull();
    // Reset clears everything cleanly
    expect(machine.reset(null)).toBeNull();
    expect(machine.getDismissed()).toBeNull();
  });

  it("routes ArrowDown/ArrowUp/Enter/Tab/Escape with IME and closed-menu guards", () => {
    const base = { shiftKey: false, altKey: false, ctrlKey: false, metaKey: false };

    expect(
      routeTriggerMenuKeyDown({ open: false, event: { ...base, key: "Enter" }, itemCount: 3, highlightedIndex: 0 }),
    ).toBeNull();
    expect(
      routeTriggerMenuKeyDown({
        open: true,
        event: { ...base, key: "Enter", isComposing: true },
        itemCount: 3,
        highlightedIndex: 0,
      }),
    ).toBeNull();

    // Wrapping navigation
    expect(
      routeTriggerMenuKeyDown({ open: true, event: { ...base, key: "ArrowDown" }, itemCount: 3, highlightedIndex: 2 }),
    ).toEqual({ type: "highlight", nextIndex: 0 });
    expect(
      routeTriggerMenuKeyDown({ open: true, event: { ...base, key: "ArrowUp" }, itemCount: 3, highlightedIndex: 0 }),
    ).toEqual({ type: "highlight", nextIndex: 2 });

    // Enter & Tab accept highlighted item
    expect(
      routeTriggerMenuKeyDown({ open: true, event: { ...base, key: "Enter" }, itemCount: 3, highlightedIndex: 1 }),
    ).toEqual({ type: "accept", index: 1 });
    expect(
      routeTriggerMenuKeyDown({ open: true, event: { ...base, key: "Tab" }, itemCount: 3, highlightedIndex: 2 }),
    ).toEqual({ type: "accept", index: 2 });

    // Escape dismisses even when empty (e.g. # empty state)
    expect(
      routeTriggerMenuKeyDown({ open: true, event: { ...base, key: "Escape" }, itemCount: 0, highlightedIndex: 0 }),
    ).toEqual({ type: "dismiss" });
    // Enter with 0 items does not accept
    expect(
      routeTriggerMenuKeyDown({ open: true, event: { ...base, key: "Enter" }, itemCount: 0, highlightedIndex: 0 }),
    ).toBeNull();
  });

  it("swallows one trailing space on replacement to avoid double spaces", () => {
    expect(replaceTriggerRangeCleanly("check @foo now", 6, 10, "[foo.ts](src/foo.ts)")).toEqual({
      text: "check [foo.ts](src/foo.ts) now",
      cursor: 27,
    });
    expect(replaceTriggerRangeCleanly("check @foo", 6, 10, "[foo.ts](src/foo.ts)")).toEqual({
      text: "check [foo.ts](src/foo.ts) ",
      cursor: 27,
    });
  });

  it("detects ProseMirror triggers cleanly after inline chips and suppresses inside codeBlock", () => {
    const editor = createChipEditor("[App.tsx](src/App.tsx) @lib", true);
    const endPos = editor.state.doc.content.size - 1;
    editor.view.dispatch(
      editor.state.tr.setSelection(TextSelection.create(editor.state.doc, endPos)),
    );
    const match = detectTriggerInEditorState(editor.state);
    expect(match?.kind).toBe("path");
    expect(match?.query).toBe("lib");
    editor.destroy();

    const codeEditor = createChipEditor("```ts\nconst x = /model\n```", true);
    // Position inside the codeBlock text right after /model
    const codeEnd = codeEditor.state.doc.content.size - 1;
    codeEditor.view.dispatch(
      codeEditor.state.tr.setSelection(TextSelection.create(codeEditor.state.doc, codeEnd)),
    );
    expect(detectTriggerInEditorState(codeEditor.state)).toBeNull();
    codeEditor.destroy();

    // P2: suppress trigger detection when caret sits inside an inline `code` mark
    const inlineCodeEditor = createChipEditor("Check `/model` here", true);
    // Paragraph starts at 1; "Check " is 6 chars -> inline code "/model" spans positions 7..13
    inlineCodeEditor.view.dispatch(
      inlineCodeEditor.state.tr.setSelection(TextSelection.create(inlineCodeEditor.state.doc, 13)),
    );
    expect(detectTriggerInEditorState(inlineCodeEditor.state)).toBeNull();
    inlineCodeEditor.destroy();
  });
});

describe("composerChipNodes + composerMarkdown — round-trip, serialization guardrail & Backspace deletion", () => {
  it("round-trips mention/skill/model/thread chips cleanly in rich and plain modes with ZERO goat-context:// URIs", () => {
    const mentionFile = createMentionChipAttrs("src/app/App.tsx", "file");
    const mentionFolder = createMentionChipAttrs("docs", "directory");
    const mentionSpaced = createMentionChipAttrs("src/my file.ts", "file");
    const skillGlobal = createSkillChipAttrs("goat:review-pr", "Review PR");
    const skillBuiltIn = createSkillChipAttrs("goat-discipline", "Development discipline");
    const modelChip = createModelChipAttrs("codex", "gpt-5.4", "GPT-5.4");
    const tabChip = createTabChipAttrs("tab-1", "GOAT Docs", "https://example.com/docs?q=1");
    const threadChip = createThreadChipAttrs("thr_42", "Fix flaky test");

    const prompt = [
      `Inspect ${mentionFile.source} and ${mentionFolder.source} and ${mentionSpaced.source}`,
      `Use ${skillGlobal.source} with ${skillBuiltIn.source} on ${modelChip.source}`,
      `Compare ${tabChip.source} and ${threadChip.source}`,
    ].join("\n");

    // CRITICAL SERIALIZATION GUARDRAIL: ZERO goat-context:// URIs!
    expect(prompt).not.toContain("goat-context://");
    expect(mentionFile.source).toBe("[App.tsx](src/app/App.tsx)");
    expect(mentionFolder.source).toBe("[docs](./docs)");
    expect(skillGlobal.source).toBe("$goat:review-pr");
    expect(skillBuiltIn.source).toBe("$goat-discipline");
    expect(modelChip.source).toBe("model:codex/gpt-5.4");
    expect(tabChip.source).toBe("[GOAT Docs](https://example.com/docs?q=1)");
    expect(threadChip.source).toBe("[Thread: Fix flaky test](thread:thr_42)");

    for (const richText of [true, false]) {
      const editor = createChipEditor(prompt, richText);
      const nodeTypes: string[] = [];
      editor.state.doc.descendants((node) => {
        if (node.type.name.startsWith("composer-")) {
          nodeTypes.push(node.type.name);
        }
        return true;
      });
      // Ordinary HTTP(S) links stay editable text on re-hydration (P1-1); other 4 chip kinds restore as chips.
      expect(nodeTypes).toEqual([
        "composer-mention",
        "composer-mention",
        "composer-mention",
        "composer-skill",
        "composer-skill",
        "composer-model",
        "composer-thread",
      ]);

      const serialized = serializeComposerDoc(editor.state.doc, richText);
      expect(serialized).toBe(prompt);
      expect(serialized).not.toContain("goat-context://");
      editor.destroy();
    }
  });

  it("P1-1: never hijacks ordinary HTTP(S) links, Markdown images, non-invocable built-ins, or code in richText=false", () => {
    const sample = [
      "See [foo](https://example.com) and ![alt](https://example.com/a.png) and ![a.png](docs/a.png)",
      "Ignore $browser $computer-use $screen-code and `$goat-discipline` and `model:codex/gpt-5.4`",
      "```ts",
      'const a = "[App.tsx](src/App.tsx)";',
      'const b = "$goat:deploy model:codex/gpt-5.4";',
      "```",
    ].join("\n");

    for (const richText of [true, false]) {
      const editor = createChipEditor(sample, richText);
      const chipNodes: string[] = [];
      editor.state.doc.descendants((node) => {
        if (node.type.name.startsWith("composer-")) chipNodes.push(node.type.name);
        return true;
      });
      expect(chipNodes).toEqual([]);
      expect(serializeComposerDoc(editor.state.doc, richText)).toBe(sample);
      editor.destroy();
    }
  });

  it("does not turn inline code, fenced code, currency, or shell env vars into chips", () => {
    const sample = [
      "Cost is $5 or $10k with $HOME and `$goat-discipline` and `model:codex/gpt-5.4`",
      "```sh",
      "echo $goat:deploy [App.tsx](src/App.tsx)",
      "```",
    ].join("\n");

    const editor = createChipEditor(sample, true);
    const chipNodes: string[] = [];
    editor.state.doc.descendants((node) => {
      if (node.type.name.startsWith("composer-")) chipNodes.push(node.type.name);
      return true;
    });
    expect(chipNodes).toEqual([]);
    expect(serializeComposerDoc(editor.state.doc, true)).toBe(sample);
    editor.destroy();
  });

  it("deletes an inline chip atom cleanly in a single Backspace keystroke", () => {
    const editor = createChipEditor("Hi [App.tsx](src/App.tsx)", true);
    // Caret right after the chip at end of paragraph
    const endPos = editor.state.doc.content.size - 1;
    editor.view.dispatch(
      editor.state.tr.setSelection(TextSelection.create(editor.state.doc, endPos)),
    );

    const beforeCount = (() => {
      let c = 0;
      editor.state.doc.descendants((n) => {
        if (n.type.name === "composer-mention") c += 1;
      });
      return c;
    })();
    expect(beforeCount).toBe(1);

    // Trigger our Backspace shortcut once
    editor.view.someProp("handleKeyDown", (fn) =>
      fn(editor.view, new KeyboardEvent("keydown", { key: "Backspace", cancelable: true })),
    );

    expect(serializeComposerDoc(editor.state.doc, true)).toBe("Hi ");
    editor.destroy();
  });
});

describe("useComposerTriggerSources — BFS file search, models, threads, tabs, skills, slash & PRs", () => {
  it("runs bounded per-cwd cached BFS skipping node_modules/.git/target/dist and supports cancellation", async () => {
    const tree: Record<string, Array<{ path: string; kind: "file" | "directory"; ignored?: boolean }>> = {
      "": [
        { path: "README.md", kind: "file" },
        { path: "src", kind: "directory" },
        { path: "node_modules", kind: "directory" },
        { path: ".git", kind: "directory" },
        { path: "target", kind: "directory" },
        { path: "dist", kind: "directory" },
      ],
      src: [
        { path: "src/App.tsx", kind: "file" },
        { path: "src/deep", kind: "directory" },
      ],
      "src/deep": [
        { path: "src/deep/level2.ts", kind: "file" },
        { path: "src/deep/too-deep", kind: "directory" },
      ],
      "src/deep/too-deep": [{ path: "src/deep/too-deep/hidden.ts", kind: "file" }],
    };

    const listDir = vi.fn(async (_cwd: string, dir: string) => ({
      ok: true,
      entries: tree[dir] ?? [],
      truncated: false,
    }));

    const port = createBfsWorkspacePathSearchPort(listDir, { maxDepth: 3, maxDirs: 40 });
    const first = await port.search({ cwd: "/repo", query: "" });
    const paths = first.entries.map((e) => e.path);

    expect(paths).toContain("README.md");
    expect(paths).toContain("src/App.tsx");
    expect(paths).toContain("src/deep/level2.ts");
    // Heavy directories skipped
    expect(paths).not.toContain("node_modules");
    expect(paths).not.toContain(".git");
    expect(paths).not.toContain("target");
    expect(paths).not.toContain("dist");
    // Depth 4 skipped because maxDepth = 3 (depth 0 = root, 1 = src, 2 = src/deep)
    expect(paths).not.toContain("src/deep/too-deep/hidden.ts");
    expect(listDir).toHaveBeenCalledTimes(3);

    // Second search for same cwd hits cache (0 extra RPCs)
    const second = await port.search({ cwd: "/repo", query: "app" });
    expect(second.entries[0]?.path).toBe("src/App.tsx");
    expect(listDir).toHaveBeenCalledTimes(3);

    // Cancellation via AbortSignal
    const abort = new AbortController();
    abort.abort();
    await expect(port.search({ cwd: "/repo-2", query: "", signal: abort.signal })).rejects.toThrow();
  });

  it("P1-3: never poisons workspaceIndexCache when root listDir fails or throws", async () => {
    let attempt = 0;
    const listDir = vi.fn(async (_cwd: string, dir: string) => {
      attempt += 1;
      if (attempt === 1) return { ok: false };
      if (attempt === 2) throw new Error("Disconnected");
      if (dir === "") {
        return { ok: true, entries: [{ path: "README.md", kind: "file" as const }], truncated: false };
      }
      return { ok: true, entries: [], truncated: false };
    });

    const port = createBfsWorkspacePathSearchPort(listDir);

    // Attempt 1: ok: false -> empty, NOT cached
    const r1 = await port.search({ cwd: "/flaky", query: "" });
    expect(r1.entries).toEqual([]);
    expect(listDir).toHaveBeenCalledTimes(1);

    // Attempt 2: throws -> empty, NOT cached
    const r2 = await port.search({ cwd: "/flaky", query: "" });
    expect(r2.entries).toEqual([]);
    expect(listDir).toHaveBeenCalledTimes(2);

    // Attempt 3: succeeds immediately and now caches
    const r3 = await port.search({ cwd: "/flaky", query: "" });
    expect(r3.entries.map((e) => e.path)).toEqual(["README.md"]);
    expect(listDir).toHaveBeenCalledTimes(3);

    // Attempt 4: hits cache (0 extra RPCs)
    const r4 = await port.search({ cwd: "/flaky", query: "readme" });
    expect(r4.entries.map((e) => e.path)).toEqual(["README.md"]);
    expect(listDir).toHaveBeenCalledTimes(3);
  });

  it("filters @ models (enabled, non-disabled probe, non-legacy, >= 2 chars), threads, and open browser tabs", () => {
    const providers = [
      {
        instanceId: "codex",
        driver: "codex",
        displayName: "Codex",
        enabled: true,
        probe: {
          status: "ready",
          models: [
            { slug: "gpt-5.4", name: "GPT-5.4", isCustom: false, isLegacy: false, capabilities: null },
            { slug: "gpt-legacy", name: "GPT Legacy", isCustom: false, isLegacy: true, capabilities: null },
          ],
        },
      },
      {
        instanceId: "disabled-p",
        driver: "claudeAgent",
        displayName: "Disabled",
        enabled: false,
        probe: {
          status: "ready",
          models: [{ slug: "claude-x", name: "Claude X", isCustom: false, capabilities: null }],
        },
      },
      {
        instanceId: "probed-disabled",
        driver: "claudeAgent",
        displayName: "Probe Disabled",
        enabled: true,
        probe: {
          status: "disabled",
          models: [{ slug: "claude-y", name: "Claude Y", isCustom: false, capabilities: null }],
        },
      },
    ] as unknown as ServerProviderEntry[];

    // Below 2 chars -> empty
    expect(buildModelMentionItems(providers, "g")).toEqual([]);
    // >= 2 chars -> only active non-legacy models
    const models = buildModelMentionItems(providers, "gp");
    expect(models.map((m) => m.model)).toEqual(["gpt-5.4"]);

    // Threads exclude active, bot, archived, and sideChatOf
    const cards = {
      active: { id: "active", kind: "user", title: "Current thread", updatedAt: "2026-11-30T10:00:00Z", engine: { cwd: "/repo" } },
      other: { id: "other", kind: "user", title: "Auth refactor", updatedAt: "2026-11-30T09:00:00Z", engine: { cwd: "/repo" } },
      bot: { id: "bot", kind: "bot", title: "Main bot", updatedAt: "2026-11-30T11:00:00Z", engine: { cwd: "/repo" } },
      arch: { id: "arch", kind: "user", title: "Archived thread", archivedAt: "2026-11-29T00:00:00Z", updatedAt: "2026-11-29T00:00:00Z", engine: { cwd: "/repo" } },
      side: { id: "side", kind: "user", title: "Side 1", sideChatOf: "active", updatedAt: "2026-11-30T10:30:00Z", engine: { cwd: "/repo" } },
    } as unknown as Record<string, ThreadCard>;

    const threads = buildThreadMentionItems(cards, "active", "");
    expect(threads.map((t) => t.threadId)).toEqual(["other"]);

    // Browser tabs skip null URLs and match title/url
    const tabs = buildBrowserTabMentionItems(
      {
        t1: { tabId: "t1", url: "https://docs.example.com/api", title: "API Reference", favicon: null },
        t2: { tabId: "t2", url: null, title: null, favicon: null },
      },
      "api",
    );
    expect(tabs).toHaveLength(1);
    expect(tabs[0]?.url).toBe("https://docs.example.com/api");
  });

  it("filters $ skills respecting disabledGlobalSkills, disabledBuiltInSkills, userInvocable, and message-invocable built-ins", () => {
    const globalSkills: GlobalSkillEntry[] = [
      { name: "goat:review", path: "/skills/review", scope: "goat", enabled: true, displayName: "Code Review", description: "Review diffs" },
      { name: "goat:disabled-flag", path: "/skills/d", scope: "goat", enabled: false, displayName: "Disabled Flag" },
      { name: "goat:disabled-setting", path: "/skills/ds", scope: "goat", enabled: true, displayName: "Disabled Setting" },
      { name: "goat:internal", path: "/skills/int", scope: "goat", enabled: true, userInvocable: false, displayName: "Internal Only" },
    ];

    const items = buildSkillTriggerItems({
      globalSkills,
      disabledGlobalSkills: ["goat:disabled-setting"],
      disabledBuiltInSkills: ["goat-docs"],
      query: "",
    });

    expect(items.map((i) => i.name)).toEqual(["goat:review", "goat-discipline"]);
  });

  it("gates / commands (/side, /model, /fork) and supports pluggable # pull requests", () => {
    expect(
      buildSlashCommandItems({ query: "", sideChatAvailable: true, canFork: true }).map((c) => c.command),
    ).toEqual(["side", "model", "fork"]);
    expect(
      buildSlashCommandItems({ query: "", sideChatAvailable: false, canFork: false }).map((c) => c.command),
    ).toEqual(["model"]);
    expect(
      buildSlashCommandItems({ query: "fo", sideChatAvailable: true, canFork: true }).map((c) => c.command),
    ).toEqual(["fork"]);

    expect(buildPullRequestItems(null, "12")).toEqual([]);
    const prs = buildPullRequestItems(
      [{ number: 42, title: "Add composer triggers", url: "https://github.com/org/repo/pull/42", state: "open" }],
      "42",
    );
    expect(prs).toHaveLength(1);
    expect(prs[0]?.label).toBe("#42 Add composer triggers");
  });

  it("merges deduplicated user-invocable skills into / slash menu when showSkillsInSlashMenu is true and omits them when false", () => {
    const globalSkills: GlobalSkillEntry[] = [
      { name: "goat:review-pr", path: "/skills/review", scope: "goat", enabled: true, displayName: "Review PR", description: "Review diffs" },
      // Duplicate name (different case) must be deduped
      { name: "GOAT:REVIEW-PR", path: "/skills/review-dup", scope: "goat", enabled: true, displayName: "Dup Review", description: "Duplicate" },
      // Overrides built-in with same normalized name
      { name: "goat-discipline", path: "/skills/custom-disc", scope: "goat", enabled: true, displayName: "Custom Discipline", description: "User override" },
      { name: "goat:internal", path: "/skills/int", scope: "goat", enabled: true, userInvocable: false, displayName: "Internal" },
    ];

    // showSkillsInSlashMenu = true -> commands first, then deduped global + built-in skills
    const withSkills = buildSlashMenuItems({
      query: "",
      sideChatAvailable: true,
      canFork: true,
      showSkillsInSlashMenu: true,
      globalSkills,
      disabledGlobalSkills: [],
      disabledBuiltInSkills: [],
    });
    expect(withSkills.map((item) => item.id)).toEqual([
      "slash:side",
      "slash:model",
      "slash:fork",
      "skill:global:goat-discipline",
      "skill:global:goat:review-pr",
      "skill:builtin:goat-docs",
    ]);

    // `/skill:review` matches skill query after `skill:` prefix (GOAT v1 composerSlashCommandSearch.ts)
    const prefixMatch = buildSlashMenuItems({
      query: "skill:review",
      sideChatAvailable: true,
      canFork: true,
      showSkillsInSlashMenu: true,
      globalSkills,
      disabledGlobalSkills: [],
      disabledBuiltInSkills: [],
    });
    expect(prefixMatch.map((item) => item.id)).toEqual(["skill:global:goat:review-pr"]);

    // `/sk` surfaces skills even though no command starts with "sk"
    const skMatch = buildSlashMenuItems({
      query: "sk",
      sideChatAvailable: true,
      canFork: true,
      showSkillsInSlashMenu: true,
      globalSkills,
      disabledGlobalSkills: [],
      disabledBuiltInSkills: [],
    });
    expect(skMatch.map((item) => item.kind)).toEqual(["skill", "skill", "skill"]);

    // `/s` keeps all Global skills contiguous before Built-in skills (no interleaved categories)
    const mixedGlobals: GlobalSkillEntry[] = [
      { name: "goat:style-lint", path: "/skills/style", scope: "goat", enabled: true, displayName: "Style Lint", description: "Check style" },
      { name: "goat:deploy-app", path: "/skills/deploy", scope: "goat", enabled: true, displayName: "Deploy App", description: "Run deploy" },
    ];
    const sMatch = buildSlashMenuItems({
      query: "s",
      sideChatAvailable: true,
      canFork: true,
      showSkillsInSlashMenu: true,
      globalSkills: mixedGlobals,
      disabledGlobalSkills: [],
      disabledBuiltInSkills: [],
    });
    expect(sMatch.map((item) => [item.category, item.id])).toEqual([
      ["Commands", "slash:side"],
      ["Global skills", "skill:global:goat:style-lint"],
      ["Global skills", "skill:global:goat:deploy-app"],
      ["Built-in skills", "skill:builtin:goat-discipline"],
      ["Built-in skills", "skill:builtin:goat-docs"],
    ]);

    // showSkillsInSlashMenu = false -> only slash commands
    const withoutSkills = buildSlashMenuItems({
      query: "",
      sideChatAvailable: true,
      canFork: true,
      showSkillsInSlashMenu: false,
      globalSkills,
      disabledGlobalSkills: [],
      disabledBuiltInSkills: [],
    });
    expect(withoutSkills.map((item) => item.id)).toEqual(["slash:side", "slash:model", "slash:fork"]);
  });
});
