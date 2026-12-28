import "../i18n/groups/boardSlash.ts";
import { webT, type WebLocale } from "../i18n/index.ts";
// Pure skill and slash-command suggestion builders for GOAT 2 composer triggers ($ and /, Web-S2/S3).
// Adapted from GOAT v1 apps/web/src/components/chat/useComposerMenuItems.ts and
// composerSlashCommandSearch.ts (@916b5ccc1b2, MIT; docs/PROVENANCE.md).
import type { BuiltInSkillName, GlobalSkillEntry } from "@goat2/contracts-rs";
import type { ComposerSkillEntry, MentionUsageMetadata, SkillSourceKind } from "@goat2/client";
import { mergeCatalogAndProviderSkills, rankSkillsTwoZone } from "./skillRanking.ts";
import { skillAlternates, skillItemIdForCatalogEntry, skillPlace, type SkillPlace } from "./skillHarness.ts";
import {
  getProviderSlashCommandsForSlashMenu,
  skillsWithoutCommand,
  isProviderSkillUserInvocable,
  resolveProviderSkillSourceKind,
  type ProviderSkillSourceKind,
} from "../lib/providerSkills.ts";
import {
  BUILTIN_SKILL_PROVIDER_DRIVERS,
  BUILTIN_SKILL_SCOPE,
  environmentDeliversBuiltInSkill,
  GOAT_SKILL_SCOPE,
  isGoatSkillName,
  type ServerProviderSkill,
  type ServerProviderSlashCommand,
} from "@goat2/contracts";
import { formatProviderSkillDisplayName } from "@goat2/client/inline-skills";
import { BUILTIN_SKILL_ITEMS } from "../skillsMcpLogic.ts";
import type { ComposerTrigger } from "./composerTriggerEngine.ts";
import {
  normalizeTriggerQuery,
  scoreProviderSkillMultiToken,
  scoreWeightedFields,
  SKILL_QUERY_LEADING_PATTERN,
  SLASH_QUERY_LEADING_PATTERN,
  slashCommandItemsForPromptPosition,
} from "./composerTriggerSearch.ts";

export type ComposerSlashCommandName = "side" | "model" | "fork" | "clear" | "status" | "plan" | "default" | "board" | "secret";

/** A section title: a fixed one ("Pinned", "Skills", "Global & Workspace", "Agents", "Built-in", "Other harnesses", ...), or the thread's harness by name. */
export type ComposerSkillCategory = string;

/** Which groups under "Other harnesses" are open, by harness id. */
export type ExpandedHarnesses = ReadonlySet<string> | "all";

export interface ComposerSkillTriggerItem {
  readonly pickBehavior?: "provider-text" | "skill-chip" | undefined;
  readonly id: string;
  readonly kind: "skill";
  readonly category: ComposerSkillCategory;
  readonly name: string;
  readonly displayName: string;
  readonly sourceKind: ProviderSkillSourceKind;
  readonly catalogSource?: SkillSourceKind | undefined;
  /** The harness of a skill whose source kind does not name it. */
  readonly harnessId?: string | undefined;
  /** The other places that offer the same skill. */
  readonly alsoIn?: ReadonlyArray<SkillPlace> | undefined;
  readonly zone?: "available" | "other" | undefined;
  readonly pluginName?: string | undefined;
  readonly label: string;
  readonly description: string;
}

export interface ComposerSkillHarnessGroupItem {
  readonly id: string;
  readonly kind: "skill-harness-group";
  readonly category: "Other harnesses";
  readonly harness: string;
  readonly count: number;
  readonly expanded: boolean;
  readonly label: string;
  readonly description: string;
}

export interface ComposerSlashCommandTriggerItem {
  readonly id: string;
  readonly kind: "slash-command";
  readonly category: "Commands";
  readonly command: ComposerSlashCommandName;
  readonly label: string;
  readonly description: string;
}

