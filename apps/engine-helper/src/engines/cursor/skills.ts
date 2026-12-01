// Cursor skill discovery for the probe, without opening an ACP session or its MCP servers.
// Port of v1 packages/provider-cursor/src/server/skills.ts:13-294 @916b5ccc1b2: same roots, scopes,
// order, first-wins names, budgets and failure reasons. Node fs stands in for Effect FileSystem
// (ENOENT = v1 NotFound) and ./frontmatter.ts for the `yaml` package.
import { promises as fs } from "node:fs";
import os from "node:os";
import path from "node:path";
import { COMPACT_SLASH_COMMAND, type ProbeCatalog, type ProviderSkill } from "../../catalog.ts";
import { parseYamlSubset } from "./frontmatter.ts";

const FRONTMATTER_PATTERN = /^---\r?\n([\s\S]*?)\r?\n---(?:\r?\n|$)/;
// skills.ts:18-22.
const MAX_SKILL_DEPTH = 10;
const MAX_SKILL_BYTES = 1_000_000;
const MAX_SKILL_SCAN_ENTRIES = 10_000;
const MAX_SKILL_SCAN_STATS = 100_000;
const MAX_SKILL_SCAN_BYTES = 8_000_000;

interface CursorSkillFrontmatter {
  readonly description?: string;
  readonly displayName?: string;
  readonly userInvocationOnly?: boolean;
  readonly userInvocable?: boolean;
  readonly cliVisible: boolean;
}

interface CursorSkillScanBudget {
  remainingEntries: number;
  remainingStats: number;
  remainingBytes: number;
  exhausted: boolean;
  incomplete: boolean;
}

/** skills.ts:40-53. */
export class CursorSkillsProbeError extends Error {
  readonly reason: "scan-budget-exhausted" | "filesystem-error";
  constructor(reason: "scan-budget-exhausted" | "filesystem-error", cwd?: string) {
    super(`Cursor skill discovery${cwd === undefined ? "" : ` for '${cwd}'`} was incomplete (${reason}).`);
    this.reason = reason;
  }
}

/** skills.ts:55-68: a missing path is quiet; any other failure marks the scan incomplete. */
async function orUndefined<A>(read: Promise<A>, budget?: CursorSkillScanBudget): Promise<A | undefined> {
  try {
    return await read;
  } catch (error) {
    if ((error as NodeJS.ErrnoException | undefined)?.code !== "ENOENT" && budget) budget.incomplete = true;
    return undefined;
  }
}

/** skills.ts:70-87. */
function parseFrontmatterBoolean(value: unknown): boolean | undefined {
  if (typeof value === "boolean") return value;
  if (typeof value === "number") return value === 1 ? true : value === 0 ? false : undefined;
  if (typeof value !== "string") return undefined;
  switch (value.trim().toLowerCase()) {
    case "true": case "yes": case "on": return true;
    case "false": case "no": case "off": return false;
    default: return undefined;
  }
}

/** skills.ts:89-127. */
function parseSkillFrontmatter(contents: string): CursorSkillFrontmatter | undefined {
  const match = FRONTMATTER_PATTERN.exec(contents);
  if (!match) return { cliVisible: true };
  const record = parseYamlSubset(match[1] ?? "");
  if (record === undefined) return undefined;
  const metadata = typeof record.metadata === "object" && record.metadata !== null && !Array.isArray(record.metadata)
    ? (record.metadata as Record<string, unknown>)
    : undefined;
  const rawSurfaces = metadata?.surfaces;
  const surfaces = Array.isArray(rawSurfaces)
    ? rawSurfaces.filter((surface): surface is string => typeof surface === "string")
    : typeof rawSurfaces === "string" ? rawSurfaces.split(",") : [];
  const description = typeof record.description === "string" ? record.description.trim() : "";
  const displayName = typeof record.name === "string" ? record.name.trim() : "";
  return {
    cliVisible: surfaces.length === 0 || surfaces.some((surface) => surface.trim().toLowerCase() === "cli"),
    ...(description ? { description } : {}),
    ...(displayName ? { displayName } : {}),
    ...(parseFrontmatterBoolean(record["disable-model-invocation"]) === true ? { userInvocationOnly: true } : {}),
    ...(parseFrontmatterBoolean(record["user-invocable"]) === false ? { userInvocable: false } : {}),
  };
}

