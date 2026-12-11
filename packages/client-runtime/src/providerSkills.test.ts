import {
  BUILTIN_SKILL_SCOPE,
  EnvironmentId,
  GOAT_SKILL_SCOPE,
  ProjectId,
  ProviderDriverKind,
  ProviderInstanceId,
  type ServerProvider,
} from "@goat2/contracts";
import * as Cause from "effect/Cause";
import { AsyncResult, Atom, AtomRegistry } from "effect/reactivity";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";

import {
  createProviderWorkspaceSnapshotRefreshAtomFamily,
  getProviderSkillsForSlashMenu,
  hasCompleteProviderWorkspaceSnapshot,
  isProviderWorkspaceSnapshotScanning,
  resolveProviderSkillsForCwd,
  resolveProviderSkillSourceKind,
  resolveProviderSlashCommandsForCwd,
  resolveProvidersForCwd,
  withBuiltInProviderSkills,
} from "./providerSkills.ts";

const provider = {
  instanceId: ProviderInstanceId.make("codex"),
  driver: ProviderDriverKind.make("codex"),
  enabled: true,
  installed: true,
  version: "1.0.0",
  status: "ready",
  auth: { status: "authenticated" },
  checkedAt: "2026-01-01T00:00:00.000Z",
  models: [],
  slashCommands: [{ name: "global" }],
  skills: [{ name: "global", path: "/global/SKILL.md", enabled: true }],
  workspaceSnapshots: [
    {
      cwd: "/workspace/project-a",
      checkedAt: "2026-01-01T00:01:00.000Z",
      slashCommands: [{ name: "project" }],
      skills: [{ name: "project", path: "/workspace/project-a/SKILL.md", enabled: true }],
    },
  ],
} satisfies ServerProvider;

describe("getProviderSkillsForSlashMenu", () => {
  it("shows one row when enabled skills share a name", () => {
    const skills = [
      {
        name: "babysit-pr",
        path: "/Users/matt/.codex/skills/babysit-pr/SKILL.md",
        enabled: true,
      },
      {
        name: "browser",
        path: "/Users/matt/.agents/skills/browser/SKILL.md",
        enabled: true,
      },
      {
        name: "babysit-pr",
        path: "/Users/matt/.agents/skills/babysit-pr/SKILL.md",
        enabled: true,
      },
    ];

    expect(getProviderSkillsForSlashMenu(skills, true).map((skill) => skill.name)).toEqual([
      "babysit-pr",
      "browser",
    ]);
  });

  it("keeps an enabled skill when a disabled duplicate appears first", () => {
    const enabledSkill = {
      name: "babysit-pr",
      path: "/Users/matt/.agents/skills/babysit-pr/SKILL.md",
      enabled: true,
    };
    const skills = [
      {
        name: "babysit-pr",
        path: "/Users/matt/.codex/skills/babysit-pr/SKILL.md",
        enabled: false,
      },
      enabledSkill,
    ];

    expect(getProviderSkillsForSlashMenu(skills, true)).toEqual([enabledSkill]);
  });
});