export interface ComposerProviderSlashCommandTriggerItem {
  readonly id: string;
  readonly kind: "provider-slash-command";
  readonly category: "Commands";
  readonly command: ServerProviderSlashCommand;
  readonly provider: string;
  readonly label: string;
  readonly description: string;
}

/** Built-in skills that can be invoked directly in a composer message via `$<name>` (matching BUILTIN_SKILL_ITEMS). */
export const MESSAGE_INVOCABLE_BUILTIN_SKILLS: ReadonlySet<BuiltInSkillName> = new Set([
  "goat-discipline",
  "goat-docs",
]);

/** Narrows a built-in skill to one a composer message may invoke as `$<name>`. */
function isMessageInvocableBuiltInSkill(name: BuiltInSkillName): name is "goat-discipline" | "goat-docs" {
  return MESSAGE_INVOCABLE_BUILTIN_SKILLS.has(name);
}

function globalEntryToProviderSkill(skill: GlobalSkillEntry): ServerProviderSkill {
  return {
    name: skill.name,
    path: skill.path,
    scope: skill.scope,
    enabled: skill.enabled,
    ...(skill.displayName !== undefined ? { displayName: skill.displayName } : {}),
    ...(skill.description !== undefined ? { description: skill.description } : {}),
    ...(skill.userInvocationOnly !== undefined
      ? { userInvocationOnly: skill.userInvocationOnly }
      : {}),
    ...(skill.userInvocable !== undefined ? { userInvocable: skill.userInvocable } : {}),
  };
}

function formatSkillDescription(skill: ServerProviderSkill): string {
  return (
    skill.shortDescription?.trim() ||
    skill.description?.trim() ||
    (skill.scope ? `${skill.scope} skill` : "")
  );
}

export function isTriggerAtPromptStart(trigger: ComposerTrigger): boolean {
  if (trigger.rangeStart !== 0) return false;
  if ("pmFrom" in trigger && typeof trigger.pmFrom === "number") {
    return trigger.pmFrom <= 1;
  }
  return true;
}

export interface BuildSkillTriggerItemsInput {
  readonly globalSkills: ReadonlyArray<GlobalSkillEntry>;
  readonly disabledGlobalSkills: ReadonlyArray<string>;
  readonly disabledBuiltInSkills: ReadonlyArray<string>;
  readonly query: string;
  /** Optional unified catalog skills (`rescan_global_skills` multi-root inventory); never gated by `BUILTIN_SKILL_PROVIDER_DRIVERS`. */
  readonly catalogSkills?: ReadonlyArray<ComposerSkillEntry> | null | undefined;
  /** Optional client usage store lookup for frecency/latch ranking. */
  readonly getUsage?: ((id: string) => MentionUsageMetadata | null | undefined) | undefined;
  readonly now?: number | undefined;
  /** Optional active provider driver; when set, gates legacy `goat:*` & built-in fallback skills by `BUILTIN_SKILL_PROVIDER_DRIVERS`. */
  readonly providerDriver?: string | null | undefined;
  /** The thread's harness when the driver alone does not name it (registry agents). */
  readonly activeHarness?: string | null | undefined;
  /** Optional provider-discovered skills (repo/project/personal/app/system/other); merged & deduped. */
  readonly providerSkills?: ReadonlyArray<ServerProviderSkill> | null | undefined;
  /** Optional list of built-in skills advertised as delivered by the host environment. */
  readonly deliveredBuiltInSkills?: ReadonlyArray<string> | null | undefined;
  /** When true, formats item `label` as `/skill:<name>` for the `/` slash menu (GOAT 1 useComposerMenuItems.ts:347-357). */
  readonly formatForSlashMenu?: boolean | undefined;
  /** Set of non-active harness groups expanded inline under "Other harnesses" on empty `$`. */
  readonly expandedOtherHarnesses?: ExpandedHarnesses | undefined;
}

const PROVIDER_KIND_BY_SOURCE: Partial<Record<SkillSourceKind, ProviderSkillSourceKind>> = { workspace: "repo", goat: "goat", builtIn: "builtin" };