/** skills.ts:129-225. */
async function discoverSkillsInRoot(input: {
  readonly directory: string;
  readonly scope: "user" | "project" | "system";
  readonly budget: CursorSkillScanBudget;
  readonly scannedRoots: Set<string>;
}): Promise<ProviderSkill[]> {
  const { budget } = input;
  const skills: ProviderSkill[] = [];
  if (budget.exhausted) return skills;
  const rootDirectory = await orUndefined(fs.realpath(input.directory), budget);
  if (!rootDirectory) return skills;
  // Symlinked roots may share a tree; do not charge its scan budget twice.
  if (input.scannedRoots.has(rootDirectory)) return skills;
  input.scannedRoots.add(rootDirectory);
  const visitedDirectories = new Set<string>();

  const visit = async (directory: string, depth: number): Promise<void> => {
    if (budget.exhausted) return;
    const resolvedDirectory = await orUndefined(fs.realpath(directory), budget);
    if (!resolvedDirectory || visitedDirectories.has(resolvedDirectory)) return;
    visitedDirectories.add(resolvedDirectory);
    // Outside-root symlinks expose only their own SKILL.md; never traverse the target tree.
    const insideRoot = resolvedDirectory === rootDirectory || resolvedDirectory.startsWith(`${rootDirectory}${path.sep}`);
    if (budget.remainingStats === 0) { budget.exhausted = true; return; }
    budget.remainingStats -= 1;
    const skillPath = path.join(directory, "SKILL.md");
    const skillInfo = await orUndefined(fs.stat(skillPath), budget);
    if (skillInfo?.isFile()) {
      let frontmatter: CursorSkillFrontmatter | undefined = { cliVisible: true };
      if (skillInfo.size <= MAX_SKILL_BYTES && skillInfo.size <= budget.remainingBytes) {
        const contents = await orUndefined(fs.readFile(skillPath, "utf8"));
        if (contents !== undefined) {
          budget.remainingBytes -= skillInfo.size;
          frontmatter = parseSkillFrontmatter(contents);
        }
      }
      const name = path.basename(directory).trim();
      if (frontmatter?.cliVisible && name) {
        skills.push({
          name,
          path: skillPath,
          scope: input.scope,
          enabled: true,
          ...(frontmatter.displayName && frontmatter.displayName !== name ? { displayName: frontmatter.displayName } : {}),
          ...(frontmatter.description ? { description: frontmatter.description } : {}),
          ...(frontmatter.userInvocationOnly ? { userInvocationOnly: true } : {}),
          ...(frontmatter.userInvocable === false ? { userInvocable: false } : {}),
        });
      }
    }
    if (!insideRoot) return;
    const entries = await orUndefined(fs.readdir(directory), budget);
    if (!entries) return;
    for (const entry of [...entries].sort()) {
      // Installed dependencies can exhaust the shared budget and hide unrelated skills.
      if (entry === "node_modules") continue;
      // Files spend no directory budget, so a separate cap keeps a huge file tree bounded.
      if (budget.remainingStats === 0) { budget.exhausted = true; return; }
      budget.remainingStats -= 1;
      const child = path.join(directory, entry);
      const info = await orUndefined(fs.stat(child), budget);
      // Only directories can hold skills, so only they spend the budget.
      if (!info?.isDirectory()) continue;
      if (depth >= MAX_SKILL_DEPTH) continue;
      if (budget.remainingEntries === 0) { budget.exhausted = true; return; }
      budget.remainingEntries -= 1;
      await visit(child, depth + 1);
    }
  };

  await visit(rootDirectory, 0);
  return skills;
}

/** skills.ts:227-294: project roots (with a cwd), then user roots, then Cursor's synced built-ins. */
export async function probeCursorSkills(cwd: string | undefined, environment: NodeJS.ProcessEnv): Promise<ProviderSkill[]> {
  const userHome = environment.HOME?.trim() || environment.USERPROFILE?.trim() || os.homedir();
  const rootsBelow = (base: string, scope: "user" | "project") => [
    { directory: path.join(base, ".cursor", "skills"), scope },
    { directory: path.join(base, ".agents", "skills"), scope },
    { directory: path.join(base, ".codex", "skills"), scope },
    { directory: path.join(base, ".claude", "skills"), scope },
  ];
  const roots = [
    ...(cwd ? rootsBelow(cwd, "project") : []),
    ...rootsBelow(userHome, "user"),
    // Cursor syncs its built-in skills here; same-named user and project skills win.
    { directory: path.join(userHome, ".cursor", "skills-cursor"), scope: "system" as const },
  ];
  const skillsByName = new Map<string, ProviderSkill>();
  const budget: CursorSkillScanBudget = {
    remainingEntries: MAX_SKILL_SCAN_ENTRIES,
    remainingStats: MAX_SKILL_SCAN_STATS,
    remainingBytes: MAX_SKILL_SCAN_BYTES,
    exhausted: false,
    incomplete: false,
  };
  const scannedRoots = new Set<string>();
  for (const root of roots) {
    if (budget.exhausted) break;
    for (const skill of await discoverSkillsInRoot({ ...root, budget, scannedRoots })) {
      if (!skillsByName.has(skill.name)) skillsByName.set(skill.name, skill);
    }
  }
  if (budget.exhausted) throw new CursorSkillsProbeError("scan-budget-exhausted", cwd);
  if (budget.incomplete) throw new CursorSkillsProbeError("filesystem-error", cwd);
  return [...skillsByName.values()].sort((left, right) => left.name.localeCompare(right.name));
}

/**
 * The probe's lists. Every enabled Cursor snapshot offers /compact (status.ts:61-74,232-249); skills
 * are discovered only for a folder (driver.ts:451-470), so the machine probe reports none, and a
 * failed folder scan fails that folder's lists (driver.ts:460-468).
 */
export async function cursorProbeCatalog(cwd: string | null, environment: NodeJS.ProcessEnv): Promise<ProbeCatalog> {
  if (cwd === null) return { skills: [], slashCommands: [COMPACT_SLASH_COMMAND] };
  try {
    return { skills: await probeCursorSkills(cwd, environment), slashCommands: [COMPACT_SLASH_COMMAND] };
  } catch (error) {
    const reason = error instanceof CursorSkillsProbeError ? ` (${error.reason})` : "";
    return { catalogError: `Failed to discover Cursor skills for '${cwd}'${reason}` };
  }
}
