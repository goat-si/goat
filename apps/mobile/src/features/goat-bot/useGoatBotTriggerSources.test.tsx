// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";

// The bot's machine with its model's skills and commands, a second machine, and their threads.
const state = vi.hoisted(() => {
  const shell = (id: string, environmentId: string, extra: Record<string, unknown> = {}) => ({
    id,
    environmentId,
    title: `Thread ${id}`,
    updatedAt: "2026-12-01T00:00:00Z",
    archivedAt: null,
    deletedAt: null,
    lineage: { relationshipToParent: null },
    source: {},
    ...extra,
  });
  const mbpConfig = {
    providers: [
      {
        instanceId: "claude",
        driver: "claudeAgent",
        skills: [{ name: "dev-design", path: "/s/dev-design", enabled: true }],
        slashCommands: [{ name: "review" }],
      },
      {
        instanceId: "codex",
        driver: "codex",
        skills: [{ name: "other-only", path: "/s/other", enabled: true }],
        slashCommands: [],
      },
    ],
    settings: { enableCua: false, disabledBuiltInSkills: [] },
    environment: { capabilities: {} },
  };
  const baseShells = [
    shell("bot-chat", "mbp"),
    shell("main", "mbp", { updatedAt: "2026-12-02T00:00:00Z" }),
    shell("old", "mbp", { archivedAt: "2026-11-01T00:00:00Z" }),
    shell("deleted", "mbp", { deletedAt: "2026-12-03T00:00:00Z" }),
    shell("child", "mbp", { lineage: { relationshipToParent: "subagent" } }),
    shell("far", "studio", { updatedAt: "2026-12-01T00:00:00Z" }),
  ];
  const emptyShells: typeof baseShells = [];
  const environments = [
    { environmentId: "mbp", label: "MacBook Pro" },
    { environmentId: "studio", label: "Mac Studio" },
  ];
  return {
    threadsRead: [] as boolean[],
    shell,
    mbpConfig,
    baseShells,
    emptyShells,
    activeShells: baseShells,
    environments,
  };
});
vi.mock("../../state/entities", () => ({
  useEnvironmentServerConfig: (environmentId: string | null) =>
    environmentId === "mbp" ? state.mbpConfig : null,
  useQuietThreadShells: (enabled: boolean) => {
    state.threadsRead.push(enabled);
    return enabled ? state.activeShells : state.emptyShells;
  },
}));
vi.mock("../../state/environments", () => ({
  useEnvironments: () => ({
    environments: state.environments,
  }),
}));

import type { GoatBotTriggerSources } from "./goatBotComposerTriggers";
import { useGoatBotTriggerSources } from "./useGoatBotTriggerSources";

async function read(input: Parameters<typeof useGoatBotTriggerSources>[0]) {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  let result: GoatBotTriggerSources | null | undefined;
  function Probe() {
    result = useGoatBotTriggerSources(input);
    return null;
  }
  const root = createRoot(document.createElement("div"));
  await act(async () => root.render(<Probe />));
  await act(async () => root.unmount());
  return result;
}

it("offers the bot model's skills and commands, every machine, and other threads only once @ is typed", async () => {
  const base = {
    environmentId: "mbp" as never,
    chatThreadId: "bot-chat",
    providerInstanceId: "claude",
  };
  const idle = await read({ ...base, text: "hello" });
  expect(state.threadsRead.at(-1)).toBe(false);
  expect(idle?.threads).toEqual([]);
  expect(idle?.skills.map((skill) => skill.name)).toContain("dev-design");
  expect(idle?.skills.map((skill) => skill.name)).not.toContain("other-only");
  expect(idle?.providerCommands.map((command) => command.name)).toEqual(["review"]);
  expect(idle?.machines.map((machine) => machine.label)).toEqual(["MacBook Pro", "Mac Studio"]);

  const mention = await read({ ...base, text: "ask @" });
  expect(state.threadsRead.at(-1)).toBe(true);
  // Not the chat itself, nothing archived, no subagents; another machine's thread says where it is.
  expect(mention?.threads.map((thread) => [thread.threadId, thread.machine])).toEqual([
    ["main", null],
    ["far", "Mac Studio"],
  ]);
});

it("falls back to every provider's skills when the bot's model is unknown, and offers nothing without a machine", async () => {
  const unknown = await read({
    environmentId: "mbp" as never,
    chatThreadId: null,
    providerInstanceId: null,
    text: "$",
  });
  expect(unknown?.skills.map((skill) => skill.name)).toEqual(["dev-design", "other-only"]);
  expect(unknown?.providerCommands).toEqual([]);
  expect(
    await read({ environmentId: null, chatThreadId: null, providerInstanceId: null, text: "$" }),
  ).toBeNull();
});

it("filters soft-deleted threads, resolves relayed remoteMachine labels, pre-sorts threads by recency, and memoizes across keystrokes (P2-9)", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  state.activeShells = [
    state.shell("bot-chat", "mbp"),
    state.shell("older", "mbp", { updatedAt: "2026-12-01T00:00:00Z" }),
    state.shell("deleted", "mbp", { deletedAt: "2026-12-04T00:00:00Z" }),
    state.shell("goat2-remote:peer-1:relayed", "mbp", {
      updatedAt: "2026-12-05T00:00:00Z",
      source: { remoteMachine: { nodeId: "peer-1", name: "Mac Mini" } },
    }),
    state.shell("far", "studio", { updatedAt: "2026-12-03T00:00:00Z" }),
  ];
  try {
    const snapshots: Array<GoatBotTriggerSources | null> = [];
    function Probe(props: { readonly text: string }) {
      snapshots.push(
        useGoatBotTriggerSources({
          environmentId: "mbp" as never,
          chatThreadId: "bot-chat",
          providerInstanceId: "claude",
          text: props.text,
        }),
      );
      return null;
    }
    const root = createRoot(document.createElement("div"));
    await act(async () => root.render(<Probe text="ask @" />));
    await act(async () => root.render(<Probe text="ask @m" />));
    await act(async () => root.unmount());

    expect(snapshots).toHaveLength(2);
    const [first, second] = snapshots;
    expect(first).not.toBeNull();
    expect(second).not.toBeNull();
    // Soft-deleted omitted; relayed thread keeps remoteMachine.name; sorted newest-first with updatedAtMs.
    expect(
      first?.threads.map((thread) => [thread.threadId, thread.machine, thread.updatedAtMs]),
    ).toEqual([
      ["goat2-remote:peer-1:relayed", "Mac Mini", Date.parse("2026-12-05T00:00:00Z")],
      ["far", "Mac Studio", Date.parse("2026-12-03T00:00:00Z")],
      ["older", null, Date.parse("2026-12-01T00:00:00Z")],
    ]);
    expect(first?.threadsSortedByRecency).toBe(true);
    // Memoized references stay identical across keystrokes after "@".
    expect(second).toBe(first);
    expect(second?.skills).toBe(first?.skills);
    expect(second?.providerCommands).toBe(first?.providerCommands);
    expect(second?.machines).toBe(first?.machines);
    expect(second?.threads).toBe(first?.threads);
  } finally {
    state.activeShells = state.baseShells;
  }
});