/** One catalog skill as a menu row, for "$", "/" and "@". */
export function catalogEntryToTriggerItem(
  skill: ComposerSkillEntry,
  category: ComposerSkillCategory,
  zone: "available" | "other",
  formatForSlashMenu: boolean,
): ComposerSkillTriggerItem {
  const displayName = skill.displayName?.trim() || skill.name;
  const place = skillPlace(skill);
  const alsoIn = skillAlternates(skill);
  return {
    id: skillItemIdForCatalogEntry(skill),
    kind: "skill",
    pickBehavior: skill.pickBehavior ?? "skill-chip",
    category,
    name: skill.name,
    displayName,
    sourceKind: PROVIDER_KIND_BY_SOURCE[skill.source] ?? "personal",
    catalogSource: skill.source,
    ...(place === skill.source ? {} : { harnessId: place }),
    zone,
    ...(skill.pluginName ? { pluginName: skill.pluginName } : {}),
    ...(alsoIn.length > 0 ? { alsoIn } : {}),
    label: formatForSlashMenu ? `/skill:${skill.name}` : displayName,
    description: skill.description?.trim() ?? "",
  };
}

/**
 * Filters, ranks, and formats `$` / `/` skill suggestions.
 * When `catalogSkills` is provided, merges `providerSkills` and partitions into two strict zones:
 * Zone 1 ("Available in this thread") and Zone 2 ("Other harnesses"), never gated by
 * `BUILTIN_SKILL_PROVIDER_DRIVERS`.
 */