describe("workspace provider snapshots", () => {
  it("uses the cwd snapshot after a provider session has populated it", () => {
    expect(resolveProviderSkillsForCwd(provider, "/workspace/project-a")).toEqual([
      { name: "project", path: "/workspace/project-a/SKILL.md", enabled: true },
    ]);
    expect(resolveProviderSlashCommandsForCwd(provider, "/workspace/project-a")).toEqual([
      { name: "project" },
    ]);
  });

  it("keeps the machine snapshot before this cwd has a provider snapshot", () => {
    expect(resolveProviderSkillsForCwd(provider, "/workspace/project-b")).toEqual(provider.skills);
    expect(resolveProviderSlashCommandsForCwd(provider, null)).toEqual(provider.slashCommands);
  });

  it("uses partial workspace skills and commands while keeping discovery retryable", () => {
    const partial = {
      ...provider,
      workspaceSnapshots: provider.workspaceSnapshots.map((snapshot) => ({
        ...snapshot,
        slashCommands: [{ name: "compact" }],
        slashCommandsPending: true,
      })),
    } satisfies ServerProvider;
    expect(resolveProviderSkillsForCwd(partial, "/workspace/project-a")).toEqual(
      provider.workspaceSnapshots[0]?.skills,
    );
    expect(resolveProviderSlashCommandsForCwd(partial, "/workspace/project-a")).toEqual([
      { name: "compact" },
    ]);
    expect(hasCompleteProviderWorkspaceSnapshot(partial, "/workspace/project-a")).toBe(false);
    expect(hasCompleteProviderWorkspaceSnapshot(provider, "/workspace/project-a")).toBe(true);
    expect(hasCompleteProviderWorkspaceSnapshot(provider, "/workspace/project-b")).toBe(false);
    expect(hasCompleteProviderWorkspaceSnapshot(undefined, "/workspace/project-a")).toBe(false);
    expect(hasCompleteProviderWorkspaceSnapshot(provider, null)).toBe(false);
  });

  it("lists a project's own models only for that project", () => {
    const projectModel = {
      slug: "uni/medium-gpt",
      name: "Medium GPT",
      isCustom: false,
      capabilities: null,
    } satisfies ServerProvider["models"][number];
    const withProjectModels = {
      ...provider,
      workspaceSnapshots: provider.workspaceSnapshots.map((snapshot) => ({
        ...snapshot,
        models: [projectModel],
      })),
    } satisfies ServerProvider;
    const providers = [provider, withProjectModels];

    expect(resolveProvidersForCwd(providers, "/workspace/project-a").map((p) => p.models)).toEqual([
      [],
      [projectModel],
    ]);
    expect(resolveProvidersForCwd(providers, "/workspace/project-a")[0]).toBe(provider);
    expect(resolveProvidersForCwd(providers, "/workspace/project-b")).toBe(providers);
  });

  it("rebuilds a project's catalog from the machine models and the project's differences", () => {
    const model = (slug: string, name = slug) =>
      ({
        slug,
        name,
        isCustom: false,
        capabilities: null,
      }) satisfies ServerProvider["models"][number];
    const withDifferences = {
      ...provider,
      models: [model("a"), model("b"), model("c")],
      workspaceSnapshots: provider.workspaceSnapshots.map((snapshot) => ({
        ...snapshot,
        models: [model("b", "B for this project"), model("d")],
        removedModels: ["c"],
      })),
    } satisfies ServerProvider;

    const [resolved] = resolveProvidersForCwd([withDifferences], "/workspace/project-a");
    expect(resolved?.models).toEqual([model("a"), model("b", "B for this project"), model("d")]);
    // Pickers memoize on the catalog, so an unchanged snapshot keeps its array.
    expect(resolveProvidersForCwd([withDifferences], "/workspace/project-a")[0]?.models).toBe(
      resolved?.models,
    );
  });
});

