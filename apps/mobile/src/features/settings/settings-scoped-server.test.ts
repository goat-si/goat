import {
  DEFAULT_SERVER_SETTINGS,
  type EnvironmentId,
  type ProjectId,
  type ServerSettings,
} from "@goat2/contracts";
import { describe, expect, it } from "vite-plus/test";

import type { SettingsTarget } from "./settings-environment-filter";
import {
  planMobileBuiltInSkillToggle,
  planMobileBuiltInSkillProjectPatch,
  planMobileScopedSettingsClear,
  planMobileScopedSettingsPatch,
  resolveMobileSettingsTargets,
  uniformMobileSetting,
} from "./settings-scoped-server";

const firstId = "first" as EnvironmentId;
const secondId = "second" as EnvironmentId;
const firstProject = "first-project" as ProjectId;
const secondProject = "second-project" as ProjectId;

describe("mobile usage-limit settings across environments", () => {
  it.each(["autoResumeLimitedThreads", "snoozeLimitedThreads"] as const)(
    "shows %s as mixed and can enable it everywhere without changing other settings",
    (key) => {
      const targets = resolveMobileSettingsTargets(
        [
          environment(firstId, { ...DEFAULT_SERVER_SETTINGS, [key]: true }),
          environment(secondId, { ...DEFAULT_SERVER_SETTINGS, [key]: false }),
        ],
        null,
      );

      expect(uniformMobileSetting(targets, key)).toBeNull();
      const writes = planMobileScopedSettingsPatch(targets, false, { [key]: true });
      expect(writes).toEqual([
        { environmentId: firstId, patch: { [key]: true } },
        { environmentId: secondId, patch: { [key]: true } },
      ]);
      const updatedTargets = targets.map((target) => ({
        ...target,
        settings: {
          ...target.settings,
          [key]:
            writes.find((write) => write.environmentId === target.environment.environmentId)?.patch[
              key
            ] ?? target.settings[key],
        },
      }));
      expect(uniformMobileSetting(updatedTargets, key)).toBe(true);
      expect(uniformMobileSetting(targets.slice(0, 1), key)).toBe(true);
      expect(uniformMobileSetting(targets.slice(1), key)).toBe(false);
      expect(uniformMobileSetting([], key)).toBeNull();
    },
  );
});

function environment(environmentId: EnvironmentId, settings: ServerSettings): SettingsTarget {
  return {
    environmentId,
    serverConfig: {
      settings,
      environment: { capabilities: { projectSettingsOverrides: true } },
    },
  } as SettingsTarget;
}