export function buildSkillTriggerItems(
  input: BuildSkillTriggerItemsInput & {
    readonly catalogSkills: ReadonlyArray<ComposerSkillEntry>;
  },
): ReadonlyArray<ComposerSkillTriggerItem | ComposerSkillHarnessGroupItem>;
export function buildSkillTriggerItems(
  input: BuildSkillTriggerItemsInput & {
    readonly catalogSkills?: null | undefined;
  },
): ReadonlyArray<ComposerSkillTriggerItem>;
export function buildSkillTriggerItems(
  input: BuildSkillTriggerItemsInput,
): ReadonlyArray<ComposerSkillTriggerItem | ComposerSkillHarnessGroupItem>;
export function buildSkillTriggerItems(
  input: BuildSkillTriggerItemsInput,
): ReadonlyArray<ComposerSkillTriggerItem | ComposerSkillHarnessGroupItem> {
  const {
    globalSkills,
    disabledGlobalSkills,
    disabledBuiltInSkills,
    query,
    catalogSkills,
    getUsage,
    now,
    providerDriver,
    activeHarness,
    providerSkills,
    deliveredBuiltInSkills,
    formatForSlashMenu = false,
    expandedOtherHarnesses,
  } = input;
  const q = normalizeTriggerQuery(query, SKILL_QUERY_LEADING_PATTERN);
  const disabledGlobal = new Set(disabledGlobalSkills);
  const disabledBuiltIn = new Set(disabledBuiltInSkills);

  // Unified catalog path: merges providerSkills + two-zone harness-aware ranking & partitioning.
  if (catalogSkills && catalogSkills.length > 0) {
    const mergedSkills = mergeCatalogAndProviderSkills({
      catalogSkills,
      providerSkills,
      disabledGlobalSkills,
      disabledBuiltInSkills,
      providerDriver,
      activeHarness,
    });
    const ranked = rankSkillsTwoZone({
      skills: mergedSkills,
      query: q,
      providerDriver,
      activeHarness,
      getUsage,
      now,
    });

    if (ranked.isEmptyQuery) {
      const out: Array<ComposerSkillTriggerItem | ComposerSkillHarnessGroupItem> = ranked.available.map(
        (entry) =>
          catalogEntryToTriggerItem(
            entry.skill,
            entry.sectionTitle,
            "available",
            formatForSlashMenu,
          ),
      );
      if (!formatForSlashMenu) {
        for (const group of ranked.otherHarnessGroups) {
          const expanded = expandedOtherHarnesses === "all" || Boolean(expandedOtherHarnesses?.has(group.harness));
          out.push({
            id: `skill-harness-group:${group.harness}`,
            kind: "skill-harness-group",
            category: "Other harnesses",
            harness: group.harness,
            count: group.skills.length,
            expanded,
            label: group.label,
            description: `${group.skills.length} ${group.skills.length === 1 ? "skill" : "skills"}`,
          });
          if (expanded) {
            for (const skill of group.skills) {
              out.push(
                catalogEntryToTriggerItem(skill, "Other harnesses", "other", formatForSlashMenu),
              );
            }
          }
        }
      }
      return out;
    }

    const availableItems = ranked.available.map((entry) =>
      catalogEntryToTriggerItem(entry.skill, "Skills", "available", formatForSlashMenu),
    );
    const otherItems = ranked.other.map((entry) =>
      catalogEntryToTriggerItem(entry.skill, "Other harnesses", "other", formatForSlashMenu),
    );
    return [...availableItems, ...otherItems];
  }

  const allowsBuiltInAndGoat =
    !providerDriver || BUILTIN_SKILL_PROVIDER_DRIVERS.has(providerDriver);

  const seenNames = new Set<string>();
  const globalMatches: Array<{ item: ComposerSkillTriggerItem; score: number }> = [];
  const providerMatches: Array<{ item: ComposerSkillTriggerItem; score: number }> = [];
  const builtInMatches: Array<{ item: ComposerSkillTriggerItem; score: number }> = [];

  if (allowsBuiltInAndGoat) {
    for (const rawSkill of globalSkills) {
      if (!rawSkill.enabled) continue;
      if (disabledGlobal.has(rawSkill.name)) continue;
      if (rawSkill.userInvocable === false) continue;
      const normalizedName = rawSkill.name.trim().toLowerCase();
      if (seenNames.has(normalizedName)) continue;
      seenNames.add(normalizedName);

      const skill = globalEntryToProviderSkill(rawSkill);
      const score = scoreProviderSkillMultiToken(skill, q);
      if (score === null) continue;
      const displayName = formatProviderSkillDisplayName(skill);
      const sourceKind = resolveProviderSkillSourceKind(skill);
      globalMatches.push({
        score,
        item: {
          id: `skill:global:${skill.name}`,
          kind: "skill",
          category: "Global skills",
          name: skill.name,
          displayName,
          sourceKind,
          label: formatForSlashMenu ? `/skill:${skill.name}` : displayName,
          description: formatSkillDescription(skill),
        },
      });
    }
  }

  for (const skill of providerSkills ?? []) {
    // Match GOAT 1 withBuiltInProviderSkills: the `goat:` namespace belongs to GOAT alone.
    if (isGoatSkillName(skill.name) && skill.scope !== GOAT_SKILL_SCOPE) continue;
    if (!isProviderSkillUserInvocable(skill)) continue;

    const sourceKind = resolveProviderSkillSourceKind(skill);
    if (
      !allowsBuiltInAndGoat &&
      (sourceKind === "goat" || sourceKind === "builtin" || isGoatSkillName(skill.name))
    ) {
      continue;
    }
    if (sourceKind === "goat" && disabledGlobal.has(skill.name)) continue;
    if (sourceKind === "builtin" && disabledBuiltIn.has(skill.name)) continue;

    const normalizedName = skill.name.trim().toLowerCase();
    if (seenNames.has(normalizedName)) continue;
    seenNames.add(normalizedName);

    const score = scoreProviderSkillMultiToken(skill, q);
    if (score === null) continue;
    const displayName = formatProviderSkillDisplayName(skill);
    const label = formatForSlashMenu ? `/skill:${skill.name}` : displayName;
    const description = formatSkillDescription(skill);

    if (sourceKind === "goat") {
      globalMatches.push({
        score,
        item: {
          id: `skill:global:${skill.name}`,
          kind: "skill",
          pickBehavior: "skill-chip",
          category: "Global skills",
          name: skill.name,
          displayName,
          sourceKind,
          label,
          description,
        },
      });
    } else if (sourceKind === "builtin") {
      builtInMatches.push({
        score,
        item: {
          id: `skill:builtin:${skill.name}`,
          kind: "skill",
          pickBehavior: "skill-chip",
          category: "Built-in skills",
          name: skill.name,
          displayName,
          sourceKind,
          label,
          description,
        },
      });
    } else {
      providerMatches.push({
        score,
        item: {
          id: `skill:provider:${skill.name}`,
          kind: "skill",
          pickBehavior: "skill-chip",
          category: "Provider skills",
          name: skill.name,
          displayName,
          sourceKind,
          label,
          description,
        },
      });
    }
  }

  if (allowsBuiltInAndGoat) {
    for (const builtIn of BUILTIN_SKILL_ITEMS) {
      if (!isMessageInvocableBuiltInSkill(builtIn.name)) continue;
      if (disabledBuiltIn.has(builtIn.name)) continue;
      if (
        deliveredBuiltInSkills !== undefined &&
        deliveredBuiltInSkills !== null &&
        !environmentDeliversBuiltInSkill({ builtInSkills: deliveredBuiltInSkills }, builtIn.name)
      ) {
        continue;
      }
      const normalizedName = builtIn.name.trim().toLowerCase();
      if (seenNames.has(normalizedName)) continue;
      seenNames.add(normalizedName);

      const asSkill: ServerProviderSkill = {
        name: builtIn.name,
        displayName: builtIn.label,
        description: builtIn.description,
        path: `goat:builtin/${builtIn.name}`,
        scope: BUILTIN_SKILL_SCOPE,
        enabled: true,
      };
      const score = scoreProviderSkillMultiToken(asSkill, q);
      if (score === null) continue;
      const sourceKind = resolveProviderSkillSourceKind(asSkill);
      builtInMatches.push({
        score,
        item: {
          id: `skill:builtin:${builtIn.name}`,
          kind: "skill",
          category: "Built-in skills",
          name: builtIn.name,
          displayName: builtIn.label,
          sourceKind,
          label: formatForSlashMenu ? `/skill:${builtIn.name}` : builtIn.label,
          description: formatForSlashMenu
            ? builtIn.description
            : `$${builtIn.name} · ${builtIn.description}`,
        },
      });
    }
  }

  globalMatches.sort((a, b) => a.score - b.score || a.item.name.localeCompare(b.item.name));
  providerMatches.sort((a, b) => a.score - b.score || a.item.name.localeCompare(b.item.name));
  builtInMatches.sort((a, b) => a.score - b.score || a.item.name.localeCompare(b.item.name));

  return [
    ...globalMatches.map((m) => m.item),
    ...providerMatches.map((m) => m.item),
    ...builtInMatches.map((m) => m.item),
  ];
}