describe.each(["codex", "fx"])("built-in skills in the skill menu (%s)", (driver) => {
  const localProvider = { driver: ProviderDriverKind.make(driver) };
  const on = { enableCua: true, disabledBuiltInSkills: [] };
  const names = (skills: ReadonlyArray<{ name: string }>) => skills.map((skill) => skill.name);

  it("a local provider with computer use on lists computer-use, browser and screen-code", () => {
    const listed = withBuiltInProviderSkills([], localProvider, on);
    expect(listed).toMatchObject([
      { name: "computer-use", scope: "builtin", enabled: true },
      { name: "browser", scope: "builtin", enabled: true },
      { name: "screen-code", scope: "builtin", enabled: true },
    ]);
    expect(getProviderSkillsForSlashMenu(listed, true).map((skill) => skill.name)).toEqual([
      "computer-use",
      "browser",
      "screen-code",
    ]);
  });

  it("a local provider with computer use off still lists browser and screen-code", () => {
    expect(
      names(withBuiltInProviderSkills([], localProvider, { ...on, enableCua: false })),
    ).toEqual(["browser", "screen-code"]);
  });

  it("a cloud provider lists neither screen skill", () => {
    expect(withBuiltInProviderSkills([], { driver: ProviderDriverKind.make("muse") }, on)).toEqual(
      [],
    );
  });

  it("keeps a skill switched off in Settings out of the menu", () => {
    const listed = withBuiltInProviderSkills([], localProvider, {
      ...on,
      disabledBuiltInSkills: ["computer-use"],
    });
    expect(names(getProviderSkillsForSlashMenu(listed, true))).toEqual(["browser", "screen-code"]);
  });

  it("lets a skill the person wrote with the same name win", () => {
    const own = {
      name: "computer-use",
      path: "/home/me/.agents/skills/computer-use",
      enabled: true,
    };
    const menu = getProviderSkillsForSlashMenu(
      withBuiltInProviderSkills([own], localProvider, on),
      true,
    );
    expect(names(menu)).toEqual(["computer-use", "browser", "screen-code"]);
    expect(menu[0]?.path).toBe(own.path);
    // Many people already keep a skill called browser; theirs stays the one the menu offers.
    const ownBrowser = { name: "browser", path: "/home/me/.agents/skills/browser", enabled: true };
    const withOwnBrowser = getProviderSkillsForSlashMenu(
      withBuiltInProviderSkills([ownBrowser], localProvider, on),
      true,
    );
    expect(withOwnBrowser.find((skill) => skill.name === "browser")?.path).toBe(ownBrowser.path);
  });
});

describe("GOAT skills", () => {
  const goatSkill = {
    name: "goat:review",
    path: "/home/me/.goat/skills/review/SKILL.md",
    scope: "goat",
    enabled: true,
  };

  it("shows a GOAT skill as GOAT even when its path looks like a plugin", () => {
    expect(resolveProviderSkillSourceKind(goatSkill)).toBe("goat");
    expect(
      resolveProviderSkillSourceKind({
        ...goatSkill,
        path: "/home/me/.goat/.codex/plugins/x/skills/review/SKILL.md",
      }),
    ).toBe("goat");
    expect(resolveProviderSkillSourceKind({ ...goatSkill, scope: "user" })).toBe("personal");
  });

  it("reads the contract's GOAT and built-in skill scopes (@goat2/client keeps its own copies)", () => {
    const path = "/home/me/skills/x/SKILL.md";
    expect(resolveProviderSkillSourceKind({ path, scope: GOAT_SKILL_SCOPE })).toBe("goat");
    expect(resolveProviderSkillSourceKind({ path, scope: BUILTIN_SKILL_SCOPE })).toBe("builtin");
  });

  it("drops a provider's own skill in the goat: namespace and keeps GOAT's", () => {
    const pluginNamed = {
      name: "goat:review",
      path: "/home/me/.claude/plugins/goat/skills/review/SKILL.md",
      scope: "user",
      enabled: true,
    };
    const codex = { driver: ProviderDriverKind.make("codex") };
    const settings = { enableCua: false, disabledBuiltInSkills: [] };
    expect(withBuiltInProviderSkills([pluginNamed], codex, settings)).not.toContainEqual(
      pluginNamed,
    );
    expect(withBuiltInProviderSkills([pluginNamed, goatSkill], null, null)).toEqual([goatSkill]);
  });
});

