import type { ProjectId, ProjectScript, ServerSettings } from "@goat2/contracts";

type ProjectScriptSettings = Pick<
  ServerSettings,
  | "defaultProjectScripts"
  | "projectScriptOverrides"
  | "projectSettingsOverrides"
  | "projectSettingsFolded"
>;

export function resolveProjectScripts(
  settings: ProjectScriptSettings,
  project: { id: ProjectId; scripts: readonly ProjectScript[] },
): readonly ProjectScript[] {
  return resolveProjectScriptConfiguration(settings, project).scripts;
}

export function resolveProjectScriptConfiguration(
  settings: ProjectScriptSettings,
  project: { id: ProjectId; scripts: readonly ProjectScript[] },
) {
  const override = settings.projectSettingsOverrides[project.id]?.defaultProjectScripts;
  if (override !== undefined) return { scripts: override, source: "project-override" } as const;
  // Ignoring retired legacy sources prevents a reset from reviving old DB scripts.
  if (!settings.projectSettingsFolded) {
    const legacy = settings.projectScriptOverrides[project.id];
    if (legacy !== undefined)
      return {
        scripts: legacy ?? settings.defaultProjectScripts,
        source: "legacy-override",
      } as const;
    if (project.scripts.length > 0) return { scripts: project.scripts, source: "stored" } as const;
  }
  return {
    scripts: settings.defaultProjectScripts,
    source: settings.defaultProjectScripts.length > 0 ? "defaults" : "unconfigured",
  } as const;
}

export function projectScriptsInheritDefaults(
  settings: ProjectScriptSettings,
  project: { id: ProjectId; scripts: readonly ProjectScript[] },
): boolean {
  if (settings.projectSettingsOverrides[project.id]?.defaultProjectScripts !== undefined) {
    return false;
  }
  if (settings.projectSettingsFolded) return true;
  const legacy = settings.projectScriptOverrides[project.id];
  return legacy === null || (legacy === undefined && project.scripts.length === 0);
}

export function projectScriptMenuLabel(script: ProjectScript): string {
  const roles = [
    ...(script.runOnWorktreeCreate ? ["setup"] : []),
    ...(script.runOnSettle ? ["on settle"] : []),
    ...(script.runAsCheck ? ["check"] : []),
  ];
  return roles.length === 0 ? script.name : `${script.name} (${roles.join(", ")})`;
}