/** Builds `/` built-in slash command suggestions (`/side`, `/model`, `/fork`, `/clear`, `/status`). */
export function buildSlashCommandItems(input: {
  readonly query: string;
  readonly sideChatAvailable: boolean;
  readonly canFork: boolean;
  readonly canClear?: boolean | undefined;
  readonly boardAvailable?: boolean | undefined;
  readonly secretAvailable?: boolean | undefined;
  readonly interactionModeEnabled?: boolean | undefined;
  /** The language of the descriptions (the page locale when absent). */
  readonly locale?: WebLocale | undefined;
}): ReadonlyArray<ComposerSlashCommandTriggerItem> {
  const all: ComposerSlashCommandTriggerItem[] = [];
  if (input.interactionModeEnabled) {
    all.push({ id: "slash:plan", kind: "slash-command", category: "Commands", command: "plan", label: "/plan", description: webT("composer.slashPlan", undefined, input.locale) });
    all.push({ id: "slash:default", kind: "slash-command", category: "Commands", command: "default", label: "/default", description: webT("composer.slashBuild", undefined, input.locale) });
  }
  if (input.sideChatAvailable) {
    all.push({
      id: "slash:side",
      kind: "slash-command",
      category: "Commands",
      command: "side",
      label: "/side",
      description: webT("composer.slashSide", undefined, input.locale),
    });
  }
  all.push({
    id: "slash:model",
    kind: "slash-command",
    category: "Commands",
    command: "model",
    label: "/model",
    description: webT("composer.slashModel", undefined, input.locale),
  });
  if (input.canFork) {
    all.push({
      id: "slash:fork",
      kind: "slash-command",
      category: "Commands",
      command: "fork",
      label: "/fork",
      description: webT("composer.slashFork", undefined, input.locale),
    });
  }
  if (input.canClear) {
    all.push({
      id: "slash:clear",
      kind: "slash-command",
      category: "Commands",
      command: "clear",
      label: "/clear",
      description: webT("composer.slashClear", undefined, input.locale),
    });
  }
  if (input.boardAvailable) {
    all.push({
      id: "slash:board",
      kind: "slash-command",
      category: "Commands",
      command: "board",
      label: "/board",
      description: webT("boardSlash.description", undefined, input.locale),
    });
  }
  all.push({
    id: "slash:status",
    kind: "slash-command",
    category: "Commands",
    command: "status",
    label: "/status",
    description: webT("composer.slashStatus", undefined, input.locale),
  });

  if (input.secretAvailable) {
    all.push({
      id: "slash:secret",
      kind: "slash-command",
      category: "Commands",
      command: "secret",
      label: "/secret",
      description: webT("composer.slashSecret", undefined, input.locale),
    });
  }

  const q = normalizeTriggerQuery(input.query, SLASH_QUERY_LEADING_PATTERN);
  if (q.length === 0) return all;
  const scored: Array<{ item: ComposerSlashCommandTriggerItem; score: number }> = [];
  for (const item of all) {
    const score = scoreWeightedFields(q, [
      {
        value: item.command,
        exactBase: 0,
        prefixBase: 2,
        boundaryBase: 4,
        includesBase: 6,
        fuzzyBase: 100,
        boundaryMarkers: ["-", "_", "/"],
      },
      ...(q.length >= 2
        ? [
            {
              value: item.description,
              exactBase: 20,
              prefixBase: 22,
              boundaryBase: 24,
            },
          ]
        : []),
    ]);
    if (score !== null) {
      scored.push({ item, score });
    }
  }
  scored.sort((a, b) => a.score - b.score);
  return scored.map((entry) => entry.item);
}

