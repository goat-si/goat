// @vitest-environment jsdom
import { act, createElement, useLayoutEffect, useState, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";
import {
  EnvironmentId,
  ProjectId,
  ProviderDriverKind,
  ProviderInstanceId,
  ThreadId,
  type ServerProvider,
  type ServerProviderSkill,
} from "@goat2/contracts";
import type { EnvironmentThreadShell } from "@goat2/client-runtime/state/models";
import type { ModelOption } from "../../lib/modelOptions";

vi.hoisted(() =>
  Object.assign(globalThis, {
    __DEV__: true,
    expo: {
      EventEmitter: class {
        readonly native = true;
      },
    },
  }),
);

vi.mock("react-native", () => ({
  Alert: { alert: vi.fn() },
  View: ({ children }: { children?: ReactNode }) => createElement("div", null, children),
  ScrollView: ({ children }: { children?: ReactNode }) => createElement("div", null, children),
  Pressable: ({
    children,
    onPress,
    accessibilityLabel,
  }: {
    children?: ReactNode;
    onPress?: () => void;
    accessibilityLabel?: string;
  }) =>
    createElement(
      "button",
      { type: "button", onClick: onPress, "aria-label": accessibilityLabel },
      children,
    ),
  StyleSheet: { hairlineWidth: 1 },
}));
vi.mock("expo-image", () => ({ Image: () => null }));
vi.mock("../../components/ui/AppText", () => ({
  AppText: ({ children }: { children?: ReactNode }) => createElement("span", null, children),
}));
vi.mock("../../components/ui/GlassSurface", () => ({
  GlassSurface: ({ children }: { children?: ReactNode }) => createElement("div", null, children),
}));
vi.mock("../../components/ui/AppSymbol", () => ({ SymbolView: () => null }));
vi.mock("../../components/ui/SurfaceUseIcons", () => ({
  BrowserUseIcon: () => null,
  ComputerUseIcon: () => null,
  PhoneUseIcon: () => null,
  SurfaceUseIcon: () => null,
}));
vi.mock("../../components/PierreEntryIcon", () => ({ PierreEntryIcon: () => null }));
vi.mock("../../components/ProviderIcon", () => ({ ProviderIcon: () => null }));
vi.mock("../pull-requests/pullRequestStatus", () => ({
  pullRequestStatus: () => ({ icon: "arrow.triangle.pull", tint: "accent-icon-subtle" }),
}));
vi.mock("expo", () => ({ requireNativeModule: vi.fn(), requireOptionalNativeModule: vi.fn() }));
vi.mock("expo-crypto", () => ({
  EncryptionKey: class {
    readonly native = true;
  },
  getRandomBytes: (length: number) => new Uint8Array(length),
  digest: async () => new Uint8Array(32),
  CryptoDigestAlgorithm: { SHA1: "SHA-1", SHA256: "SHA-256", SHA384: "SHA-384", SHA512: "SHA-512" },
}));
vi.mock("expo-secure-store", () => ({ AFTER_FIRST_UNLOCK: "afterFirstUnlock" }));
vi.mock("expo-constants", () => ({ default: {} }));
vi.mock("expo-modules-core", () => ({
  EventEmitter: class {
    readonly native = true;
  },
}));
vi.mock("@react-navigation/native", () => ({ useNavigation: vi.fn(() => ({ navigate: vi.fn() })) }));

vi.mock("@effect/atom-react", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@effect/atom-react")>();
  return {
    ...actual,
    useAtomRefresh: () => vi.fn(),
  };
});

const queryHarness = vi.hoisted(() => ({
  pathCalls: [] as Array<{ cwd: string | null; query: string | null }>,
  pathEntries: [] as Array<{ path: string; kind: "file" | "directory" }>,
  pathPending: false,
  pathError: null as string | null,
  pathRefresh: vi.fn(),
  threadSearchCalls: [] as Array<{ query: string }>,
  threadSearchPending: false,
  threadSearchFailed: false,
  computerUseAppsCalls: 0,
  computerUseApps: [] as Array<{ id: string; name: string }>,
  computerUseAppsError: null as string | null,
  capabilityError: null as string | null,
  capabilityStatus: { platform: "darwin" as const, running: true } as {
    platform: "darwin" | "linux" | "win32" | "other";
    running: boolean;
    failure?: string;
    display?: { capability: "available" | "partial" | "unavailable"; reason: string };
  },
  pullRequestSearchError: null as string | null,
  pullRequestSearchNoRepository: false,
}));

