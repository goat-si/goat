import { describe, expect, it } from "vitest";
import type { CodexHookMetadata, CodexHooksListEntry } from "@goat2/contracts-rs";
import {
  buildCodexHooksListCommand,
  buildCodexHooksUpdateCommand,
  buildSelectedTrustUpdates,
  buildToggleEnabledUpdate,
  buildTrustAllUpdates,
  codexHookHandlerSummary,
  codexHookNeedsBanner,
  codexHookNeedsReview,
  codexHooksSnapshotSignature,
  groupCodexHooksBySource,
  hooksNeedingReview,
  readCodexHooksResult,
  summarizeCodexHooks,
} from "./codexHooks.ts";

function makeHook(overrides: Partial<CodexHookMetadata> = {}): CodexHookMetadata {
  return {
    hookId: "codex_hook_0123456789abcdef0123456789abcdef",
    eventName: "preToolUse",
    handlerType: "command",
    command: "echo check",
    async: false,
    timeoutSec: 30,
    sourcePath: "/repo/.codex/hooks.json",
    source: "project",
    displayOrder: 0,
    enabled: true,
    isManaged: false,
    currentHash: "decl1/content1",
    trustStatus: "untrusted",
    ...overrides,
  } as CodexHookMetadata;
}

describe("codexHooks helpers", () => {
  it("flags only non-managed untrusted or modified hooks for review and enabled ones for banner", () => {
    const untrusted = makeHook({ hookId: "h1", trustStatus: "untrusted", enabled: true });
    const modified = makeHook({ hookId: "h2", trustStatus: "modified", enabled: true });
    const disabledUntrusted = makeHook({ hookId: "h3", trustStatus: "untrusted", enabled: false });
    const trusted = makeHook({ hookId: "h4", trustStatus: "trusted", enabled: true });
    const managed = makeHook({ hookId: "h5", trustStatus: "untrusted", isManaged: true, enabled: true });

    expect(codexHookNeedsReview(untrusted)).toBe(true);
    expect(codexHookNeedsBanner(untrusted)).toBe(true);
    expect(codexHookNeedsReview(modified)).toBe(true);
    expect(codexHookNeedsBanner(modified)).toBe(true);
    expect(codexHookNeedsReview(disabledUntrusted)).toBe(true);
    expect(codexHookNeedsBanner(disabledUntrusted)).toBe(false);
    expect(codexHookNeedsReview(trusted)).toBe(false);
    expect(codexHookNeedsReview(managed)).toBe(false);
  });

  it("builds atomic Trust All batch pinning exact currentHash and excluding managed/trusted hooks", () => {
    const h1 = makeHook({ hookId: "h1", currentHash: "d1/c1", trustStatus: "untrusted" });
    const h2 = makeHook({ hookId: "h2", currentHash: "d2/c2", trustStatus: "modified" });
    const h3 = makeHook({ hookId: "h3", currentHash: "d3/c3", trustStatus: "trusted" });
    const h4 = makeHook({ hookId: "h4", currentHash: "d4/c4", trustStatus: "untrusted", isManaged: true });

    const all = buildTrustAllUpdates([h1, h2, h3, h4, h1]);
    expect(all).toEqual([
      { hookId: "h1", trustedHash: "d1/c1" },
      { hookId: "h2", trustedHash: "d2/c2" },
    ]);

    const selected = buildSelectedTrustUpdates([h1, h2, h3, h4], new Set(["h2", "h4"]));
    expect(selected).toEqual([{ hookId: "h2", trustedHash: "d2/c2" }]);
  });

  it("refuses toggle update for managed hooks and allows it for non-managed hooks", () => {
    const managed = makeHook({ hookId: "hm", isManaged: true });
    const userHook = makeHook({ hookId: "hu", isManaged: false });
    expect(buildToggleEnabledUpdate(managed, false)).toBeNull();
    expect(buildToggleEnabledUpdate(userHook, false)).toEqual({ hookId: "hu", enabled: false });
  });

  it("changes snapshot signature when a hook hash or trust state changes", () => {
    const h1 = makeHook({ hookId: "h1", currentHash: "a/1", trustStatus: "untrusted" });
    const h2 = makeHook({ hookId: "h2", currentHash: "b/1", trustStatus: "modified" });
    const sig1 = codexHooksSnapshotSignature([h1, h2]);
    const sigReordered = codexHooksSnapshotSignature([h2, h1]);
    const sigChanged = codexHooksSnapshotSignature([
      h1,
      makeHook({ hookId: "h2", currentHash: "b/2", trustStatus: "modified" }),
    ]);
    expect(sig1).toBe(sigReordered);
    expect(sig1).not.toBe(sigChanged);
  });

  it("groups hooks into projects, config, plugins, and other buckets and summarizes counts", () => {
    const entries: CodexHooksListEntry[] = [
      {
        cwd: "/repo",
        hooks: [
          makeHook({ hookId: "p1", source: "project", trustStatus: "untrusted" }),
          makeHook({ hookId: "u1", source: "user", trustStatus: "modified" }),
          makeHook({ hookId: "pl1", source: "plugin", trustStatus: "untrusted" }),
          makeHook({ hookId: "unk1", source: "unknown", trustStatus: "trusted" }),
        ],
        warnings: [],
        errors: [],
      },
    ];
    const grouped = groupCodexHooksBySource(entries);
    expect(grouped.projects.map((h) => h.hookId)).toEqual(["p1"]);
    expect(grouped.config.map((h) => h.hookId)).toEqual(["u1"]);
    expect(grouped.plugins.map((h) => h.hookId)).toEqual(["pl1"]);
    expect(grouped.other.map((h) => h.hookId)).toEqual(["unk1"]);

    const pending = hooksNeedingReview(entries, { enabledOnly: true });
    expect(summarizeCodexHooks(pending)).toEqual({
      total: 3,
      projects: 1,
      config: 1,
      plugins: 1,
      other: 0,
      modifiedCount: 1,
      untrustedCount: 2,
    });
  });

  it("formats handler summaries and builds list/update commands cleanly", () => {
    const mcpHook = makeHook({
      handlerType: "mcpTool",
      server: "github",
      tool: "check_pr",
    } as Partial<CodexHookMetadata>);
    expect(codexHookHandlerSummary(mcpHook)).toBe("github.check_pr");

    const listCmd = buildCodexHooksListCommand({
      threadId: "thr_1",
      forceRefresh: true,
      machine: { nodeId: "node-1", name: "Mac Studio" },
    });
    expect(listCmd).toEqual({
      type: "codex_hooks",
      request: { op: "list", threadId: "thr_1", forceRefresh: true },
      machine: { nodeId: "node-1", name: "Mac Studio" },
    });

    const updateCmd = buildCodexHooksUpdateCommand(
      { instanceId: "codex" },
      [{ hookId: "h1", trustedHash: "a/b" }],
    );
    expect(updateCmd).toEqual({
      type: "codex_hooks",
      request: {
        op: "update",
        instanceId: "codex",
        updates: [{ hookId: "h1", trustedHash: "a/b" }],
      },
    });

    expect(
      readCodexHooksResult({
        codexHooks: { status: "ok", bypassHookTrust: false, entries: [] },
      }),
    ).toEqual({ status: "ok", bypassHookTrust: false, entries: [] });
    expect(readCodexHooksResult({})).toBeNull();
  });
});
