// @vitest-environment jsdom
import { act, createElement, useRef, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { GlobalSkillEntry, ServerProviderEntry, ThreadCard } from "@goat2/contracts-rs";
import type {
  ServerProviderSkill,
  ServerProviderSlashCommand,
} from "../../../packages/contracts/src/server.ts";
import { ComposerPromptEditor, type ComposerEditorHandle } from "./ComposerPromptEditor.tsx";
import {
  __resetComposerStatusSheetForTests,
  ComposerStatusSheet,
  composerStatusScopeKey,
  type ComposerStatusSnapshot,
} from "./composerStatusSheet.ts";
import { ComposerTriggerMenu } from "./ComposerTriggerMenu.tsx";
import { V1ThreadComposer } from "./V1ThreadComposer.tsx";
import { isPathSuggestionCurrent, useComposerTriggers } from "./useComposerTriggers.ts";
import {
  __resetComposerTriggerCachesForTests,
  buildBrowserTabMentionItems,
  buildModelMentionItems,
  buildSkillTriggerItems,
  buildSlashCommandItems,
  buildSlashMenuItems,
  buildThreadMentionItems,
  rankWorkspaceEntries,
  useComposerTriggerSources,
  slashCommandItemsForPromptPosition,
  type ProviderSkillSourceKind,
} from "./useComposerTriggerSources.ts";
import { foldSearchText, scoreProviderSkillMultiToken } from "./composerTriggerSearch.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

it("only accepts file suggestions produced for the current query and cwd", () => {
  const trigger = { kind: "path" as const, query: "file:  alpha  ", rangeStart: 0, rangeEnd: 12, pmFrom: 0, pmTo: 12, hasTrailingSpace: false };
  const target = { cwd: "/repo", query: "alpha" };
  expect(isPathSuggestionCurrent(target, trigger, "/repo")).toBe(true);
  expect(isPathSuggestionCurrent(target, { ...trigger, query: "beta" }, "/repo")).toBe(false);
  expect(isPathSuggestionCurrent(target, trigger, "/other")).toBe(false);
  expect(isPathSuggestionCurrent(null, trigger, "/repo")).toBe(false);
  expect(isPathSuggestionCurrent(target, { ...trigger, query: "thread:alpha" }, "/repo")).toBe(false);
  expect(isPathSuggestionCurrent(target, { ...trigger, kind: "skill" }, "/repo")).toBe(false);
});

it("rejects stale path picks by keyboard and click until the matching search settles", async () => {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  const replace = vi.fn();
  const editorRef = { current: { replaceTriggerWithChip: replace } as unknown as ComposerEditorHandle };
  let current!: ReturnType<typeof useComposerTriggers>;
  let resolveNext!: (result: { entries: { path: string; kind: "file" }[]; truncated: boolean }) => void;
  const pathSearchPort = {
    search: vi.fn(({ query }: { query: string }) => query === "a"
      ? Promise.resolve({ entries: [{ path: "abacus.ts", kind: "file" as const }], truncated: false })
      : new Promise<{ entries: { path: string; kind: "file" }[]; truncated: boolean }>((resolve) => { resolveNext = resolve; })),
  };
  let cwd = "/repo";
  function Harness() {
    current = useComposerTriggers({ cwd, threadId: null, sideChatAvailable: false, canFork: false, editorRef, pathSearchPort });
    return null;
  }
  const trigger = (query: string) => ({ kind: "path" as const, query, rangeStart: 0, rangeEnd: query.length + 1, pmFrom: 1, pmTo: query.length + 2, hasTrailingSpace: false });
  try {
    act(() => root.render(createElement(Harness)));
    act(() => current.onTriggerEvent({ type: "edit", trigger: trigger("a") }));
    await act(async () => { await new Promise((resolve) => setTimeout(resolve, 110)); });
    const old = current.items.find((item) => item.kind === "path");
    expect(old).toBeDefined();
    act(() => current.onTriggerEvent({ type: "edit", trigger: trigger("ab") }));
    const stale = current.items.find((item) => item.kind === "path");
    expect(stale).toBeDefined();
    act(() => current.setHighlightedIndex(current.items.indexOf(stale!)));
    for (const key of ["Enter", "Tab"]) {
      const event = new KeyboardEvent("keydown", { key, cancelable: true });
      act(() => { expect(current.onEditorKeyDown(event)).toBe(true); });
      expect(event.defaultPrevented).toBe(true);
    }
    act(() => current.selectItem(stale!));
    expect(replace).not.toHaveBeenCalled();
    expect(current.open).toBe(true);
    await act(async () => { await new Promise((resolve) => setTimeout(resolve, 110)); });
    await act(async () => resolveNext({ entries: [{ path: "abacus.ts", kind: "file" }], truncated: false }));
    const fresh = current.items.find((item) => item.kind === "path");
    expect(fresh).toBeDefined();
    cwd = "/other";
    act(() => root.render(createElement(Harness)));
    act(() => current.selectItem(fresh!));
    expect(replace).not.toHaveBeenCalled();
    cwd = "/repo";
    act(() => root.render(createElement(Harness)));
    act(() => current.setHighlightedIndex(current.items.findIndex((item) => item.kind === "path")));
    const enter = new KeyboardEvent("keydown", { key: "Enter", cancelable: true });
    act(() => { expect(current.onEditorKeyDown(enter)).toBe(true); });
    expect(enter.defaultPrevented).toBe(true);
    expect(replace).toHaveBeenCalledOnce();
  } finally {
    act(() => root.unmount());
    container.remove();
  }
});

function makeProviderSkill(
  input: Partial<ServerProviderSkill> & Pick<ServerProviderSkill, "name">,
): ServerProviderSkill {
  return {
    path: `/repo/.agents/skills/${input.name}/SKILL.md`,
    enabled: true,
    ...input,
  };
}

describe("Web-S2 — optional providerSkills, providerSlashCommands & driver/delivery gating", () => {
  it("retains provider text behavior through a nonempty catalog", () => {
    const items = buildSkillTriggerItems({
      globalSkills: [], disabledGlobalSkills: [], disabledBuiltInSkills: [], query: "remote",
      catalogSkills: [{ name: "local", source: "workspace", path: "/repo/local" }],
      providerSkills: [{ name: "remote", path: "acp://skill/remote", enabled: true }], providerDriver: "codex",
    });
    expect(items.find((item) => item.kind === "skill" && item.name === "remote")).toMatchObject({ pickBehavior: "provider-text" });
  });
  const globalSkills: GlobalSkillEntry[] = [
    {
      name: "goat:review",
      path: "/home/.goat/skills/review",
      scope: "goat",
      enabled: true,
      displayName: "Code Review",
      description: "Review pull request diffs",
    },
  ];

  const providerSkills: ServerProviderSkill[] = [
    makeProviderSkill({
      name: "repo-audit",
      displayName: "Repo Audit",
      shortDescription: "Audit repository layout",
      scope: "repo",
      path: "/repo/.agents/skills/repo-audit/SKILL.md",
    }),
    makeProviderSkill({
      name: "goat:spoofed",
      displayName: "Spoofed GOAT",
      scope: "project",
      path: "/repo/.agents/skills/spoofed/SKILL.md",
    }),
    makeProviderSkill({
      name: "agent-only",
      displayName: "Agent Only",
      scope: "project",
      userInvocable: false,
    }),
    makeProviderSkill({
      name: "goat-discipline",
      displayName: "Custom Repo Discipline",
      scope: "repo",
      path: "/repo/.agents/skills/goat-discipline/SKILL.md",
    }),
  ];

  const providerSlashCommands: ServerProviderSlashCommand[] = [
    { name: "repo-audit", description: "Duplicate of visible skill" },
    { name: "compact", description: "Compact thread history" },
    { name: "review-branch", description: "Review current git branch", input: { hint: "[branch]" } },
  ];

  it("merges providerSkills, filters spoofed goat:* names and userInvocable:false, and lets provider/global skills override built-ins", () => {
    const items = buildSkillTriggerItems({
      globalSkills,
      providerSkills,
      disabledGlobalSkills: [],
      disabledBuiltInSkills: [],
      providerDriver: "codex",
      query: "",
    });

    expect(items.map((item) => [item.name, item.sourceKind, item.category])).toEqual([
      ["goat:review", "goat", "Global skills"],
      ["goat-discipline", "repo", "Provider skills"],
      ["repo-audit", "repo", "Provider skills"],
      ["goat-docs", "builtin", "Built-in skills"],
    ]);
  });

  it("gates goat:* and built-in skills by BUILTIN_SKILL_PROVIDER_DRIVERS when providerDriver is provided, preserving backward compatibility when omitted", () => {
    const unsupportedDriverItems = buildSkillTriggerItems({
      globalSkills,
      providerSkills,
      disabledGlobalSkills: [],
      disabledBuiltInSkills: [],
      providerDriver: "muse",
      query: "",
    });
    expect(unsupportedDriverItems.map((i) => i.name)).toEqual(["goat-discipline", "repo-audit"]);
    expect(unsupportedDriverItems.every((i) => i.sourceKind === "repo")).toBe(true);

    const supportedDriverItems = buildSkillTriggerItems({
      globalSkills,
      providerSkills: [],
      disabledGlobalSkills: [],
      disabledBuiltInSkills: [],
      providerDriver: "claudeAgent",
      query: "",
    });
    expect(supportedDriverItems.map((i) => i.name)).toEqual([
      "goat:review",
      "goat-discipline",
      "goat-docs",
    ]);

    // Omitting providerDriver preserves backward-compatible behavior for current callers
    const omittedDriverItems = buildSkillTriggerItems({
      globalSkills,
      disabledGlobalSkills: [],
      disabledBuiltInSkills: [],
      query: "",
    });
    expect(omittedDriverItems.map((i) => i.name)).toEqual([
      "goat:review",
      "goat-discipline",
      "goat-docs",
    ]);
  });

  it("respects optional deliveredBuiltInSkills when advertised by the host environment", () => {
    const items = buildSkillTriggerItems({
      globalSkills: [],
      disabledGlobalSkills: [],
      disabledBuiltInSkills: [],
      providerDriver: "codex",
      deliveredBuiltInSkills: ["goat-discipline"],
      query: "",
    });
    expect(items.map((i) => i.name)).toEqual(["goat-discipline"]);
  });

  it("deduplicates providerSlashCommands against visible skills and enforces rangeStart === 0 prompt-position filtering", () => {
    const atStart = buildSlashMenuItems({
      query: "",
      rangeStart: 0,
      sideChatAvailable: true,
      canFork: true,
      showSkillsInSlashMenu: true,
      globalSkills,
      providerDriver: "claudeAgent",
      providerSkills,
      providerSlashCommands,
      disabledGlobalSkills: [],
      disabledBuiltInSkills: [],
    });

    const providerCmdNamesAtStart = atStart
      .filter((item) => item.kind === "provider-slash-command")
      .map((item) => item.command.name);
    // `repo-audit` was deduped because it is already visible as a skill!
    expect(providerCmdNamesAtStart).toEqual(["compact", "review-branch"]);

    // Mid-prompt (`rangeStart > 0`): provider slash commands are filtered out; built-in commands + skills stay!
    const midPrompt = buildSlashMenuItems({
      query: "",
      rangeStart: 12,
      sideChatAvailable: true,
      canFork: true,
      showSkillsInSlashMenu: true,
      globalSkills,
      providerDriver: "claudeAgent",
      providerSkills,
      providerSlashCommands,
      disabledGlobalSkills: [],
      disabledBuiltInSkills: [],
    });
    expect(midPrompt.filter((item) => item.kind === "provider-slash-command")).toEqual([]);
    expect(midPrompt.some((item) => item.kind === "slash-command" && item.command === "model")).toBe(true);
    expect(midPrompt.some((item) => item.kind === "skill" && item.name === "repo-audit")).toBe(true);

    // Direct helper check
    expect(
      slashCommandItemsForPromptPosition(
        [
          { kind: "slash-command" },
          { kind: "provider-slash-command" },
          { kind: "skill" },
        ],
        false,
      ).map((item) => item.kind),
    ).toEqual(["slash-command", "skill"]);
  });

  it("hides compact when unavailable and keeps the other provider commands in order", () => {
    const items = buildSlashMenuItems({ query: "", rangeStart: 0, sideChatAvailable: false, canFork: false,
      showSkillsInSlashMenu: false, globalSkills: [], disabledGlobalSkills: [], disabledBuiltInSkills: [],
      providerDriver: "claudeAgent", providerSlashCommands, compactSlashCommandAvailable: false });
    expect(items.filter((item) => item.kind === "provider-slash-command").map((item) => item.command.name))
      .toEqual(["repo-audit", "review-branch"]);
  });

  it("deduplicates duplicate providerSlashCommands names case-insensitively to prevent duplicate React keys", () => {
    const duplicateCommands: ServerProviderSlashCommand[] = [
      { name: "compact", description: "First compact" },
      { name: "compact", description: "Exact duplicate" },
      { name: "COMPACT", description: "Case duplicate" },
      { name: "review-branch", description: "Review branch" },
    ];

    const items = buildSlashMenuItems({
      query: "",
      rangeStart: 0,
      sideChatAvailable: false,
      canFork: false,
      showSkillsInSlashMenu: false,
      globalSkills: [],
      providerDriver: "claudeAgent",
      providerSlashCommands: duplicateCommands,
      disabledGlobalSkills: [],
      disabledBuiltInSkills: [],
    });

    const providerItems = items.filter((item) => item.kind === "provider-slash-command");
    expect(providerItems.map((item) => [item.id, item.description])).toEqual([
      ["provider-slash-command:claudeAgent:compact", "First compact"],
      ["provider-slash-command:claudeAgent:review-branch", "Review branch"],
    ]);
  });
});

describe("Web-S3 — GOAT 1 skill & trigger ranking, Korean/multi-token/NFKD, 8-kind badges, /skill:<name>, /status", () => {
  it("strips leading currency symbols ($, €, £, ¥, ₩, ₿) and uses GOAT 1 fuzzy + multi-token + Korean + NFKD ranking", () => {
    const skills: GlobalSkillEntry[] = [
      {
        name: "gh-fix-ci",
        path: "/skills/gh-fix-ci",
        scope: "goat",
        enabled: true,
        displayName: "Gh Fix Ci",
        description: "Diagnose and repair GitHub Actions CI failures",
      },
      {
        name: "gdrive",
        path: "/skills/gdrive",
        scope: "goat",
        enabled: true,
        displayName: "Google Drive",
        description: "구글 드라이브 업로드 및 폴더 동기화 via gws CLI and rclone",
      },
      {
        name: "pdf-expert",
        path: "/skills/pdf-expert",
        scope: "goat",
        enabled: true,
        displayName: "PDF Expert",
        description: "PDF RAG pipeline: text extraction + Apple Vision OCR + embedding",
      },
      {
        name: "café-notes",
        path: "/skills/cafe-notes",
        scope: "goat",
        enabled: true,
        displayName: "Café Notes",
        description: "Organize résumé drafts and naïve outlines",
      },
    ];

    // Unicode currency symbol stripping
    for (const prefix of ["$", "€", "£", "¥", "₩", "₿"]) {
      const matched = buildSkillTriggerItems({
        globalSkills: skills,
        disabledGlobalSkills: [],
        disabledBuiltInSkills: [],
        query: `${prefix}gdrive`,
      });
      expect(matched[0]?.name).toBe("gdrive");
    }

    // GOAT 1 fuzzy subsequence ranking (`gfc` -> `gh-fix-ci`)
    const fuzzy = buildSkillTriggerItems({
      globalSkills: skills,
      disabledGlobalSkills: [],
      disabledBuiltInSkills: [],
      query: "gfc",
    });
    expect(fuzzy.map((i) => i.name)).toEqual(["gh-fix-ci"]);

    // Korean multi-token non-adjacent trigger ("드라이브 동기화")
    const koreanMulti = buildSkillTriggerItems({
      globalSkills: skills,
      disabledGlobalSkills: [],
      disabledBuiltInSkills: [],
      query: "드라이브 동기화",
    });
    expect(koreanMulti.map((i) => i.name)).toEqual(["gdrive"]);

    // macOS NFD Korean query matches NFC Korean description
    const nfdKorean = "드라이브".normalize("NFD");
    expect(foldSearchText(nfdKorean)).toBe(foldSearchText("드라이브"));
    const nfdMatch = buildSkillTriggerItems({
      globalSkills: skills,
      disabledGlobalSkills: [],
      disabledBuiltInSkills: [],
      query: `${nfdKorean} 동기화`,
    });
    expect(nfdMatch.map((i) => i.name)).toEqual(["gdrive"]);

    // Multi-token across name + description ("pdf rag")
    const pdfRag = buildSkillTriggerItems({
      globalSkills: skills,
      disabledGlobalSkills: [],
      disabledBuiltInSkills: [],
      query: "pdf rag",
    });
    expect(pdfRag.map((i) => i.name)).toEqual(["pdf-expert"]);

    // NFKD diacritic folding ("cafe resume" matches "Café Notes" + "résumé")
    const accented = buildSkillTriggerItems({
      globalSkills: skills,
      disabledGlobalSkills: [],
      disabledBuiltInSkills: [],
      query: "cafe resume",
    });
    expect(accented.map((i) => i.name)).toEqual(["café-notes"]);

    // Scores shortDescription above description and name above scope
    const shortDescSkill = makeProviderSkill({
      name: "alpha",
      shortDescription: "Deploy cluster",
      description: "Other details",
      scope: "project",
    });
    const descOnlySkill = makeProviderSkill({
      name: "beta",
      description: "Deploy cluster",
      scope: "project",
    });
    expect(scoreProviderSkillMultiToken(shortDescSkill, "deploy")!).toBeLessThan(
      scoreProviderSkillMultiToken(descOnlySkill, "deploy")!,
    );
  });

  it("supports multi-token and NFKD matching across @ files, threads, tabs, and models", () => {
    const files = rankWorkspaceEntries(
      [
        { path: "apps/web/src/v1/seam/goat2/composer/composerTriggerSearch.ts", kind: "file" },
        { path: "docs/Café-Guide.md", kind: "file" },
        { path: "README.md", kind: "file" },
      ],
      "composer search",
    );
    expect(files.map((f) => f.path)).toEqual([
      "apps/web/src/v1/seam/goat2/composer/composerTriggerSearch.ts",
    ]);

    const accentedFiles = rankWorkspaceEntries(
      [
        { path: "docs/Café-Guide.md", kind: "file" },
        { path: "README.md", kind: "file" },
      ],
      "cafe guide",
    );
    expect(accentedFiles.map((f) => f.path)).toEqual(["docs/Café-Guide.md"]);

    const cards = {
      t1: {
        id: "t1",
        kind: "user",
        title: "Fix résumé export pipeline",
        updatedAt: "2026-12-01T10:00:00Z",
        engine: { cwd: "/repo/payments" },
      },
      t2: {
        id: "t2",
        kind: "user",
        title: "Auth refactor",
        updatedAt: "2026-12-01T09:00:00Z",
        engine: { cwd: "/repo/core" },
      },
    } as unknown as Record<string, ThreadCard>;

    expect(buildThreadMentionItems(cards, null, "resume payments").map((t) => t.threadId)).toEqual(["t1"]);
    expect(buildThreadMentionItems(cards, null, "refactor auth").map((t) => t.threadId)).toEqual(["t2"]);

    const tabs = buildBrowserTabMentionItems(
      {
        tab1: { tabId: "tab1", url: "https://docs.example.com/café/api", title: "API Reference", favicon: null },
      },
      "cafe api",
    );
    expect(tabs.map((t) => t.tabId)).toEqual(["tab1"]);

    const providers = [
      {
        instanceId: "codex-main",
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
      {
        instanceId: "claude-main",
        driver: "claudeAgent",
        displayName: "Claude",
        enabled: true,
        probe: {
          status: "ready",
          models: [
            { slug: "claude-sonnet-4-6", name: "Claude Sonnet 4.6", shortName: "Sonnet 4.6", isCustom: false, isLegacy: false, capabilities: null },
          ],
        },
      },
    ] as unknown as ServerProviderEntry[];

    expect(buildModelMentionItems(providers, "codex 5.4").map((m) => m.model)).toEqual(["gpt-5.4"]);
    expect(buildModelMentionItems(providers, "claude sonnet").map((m) => m.model)).toEqual([
      "claude-sonnet-4-6",
    ]);
  });

  it("classifies all 8 GOAT 1 skill source kinds and formats / menu skill labels as /skill:<name>", () => {
    const allEightProviderSkills: ServerProviderSkill[] = [
      makeProviderSkill({ name: "app-plugin", scope: "user", path: "/home/.agents/plugins/demo/SKILL.md" }),
      makeProviderSkill({ name: "repo-skill", scope: "repo", path: "/repo/.agents/skills/repo-skill/SKILL.md" }),
      makeProviderSkill({ name: "proj-skill", scope: "project", path: "/repo/.claude/skills/proj-skill/SKILL.md" }),
      makeProviderSkill({ name: "personal-skill", scope: "user", path: "/home/.claude/skills/personal-skill/SKILL.md" }),
      makeProviderSkill({ name: "system-skill", scope: "system", path: "/etc/claude/skills/system-skill/SKILL.md" }),
      makeProviderSkill({ name: "other-skill", scope: "custom", path: "/opt/skills/other-skill/SKILL.md" }),
    ];
    const goatGlobal: GlobalSkillEntry[] = [
      { name: "goat:global-one", path: "/home/.goat/skills/global-one", scope: "goat", enabled: true, displayName: "Global One" },
    ];

    const dollarSkills = buildSkillTriggerItems({
      globalSkills: goatGlobal,
      providerSkills: allEightProviderSkills,
      disabledGlobalSkills: [],
      disabledBuiltInSkills: ["goat-docs"],
      query: "",
    });
    const sourceKinds = new Set<ProviderSkillSourceKind>(dollarSkills.map((s) => s.sourceKind));
    expect(sourceKinds).toEqual(
      new Set(["goat", "app", "repo", "project", "personal", "system", "other", "builtin"]),
    );

    // `/` slash menu formats skill labels as `/skill:<name>` while preserving `displayName`
    const slashItems = buildSlashMenuItems({
      query: "",
      rangeStart: 0,
      sideChatAvailable: false,
      canFork: false,
      showSkillsInSlashMenu: true,
      globalSkills: goatGlobal,
      providerSkills: [allEightProviderSkills[1]!],
      disabledGlobalSkills: [],
      disabledBuiltInSkills: ["goat-docs"],
    });
    const slashSkills = slashItems.filter((item) => item.kind === "skill");
    expect(slashSkills.map((s) => [s.label, s.displayName, s.sourceKind])).toEqual([
      ["/skill:goat:global-one", "Global One", "goat"],
      ["/skill:repo-skill", "repo-skill", "repo"],
      ["/skill:goat-discipline", "Development discipline", "builtin"],
    ]);
  });

  it("gates /plan and /default and strips leading slashes on search", () => {
    expect(
      buildSlashCommandItems({ query: "", sideChatAvailable: false, canFork: false }).map((c) => c.command),
    ).toEqual(["model", "status"]);

    expect(
      buildSlashCommandItems({ query: "", sideChatAvailable: true, canFork: true }).map((c) => c.command),
    ).toEqual(["side", "model", "fork", "status"]);

    // Disabled mode omits /plan and /default, even on explicit search
    for (const legacyQuery of ["plan", "/plan", "default", "/default"]) {
      expect(
        buildSlashCommandItems({ query: legacyQuery, sideChatAvailable: true, canFork: true }),
      ).toEqual([]);
      expect(
        buildSlashMenuItems({
          query: legacyQuery,
          rangeStart: 0,
          sideChatAvailable: true,
          canFork: true,
          showSkillsInSlashMenu: false,
          globalSkills: [],
          disabledGlobalSkills: [],
          disabledBuiltInSkills: [],
        }),
      ).toEqual([]);
    }

    expect(buildSlashCommandItems({ query: "", sideChatAvailable: false, canFork: false, interactionModeEnabled: true }).map((c) => c.command)).toEqual(["plan", "default", "model", "status"]);
    expect(buildSlashCommandItems({ query: "/plan", sideChatAvailable: false, canFork: false, interactionModeEnabled: true }).map((c) => c.command)).toEqual(["plan"]);

    // Leading slashes are stripped and `/status` matches prefix queries
    expect(
      buildSlashCommandItems({
        query: "//status",
        sideChatAvailable: false,
        canFork: false,
      }).map((c) => c.command),
    ).toEqual(["status"]);

    expect(
      buildSlashCommandItems({
        query: "stat",
        sideChatAvailable: true,
        canFork: true,
      }).map((c) => c.command),
    ).toEqual(["status"]);
  });
});

describe("ComposerTriggerMenu + useComposerTriggers DOM parity (badges, /skill:<name>, provider commands, /status)", () => {
  let host: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    __resetComposerTriggerCachesForTests();
    __resetComposerStatusSheetForTests();
    document.querySelectorAll("body > [data-v1-portal]").forEach((el) => el.remove());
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
    document.querySelectorAll("body > [data-v1-portal]").forEach((el) => el.remove());
  });

  it("renders 8-kind scope badges, /skill:<name> labels, provider slash command insertion, and /status summary sheet", async () => {
    const openedStatuses: ComposerStatusSnapshot[] = [];
    let editorHandle: ComposerEditorHandle | null = null;
    let latestValue = "";

    const providers = [
      {
        instanceId: "codex-main",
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

    const cards = {
      "t-1": {
        id: "t-1",
        kind: "user",
        title: "Status check thread",
        updatedAt: "2026-12-01T10:00:00Z",
        machine: { nodeId: "node-1", name: "mac-studio" },
        engine: {
          providerInstanceId: "codex-main",
          modelSelection: { instanceId: "codex-main", model: "gpt-5.4" },
          runtimeMode: "full-access",
          cwd: "/repo",
        },
        effectiveCwd: "/repo/worktrees/feat-status",
        workspace: {
          mode: "worktree",
          root: "/repo",
          worktreePath: "/repo/worktrees/feat-status",
          branch: "feat/status",
          baseRef: "main",
          managed: true,
          preparation: null,
        },
        contextUsage: {
          usedTokens: 50_000,
          maxTokens: 200_000,
        },
      },
    } as unknown as Record<string, ThreadCard>;

    const providerSkills: ServerProviderSkill[] = [
      makeProviderSkill({
        name: "repo-audit",
        displayName: "Repo Audit",
        shortDescription: "Audit workspace conventions",
        scope: "repo",
      }),
      makeProviderSkill({
        name: "app-sync",
        displayName: "App Sync",
        scope: "user",
        path: "/home/.codex/plugins/sync/SKILL.md",
      }),
    ];
    const providerSlashCommands: ServerProviderSlashCommand[] = [
      { name: "compact", description: "Compact thread context" },
    ];
    const globalSkills: GlobalSkillEntry[] = [
      {
        name: "goat:review-pr",
        path: "/home/.goat/skills/review-pr",
        scope: "goat",
        enabled: true,
        displayName: "Review PR",
        description: "Review pull request diffs",
      },
    ];

    function ParityHarness() {
      const [value, setValue] = useState("");
      const ref = useRef<ComposerEditorHandle | null>(null);
      const triggers = useComposerTriggers({
        cwd: "/repo",
        threadId: "t-1",
        providers,
        sideChatAvailable: false,
        canFork: false,
        onOpenStatusSheet: (snapshot) => openedStatuses.push(snapshot),
        providerDriver: "claudeAgent",
        providerSkills,
        providerSlashCommands,
        editorRef: ref,
        cardsOverride: cards,
        globalSkillsOverride: globalSkills,
        disabledGlobalSkillsOverride: [],
        disabledBuiltInSkillsOverride: ["goat-docs"],
        showSkillsInSlashMenuOverride: true,
      });

      return createElement(V1ThreadComposer, {
        runtimeMode: "full-access",
        onRuntimeModeChange: null,
        banner: createElement(ComposerStatusSheet, {
          scopeKey: composerStatusScopeKey("t-1"),
        }),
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

    act(() => root.render(createElement(ParityHarness)));

    // 1. `$` popup shows crisp "<Scope> Skill" badges
    act(() => editorHandle!.insertText("$"));
    const dollarBadges = Array.from(
      document.querySelectorAll<HTMLElement>("[data-skill-source-badge]"),
    ).map((el) => [el.dataset.skillSourceBadge, el.textContent?.trim()]);
    expect(dollarBadges).toEqual([
      ["goat", "GOAT Skill"],
      ["app", "App Skill"],
      ["repo", "Repo Skill"],
      ["builtin", "Built in Skill"],
    ]);

    // 2. `/` at prompt start shows `/status`, `/compact` (provider slash), and `/skill:<name>` with scope badges (no " Skill" suffix), and NEVER `/plan` or `/default`
    act(() => editorHandle!.setValue(""));
    act(() => editorHandle!.insertText("/"));

    expect(document.querySelector('[data-composer-item-id="slash:plan"]')).toBeNull();
    expect(document.querySelector('[data-composer-item-id="slash:default"]')).toBeNull();
    expect(
      document.querySelector('[data-composer-item-id="provider-slash-command:claudeAgent:compact"]'),
    ).not.toBeNull();
    const slashSkillOpt = document.querySelector<HTMLElement>(
      '[data-composer-item-id="skill:global:goat:review-pr"]',
    );
    expect(slashSkillOpt?.textContent).toContain("/skill:goat:review-pr");
    const slashBadge = slashSkillOpt?.querySelector<HTMLElement>("[data-skill-source-badge]");
    expect(slashBadge?.dataset.skillSourceBadge).toBe("goat");
    expect(slashBadge?.textContent?.trim()).toBe("GOAT");

    // Clicking `/status` clears the trigger, notifies onOpenStatusSheet, and renders the one-shot status sheet
    const statusOpt = document.querySelector<HTMLElement>('[data-composer-item-id="slash:status"]');
    expect(statusOpt).not.toBeNull();
    act(() => statusOpt!.click());
    expect(latestValue).toBe("");
    expect(openedStatuses).toEqual([
      {
        providerModel: "Codex · gpt-5.4",
        machine: "mac-studio",
        workspace: "feat/status · /repo/worktrees/feat-status",
        contextUsage: "25% used (50k / 200k tokens)",
      },
    ]);

    const statusSheet = host.querySelector<HTMLElement>('[data-composer-status-sheet="true"]');
    expect(statusSheet).not.toBeNull();
    expect(statusSheet?.textContent).toContain("Codex · gpt-5.4");
    expect(statusSheet?.textContent).toContain("mac-studio");
    expect(statusSheet?.textContent).toContain("feat/status · /repo/worktrees/feat-status");
    expect(statusSheet?.textContent).toContain("25% used (50k / 200k tokens)");

    // Dismissing via button closes the sheet
    const dismissBtn = statusSheet?.querySelector<HTMLButtonElement>('[data-composer-status-dismiss="true"]');
    expect(dismissBtn).not.toBeNull();
    act(() => dismissBtn!.click());
    expect(host.querySelector('[data-composer-status-sheet="true"]')).toBeNull();

    // Re-opening via `/stat` and pressing Escape in the composer editor (without focusing the sheet) closes it
    act(() => editorHandle!.insertText("/stat"));
    const statusOptAgain = document.querySelector<HTMLElement>('[data-composer-item-id="slash:status"]');
    expect(statusOptAgain).not.toBeNull();
    act(() => statusOptAgain!.click());
    expect(host.querySelector('[data-composer-status-sheet="true"]')).not.toBeNull();
    const editorEl = host.querySelector<HTMLElement>('[data-testid="composer-editor"]');
    expect(editorEl).not.toBeNull();
    act(() => {
      editorEl!.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    });
    expect(host.querySelector('[data-composer-status-sheet="true"]')).toBeNull();

    // Clicking `/compact` inserts `/compact ` into editor
    act(() => editorHandle!.insertText("/com"));
    const compactOpt = document.querySelector<HTMLElement>(
      '[data-composer-item-id="provider-slash-command:claudeAgent:compact"]',
    );
    expect(compactOpt).not.toBeNull();
    act(() => compactOpt!.click());
    expect(latestValue).toBe("/compact ");

    act(() => editorHandle!.setValue(""));
    act(() => editorHandle!.insertText("$repo"));
    const providerSkill = document.querySelector<HTMLElement>('[data-composer-item-id="skill:provider:repo-audit"]');
    expect(providerSkill).not.toBeNull();
    act(() => providerSkill!.click());
    expect(latestValue).toBe("$repo-audit ");

    act(() => editorHandle!.setValue(""));
    act(() => editorHandle!.insertText("$review"));
    const globalSkill = document.querySelector<HTMLElement>('[data-composer-item-id="skill:global:goat:review-pr"]');
    expect(globalSkill).not.toBeNull();
    await act(async () => { globalSkill!.click(); await Promise.resolve(); });
    expect(host.querySelector('[data-composer-chip="skill"]')).not.toBeNull();

    // Mid-prompt (`rangeStart > 0`) hides provider slash commands like `/compact` while keeping `/skill:` entries
    act(() => editorHandle!.setValue(""));
    act(() => editorHandle!.insertText("hello /"));
    expect(
      document.querySelector('[data-composer-item-id="provider-slash-command:claudeAgent:compact"]'),
    ).toBeNull();
    expect(
      document.querySelector('[data-composer-item-id="skill:global:goat:review-pr"]'),
    ).not.toBeNull();
  });

  it("merges providerSkills into non-empty catalogSkills and expands Other harnesses groups inline on empty $", () => {
    const catalogSkills = [
      {
        name: "workspace-lint",
        displayName: "Workspace Lint",
        source: "workspace" as const,
        path: "/repo/.agents/skills/workspace-lint/SKILL.md",
      },
      {
        name: "cxc-loop",
        displayName: "cxc-loop",
        source: "antigravity" as const,
        path: "/home/.antigravity/skills/cxc-loop/SKILL.md",
      },
      {
        name: "wrangler",
        displayName: "wrangler",
        source: "codex" as const,
        path: "/home/.codex/skills/wrangler/SKILL.md",
      },
      {
        name: "goat-discipline",
        displayName: "Development discipline",
        source: "builtIn" as const,
        path: "goat:builtin/goat-discipline",
      },
    ];

    const collapsed = buildSkillTriggerItems({
      globalSkills: [],
      catalogSkills,
      providerSkills: [
        makeProviderSkill({
          name: "runtime-plugin-skill",
          displayName: "Runtime Plugin Skill",
          scope: "user",
          path: "/home/.antigravity/plugins/demo/skills/runtime-plugin-skill/SKILL.md",
        }),
      ],
      disabledGlobalSkills: [],
      disabledBuiltInSkills: [],
      providerDriver: "antigravity",
      query: "",
    });
    expect(collapsed.some((i) => i.kind === "skill" && i.name === "runtime-plugin-skill")).toBe(true);
    expect(collapsed.map((i) => i.id)).toEqual([
      "skill:catalog:workspace:workspace-lint",
      "skill:catalog:antigravity:cxc-loop",
      "skill:catalog:antigravity:runtime-plugin-skill",
      "skill:builtin:goat-discipline",
      "skill-harness-group:codex",
    ]);

    const expanded = buildSkillTriggerItems({
      globalSkills: [],
      catalogSkills,
      disabledGlobalSkills: [],
      disabledBuiltInSkills: [],
      providerDriver: "antigravity",
      expandedOtherHarnesses: new Set(["codex"]),
      query: "",
    });
    expect(expanded.map((i) => i.id)).toEqual([
      "skill:catalog:workspace:workspace-lint",
      "skill:catalog:antigravity:cxc-loop",
      "skill:builtin:goat-discipline",
      "skill-harness-group:codex",
      "skill:catalog:codex:wrangler",
    ]);
  });
});