vi.mock("../../state/queries", () => ({
  useComposerPathSearch: (target: { cwd: string | null; query: string | null }) => {
    queryHarness.pathCalls.push({ cwd: target.cwd, query: target.query });
    return {
      entries: target.query === null ? [] : queryHarness.pathEntries,
      isPending: target.query !== null && queryHarness.pathPending,
      error: target.query === null ? null : queryHarness.pathError,
      refresh: queryHarness.pathRefresh,
    };
  },
  useThreadSearch: (_envs: unknown, query: string) => {
    if (query) queryHarness.threadSearchCalls.push({ query });
    return {
      matches: [],
      query,
      isPending: Boolean(query) && queryHarness.threadSearchPending,
      failed: Boolean(query) && queryHarness.threadSearchFailed,
    };
  },
  useComposerPullRequestSearch: () => ({
    entries: [],
    isPending: false,
    error: queryHarness.pullRequestSearchError,
    noRepository: queryHarness.pullRequestSearchNoRepository,
  }),
}));

vi.mock("../../state/use-composer-drafts", () => ({
  getComposerDraftSnapshot: vi.fn(() => ({ text: "", attachments: [], context: undefined })),
  useComposerDraftSelection: vi.fn(() => null),
  setComposerDraftContext: vi.fn(),
}));
vi.mock("../../lib/uuid", () => ({ uuidv4: () => "context-id" }));
vi.mock("../../state/server", () => ({
  serverEnvironment: {
    providersValueAtom: vi.fn(),
    refreshProviders: Symbol("refreshProviders"),
    computerUseApps: vi.fn(() => {
      queryHarness.computerUseAppsCalls += 1;
      return Symbol("computerUseApps");
    }),
  },
  environmentServerConfigsAtom: {},
}));
vi.mock("../../lib/useThreadContextHosts", () => ({ useThreadContextHosts: () => new Map() }));
vi.mock("../../state/query", () => ({
  useEnvironmentQuery: (atom: unknown) => ({
    data: atom ? { apps: queryHarness.computerUseApps } : null,
    error: atom ? queryHarness.computerUseAppsError : null,
    isPending: false,
  }),
}));
vi.mock("./useComposerCapabilityContext", () => ({
  useComposerCapabilityContext: () => ({
    interactionMode: "default",
    providerDrivers: ["codex"],
    mayRunUnattended: false,
    computerUse: queryHarness.capabilityError
      ? { error: queryHarness.capabilityError }
      : { enabled: true, status: queryHarness.capabilityStatus },
  }),
}));

import { ComposerCommandPopover, shouldShowComposerMenu } from "./ComposerCommandPopover";
import { __resetMobileMentionUsageStoreForTests } from "./mobileMentionUsageStore";
import { useComposerCommandMenu } from "./use-composer-command-menu";

const ENV_ID = EnvironmentId.make("env-1");
const PROJECT_ID = ProjectId.make("proj-1");

function makeSkill(
  name: string,
  overrides: Partial<ServerProviderSkill> = {},
): ServerProviderSkill {
  return {
    name,
    path: `/skills/${name}/SKILL.md`,
    enabled: true,
    ...overrides,
  };
}

function makeProvider(skills: ReadonlyArray<ServerProviderSkill>): ServerProvider {
  return {
    instanceId: ProviderInstanceId.make("codex"),
    driver: ProviderDriverKind.make("codex"),
    enabled: true,
    installed: true,
    status: "ready",
    auth: { status: "authenticated" },
    slashCommands: [],
    skills,
  } as unknown as ServerProvider;
}

function makeThreadShell(id: string, title: string, updatedAt = "2026-12-03T10:00:00Z"): EnvironmentThreadShell {
  return {
    environmentId: ENV_ID,
    id: ThreadId.make(id),
    projectId: PROJECT_ID,
    title,
    updatedAt,
    createdAt: updatedAt,
    archivedAt: null,
    lineage: { relationshipToParent: null },
  } as unknown as EnvironmentThreadShell;
}

function makeModelOption(slug: string, label: string): ModelOption {
  return {
    key: `codex:${slug}`,
    label,
    subtitle: "",
    providerKey: "codex",
    providerLabel: "Codex",
    providerDriver: "codex",
    isDefault: false,
    isLegacy: false,
    capabilities: null,
    selection: { instanceId: ProviderInstanceId.make("codex"), model: slug },
  };
}

beforeEach(() => {
  __resetMobileMentionUsageStoreForTests();
  queryHarness.pathCalls = [];
  queryHarness.pathEntries = [];
  queryHarness.pathPending = false;
  queryHarness.pathError = null;
  queryHarness.pathRefresh.mockClear();
  queryHarness.threadSearchCalls = [];
  queryHarness.threadSearchPending = false;
  queryHarness.threadSearchFailed = false;
  queryHarness.computerUseAppsCalls = 0;
  queryHarness.computerUseApps = [];
  queryHarness.computerUseAppsError = null;
  queryHarness.capabilityError = null;
  queryHarness.capabilityStatus = { platform: "darwin", running: true };
  queryHarness.pullRequestSearchError = null;
  queryHarness.pullRequestSearchNoRepository = false;
});