describe("mobile project settings scope", () => {
  it("edits each checkout's own override without changing either environment default", () => {
    const firstSettings: ServerSettings = {
      ...DEFAULT_SERVER_SETTINGS,
      responseStreamingMode: "paragraph",
      projectSettingsOverrides: { [firstProject]: { defaultAutoPull: true } },
    };
    const secondSettings: ServerSettings = {
      ...DEFAULT_SERVER_SETTINGS,
      responseStreamingMode: "turn",
      projectSettingsOverrides: {},
    };
    const targets = resolveMobileSettingsTargets(
      [environment(firstId, firstSettings), environment(secondId, secondSettings)],
      [
        { environmentId: firstId, id: firstProject },
        { environmentId: secondId, id: secondProject },
      ],
    );

    const writes = planMobileScopedSettingsPatch(targets, true, {
      responseStreamingMode: "turn",
    });
    expect(writes).toEqual([
      {
        environmentId: firstId,
        patch: {
          projectSettingsOverrides: {
            [firstProject]: { defaultAutoPull: true, responseStreamingMode: "turn" },
          },
        },
      },
      {
        environmentId: secondId,
        patch: { projectSettingsOverrides: { [secondProject]: { responseStreamingMode: "turn" } } },
      },
    ]);
    expect(firstSettings.responseStreamingMode).toBe("paragraph");
    expect(secondSettings.responseStreamingMode).toBe("turn");
  });

  it("removes a project override when a picker sends null for a key that cannot store it", () => {
    const settings: ServerSettings = {
      ...DEFAULT_SERVER_SETTINGS,
      projectSettingsOverrides: {
        [firstProject]: { defaultThreadEnvMode: "worktree", defaultAutoPull: true },
      },
    };
    const targets = resolveMobileSettingsTargets(
      [environment(firstId, settings)],
      [{ environmentId: firstId, id: firstProject }],
    );
    expect(planMobileScopedSettingsPatch(targets, true, { defaultThreadEnvMode: null })).toEqual([
      {
        environmentId: firstId,
        patch: { projectSettingsOverrides: { [firstProject]: { defaultAutoPull: true } } },
      },
    ]);
    expect(planMobileScopedSettingsPatch(targets, true, { defaultModelSelection: null })).toEqual([
      {
        environmentId: firstId,
        patch: {
          projectSettingsOverrides: {
            [firstProject]: {
              defaultThreadEnvMode: "worktree",
              defaultAutoPull: true,
              defaultModelSelection: null,
            },
          },
        },
      },
    ]);
  });

  it("resets only the selected page's override and rejects environment-wide writes", () => {
    const settings: ServerSettings = {
      ...DEFAULT_SERVER_SETTINGS,
      projectSettingsOverrides: {
        [firstProject]: { defaultAutoPull: true, responseStreamingMode: "turn" },
      },
    };
    const targets = resolveMobileSettingsTargets(
      [environment(firstId, settings)],
      [{ environmentId: firstId, id: firstProject }],
    );

    expect(planMobileScopedSettingsClear(targets, ["responseStreamingMode"])).toEqual([
      {
        environmentId: firstId,
        patch: { projectSettingsOverrides: { [firstProject]: { defaultAutoPull: true } } },
      },
    ]);
    expect(
      planMobileScopedSettingsPatch(targets, true, { enableProviderUpdateChecks: false }),
    ).toEqual([]);
    expect(planMobileScopedSettingsPatch(targets, true, { automaticServerUpdates: false })).toEqual(
      [],
    );
    expect(
      planMobileScopedSettingsPatch(targets, false, { automaticServerUpdates: false }),
    ).toEqual([{ environmentId: firstId, patch: { automaticServerUpdates: false } }]);
  });
});