function dedupeProviderSlashCommandsByName(
  commands: ReadonlyArray<ServerProviderSlashCommand>,
): ServerProviderSlashCommand[] {
  const seenNames = new Set<string>();
  const unique: ServerProviderSlashCommand[] = [];
  for (const command of commands) {
    const normalized = command.name.trim().toLowerCase();
    if (!normalized || seenNames.has(normalized)) continue;
    seenNames.add(normalized);
    unique.push(command);
  }
  return unique;
}

export function buildProviderSlashCommandItems(input: {
  readonly providerSlashCommands: ReadonlyArray<ServerProviderSlashCommand> | null | undefined;
  readonly visibleSkillNames: ReadonlyArray<{ readonly name: string; readonly pluginName?: string | undefined }>;
  readonly providerDriver: string;
  readonly query: string;
  readonly isAtPromptStart: boolean;
  readonly locale?: WebLocale | undefined;
}): ReadonlyArray<ComposerProviderSlashCommandTriggerItem> {
  const { providerSlashCommands, visibleSkillNames, providerDriver, query, isAtPromptStart } =
    input;
  if (!providerSlashCommands || providerSlashCommands.length === 0) return [];

  const dedupedAgainstSkills = getProviderSlashCommandsForSlashMenu(
    providerSlashCommands,
    visibleSkillNames,
  );
  const uniqueCommands = dedupeProviderSlashCommandsByName(dedupedAgainstSkills);

  const items: ComposerProviderSlashCommandTriggerItem[] = uniqueCommands.map((command) => ({
    id: `provider-slash-command:${providerDriver}:${command.name}`,
    kind: "provider-slash-command",
    category: "Commands",
    command,
    provider: providerDriver,
    label: `/${command.name}`,
    description: command.description ?? command.input?.hint ?? webT("composer.providerCommand", undefined, input.locale),
  }));

  const positionFiltered = slashCommandItemsForPromptPosition(items, isAtPromptStart);
  if (query.length === 0) return positionFiltered;

  const scored: Array<{ item: ComposerProviderSlashCommandTriggerItem; score: number }> = [];
  for (const item of positionFiltered) {
    const score = scoreWeightedFields(query, [
      {
        value: item.command.name,
        exactBase: 0,
        prefixBase: 2,
        boundaryBase: 4,
        includesBase: 6,
        fuzzyBase: 100,
        boundaryMarkers: ["-", "_", "/"],
      },
      ...(query.length >= 2
        ? [
            {
              value: item.description,
              exactBase: 20,
              prefixBase: 22,
              boundaryBase: 24,
            },
          ]
        : []),
    ]);
    if (score !== null) {
      scored.push({ item, score });
    }
  }
  scored.sort(
    (a, b) => a.score - b.score || a.item.command.name.localeCompare(b.item.command.name),
  );
  return scored.map((entry) => entry.item);
}