describe("provider workspace snapshot refresh atom", () => {
  afterEach(() => {
    vi.useRealTimers();
  });

  const cwd = "/workspace/project-a";
  const environmentId = EnvironmentId.make("env");
  const withSnapshot = (
    checkedAt: string,
    slashCommandsPending?: boolean,
  ): ReadonlyArray<ServerProvider> => [
    {
      ...provider,
      workspaceSnapshots: [
        {
          ...provider.workspaceSnapshots[0]!,
          checkedAt,
          ...(slashCommandsPending ? { slashCommandsPending } : {}),
        },
      ],
    },
  ];
  const noSnapshot: ReadonlyArray<ServerProvider> = [{ ...provider, workspaceSnapshots: [] }];

  type Response = () =>
    | ReadonlyArray<ServerProvider>
    | null
    | Promise<ReadonlyArray<ServerProvider> | null>;

  function setup(initialProviders: ReadonlyArray<ServerProvider>, initialResponses?: Response[]) {
    const providersAtom = Atom.make<ReadonlyArray<ServerProvider> | null>(initialProviders);
    const responses: Response[] = [...(initialResponses ?? [])];
    const run = vi.fn(async () => {
      const providers = await (responses.shift() ?? (() => null))();
      return providers === null
        ? AsyncResult.failure<{ providers: ReadonlyArray<ServerProvider> }, string>(
            Cause.fail("offline"),
          )
        : AsyncResult.success({ providers });
    });
    const family = createProviderWorkspaceSnapshotRefreshAtomFamily({
      providers: () => providersAtom,
      refreshProviders: { label: "refresh", run },
    });
    const registry = AtomRegistry.make();
    const atom = family({ environmentId, instanceId: provider.instanceId, cwd });
    const unmount = registry.mount(atom);
    return { registry, atom, family, providersAtom, responses, run, unmount };
  }

  it("scans a missing snapshot once and skips a repeat inside the TTL", async () => {
    vi.useFakeTimers({ now: Date.parse("2026-01-01T00:00:00.000Z") });
    const { registry, atom, family, responses, run, unmount } = setup(noSnapshot);
    // A second composer on the same target shares the scan.
    registry.mount(family({ environmentId, instanceId: provider.instanceId, cwd }))();
    expect(run).toHaveBeenCalledTimes(1);
    expect(run).toHaveBeenCalledWith(expect.anything(), {
      environmentId,
      input: { instanceId: provider.instanceId, cwd },
    });
    responses.push(() => withSnapshot("2026-01-01T00:00:00.000Z"));
    await vi.advanceTimersByTimeAsync(0);
    registry.refresh(atom);
    expect(run).toHaveBeenCalledTimes(1);
    unmount();
  });

  it.each(["already expired", "expires during discovery"])(
    "retries an unchanged catalog that %s after the short cooldown",
    async (expiry) => {
      const start = Date.parse("2026-01-01T00:05:00.000Z");
      vi.useFakeTimers({ now: expiry === "expires during discovery" ? start - 1 : start });
      const stale = withSnapshot("2026-01-01T00:00:00.000Z");
      const { registry, atom, responses, run, unmount } = setup(
        expiry === "expires during discovery"
          ? withSnapshot("2026-01-01T00:00:00.000Z", true)
          : stale,
        [
          () => {
            if (expiry === "expires during discovery") vi.setSystemTime(start + 1);
            return stale;
          },
        ],
      );
      await vi.advanceTimersByTimeAsync(0);
      await vi.advanceTimersByTimeAsync(9_999);
      registry.refresh(atom);
      expect(run).toHaveBeenCalledTimes(1);
      responses.push(() => withSnapshot("2026-01-01T00:05:10.000Z"));
      await vi.advanceTimersByTimeAsync(1);
      registry.refresh(atom);
      expect(run).toHaveBeenCalledTimes(2);
      unmount();
    },
  );

  it("retries immediately when a rescan revision invalidates an in-flight workspace reply", async () => {
    vi.useFakeTimers({ now: Date.parse("2026-01-01T00:01:01.000Z") });
    const first = Promise.withResolvers<ReadonlyArray<ServerProvider>>();
    const { registry, providersAtom, responses, run, unmount } = setup(noSnapshot, [
      () => first.promise,
    ]);
    try {
      registry.set(providersAtom, [
        { ...noSnapshot[0]!, workspaceRescannedAt: "2026-01-01T00:01:00.000Z" },
      ]);
      responses.push(() => withSnapshot("2026-01-01T00:01:01.000Z"));
      first.resolve(withSnapshot("2026-01-01T00:00:30.000Z"));
      await vi.advanceTimersByTimeAsync(0);
      expect(run).toHaveBeenCalledTimes(2);
    } finally {
      unmount();
      registry.dispose();
    }
  });

  it.each(["recovers", "stops after three discarded replies"])(
    "%s when the initial cwd reply belongs to an older catalog digest",
    async (expected) => {
      vi.useFakeTimers({ now: Date.parse("2026-01-01T00:01:01.000Z") });
      const initial = { ...provider, catalogDigest: "A", workspaceSnapshots: [] };
      const current = { ...initial, catalogDigest: "B" };
      const oldReply = { ...provider, catalogDigest: "A" };
      const nextReply = { ...provider, catalogDigest: "B" };
      const first = Promise.withResolvers<ReadonlyArray<ServerProvider>>();
      const { registry, atom, providersAtom, run, unmount } = setup(
        [initial],
        [
          () => first.promise,
          () => {
            if (expected === "recovers") {
              registry.set(providersAtom, [nextReply]);
              return [nextReply];
            }
            return [oldReply];
          },
          () => [oldReply],
        ],
      );
      try {
        registry.set(providersAtom, [current]);
        first.resolve([oldReply]);
        await vi.advanceTimersByTimeAsync(9_999);
        expect(run).toHaveBeenCalledTimes(1);
        expect(registry.get(providersAtom)?.[0]?.workspaceSnapshots).toEqual([]);

        await vi.advanceTimersByTimeAsync(1);
        expect(run).toHaveBeenCalledTimes(2);
        if (expected === "recovers") {
          expect(registry.get(providersAtom)?.[0]?.workspaceSnapshots).toEqual(
            nextReply.workspaceSnapshots,
          );
          await vi.advanceTimersByTimeAsync(20_000);
          expect(run).toHaveBeenCalledTimes(2);
        } else {
          await vi.advanceTimersByTimeAsync(30_000);
          expect(run).toHaveBeenCalledTimes(3);
          expect(isProviderWorkspaceSnapshotScanning(registry.get(atom))).toBe(false);
        }
      } finally {
        unmount();
        registry.dispose();
      }
    },
  );

  it("restarts an exhausted cwd refresh when the digest changes while the snapshot stays absent", async () => {
    vi.useFakeTimers({ now: Date.parse("2026-01-01T00:01:01.000Z") });
    const initial = { ...provider, catalogDigest: "A", workspaceSnapshots: [] };
    const { registry, providersAtom, run, unmount } = setup([initial]);
    try {
      await vi.advanceTimersByTimeAsync(30_000);
      expect(run).toHaveBeenCalledTimes(3);
      registry.set(providersAtom, [{ ...initial, status: "warning" }]);
      await vi.advanceTimersByTimeAsync(10_000);
      expect(run).toHaveBeenCalledTimes(3);

      registry.set(providersAtom, [{ ...initial, catalogDigest: "B" }]);
      await vi.advanceTimersByTimeAsync(0);
      expect(run).toHaveBeenCalledTimes(4);
      await vi.advanceTimersByTimeAsync(30_000);
      expect(run).toHaveBeenCalledTimes(6);
    } finally {
      unmount();
      registry.dispose();
    }
  });

  it("restarts an exhausted cwd refresh after an installed CLI update with the same digest", async () => {
    vi.useFakeTimers({ now: Date.parse("2026-01-01T00:01:01.000Z") });
    const initial = {
      ...provider,
      installedVersion: "1.0.0",
      catalogDigest: "A",
      workspaceSnapshots: [],
    };
    const { registry, providersAtom, run, unmount } = setup([initial]);
    try {
      await vi.advanceTimersByTimeAsync(30_000);
      expect(run).toHaveBeenCalledTimes(3);

      registry.set(providersAtom, [{ ...initial, installedVersion: "1.1.0" }]);
      await vi.advanceTimersByTimeAsync(0);
      expect(run).toHaveBeenCalledTimes(4);
      await vi.advanceTimersByTimeAsync(30_000);
      expect(run).toHaveBeenCalledTimes(6);
    } finally {
      unmount();
      registry.dispose();
    }
  });

  it("keeps the TTL guard for a newly scanned catalog when the client clock is ahead", async () => {
    vi.useFakeTimers({ now: Date.parse("2026-01-01T01:00:00.000Z") });
    const { registry, atom, run, unmount } = setup(withSnapshot("2026-01-01T00:00:00.000Z"), [
      () => withSnapshot("2026-01-01T00:01:00.000Z"),
    ]);
    await vi.advanceTimersByTimeAsync(10_000);
    registry.refresh(atom);
    expect(run).toHaveBeenCalledTimes(1);
    unmount();
  });

  it("bounds retries when discovery repeatedly returns the same expired catalog", async () => {
    vi.useFakeTimers({ now: Date.parse("2026-01-01T00:05:00.000Z") });
    const stale = withSnapshot("2026-01-01T00:00:00.000Z");
    const { registry, atom, run, unmount } = setup(stale, [() => stale, () => stale, () => stale]);
    await vi.advanceTimersByTimeAsync(0);
    await vi.advanceTimersByTimeAsync(10_000);
    registry.refresh(atom);
    await vi.advanceTimersByTimeAsync(0);
    await vi.advanceTimersByTimeAsync(10_000);
    registry.refresh(atom);
    await vi.advanceTimersByTimeAsync(0);
    await vi.advanceTimersByTimeAsync(10_000);
    registry.refresh(atom);
    expect(run).toHaveBeenCalledTimes(3);
    unmount();
  });

  it("does not rescan a current snapshot, and rescans once it ages past the TTL", () => {
    vi.useFakeTimers({ now: Date.parse("2026-01-01T00:01:00.000Z") });
    const { registry, atom, run, unmount } = setup(withSnapshot("2026-01-01T00:00:00.000Z"));
    expect(run).not.toHaveBeenCalled();
    vi.setSystemTime(Date.parse("2026-01-01T00:05:00.000Z"));
    registry.refresh(atom);
    expect(run).toHaveBeenCalledTimes(1);
    unmount();
  });

  it("cools down a failed scan, then retries on its own while the scan stays pending", async () => {
    vi.useFakeTimers({ now: Date.parse("2026-01-01T00:00:00.000Z") });
    const { registry, atom, run, unmount } = setup(withSnapshot("2026-01-01T00:00:00.000Z", true));
    expect(run).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(0);
    registry.refresh(atom);
    expect(run).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(9_999);
    expect(run).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(1);
    expect(run).toHaveBeenCalledTimes(2);
    unmount();
    await vi.advanceTimersByTimeAsync(20_000);
    expect(run).toHaveBeenCalledTimes(2);
    expect(vi.getTimerCount()).toBe(0);
  });

  it("rescans a current snapshot whose commands are complete but models are pending", () => {
    vi.useFakeTimers({ now: Date.parse("2026-01-01T00:00:00.000Z") });
    const [current] = withSnapshot("2026-01-01T00:00:00.000Z");
    const { run, unmount } = setup([
      {
        ...current!,
        workspaceSnapshots: current!.workspaceSnapshots!.map((snapshot) => ({
          ...snapshot,
          modelsPending: true,
        })),
      },
    ]);
    expect(run).toHaveBeenCalledTimes(1);
    unmount();
  });

  it("stops retrying after three failed scans until the TTL lapses", async () => {
    vi.useFakeTimers({ now: Date.parse("2026-01-01T00:00:00.000Z") });
    const { registry, atom, run, unmount } = setup(withSnapshot("2026-01-01T00:00:00.000Z", true));
    await vi.advanceTimersByTimeAsync(60_000);
    expect(run).toHaveBeenCalledTimes(3);
    registry.refresh(atom);
    await vi.advanceTimersByTimeAsync(0);
    expect(run).toHaveBeenCalledTimes(3);
    expect(vi.getTimerCount()).toBe(0);
    vi.setSystemTime(Date.parse("2026-01-01T00:10:00.000Z"));
    registry.refresh(atom);
    expect(run).toHaveBeenCalledTimes(4);
    unmount();
  });

  it("reports skills loading while a missing snapshot is scanned, until it arrives", async () => {
    vi.useFakeTimers({ now: Date.parse("2026-01-01T00:00:00.000Z") });
    const scanned = withSnapshot("2026-01-01T00:00:00.000Z");
    const { registry, atom, providersAtom, unmount } = setup(noSnapshot, [() => scanned]);
    expect(isProviderWorkspaceSnapshotScanning(registry.get(atom))).toBe(true);
    registry.set(providersAtom, scanned);
    await vi.advanceTimersByTimeAsync(0);
    expect(isProviderWorkspaceSnapshotScanning(registry.get(atom))).toBe(false);
    unmount();
  });

  it("stops reporting skills loading when the scan fails", async () => {
    vi.useFakeTimers({ now: Date.parse("2026-01-01T00:00:00.000Z") });
    const { registry, atom, unmount } = setup(noSnapshot);
    expect(isProviderWorkspaceSnapshotScanning(registry.get(atom))).toBe(true);
    await vi.advanceTimersByTimeAsync(0);
    expect(isProviderWorkspaceSnapshotScanning(registry.get(atom))).toBe(false);
    unmount();
  });

  it("keeps reporting skills loading while the scan returns a pending snapshot", async () => {
    vi.useFakeTimers({ now: Date.parse("2026-01-01T00:00:00.000Z") });
    const pending = withSnapshot("2026-01-01T00:00:00.000Z", true);
    const { registry, atom, providersAtom, unmount } = setup(pending, [() => pending]);
    await vi.advanceTimersByTimeAsync(0);
    expect(isProviderWorkspaceSnapshotScanning(registry.get(atom))).toBe(true);
    registry.set(providersAtom, withSnapshot("2026-01-01T00:00:00.000Z"));
    expect(isProviderWorkspaceSnapshotScanning(registry.get(atom))).toBe(false);
    unmount();
  });

  it("stops reporting skills loading once a pending snapshot exhausts its retries", async () => {
    vi.useFakeTimers({ now: Date.parse("2026-01-01T00:00:00.000Z") });
    const { registry, atom, run, unmount } = setup(withSnapshot("2026-01-01T00:00:00.000Z", true));
    await vi.advanceTimersByTimeAsync(60_000);
    expect(run).toHaveBeenCalledTimes(3);
    expect(isProviderWorkspaceSnapshotScanning(registry.get(atom))).toBe(false);
    unmount();
  });

  it("does not report skills loading for a current snapshot", () => {
    vi.useFakeTimers({ now: Date.parse("2026-01-01T00:01:00.000Z") });
    const { registry, atom, unmount } = setup(withSnapshot("2026-01-01T00:00:00.000Z"));
    expect(isProviderWorkspaceSnapshotScanning(registry.get(atom))).toBe(false);
    unmount();
  });

  it("does not retry on a timer when the failed scan left no pending snapshot", async () => {
    vi.useFakeTimers({ now: Date.parse("2026-01-01T00:00:00.000Z") });
    const { registry, atom, run, unmount } = setup(noSnapshot);
    await vi.advanceTimersByTimeAsync(10_000);
    expect(run).toHaveBeenCalledTimes(1);
    registry.refresh(atom);
    expect(run).toHaveBeenCalledTimes(2);
    unmount();
  });

  it("rescans at once when the server drops the snapshot, lifting TTL and cooldown", async () => {
    vi.useFakeTimers({ now: Date.parse("2026-01-01T00:00:00.000Z") });
    const { registry, providersAtom, run, unmount } = setup(noSnapshot);
    await vi.advanceTimersByTimeAsync(0);
    expect(run).toHaveBeenCalledTimes(1);
    registry.set(providersAtom, withSnapshot("2026-01-01T00:00:00.000Z"));
    expect(run).toHaveBeenCalledTimes(1);
    registry.set(providersAtom, noSnapshot);
    expect(run).toHaveBeenCalledTimes(2);
    unmount();
  });

  it("does not scan again when a scan fails after the last subscriber left", async () => {
    vi.useFakeTimers({ now: Date.parse("2026-01-01T00:00:00.000Z") });
    let release = () => {};
    const gate = new Promise<void>((resolve) => {
      release = resolve;
    });
    const { run, unmount } = setup(withSnapshot("2026-01-01T00:00:00.000Z", true), [
      async () => {
        await gate;
        return null;
      },
    ]);
    expect(run).toHaveBeenCalledTimes(1);
    unmount();
    await vi.advanceTimersByTimeAsync(0);
    release();
    await vi.advanceTimersByTimeAsync(20_000);
    expect(run).toHaveBeenCalledTimes(1);
    expect(vi.getTimerCount()).toBe(0);
  });

  it("ignores provider updates that leave the snapshot status unchanged", () => {
    vi.useFakeTimers({ now: Date.parse("2026-01-01T00:01:00.000Z") });
    const { registry, providersAtom, run, unmount } = setup(
      withSnapshot("2026-01-01T00:00:00.000Z"),
    );
    vi.setSystemTime(Date.parse("2026-01-01T00:06:00.000Z"));
    registry.set(providersAtom, withSnapshot("2026-01-01T00:00:00.000Z"));
    expect(run).not.toHaveBeenCalled();
    unmount();
  });
});