describe("mobile built-in skill switch across environments", () => {
  it("writes and clears each project's skill override without replacing sibling settings", () => {
    const settings: ServerSettings = {
      ...DEFAULT_SERVER_SETTINGS,
      projectSettingsOverrides: {
        [firstProject]: {
          defaultAutoPull: true,
          responseStreamingMode: "turn",
          builtInSkills: { other: { enabled: false }, "goat-discipline": { enabled: false } },
        },
        [secondProject]: { builtInSkills: { "goat-discipline": { enabled: true } } },
      },
    };
    const env = environment(firstId, settings);
    const supported = {
      ...env,
      serverConfig: {
        ...env.serverConfig,
        environment: {
          ...env.serverConfig.environment,
          capabilities: { ...env.serverConfig.environment.capabilities, devDisciplineSkill: true },
        },
      },
    };
    const targets = resolveMobileSettingsTargets(
      [supported],
      [
        { environmentId: firstId, id: firstProject },
        { environmentId: firstId, id: secondProject },
      ],
    );
    expect(planMobileBuiltInSkillProjectPatch(targets, "goat-discipline", true)).toEqual([
      {
        environmentId: firstId,
        patch: {
          projectSettingsOverrides: {
            [firstProject]: {
              defaultAutoPull: true,
              responseStreamingMode: "turn",
              builtInSkills: { other: { enabled: false }, "goat-discipline": { enabled: true } },
            },
            [secondProject]: { builtInSkills: { "goat-discipline": { enabled: true } } },
          },
        },
      },
    ]);
    expect(planMobileBuiltInSkillProjectPatch(targets, "goat-discipline", undefined)).toEqual([
      {
        environmentId: firstId,
        patch: {
          projectSettingsOverrides: {
            [firstProject]: {
              defaultAutoPull: true,
              responseStreamingMode: "turn",
              builtInSkills: { other: { enabled: false } },
            },
            [secondProject]: { builtInSkills: {} },
          },
        },
      },
    ]);
    expect(
      planMobileScopedSettingsClear(targets, ["responseStreamingMode"], ["goat-discipline"]),
    ).toEqual([
      {
        environmentId: firstId,
        patch: {
          projectSettingsOverrides: {
            [firstProject]: { defaultAutoPull: true, builtInSkills: { other: { enabled: false } } },
            [secondProject]: { builtInSkills: {} },
          },
        },
      },
    ]);
    expect(
      settings.projectSettingsOverrides[firstProject]?.builtInSkills?.["goat-discipline"]?.enabled,
    ).toBe(false);
  });

  it("does not write discipline switches to servers without the capability", () => {
    const targets = resolveMobileSettingsTargets(
      [environment(firstId, DEFAULT_SERVER_SETTINGS)],
      [{ environmentId: firstId, id: firstProject }],
    );
    expect(planMobileBuiltInSkillProjectPatch(targets, "goat-discipline", false)).toEqual([]);
    expect(planMobileBuiltInSkillToggle(targets, "goat-discipline", false)).toEqual([]);
  });

  it("allows only docs on a docs-only server and only discipline on an older server", () => {
    const docs = environment(firstId, DEFAULT_SERVER_SETTINGS);
    const older = environment(secondId, DEFAULT_SERVER_SETTINGS);
    const withCapabilities = (target: SettingsTarget, capabilities: object) => ({
      ...target,
      serverConfig: {
        ...target.serverConfig,
        environment: {
          ...target.serverConfig.environment,
          capabilities: { ...target.serverConfig.environment.capabilities, ...capabilities },
        },
      },
    });
    const docsTargets = resolveMobileSettingsTargets(
      [withCapabilities(docs, { builtInSkills: ["goat-docs"] })],
      [{ environmentId: firstId, id: firstProject }],
    );
    const olderTargets = resolveMobileSettingsTargets(
      [withCapabilities(older, { devDisciplineSkill: true })],
      [{ environmentId: secondId, id: secondProject }],
    );
    expect(planMobileBuiltInSkillProjectPatch(docsTargets, "goat-docs", true)).toEqual([
      {
        environmentId: firstId,
        patch: {
          projectSettingsOverrides: {
            [firstProject]: { builtInSkills: { "goat-docs": { enabled: true } } },
          },
        },
      },
    ]);
    expect(planMobileBuiltInSkillProjectPatch(docsTargets, "goat-discipline", true)).toEqual([]);
    expect(planMobileBuiltInSkillToggle(docsTargets, "goat-docs", false)).toHaveLength(1);
    expect(planMobileBuiltInSkillProjectPatch(olderTargets, "goat-discipline", true)).toHaveLength(
      1,
    );
    expect(planMobileBuiltInSkillProjectPatch(olderTargets, "goat-docs", true)).toEqual([]);
    expect(planMobileBuiltInSkillToggle(olderTargets, "goat-docs", false)).toEqual([]);
  });

  it("changes only the toggled skill in each environment's own switched-off list", () => {
    const targets = resolveMobileSettingsTargets(
      [
        environment(firstId, DEFAULT_SERVER_SETTINGS),
        environment(secondId, {
          ...DEFAULT_SERVER_SETTINGS,
          disabledBuiltInSkills: ["skill-from-a-newer-build"],
        }),
      ],
      null,
    );
    expect(planMobileBuiltInSkillToggle(targets, "computer-use", false)).toEqual([
      { environmentId: firstId, patch: { disabledBuiltInSkills: ["computer-use"] } },
      {
        environmentId: secondId,
        patch: { disabledBuiltInSkills: ["skill-from-a-newer-build", "computer-use"] },
      },
    ]);
    expect(planMobileBuiltInSkillToggle(targets, "computer-use", true)).toEqual([
      { environmentId: firstId, patch: { disabledBuiltInSkills: [] } },
      { environmentId: secondId, patch: { disabledBuiltInSkills: ["skill-from-a-newer-build"] } },
    ]);
  });
});
