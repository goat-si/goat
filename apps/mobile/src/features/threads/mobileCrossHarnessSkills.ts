import {
  dedupeProviderSkillsByName,
  isProviderSkillUserInvocable,
  resolveProviderSkillSourceKind,
} from "@goat2/client/provider-skills";
import { resolveProviderSkillsForCwd } from "@goat2/client-runtime/providerSkills";
import type { ServerProvider, ServerProviderSkill } from "@goat2/contracts";
import type { ComposerCommandItem } from "./ComposerCommandPopover";
import {
  computeMobileFrecency,
  computeMobileLatchBonus,
  type MobileMentionUsageRecord,
} from "./mobileMentionUsageStore";
import { scoreMobileCandidateText, type MobileSearchableFields } from "./composerTriggerParity";

const SKILL_QUERY_LEADING_PATTERN = /^\p{Sc}+/u;
const ZONE1_EMPTY_CAP = 20;
const TYPED_RESULTS_CAP = 20;
const ZONE2_MIN_TEXT_MATCH = 0.72;

export function resolveMobileHarnessKey(driver: string | null | undefined): string | null {
  if (!driver) return null;
  const normalized = driver.trim().toLowerCase();
  if (!normalized) return null;
  if (normalized === "antigravity" || normalized === "gemini") return "antigravity";
  if (normalized === "codex") return "codex";
  if (
    normalized === "claude" ||
    normalized === "claudeagent" ||
    normalized === "claude-code" ||
    normalized === "claude_code"
  ) {
    return "claude";
  }
  return normalized;
}

export function formatMobileHarnessLabel(
  harnessKey: string,
  fallbackDisplayName?: string | null,
): string {
  switch (harnessKey) {
    case "codex":
      return "Codex";
    case "claude":
      return "Claude";
    case "antigravity":
      return "Antigravity";
    default: {
      const trimmed = fallbackDisplayName?.trim();
      if (trimmed) return trimmed;
      return harnessKey.length > 0
        ? `${harnessKey.charAt(0).toUpperCase()}${harnessKey.slice(1)}`
        : "Other";
    }
  }
}

export function buildMobileSkillSearchFields(skill: ServerProviderSkill): MobileSearchableFields {
  const displayName = skill.displayName?.trim() || skill.name;
  const aliases: string[] = [];
  if (skill.name !== displayName) aliases.push(skill.name);
  if (skill.name.startsWith("goat:")) aliases.push(skill.name.slice("goat:".length));
  const secondary: Array<{ readonly text: string; readonly weight: number }> = [];
  if (skill.shortDescription?.trim()) {
    secondary.push({ text: skill.shortDescription.trim(), weight: 0.6 });
  }
  if (skill.description?.trim()) {
    secondary.push({ text: skill.description.trim(), weight: 0.55 });
  }
  return { primary: displayName, aliases, secondary };
}

/** The host lists `.agents` skills (every harness reads them) with scope `agents`. */
function isSharedAgentsSkill(skill: ServerProviderSkill): boolean {
  return skill.scope?.trim().toLowerCase() === "agents";
}

function zone1EmptySection(skill: ServerProviderSkill, activeHarnessLabel: string | null): string {
  const kind = resolveProviderSkillSourceKind(skill);
  // Desktop skillRanking.ts tier 0: workspace, GOAT and .agents.
  if (kind === "goat" || kind === "repo" || kind === "project" || isSharedAgentsSkill(skill)) {
    return "Global & Workspace";
  }
  if (kind === "builtin") return "Built-in";
  return activeHarnessLabel ?? "Provider skills";
}

function zone1StateBonus(skill: ServerProviderSkill): number {
  const kind = resolveProviderSkillSourceKind(skill);
  if (kind === "repo" || kind === "project") return 3;
  if (kind === "goat" || isSharedAgentsSkill(skill)) return 2;
  if (kind === "builtin") return 0;
  return 1;
}

interface OtherHarnessSkillBucket {
  readonly harness: string;
  readonly label: string;
  readonly skills: ReadonlyArray<ServerProviderSkill>;
}

const HARNESS_SCOPES: ReadonlySet<string> = new Set(["antigravity", "codex", "claude"]);

/** The host scopes each skill by its root, and a row also lists the other harnesses' skills. */
function harnessScopeOf(skill: ServerProviderSkill): string | null {
  const scope = skill.scope?.trim().toLowerCase();
  return scope !== undefined && HARNESS_SCOPES.has(scope) ? scope : null;
}