async function mountMenu(input: {
  readonly projectCwd?: string;
  readonly initialDraft: string;
  readonly provider?: ServerProvider | null;
  readonly providers?: ReadonlyArray<ServerProvider>;
  readonly threadShells?: ReadonlyArray<EnvironmentThreadShell>;
  readonly modelOptions?: ReadonlyArray<ModelOption>;
  readonly offersSideChat?: boolean;
  readonly onShowStatus?: () => void;
  readonly pullRequestProjectId?: ProjectId | null;
  readonly pullRequestRepositoryIdentity?: Parameters<
    typeof useComposerCommandMenu
  >[0]["pullRequestRepositoryIdentity"];
}) {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const state: {
    menu?: ReturnType<typeof useComposerCommandMenu>;
    draft: string;
    setDraft?: (next: string) => void;
  } = { draft: input.initialDraft };

  function Harness() {
    const [draft, setDraft] = useState(input.initialDraft);
    state.draft = draft;
    state.setDraft = setDraft;
    const allProviders = input.providers ?? (input.provider ? [input.provider] : []);
    const menu = useComposerCommandMenu({
      draftMessage: draft,
      ownerKey: "draft-parity",
      environmentId: ENV_ID,
      projectCwd: input.projectCwd ?? "/repo",
      ...(input.pullRequestProjectId !== undefined
        ? { pullRequestProjectId: input.pullRequestProjectId }
        : {}),
      ...(input.pullRequestRepositoryIdentity !== undefined
        ? { pullRequestRepositoryIdentity: input.pullRequestRepositoryIdentity }
        : {}),
      threadShells: input.threadShells ?? [],
      selectedProviderStatus: input.provider ?? null,
      serverConfig:
        input.providers && input.providers.length > 0
          ? ({
              providers: allProviders,
              settings: { disabledBuiltInSkills: [], enableCua: false },
              environment: { capabilities: {} },
            } as unknown as Parameters<typeof useComposerCommandMenu>[0]["serverConfig"])
          : null,
      hasThread: true,
      hasCompactableConversation: false,
      offersSideChat: input.offersSideChat ?? false,
      onChangeDraftMessage: setDraft,
      onOpenModelPicker: vi.fn(),
      ...(input.onShowStatus ? { onShowStatus: input.onShowStatus } : {}),
      modelOptions: input.modelOptions ?? [],
      modelProviders: allProviders,
    });
    useLayoutEffect(() => {
      state.menu = menu;
    });
    return createElement(
      "div",
      null,
      createElement("output", { "data-testid": "draft" }, draft),
      menu.trigger && shouldShowComposerMenu(menu)
        ? createElement(ComposerCommandPopover, {
            items: menu.items,
            triggerKind: menu.trigger.kind,
            query: menu.trigger.query,
            isLoading: menu.isLoading,
            error: menu.error,
            onSelect: menu.onSelect,
            onDismiss: menu.dismiss,
            onRetrySearch: menu.onRetrySearch,
          })
        : null,
    );
  }

  const container = document.createElement("div");
  const root = createRoot(container);
  await act(async () => root.render(createElement(Harness)));
  return {
    container,
    state,
    cleanup: async () => {
      await act(async () => root.unmount());
      vi.unstubAllGlobals();
    },
  };
}

