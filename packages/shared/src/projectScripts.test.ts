import { DEFAULT_SERVER_SETTINGS, ProjectId } from "@goat2/contracts";
import { applyServerSettingsPatch } from "@goat2/client/runtime/shared/serverSettings";
import { expect, it } from "vite-plus/test";
import { projectScriptsInheritDefaults, resolveProjectScripts } from "./projectScripts.ts";

it("inherits actions, preserves existing actions, and supports empty overrides and reset", () => {
  const project = { id: ProjectId.make("project-actions"), scripts: [] };
  const action = {
    id: "check",
    name: "Check",
    command: "npm test",
    icon: "play" as const,
    runOnWorktreeCreate: false,
  };
  const existing = { ...project, scripts: [{ ...action, command: "npm run lint" }] };
  const unfolded = applyServerSettingsPatch(DEFAULT_SERVER_SETTINGS, {
    defaultProjectScripts: [action],
  });
  expect(resolveProjectScripts(unfolded, existing)).toEqual(existing.scripts);
  expect(projectScriptsInheritDefaults(unfolded, existing)).toBe(false);
  const defaults = applyServerSettingsPatch({ ...DEFAULT_SERVER_SETTINGS, projectSettingsFolded: true }, {
    defaultProjectScripts: [action],
  });
  expect(resolveProjectScripts(defaults, project)).toEqual([action]);
  expect(projectScriptsInheritDefaults(defaults, project)).toBe(true);
  expect(resolveProjectScripts(defaults, existing)).toEqual([action]);
  const disabled = applyServerSettingsPatch(defaults, {
    projectScriptOverrides: { [project.id]: [] },
  });
  expect(resolveProjectScripts(disabled, project)).toEqual([]);
  expect(projectScriptsInheritDefaults(disabled, project)).toBe(false);
  const changedDefault = applyServerSettingsPatch(disabled, {
    defaultProjectScripts: [{ ...action, command: "npm run build" }],
  });
  expect(resolveProjectScripts(changedDefault, project)).toEqual([]);
  const reset = applyServerSettingsPatch(changedDefault, {
    projectScriptOverrides: { [project.id]: null },
  });
  expect(resolveProjectScripts(reset, existing)).toEqual(changedDefault.defaultProjectScripts);
  expect(projectScriptsInheritDefaults(reset, existing)).toBe(true);
  expect(
    resolveProjectScripts(
      applyServerSettingsPatch(reset, { defaultProjectScripts: [] }),
      existing,
    ),
  ).toEqual([]);
});

it("preserves other projects' actions when overriding, clearing, or resetting one project", () => {
  const firstProject = { id: ProjectId.make("first-project"), scripts: [] };
  const secondProject = { id: ProjectId.make("second-project"), scripts: [] };
  const defaultAction = {
    id: "check",
    name: "Check",
    command: "npm test",
    icon: "play" as const,
    runOnWorktreeCreate: false,
  };
  const firstAction = { ...defaultAction, command: "npm run lint" };
  const secondAction = { ...defaultAction, command: "npm run build" };
  const firstUpdate = applyServerSettingsPatch({ ...DEFAULT_SERVER_SETTINGS, projectSettingsFolded: true }, {
    defaultProjectScripts: [defaultAction],
    projectScriptOverrides: { [firstProject.id]: [firstAction] },
  });
  const secondUpdate = applyServerSettingsPatch(firstUpdate, {
    projectScriptOverrides: { [secondProject.id]: [secondAction] },
  });
  expect(resolveProjectScripts(secondUpdate, firstProject)).toEqual([firstAction]);
  expect(resolveProjectScripts(secondUpdate, secondProject)).toEqual([secondAction]);

  const cleared = applyServerSettingsPatch(secondUpdate, {
    projectScriptOverrides: { [firstProject.id]: [] },
  });
  expect(resolveProjectScripts(cleared, firstProject)).toEqual([]);
  expect(resolveProjectScripts(cleared, secondProject)).toEqual([secondAction]);

  const reset = applyServerSettingsPatch(cleared, {
    projectScriptOverrides: { [firstProject.id]: null },
  });
  expect(resolveProjectScripts(reset, { ...firstProject, scripts: [firstAction] })).toEqual([
    defaultAction,
  ]);
  expect(resolveProjectScripts(reset, secondProject)).toEqual([secondAction]);
  expect(resolveProjectScripts(secondUpdate, firstProject)).toEqual([firstAction]);
});