describe("message-named built-in skills in the skill menu", () => {
  const settings = {
    enableCua: false,
    disabledBuiltInSkills: [],
    projectSettingsOverrides: {
      [ProjectId.make("opted-out")]: { builtInSkills: { "goat-discipline": { enabled: false } } },
    },
  };
  const serving = {
    builtInSkills: ["goat-discipline", "goat-docs"],
    projectId: ProjectId.make("ordinary"),
  };
  const menu = (driver: string, context: Parameters<typeof withBuiltInProviderSkills>[3]) =>
    getProviderSkillsForSlashMenu(
      withBuiltInProviderSkills([], { driver: ProviderDriverKind.make(driver) }, settings, context),
      true,
    ).map((skill) => skill.name);

  it("lists advertised skills for providers that carry GOAT instructions", () => {
    expect(menu("codex", serving)).toEqual([
      "browser",
      "screen-code",
      "goat-discipline",
      "goat-docs",
    ]);
    expect(menu("claudeAgent", serving)).toEqual([
      "browser",
      "screen-code",
      "goat-discipline",
      "goat-docs",
    ]);
    expect(menu("fx", serving)).toEqual(["browser", "screen-code", "goat-discipline", "goat-docs"]);
    expect(menu("muse", serving)).toEqual([]);
  });

  it("omits a skill absent from an explicit server list", () => {
    expect(menu("codex", { ...serving, builtInSkills: ["goat-discipline"] })).toEqual([
      "browser",
      "screen-code",
      "goat-discipline",
    ]);
  });

  it("keeps discipline on older servers without offering docs", () => {
    expect(menu("codex", { devDisciplineSkill: true })).toEqual([
      "browser",
      "screen-code",
      "goat-discipline",
    ]);
    expect(menu("codex", undefined)).toEqual(["browser", "screen-code"]);
  });

  it("keeps it out of a project that switched it off and in every other project", () => {
    expect(menu("codex", { ...serving, projectId: ProjectId.make("opted-out") })).toEqual([
      "browser",
      "screen-code",
      "goat-docs",
    ]);
    expect(menu("codex", { ...serving, projectId: null })).toEqual([
      "browser",
      "screen-code",
      "goat-discipline",
      "goat-docs",
    ]);
    expect(menu("fx", { ...serving, projectId: ProjectId.make("opted-out") })).toEqual([
      "browser",
      "screen-code",
      "goat-docs",
    ]);
  });
});