function isOtherHarnessSkill(skill: ServerProviderSkill, activeHarnessKey: string | null): boolean {
  const harness = harnessScopeOf(skill);
  return harness !== null && harness !== activeHarnessKey;
}

function collectOtherHarnessSkillBuckets(input: {
  readonly activeSkills: ReadonlyArray<ServerProviderSkill>;
  /** The thread provider's whole row, other harnesses' skills included. */
  readonly rowSkills: ReadonlyArray<ServerProviderSkill>;
  readonly activeHarnessKey: string | null;
  readonly allProviders: ReadonlyArray<ServerProvider>;
  readonly projectCwd: string | null;
}): ReadonlyArray<OtherHarnessSkillBucket> {
  const activeNames = new Set(input.activeSkills.map((skill) => skill.name.trim().toLowerCase()));
  const byHarness = new Map<string, { label: string; skills: ServerProviderSkill[] }>();
  // A harness-scoped skill goes to its own harness; any other skill to its provider's.
  const consider = (skill: ServerProviderSkill, provider: ServerProvider | null) => {
    if (!isProviderSkillUserInvocable(skill)) return;
    const sourceKind = resolveProviderSkillSourceKind(skill);
    if (sourceKind === "goat" || sourceKind === "builtin") return;
    if (activeNames.has(skill.name.trim().toLowerCase())) return;
    const scoped = harnessScopeOf(skill);
    const harness = scoped ?? (provider ? resolveMobileHarnessKey(provider.driver) : null);
    if (!harness || harness === input.activeHarnessKey) return;
    let bucket = byHarness.get(harness);
    if (!bucket) {
      bucket = {
        label: formatMobileHarnessLabel(harness, scoped ? null : provider?.displayName),
        skills: [],
      };
      byHarness.set(harness, bucket);
    }
    bucket.skills.push(skill);
  };

  for (const skill of input.rowSkills) consider(skill, null);
  for (const provider of input.allProviders) {
    if (resolveMobileHarnessKey(provider.driver) === input.activeHarnessKey) continue;
    for (const skill of resolveProviderSkillsForCwd(provider, input.projectCwd)) {
      consider(skill, provider);
    }
  }

  const out: OtherHarnessSkillBucket[] = [];
  for (const [harness, bucket] of byHarness.entries()) {
    const deduped = dedupeProviderSkillsByName(bucket.skills);
    if (deduped.length === 0) continue;
    out.push({ harness, label: bucket.label, skills: deduped });
  }
  out.sort((left, right) => left.label.localeCompare(right.label));
  return out;
}

function toSkillCommandItem(
  skill: ServerProviderSkill,
  section: string,
  harnessLabel?: string,
): ComposerCommandItem {
  return {
    id: `skill:${skill.name}`,
    type: "skill",
    section,
    skill,
    label: skill.displayName ?? skill.name,
    description: skill.shortDescription ?? skill.description ?? "",
    ...(harnessLabel ? { harnessLabel } : {}),
  };
}

/**
 * Builds two-zone `$` skill suggestions matching desktop `skillRanking.ts`:
 * - Zone 1 (Available in this thread): Global & Workspace, active harness, Built-in.
 * - Zone 2 (Other harnesses): collapsed into per-harness accordion rows on empty `$`
 *   (expanding inline when toggled), and strictly behind Zone 1 on typed queries.
 */
