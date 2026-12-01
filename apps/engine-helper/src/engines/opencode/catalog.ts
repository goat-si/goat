// OpenCode skills and slash commands for the probe (v1 provider-opencode @916b5ccc1b2).
// OpenCode 1: OpenCodeRuntime.ts:837-866 reads app.skills and command.list, each failing to an empty
// list on the machine probe; driver.ts:697-739,938-967 reads them for a folder, where skills must
// load and commands give up after 10 s. Mapping: status.ts:279-320. OpenCode 2 mapping:
// status.ts:608-638; its reads live in ../opencode2/probe.ts.
import { COMPACT_SLASH_COMMAND, trimOptional, type ProbeCatalog, type ProviderSkill, type ProviderSlashCommand } from "../../catalog.ts";

const record = (value: unknown): value is Record<string, unknown> => typeof value === "object" && value !== null && !Array.isArray(value);
const string = (value: unknown): string | undefined => (typeof value === "string" ? value : undefined);
export const entries = (value: unknown): unknown[] => (Array.isArray(value) ? value : []);

/** status.ts:279-300. */
export function openCodeSkills(input: ReadonlyArray<unknown>): ProviderSkill[] {
  const skills: ProviderSkill[] = [];
  for (const skill of input) {
    if (!record(skill)) continue;
    const name = trimOptional(string(skill.name));
    const path = trimOptional(string(skill.location));
    if (!name || !path) continue;
    const description = trimOptional(string(skill.description));
    skills.push({ name, path, enabled: true, ...(description ? { description, shortDescription: description } : {}) });
  }
  return skills.toSorted((left, right) => left.name.localeCompare(right.name));
}

/** status.ts:302-320: /compact first; skill-backed commands are listed as skills, not commands. */
export function openCodeCommands(input: ReadonlyArray<unknown>): ProviderSlashCommand[] {
  const commands: ProviderSlashCommand[] = [COMPACT_SLASH_COMMAND];
  const names = new Set([COMPACT_SLASH_COMMAND.name]);
  for (const command of input) {
    if (!record(command)) continue;
    const name = trimOptional(string(command.name));
    if (!name || names.has(name) || command.source === "skill") continue;
    names.add(name);
    const description = trimOptional(string(command.description));
    const hint = trimOptional(entries(command.hints).filter((hint) => typeof hint === "string").join(" "));
    commands.push({ name, ...(description ? { description } : {}), ...(hint ? { input: { hint } } : {}) });
  }
  return commands;
}

/** status.ts:608-623: the skill id is its name; a different display name is kept. */
export function openCode2Skills(input: ReadonlyArray<unknown>): ProviderSkill[] {
  const skills: ProviderSkill[] = [];
  for (const skill of input) {
    if (!record(skill) || typeof skill.id !== "string" || typeof skill.path !== "string") continue;
    const description = trimOptional(string(skill.description));
    skills.push({
      name: skill.id,
      path: skill.path,
      enabled: true,
      ...(typeof skill.name !== "string" || skill.name === skill.id ? {} : { displayName: skill.name }),
      ...(description ? { description, shortDescription: description } : {}),
    });
  }
  return skills.toSorted((left, right) => left.name.localeCompare(right.name));
}

/** status.ts:625-638. */
export function openCode2Commands(input: ReadonlyArray<unknown>): ProviderSlashCommand[] {
  const commands: ProviderSlashCommand[] = [COMPACT_SLASH_COMMAND];
  const names = new Set([COMPACT_SLASH_COMMAND.name]);
  for (const command of input) {
    if (!record(command)) continue;
    const name = trimOptional(string(command.name));
    if (!name || names.has(name)) continue;
    names.add(name);
    const description = trimOptional(string(command.description));
    commands.push({ name, ...(description ? { description } : {}) });
  }
  return commands;
}

/** OpenCode 1 lists from a running server: the machine probe with `cwd` null, else that folder's. */
export async function openCode1Catalog(
  read: { readonly skills: () => Promise<unknown>; readonly commands: () => Promise<unknown> },
  cwd: string | null,
  commandTimeoutMs = 10_000,
): Promise<ProbeCatalog> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  // A read that throws before it returns a promise is a failed read, never a failed probe.
  const commandList = Promise.resolve().then(read.commands).then(entries);
  // driver.ts:703-719: a slow command list on a folder counts as none; SDK errors too.
  const commands = (cwd === null
    ? commandList
    : Promise.race([commandList, new Promise<unknown[]>((resolve) => { timer = setTimeout(() => resolve([]), commandTimeoutMs); })])
  ).catch(() => []).finally(() => clearTimeout(timer));
  let skills: unknown[];
  try {
    skills = entries(await read.skills());
  } catch {
    await commands;
    if (cwd !== null) return { catalogError: `Failed to probe OpenCode commands and skills for '${cwd}'` };
    skills = [];
  }
  return { skills: openCodeSkills(skills), slashCommands: openCodeCommands(await commands) };
}
