// The provider skill and slash command lists a composer shows, free of the provider contract. Workspace snapshots,
// built-in skills and the refresh atoms stay in packages/v1/client-runtime/src/providerSkills.ts.

export type ProviderSkillSourceKind =
  | "builtin"
  | "goat"
  | "app"
  | "repo"
  | "project"
  | "personal"
  | "system"
  | "other";

// The contract's GOAT_SKILL_SCOPE and BUILTIN_SKILL_SCOPE; v1's providerSkills test pins both.
const GOAT_SKILL_SCOPE = "goat";
const BUILTIN_SKILL_SCOPE = "builtin";

function normalizePathSeparators(pathValue: string): string {
  return pathValue.replaceAll("\\", "/");
}

export function dedupeProviderSkillsByName<Skill extends { readonly name: string }>(
  skills: ReadonlyArray<Skill>,
): Skill[] {
  const seenNames = new Set<string>();
  return skills.filter((skill) => {
    const normalizedName = skill.name.trim().toLowerCase();
    if (seenNames.has(normalizedName)) {
      return false;
    }
    seenNames.add(normalizedName);
    return true;
  });
}

/**
 * Exclude disabled and agent-only skills (Claude Code's `user-invocable: false`).
 * Skills the agent cannot start on its own can still be invoked by users in the provider's native form.
 */
export function isProviderSkillUserInvocable(skill: {
  readonly enabled: boolean;
  readonly userInvocable?: boolean | undefined;
}): boolean {
  return skill.enabled && skill.userInvocable !== false;
}

export function getProviderSkillsForSlashMenu<
  Skill extends {
    readonly name: string;
    readonly enabled: boolean;
    readonly userInvocable?: boolean | undefined;
  },
>(skills: ReadonlyArray<Skill>, showSkillsInSlashMenu: boolean): Skill[] {
  return showSkillsInSlashMenu
    ? dedupeProviderSkillsByName(skills.filter(isProviderSkillUserInvocable))
    : [];
}

export function getProviderSlashCommandsForSlashMenu<Command extends { readonly name: string }>(
  slashCommands: ReadonlyArray<Command>,
  visibleSkills: ReadonlyArray<{ readonly name: string }>,
): Command[] {
  const skillNames = new Set(visibleSkills.map((skill) => skill.name.trim().toLowerCase()));
  return slashCommands.filter((command) => !skillNames.has(command.name.trim().toLowerCase()));
}

export function resolveProviderSkillSourceKind(skill: {
  readonly path: string;
  readonly scope?: string | undefined;
}): ProviderSkillSourceKind {
  // GOAT's own skills live under the GOAT home, which a plugin path heuristic must not claim.
  if (skill.scope?.trim().toLowerCase() === GOAT_SKILL_SCOPE) return "goat";
  const normalizedPath = normalizePathSeparators(skill.path);
  if (normalizedPath.includes("/.codex/plugins/") || normalizedPath.includes("/.agents/plugins/")) {
    return "app";
  }

  const normalizedScope = skill.scope?.trim().toLowerCase();
  switch (normalizedScope) {
    case BUILTIN_SKILL_SCOPE:
      return "builtin";
    case "repo":
    case "repository":
      return "repo";
    case "project":
    case "workspace":
    case "local":
      return "project";
    case "user":
    case "personal":
      return "personal";
    case "system":
      return "system";
    case undefined:
    case "":
      return "other";
    default:
      return "other";
  }
}