/**
 * Builds `/` slash menu items: built-in slash commands, optional deduped provider slash commands
 * (enforcing `rangeStart === 0` prompt-position filtering), plus `/skill:<name>` entries when
 * `showSkillsInSlashMenu` is enabled (matching GOAT v1 `useComposerMenuItems.ts` + `composerSlashCommandSearch.ts` @916b5ccc1b2).
 */
export function buildSlashMenuItems(input: {
  readonly query: string;
  readonly rangeStart?: number | undefined;
  readonly isAtPromptStart?: boolean | undefined;
  readonly sideChatAvailable: boolean;
  readonly canFork: boolean;
  readonly canClear?: boolean | undefined;
  readonly boardAvailable?: boolean | undefined;
  readonly secretAvailable?: boolean | undefined;
  readonly interactionModeEnabled?: boolean | undefined;
  readonly showSkillsInSlashMenu: boolean;
  readonly globalSkills: ReadonlyArray<GlobalSkillEntry>;
  readonly catalogSkills?: ReadonlyArray<ComposerSkillEntry> | null | undefined;
  readonly getUsage?: ((id: string) => MentionUsageMetadata | null | undefined) | undefined;
  readonly disabledGlobalSkills: ReadonlyArray<string>;
  readonly disabledBuiltInSkills: ReadonlyArray<string>;
  readonly providerDriver?: string | null | undefined;
  readonly activeHarness?: string | null | undefined;
  readonly providerSkills?: ReadonlyArray<ServerProviderSkill> | null | undefined;
  readonly providerSlashCommands?: ReadonlyArray<ServerProviderSlashCommand> | null | undefined;
  readonly compactSlashCommandAvailable?: boolean | undefined;
  readonly deliveredBuiltInSkills?: ReadonlyArray<string> | null | undefined;
  /** The language of the command descriptions (the page locale when absent). */
  readonly locale?: WebLocale | undefined;
}): ReadonlyArray<
  ComposerSlashCommandTriggerItem | ComposerProviderSlashCommandTriggerItem | ComposerSkillTriggerItem
