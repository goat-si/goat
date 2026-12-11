// Installed `$skill` tokens in message text and the label a skill shows. Same code as GOAT 1's
// packages/shared/src/inlineSkills.ts @916b5ccc1b2, kept local so the seam does not reach into the lifted v1 packages.
import type { ServerProviderSkill } from "@goat2/contracts";

export type InlineSkill = Pick<ServerProviderSkill, "name" | "displayName">;

/** The provider's display name, trimmed, or the skill's name when the provider sets none. */
export function formatProviderSkillDisplayName(
  skill: Pick<ServerProviderSkill, "name"> & { readonly displayName?: string | null | undefined },
): string {
  return skill.displayName?.trim() || skill.name;
}

// A currency sign (`$`, `€`, ...) then a name with at least one letter, standing alone between spaces; an amount
// such as `$5k` or `$1e6` is left alone.
const SKILL_TOKEN_REGEX =
  /(^|\s)\p{Sc}(?![0-9][0-9_]*(?:[kKmMbBtT]|[eE][0-9]+)?(?:\s|$))(?=[a-zA-Z0-9:_-]*[a-zA-Z])([a-zA-Z0-9][a-zA-Z0-9:_-]*)(?=\s|$)/gu;

/** Each token in `text` that names one of `skills` (the first skill with that name wins), with its offsets; unknown
 * names are skipped. */
export function* matchInlineSkills<Skill extends InlineSkill>(
  text: string,
  skills: readonly Skill[],
) {
  const byName = new Map<string, Skill | undefined>();
  for (const match of text.matchAll(SKILL_TOKEN_REGEX)) {
    const name = match[2] ?? "";
    if (!byName.has(name)) {
      byName.set(
        name,
        skills.find((candidate) => candidate.name === name),
      );
    }
    const skill = byName.get(name);
    if (!skill) continue;
    const start = match.index + (match[1]?.length ?? 0);
    yield { start, end: match.index + match[0].length, skill, rawText: `$${name}` };
  }
}