export function buildMobileSkillTriggerItems(input: {
  readonly activeSkills: ReadonlyArray<ServerProviderSkill>;
  readonly selectedProviderStatus: ServerProvider | null;
  readonly allProviders: ReadonlyArray<ServerProvider>;
  readonly projectCwd: string | null;
  readonly query: string;
  readonly expandedOtherHarnesses: ReadonlySet<string>;
  readonly getUsage?: (id: string) => MobileMentionUsageRecord | undefined;
  readonly now: number;
}): ComposerCommandItem[] {
  const activeHarnessKey = resolveMobileHarnessKey(input.selectedProviderStatus?.driver);
  const enabledActive = dedupeProviderSkillsByName(
    input.activeSkills.filter(
      (skill) => isProviderSkillUserInvocable(skill) && !isOtherHarnessSkill(skill, activeHarnessKey),
    ),
  );
  const activeHarnessLabel = activeHarnessKey
    ? formatMobileHarnessLabel(activeHarnessKey, input.selectedProviderStatus?.displayName)
    : null;
  const otherBuckets = collectOtherHarnessSkillBuckets({
    activeSkills: enabledActive,
    rowSkills: input.activeSkills,
    activeHarnessKey,
    allProviders: input.allProviders,
    projectCwd: input.projectCwd,
  });

  const trimmed = input.query.replace(SKILL_QUERY_LEADING_PATTERN, "").trim();

  if (!trimmed) {
    const sectionOrder = [
      "Global & Workspace",
      activeHarnessLabel ?? "Provider skills",
      "Built-in",
    ];
    const groups = new Map<string, ServerProviderSkill[]>();
    for (const skill of enabledActive) {
      const section = zone1EmptySection(skill, activeHarnessLabel);
      const list = groups.get(section) ?? [];
      list.push(skill);
      groups.set(section, list);
    }

    const out: ComposerCommandItem[] = [];
    for (const section of sectionOrder) {
      const bucket = groups.get(section);
      if (!bucket) continue;
      const sorted = [...bucket].sort((left, right) => {
        const leftF = computeMobileFrecency(
          "skill",
          input.getUsage?.(`skill:${left.name}`),
          input.now,
        );
        const rightF = computeMobileFrecency(
          "skill",
          input.getUsage?.(`skill:${right.name}`),
          input.now,
        );
        if (Math.abs(rightF - leftF) > 1e-9) return rightF - leftF;
        return (left.displayName ?? left.name).localeCompare(right.displayName ?? right.name);
      });
      for (const skill of sorted) {
        if (out.length >= ZONE1_EMPTY_CAP) break;
        out.push(toSkillCommandItem(skill, section));
      }
    }

    for (const group of otherBuckets) {
      const expanded = input.expandedOtherHarnesses.has(group.harness);
      out.push({
        id: `skill-harness-group:${group.harness}`,
        type: "skill-harness-group",
        section: "Other harnesses",
        harness: group.harness,
        count: group.skills.length,
        expanded,
        label: group.label,
        description: `${group.skills.length} ${group.skills.length === 1 ? "skill" : "skills"}`,
      });
      if (expanded) {
        for (const skill of group.skills) {
          out.push(toSkillCommandItem(skill, "Other harnesses", group.label));
        }
      }
    }
    return out;
  }

  const scoreSkill = (skill: ServerProviderSkill, isZone1: boolean): { score: number; textMatch: number } | null => {
    const textMatch = scoreMobileCandidateText(
      trimmed,
      buildMobileSkillSearchFields(skill),
      SKILL_QUERY_LEADING_PATTERN,
    );
    if (textMatch === null) return null;
    if (!isZone1 && textMatch < ZONE2_MIN_TEXT_MATCH) return null;
    const usage = input.getUsage?.(`skill:${skill.name}`);
    const frecency = computeMobileFrecency("skill", usage, input.now);
    const latchBonus = computeMobileLatchBonus(trimmed, textMatch, usage, input.now);
    const priorBlock = Math.min(30, 6 + (isZone1 ? zone1StateBonus(skill) : 0) + 20 * frecency);
    return {
      score: 100 * textMatch + priorBlock + latchBonus,
      textMatch,
    };
  };

  const zone1Matches = enabledActive
    .flatMap((skill) => {
      const scored = scoreSkill(skill, true);
      return scored === null ? [] : [{ skill, score: scored.score }];
    })
    .sort(
      (left, right) =>
        right.score - left.score ||
        (left.skill.displayName ?? left.skill.name).localeCompare(
          right.skill.displayName ?? right.skill.name,
        ),
    )
    .slice(0, TYPED_RESULTS_CAP)
    .map(({ skill }) => toSkillCommandItem(skill, "Skills"));

  const zone2Candidates: Array<{ skill: ServerProviderSkill; label: string; score: number }> = [];
  for (const group of otherBuckets) {
    for (const skill of group.skills) {
      const scored = scoreSkill(skill, false);
      if (scored !== null) {
        zone2Candidates.push({ skill, label: group.label, score: scored.score });
      }
    }
  }
  zone2Candidates.sort(
    (left, right) =>
      right.score - left.score ||
      (left.skill.displayName ?? left.skill.name).localeCompare(
        right.skill.displayName ?? right.skill.name,
      ),
  );
  const remainingSlots = Math.max(0, TYPED_RESULTS_CAP - zone1Matches.length);
  const zone2Matches = zone2Candidates
    .slice(0, remainingSlots)
    .map(({ skill, label }) => toSkillCommandItem(skill, "Other harnesses", label));

  return [...zone1Matches, ...zone2Matches];
}