> {
  const normalizedQuery = normalizeTriggerQuery(input.query, SLASH_QUERY_LEADING_PATTERN);
  const isAtPromptStart =
    input.isAtPromptStart ?? (input.rangeStart === undefined || input.rangeStart === 0);

  const commandItems = buildSlashCommandItems({
    query: normalizedQuery,
    sideChatAvailable: input.sideChatAvailable,
    canFork: input.canFork,
    canClear: input.canClear,
    boardAvailable: input.boardAvailable,
    secretAvailable: input.secretAvailable,
    interactionModeEnabled: input.interactionModeEnabled,
    locale: input.locale,
  });

  const skillsFor = (query: string): ComposerSkillTriggerItem[] =>
    buildSkillTriggerItems({
      globalSkills: input.globalSkills,
      catalogSkills: input.catalogSkills,
      getUsage: input.getUsage,
      disabledGlobalSkills: input.disabledGlobalSkills,
      disabledBuiltInSkills: input.disabledBuiltInSkills,
      providerDriver: input.providerDriver,
      activeHarness: input.activeHarness,
      providerSkills: input.providerSkills,
      deliveredBuiltInSkills: input.deliveredBuiltInSkills,
      formatForSlashMenu: true,
      query,
    }).filter((item): item is ComposerSkillTriggerItem => item.kind === "skill");
  // Without a query these are the thread's own skills: only they stand in for a command of the same name.
  const allSkills = input.showSkillsInSlashMenu ? skillsFor("") : [];

  const filteredProviderSlashCommands = input.providerSlashCommands?.filter((command) => {
    if (input.compactSlashCommandAvailable === false && command.name === "compact") return false;
    if (input.canClear && command.name.trim().toLowerCase() === "clear") return false;
    if (input.boardAvailable && command.name.trim().toLowerCase() === "board") return false;
    return true;
  });

  const providerCommandItems = buildProviderSlashCommandItems({
    providerSlashCommands: filteredProviderSlashCommands,
    visibleSkillNames: allSkills,
    providerDriver: input.providerDriver ?? "provider",
    query: normalizedQuery,
    isAtPromptStart,
    locale: input.locale,
  });

  if (!input.showSkillsInSlashMenu) {
    return [...commandItems, ...providerCommandItems];
  }

  const skillQuery =
    normalizedQuery === "skill"
      ? ""
      : normalizedQuery.startsWith("skill:")
        ? normalizedQuery.slice("skill:".length)
        : normalizedQuery;

  // The thread's harness runs its own command, so another harness's skill of that name is not a second row for it.
  const commands = isAtPromptStart ? (filteredProviderSlashCommands ?? []) : [];
  const found = skillQuery.length === 0 ? allSkills : skillsFor(skillQuery);
  const offeredElsewhere = new Set(skillsWithoutCommand(found.filter((item) => item.zone === "other"), commands));
  const matchedSkills = found.filter((item) => item.zone !== "other" || offeredElsewhere.has(item));

  // Match GOAT v1 composerSlashCommandSearch.ts: typing a prefix of "skill" (e.g. `/sk`) also surfaces skills.
  if (
    normalizedQuery.length > 0 &&
    normalizedQuery !== "skill" &&
    !normalizedQuery.startsWith("skill:") &&
    "skill".startsWith(normalizedQuery)
  ) {
    const matchedIds = new Set(matchedSkills.map((item) => item.id));
    const fallbackSkills = allSkills.filter((item) => !matchedIds.has(item.id));
    // Keep categories contiguous so ComposerTriggerMenu never splits a category into duplicate React keys.
    const titles = new Set(["Skills", ...[...allSkills, ...matchedSkills].map((item) => item.category)]);
    titles.delete("Other harnesses");
    const orderedCategories = [...titles, "Other harnesses"];
    const mergedSkills: ComposerSkillTriggerItem[] = [];
    for (const category of orderedCategories) {
      mergedSkills.push(...matchedSkills.filter((item) => item.category === category));
      mergedSkills.push(...fallbackSkills.filter((item) => item.category === category));
    }
    return [...commandItems, ...providerCommandItems, ...mergedSkills];
  }

  return [...commandItems, ...providerCommandItems, ...matchedSkills];
}
