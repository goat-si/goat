import type {
  CodexHookMetadata,
  CodexHooksListEntry,
  CodexHooksRequest,
  CodexHooksResult,
  CodexHooksStatus,
} from "@goat2/contracts-rs";

export interface FakeCodexHooksState {
  served: boolean;
  bypassHookTrust: boolean;
  nextUpdateStatus: CodexHooksStatus | null;
  entries: CodexHooksListEntry[];
}

export function createDefaultFakeCodexHooksState(): FakeCodexHooksState {
  return {
    served: false,
    bypassHookTrust: false,
    nextUpdateStatus: null,
    entries: [],
  };
}

export function seedDemoCodexHooksEntries(): CodexHooksListEntry[] {
  return [
    {
      cwd: "/Users/demo/workspace/goat",
      hooks: [
        {
          hookId: "codex_hook_demo_project_pre_tool_use_01",
          eventName: "preToolUse",
          handlerType: "command",
          command: "pnpm --filter @goat2/web lint:changed --staged",
          async: false,
          matcher: "Bash",
          timeoutSec: 30,
          statusMessage: "Verify lint before running shell tools",
          sourcePath: "/Users/demo/workspace/goat/.codex/hooks.json",
          source: "project",
          displayOrder: 0,
          enabled: true,
          isManaged: false,
          currentHash: "decl_proj_01/content_proj_01",
          trustStatus: "untrusted",
        },
        {
          hookId: "codex_hook_demo_project_stop_02",
          eventName: "stop",
          handlerType: "command",
          command: "scripts/notify-turn-complete.sh",
          async: true,
          timeoutSec: 15,
          sourcePath: "/Users/demo/workspace/goat/.codex/hooks.json",
          source: "project",
          displayOrder: 1,
          enabled: true,
          isManaged: false,
          currentHash: "decl_proj_02/content_proj_02",
          trustStatus: "untrusted",
        },
        {
          hookId: "codex_hook_demo_user_modified_03",
          eventName: "userPromptSubmit",
          handlerType: "command",
          command: "python3 ~/.codex/hooks/check_ticket_ref.py",
          async: false,
          timeoutSec: 10,
          sourcePath: "~/.codex/hooks.json",
          source: "user",
          displayOrder: 2,
          enabled: true,
          isManaged: false,
          currentHash: "decl_user_03/content_user_03_v2",
          trustStatus: "modified",
        },
        {
          hookId: "codex_hook_demo_plugin_trusted_04",
          eventName: "postToolUse",
          handlerType: "mcpTool",
          server: "linear",
          tool: "sync_issue_status",
          timeoutSec: 20,
          sourcePath: "~/.codex/plugins/linear/hooks.json",
          source: "plugin",
          pluginId: "linear-sync",
          displayOrder: 3,
          enabled: true,
          isManaged: false,
          currentHash: "decl_plug_04/content_plug_04",
          trustStatus: "trusted",
        },
        {
          hookId: "codex_hook_demo_managed_05",
          eventName: "preToolUse",
          handlerType: "command",
          command: "/opt/enterprise/audit-hook --strict",
          async: false,
          timeoutSec: 10,
          sourcePath: "/etc/codex/managed_hooks.json",
          source: "mdm",
          displayOrder: 4,
          enabled: true,
          isManaged: true,
          currentHash: "decl_mdm_05/content_mdm_05",
          trustStatus: "managed",
        },
      ],
      warnings: [],
      errors: [],
    },
  ];
}

function cloneEntries(entries: ReadonlyArray<CodexHooksListEntry>): CodexHooksListEntry[] {
  return entries.map((entry) => ({
    ...entry,
    hooks: entry.hooks.map((hook) => ({ ...hook })),
    warnings: [...entry.warnings],
    errors: entry.errors.map((err) => ({ ...err })),
  }));
}

export function runFakeCodexHooksOp(
  state: FakeCodexHooksState,
  request: CodexHooksRequest,
): { ok: true; result: CodexHooksResult } | { ok: false; code: "not_available" | "not_allowed"; message: string } {
  if (!state.served) {
    return {
      ok: false,
      code: "not_available",
      message: "Codex hooks are not available on the demo host.",
    };
  }
  if (request.op === "list") {
    return {
      ok: true,
      result: {
        status: "ok",
        bypassHookTrust: state.bypassHookTrust,
        entries: cloneEntries(state.entries),
      },
    };
  }

  if (state.nextUpdateStatus === "overridden" || state.nextUpdateStatus === "conflict") {
    const forced = state.nextUpdateStatus;
    state.nextUpdateStatus = null;
    if (forced === "conflict") {
      for (const entry of state.entries) {
        entry.hooks = entry.hooks.map((hook) =>
          hook.trustStatus === "untrusted"
            ? { ...hook, currentHash: `${hook.currentHash}_disk_v2`, trustStatus: "modified" }
            : hook,
        );
      }
    }
    return {
      ok: true,
      result: {
        status: forced,
        bypassHookTrust: state.bypassHookTrust,
        entries: cloneEntries(state.entries),
      },
    };
  }

  const byId = new Map<string, CodexHookMetadata>();
  for (const entry of state.entries) {
    for (const hook of entry.hooks) byId.set(hook.hookId, hook);
  }

  for (const upd of request.updates) {
    const target = byId.get(upd.hookId);
    if (!target) {
      return {
        ok: true,
        result: {
          status: "conflict",
          bypassHookTrust: state.bypassHookTrust,
          entries: cloneEntries(state.entries),
        },
      };
    }
    if (target.isManaged) {
      return {
        ok: false,
        code: "not_allowed",
        message: "Managed Codex hooks cannot be modified.",
      };
    }
    if (upd.trustedHash !== undefined && upd.trustedHash !== target.currentHash) {
      return {
        ok: true,
        result: {
          status: "conflict",
          bypassHookTrust: state.bypassHookTrust,
          entries: cloneEntries(state.entries),
        },
      };
    }
  }

  for (const upd of request.updates) {
    const target = byId.get(upd.hookId);
    if (!target) continue;
    if (upd.trustedHash !== undefined) target.trustStatus = "trusted";
    if (upd.enabled !== undefined) target.enabled = upd.enabled;
  }

  return {
    ok: true,
    result: {
      status: "ok",
      bypassHookTrust: state.bypassHookTrust,
      entries: cloneEntries(state.entries),
    },
  };
}