describe("mobile composer trigger parity with GOAT 2 desktop ($ / @ / /)", () => {
  it("$ lists the host's skills for the thread's provider on codex and claude rows (GOAT 2 providers frame)", async () => {
    const notes = makeSkill("goat:team-notes", {
      displayName: "Team notes",
      path: "/data/skills/team-notes",
      scope: "goat",
    });
    const common = makeSkill("common", { path: "/home/me/.agents/skills/common", scope: "agents" });
    const loop = makeSkill("cxc-loop", {
      displayName: "cxc-loop",
      description: "Codex completion loop",
      path: "/home/me/.codex/skills/loop",
      scope: "codex",
    });
    const claudeOnly = makeSkill("claude-only", {
      path: "/home/me/.claude/skills/claude-only",
      scope: "claude",
    });
    // As the host sends them: own harness, shared, then the other harness.
    const codex = makeProvider([notes, loop, common, claudeOnly]);
    const claude = {
      ...makeProvider([notes, claudeOnly, common, loop]),
      instanceId: ProviderInstanceId.make("claudeAgent"),
      driver: ProviderDriverKind.make("claudeAgent"),
    } as ServerProvider;

    // Section and id of each row; every row also lists the shared GOAT and .agents skills.
    const rows = (mounted: Awaited<ReturnType<typeof mountMenu>>) =>
      mounted.state.menu?.items
        .map((item) => `${(item as { readonly section?: string }).section}|${item.id}`)
        .sort();
    const providers = [codex, claude];
    const onCodex = await mountMenu({ initialDraft: "$", provider: codex, providers });
    try {
      expect(rows(onCodex)).toEqual([
        "Built-in|skill:browser",
        "Built-in|skill:screen-code",
        "Codex|skill:cxc-loop",
        "Global & Workspace|skill:common",
        "Global & Workspace|skill:goat:team-notes",
        "Other harnesses|skill-harness-group:claude",
      ]);
      const claudeGroup = onCodex.state.menu?.items.find(
        (item) => item.id === "skill-harness-group:claude",
      );
      expect(claudeGroup).toMatchObject({ count: 1 });
      await act(async () => onCodex.state.setDraft?.("$loop"));
      await act(async () => onCodex.state.menu?.onSelectionChange({ start: 5, end: 5 }));
      const loop = onCodex.state.menu?.items.find((item) => item.id === "skill:cxc-loop");
      if (!loop) throw new Error("Expected cxc-loop for $loop");
      await act(async () => onCodex.state.menu?.onSelect(loop));
      expect(onCodex.state.draft).toBe("$cxc-loop ");
    } finally {
      await onCodex.cleanup();
    }

    const onClaude = await mountMenu({ initialDraft: "$", provider: claude, providers });
    try {
      expect(rows(onClaude)).toEqual([
        "Built-in|skill:browser",
        "Built-in|skill:screen-code",
        "Claude|skill:claude-only",
        "Global & Workspace|skill:common",
        "Global & Workspace|skill:goat:team-notes",
        "Other harnesses|skill-harness-group:codex",
      ]);
    } finally {
      await onClaude.cleanup();
    }

    // A Claude-only machine still finds the Codex skill the send path would resolve.
    const claudeAlone = await mountMenu({ initialDraft: "$", provider: claude, providers: [claude] });
    try {
      const codexGroup = claudeAlone.state.menu?.items.find(
        (item) => item.id === "skill-harness-group:codex",
      );
      expect(codexGroup).toMatchObject({ count: 1, label: "Codex" });
      await act(async () => claudeAlone.state.setDraft?.("$cxc"));
      await act(async () => claudeAlone.state.menu?.onSelectionChange({ start: 4, end: 4 }));
      expect(rows(claudeAlone)).toContain("Other harnesses|skill:cxc-loop");
    } finally {
      await claudeAlone.cleanup();
    }
  });

  it("$ triggers after '(' and rejects non-letter punctuation like '$!', matches multi-token & Hangul choseong, shows empty popover when no skills match, and swallows trailing space on insert", async () => {
    const provider = makeProvider([
      makeSkill("cxc-loop", {
        displayName: "cxc-loop",
        description: "Scoped HOTL completion loops",
        scope: "personal",
      }),
      makeSkill("memo-sync", {
        displayName: "메모 동기화",
        description: "Sync PDF RAG notes",
        scope: "goat",
      }),
    ]);

    // 1. Trigger after '(' matches desktop (`($cxc`), whereas `$!` does NOT trigger
    const paren = await mountMenu({ initialDraft: "use ($cxc", provider });
    try {
      expect(paren.state.menu?.trigger).toEqual({
        kind: "skill",
        query: "cxc",
        rangeStart: 5,
        rangeEnd: 9,
      });
      expect(paren.state.menu?.items[0]?.id).toBe("skill:cxc-loop");

      await act(async () => paren.state.setDraft?.("cost $!"));
      await act(async () => paren.state.menu?.onSelectionChange({ start: 7, end: 7 }));
      expect(paren.state.menu?.trigger).toBeNull();

      // 2. Hangul choseong query (`$ㅁㅁ`) matches `메모 동기화`
      await act(async () => paren.state.setDraft?.("$ㅁㅁ"));
      await act(async () => paren.state.menu?.onSelectionChange({ start: 3, end: 3 }));
      expect(paren.state.menu?.items.map((item) => item.id)).toContain("skill:memo-sync");

      // 3. Empty/no-match `$` still shows the popover with an empty message
      await act(async () => paren.state.setDraft?.("$zzzznotfound"));
      await act(async () => paren.state.menu?.onSelectionChange({ start: 13, end: 13 }));
      expect(shouldShowComposerMenu(paren.state.menu!)).toBe(true);
      expect(paren.container.textContent).toContain("No skills");

      // 4. Selecting a skill before an existing space swallows the extra space (no double space)
      await act(async () => paren.state.setDraft?.("run $cxc now"));
      await act(async () => paren.state.menu?.onSelectionChange({ start: 8, end: 8 }));
      const skillItem = paren.state.menu?.items.find((item) => item.id === "skill:cxc-loop");
      if (!skillItem) throw new Error("Expected cxc-loop skill");
      await act(async () => paren.state.menu?.onSelect(skillItem));
      expect(paren.state.draft).toBe("run $cxc-loop now");
      expect(paren.state.menu?.selection).toEqual({ start: 14, end: 14 });
    } finally {
      await paren.cleanup();
    }
  });

  it("@ bare opens Categories + Capabilities without fetching CUA apps or dumping models, supports @file: prefix narrowing, includes skills in unified @, and supports multi-token queries", async () => {
    const provider = makeProvider([
      makeSkill("cxc-loop", {
        displayName: "cxc-loop",
        description: "Scoped HOTL completion loops",
        scope: "personal",
      }),
    ]);
    queryHarness.pathEntries = [
      { path: "src/App.tsx", kind: "file" },
      { path: "src/cxcHelper.ts", kind: "file" },
    ];
    const threads = [makeThreadShell("t-pr", "PR 123 unified composer mentions")];
    const models = [makeModelOption("gpt-5.5", "GPT-5.5")];

    const mounted = await mountMenu({
      initialDraft: "@",
      provider,
      threadShells: threads,
      modelOptions: models,
    });
    try {
      // Bare @ must NOT fetch CUA apps and must NOT dump models
      expect(queryHarness.computerUseAppsCalls).toBe(0);
      expect(mounted.state.menu?.items.some((item) => item.type === "model")).toBe(false);
      // Bare @ shows Categories (`@skill:`, `@file:`, `@thread:`) alongside Capabilities
      const categoryIds = mounted.state.menu?.items
        .filter((item) => item.type === "category")
        .map((item) => item.id);
      expect(categoryIds).toContain("category:skill");
      expect(categoryIds).toContain("category:file");
      expect(categoryIds).toContain("category:thread");

      // Selecting `@file:` inserts prefix without trailing space and keeps menu open narrowed
      const fileCategory = mounted.state.menu?.items.find((item) => item.id === "category:file");
      if (!fileCategory) throw new Error("Expected category:file");
      await act(async () => mounted.state.menu?.onSelect(fileCategory));
      expect(mounted.state.draft).toBe("@file:");
      expect(mounted.state.menu?.selection).toEqual({ start: 6, end: 6 });
      expect(mounted.state.menu?.trigger).toEqual({
        kind: "path",
        query: "file:",
        rangeStart: 0,
        rangeEnd: 6,
      });

      // Typing `@file:app` passes stripped query "app" (not "file:app") to path search
      await act(async () => mounted.state.setDraft?.("@file:app"));
      await act(async () => mounted.state.menu?.onSelectionChange({ start: 9, end: 9 }));
      expect(queryHarness.pathCalls.at(-1)?.query).toBe("app");
      expect(mounted.state.menu?.items.every((item) => item.type === "path")).toBe(true);

      // Unified `@cx` includes Skills and inserts `$cxc-loop ` when picked
      await act(async () => mounted.state.setDraft?.("@cx"));
      await act(async () => mounted.state.menu?.onSelectionChange({ start: 3, end: 3 }));
      const skillItem = mounted.state.menu?.items.find((item) => item.id === "skill:cxc-loop");
      expect(skillItem).toBeDefined();
      await act(async () => mounted.state.menu?.onSelect(skillItem!));
      expect(mounted.state.draft).toBe("$cxc-loop ");

      // Multi-token `@pr 123` stays active across a space and finds the matching thread
      await act(async () => mounted.state.setDraft?.("see @pr 123"));
      await act(async () => mounted.state.menu?.onSelectionChange({ start: 11, end: 11 }));
      expect(mounted.state.menu?.trigger).toEqual({
        kind: "path",
        query: "pr 123",
        rangeStart: 4,
        rangeEnd: 11,
      });
      expect(mounted.state.menu?.items.some((item) => item.type === "thread")).toBe(true);
    } finally {
      await mounted.cleanup();
    }
  });

  it("isolates a file mention pick from the same relative path in another workspace", async () => {
    queryHarness.pathEntries = [{ path: "src/App.tsx", kind: "file" }];
    async function pathKey(projectCwd: string) {
      const mounted = await mountMenu({ initialDraft: "@file:app", projectCwd });
      try {
        const item = mounted.state.menu?.items.find((row) => row.type === "path");
        expect(item).toBeDefined();
        return item?.id;
      } finally {
        await mounted.cleanup();
      }
    }
    expect(await pathKey("/first")).not.toBe(await pathKey("/second"));
  });

  it("@ surfaces file search errors with Retry and supports dismissing the current trigger range", async () => {
    queryHarness.pathError = "Couldn't search files.";
    const mounted = await mountMenu({ initialDraft: "@foo" });
    try {
      expect(mounted.state.menu?.error).toContain("Couldn't search files.");
      expect(shouldShowComposerMenu(mounted.state.menu!)).toBe(true);
      const retryButton = mounted.container.querySelector<HTMLButtonElement>(
        'button[aria-label="Retry search"]',
      );
      expect(retryButton).not.toBeNull();
      await act(async () => retryButton!.click());
      expect(queryHarness.pathRefresh).toHaveBeenCalledOnce();

      // Dismissing via the popover button hides the trigger for the current range even while typing further
      const dismissButton = mounted.container.querySelector<HTMLButtonElement>(
        'button[aria-label="Dismiss suggestions"]',
      );
      expect(dismissButton).not.toBeNull();
      await act(async () => dismissButton!.click());
      expect(mounted.state.menu?.trigger).toBeNull();

      await act(async () => mounted.state.setDraft?.("@foobar"));
      await act(async () => mounted.state.menu?.onSelectionChange({ start: 7, end: 7 }));
      expect(mounted.state.menu?.trigger).toBeNull();

      // Starting a new trigger opens again
      await act(async () => mounted.state.setDraft?.("@foobar @baz"));
      await act(async () => mounted.state.menu?.onSelectionChange({ start: 12, end: 12 }));
      expect(mounted.state.menu?.trigger).toEqual({
        kind: "path",
        query: "baz",
        rangeStart: 8,
        rangeEnd: 12,
      });
    } finally {
      await mounted.cleanup();
    }
  });

  it("/ expands skills on '/sk' prefix with separate Commands and Skills sections, renders '/skill:<name>', swallows trailing space on insert, and shows empty state on no match", async () => {
    const provider = makeProvider([
      makeSkill("review", {
        displayName: "Review",
        description: "Review the current diff",
        scope: "repo",
      }),
    ]);

    const mounted = await mountMenu({
      initialDraft: "/sk",
      provider,
      offersSideChat: true,
    });
    try {
      // Typing `/sk` (prefix of "skill") surfaces skills formatted with `/skill:`
      const skillItem = mounted.state.menu?.items.find((item) => item.id === "skill:review");
      expect(skillItem).toBeDefined();
      expect(mounted.container.textContent).toContain("/skill:");
      expect(mounted.container.textContent).toContain("Skills");

      // Empty/no-match `/zzzz` still shows the popover with empty state copy
      await act(async () => mounted.state.setDraft?.("/zzzz"));
      await act(async () => mounted.state.menu?.onSelectionChange({ start: 5, end: 5 }));
      expect(shouldShowComposerMenu(mounted.state.menu!)).toBe(true);
      expect(mounted.container.textContent).toContain("No command");

      // Selecting `/side` before an existing space swallows the duplicate space
      await act(async () => mounted.state.setDraft?.("/si check this"));
      await act(async () => mounted.state.menu?.onSelectionChange({ start: 3, end: 3 }));
      const sideItem = mounted.state.menu?.items.find((item) => item.id === "cmd:side");
      if (!sideItem) throw new Error("Expected /side command");
      await act(async () => mounted.state.menu?.onSelect(sideItem));
      expect(mounted.state.draft).toBe("/side check this");
      expect(mounted.state.menu?.selection).toEqual({ start: 6, end: 6 });
    } finally {
      await mounted.cleanup();
    }
  });

  it("keeps the suggestion popover closed when typing @, $, or / inside inline code spans or fenced code blocks", async () => {
    const provider = makeProvider([
      makeSkill("cxc-dev", {
        displayName: "CXC Dev",
        description: "Development workflow",
        scope: "personal",
      }),
    ]);

    const mounted = await mountMenu({
      initialDraft: "run `foo $cxc",
      provider,
      offersSideChat: true,
    });
    try {
      expect(mounted.state.menu?.trigger).toBeNull();
      expect(shouldShowComposerMenu(mounted.state.menu!)).toBe(false);
      expect(mounted.container.textContent).not.toContain("CXC Dev");

      // Fenced code block suppresses @ and /
      const fenced = "```ts\n@app";
      await act(async () => mounted.state.setDraft?.(fenced));
      await act(async () =>
        mounted.state.menu?.onSelectionChange({ start: fenced.length, end: fenced.length }),
      );
      expect(mounted.state.menu?.trigger).toBeNull();
      expect(mounted.container.textContent).not.toContain("Apps");

      // Closing the inline code span allows the next trigger to open the popover
      const afterSpan = "run `code` $cxc";
      await act(async () => mounted.state.setDraft?.(afterSpan));
      await act(async () =>
        mounted.state.menu?.onSelectionChange({ start: afterSpan.length, end: afterSpan.length }),
      );
      expect(mounted.state.menu?.trigger).toEqual({
        kind: "skill",
        query: "cxc",
        rangeStart: 11,
        rangeEnd: 15,
      });
      expect(mounted.container.textContent).toContain("CXC Dev");
    } finally {
      await mounted.cleanup();
    }
  });

  it("offers /status in the slash menu, clears the trigger token on select, and invokes onShowStatus", async () => {
    const onShowStatus = vi.fn();
    const mounted = await mountMenu({
      initialDraft: "/stat",
      onShowStatus,
    });
    try {
      const statusItem = mounted.state.menu?.items.find((item) => item.id === "cmd:status");
      expect(statusItem).toBeDefined();
      expect(mounted.container.textContent).toContain("/status");
      await act(async () => mounted.state.menu?.onSelect(statusItem!));
      expect(onShowStatus).toHaveBeenCalledOnce();
      expect(mounted.state.draft).toBe("");
    } finally {
      await mounted.cleanup();
    }
  });

  it("groups other-harness skills into a collapsible accordion under Other harnesses and expands inline without dismissing", async () => {
    const codexProvider = makeProvider([
      makeSkill("codex-ship", {
        displayName: "Codex Ship",
        description: "Ship codex PR",
        scope: "personal",
      }),
      makeSkill("goat-shared", {
        displayName: "GOAT Shared",
        description: "Global skill",
        scope: "goat",
      }),
    ]);
    const claudeProvider = {
      ...makeProvider([
        makeSkill("claude-architect", {
          displayName: "Claude Architect",
          description: "Claude-only architecture review",
          scope: "personal",
        }),
        makeSkill("claude-refactor", {
          displayName: "Claude Refactor",
          description: "Claude-only refactor",
          scope: "personal",
        }),
      ]),
      instanceId: ProviderInstanceId.make("claudeAgent"),
      driver: ProviderDriverKind.make("claudeAgent"),
      displayName: "Claude",
    } as unknown as ServerProvider;

    const mounted = await mountMenu({
      initialDraft: "$",
      provider: codexProvider,
      providers: [codexProvider, claudeProvider],
    });
    try {
      // Zone 1 skills are directly visible; Zone 2 Claude skills start collapsed under an accordion row.
      expect(mounted.state.menu?.items.some((item) => item.id === "skill:codex-ship")).toBe(true);
      expect(mounted.state.menu?.items.some((item) => item.id === "skill:claude-architect")).toBe(
        false,
      );
      const accordionRow = mounted.state.menu?.items.find(
        (item) => item.id === "skill-harness-group:claude",
      );
      expect(accordionRow).toBeDefined();
      expect(mounted.container.textContent).toContain("Other harnesses");
      expect(mounted.container.textContent).toContain("Claude");

      // Clicking the accordion row expands Claude's skills inline without changing the draft or closing the menu.
      await act(async () => mounted.state.menu?.onSelect(accordionRow!));
      expect(mounted.state.draft).toBe("$");
      expect(mounted.state.menu?.trigger).not.toBeNull();
      const expandedSkill = mounted.state.menu?.items.find(
        (item) => item.id === "skill:claude-architect",
      );
      expect(expandedSkill).toBeDefined();
      expect(mounted.container.textContent).toContain("Claude Architect");

      // Clicking the accordion row again collapses it back.
      const expandedAccordionRow = mounted.state.menu?.items.find(
        (item) => item.id === "skill-harness-group:claude",
      );
      await act(async () => mounted.state.menu?.onSelect(expandedAccordionRow!));
      expect(mounted.state.menu?.items.some((item) => item.id === "skill:claude-architect")).toBe(
        false,
      );
    } finally {
      await mounted.cleanup();
    }
  });

  it("learns persistent mention picks and query latches so repeated queries rank the picked item first", async () => {
    const provider = makeProvider([
      makeSkill("alpha-check", {
        displayName: "Alpha Check",
        description: "Verify alpha builds",
        scope: "personal",
      }),
      makeSkill("zeta-check", {
        displayName: "Zeta Check",
        description: "Verify zeta builds",
        scope: "personal",
      }),
    ]);

    const first = await mountMenu({ initialDraft: "$check", provider });
    try {
      // Initially alphabetical tie-break puts Alpha Check ahead of Zeta Check.
      expect(first.state.menu?.items[0]?.id).toBe("skill:alpha-check");
      const zeta = first.state.menu?.items.find((item) => item.id === "skill:zeta-check");
      if (!zeta) throw new Error("Expected zeta-check skill");
      await act(async () => first.state.menu?.onSelect(zeta));
      expect(first.state.draft).toBe("$zeta-check ");
    } finally {
      await first.cleanup();
    }

    // Re-mounting a fresh menu instance for the same query ranks Zeta Check first via persisted latch/frecency.
    const second = await mountMenu({ initialDraft: "$check", provider });
    try {
      expect(second.state.menu?.items[0]?.id).toBe("skill:zeta-check");
    } finally {
      await second.cleanup();
    }
  });

  it("shows the owning host's CUA unavailability reason under @app: instead of an empty state", async () => {
    queryHarness.capabilityStatus = {
      platform: "other",
      running: false,
      failure: "computer use permissions are not available on this host",
      display: {
        capability: "unavailable",
        reason: "computer use permissions are not available on this host",
      },
    };
    const nonMac = await mountMenu({ initialDraft: "@app:" });
    try {
      expect(nonMac.state.menu?.items).toEqual([]);
      expect(nonMac.state.menu?.error).toBe(
        "computer use permissions are not available on this host",
      );
      expect(nonMac.container.textContent).toContain(
        "computer use permissions are not available on this host",
      );
      expect(nonMac.container.textContent).not.toContain("No matching mentions");
    } finally {
      await nonMac.cleanup();
    }

    queryHarness.capabilityStatus = { platform: "darwin", running: true };
    queryHarness.computerUseAppsError = "desktop apps listing is not available on this host";
    const appsUnavailable = await mountMenu({ initialDraft: "@app:" });
    try {
      expect(appsUnavailable.state.menu?.error).toBe(
        "desktop apps listing is not available on this host",
      );
      expect(appsUnavailable.container.textContent).toContain(
        "desktop apps listing is not available on this host",
      );
    } finally {
      await appsUnavailable.cleanup();
    }

    // Even when macOS permissions are partial and cached apps exist, a typed CUA apps error
    // suppresses selectable app rows and shows the host's unavailability reason.
    queryHarness.capabilityStatus = {
      platform: "darwin",
      running: false,
      display: {
        capability: "partial",
        reason: "Grant Screen Recording in System Settings.",
      },
    };
    queryHarness.computerUseApps = [{ id: "com.apple.Safari", name: "Safari" }];
    queryHarness.computerUseAppsError =
      "Computer use needs Accessibility and Screen Recording permission.";
    const degradedApps = await mountMenu({ initialDraft: "@app:" });
    try {
      expect(degradedApps.state.menu?.items).toEqual([]);
      expect(degradedApps.state.menu?.error).toBe(
        "Computer use needs Accessibility and Screen Recording permission.",
      );
      expect(degradedApps.container.textContent).toContain(
        "Computer use needs Accessibility and Screen Recording permission.",
      );
    } finally {
      await degradedApps.cleanup();
    }
  });

  it("distinguishes non-repository projects from PR lookup failures and no matching PRs in # search", async () => {
    const prTarget = {
      pullRequestProjectId: PROJECT_ID,
      pullRequestRepositoryIdentity: {
        displayName: "acme/app",
      } as NonNullable<Parameters<typeof useComposerCommandMenu>[0]["pullRequestRepositoryIdentity"]>,
    };
    queryHarness.pullRequestSearchNoRepository = true;
    const nonRepo = await mountMenu({ initialDraft: "#", ...prTarget });
    try {
      expect(nonRepo.state.menu?.error).toBe("Pull requests are unavailable for this project.");
      expect(nonRepo.container.textContent).toContain(
        "Pull requests are unavailable for this project.",
      );
    } finally {
      await nonRepo.cleanup();
    }

    queryHarness.pullRequestSearchNoRepository = false;
    queryHarness.pullRequestSearchError = "Forge authentication required";
    const lookupFailed = await mountMenu({ initialDraft: "#", ...prTarget });
    try {
      expect(lookupFailed.state.menu?.error).toBe("Forge authentication required");
      expect(lookupFailed.container.textContent).toContain("Forge authentication required");
    } finally {
      await lookupFailed.cleanup();
    }

    queryHarness.pullRequestSearchError = null;
    const emptyRepo = await mountMenu({ initialDraft: "#", ...prTarget });
    try {
      expect(emptyRepo.state.menu?.error).toBeNull();
      expect(emptyRepo.container.textContent).toContain("No matching pull requests.");
    } finally {
      await emptyRepo.cleanup();
    }
  });
});
