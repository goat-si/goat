// Which harness a skill belongs to, for the "$", "@" and "/" menus. A harness with its own source kind sends that kind;
// every other one sends "agents" plus its harness id, so there is no list of harnesses to keep up to date here.
// Pure: no React, no DOM.
import type { ComposerSkillEntry, SkillSourceKind } from "@goat2/client";
import { DRIVERS, PRESETS } from "../providers/catalogMeta.ts";

/** Where a skill is offered from: a harness id ("grok"), or a source no harness owns ("workspace", "goat", "agents", "builtIn"). */
export type SkillPlace = string;

const SOURCE_KINDS: ReadonlySet<string> = new Set<SkillSourceKind>(["workspace", "goat", "antigravity", "codex", "claude", "agents", "builtIn"]);
const SHARED_PLACES: ReadonlySet<string> = new Set<SkillSourceKind>(["workspace", "goat", "agents", "builtIn"]);
const isSourceKind = (place: string): place is SkillSourceKind => SOURCE_KINDS.has(place);

/** Other spellings of one harness: driver kinds, registry agent ids and cloud kinds. */
const HARNESS_ALIASES: ReadonlyMap<string, string> = new Map([
  ["claudeagent", "claude"], ["claude-code", "claude"], ["claude_code", "claude"], ["claude-acp", "claude"], ["claudecloud", "claude"],
  ["codex-acp", "codex"],
  ["gemini", "antigravity"], ["antigravity-acp", "antigravity"],
  ["cursorcloud", "cursor"],
  ["devincloud", "devin"],
  ["github-copilot", "copilot"], ["github-copilot-cli", "copilot"],
  ["kimi-code", "kimi"], ["kimi-cli", "kimi"],
  ["muse-code", "muse"],
  ["opencode-v2", "opencode2"],
]);

/** The harness id behind any of its spellings; null for none, and for the names of places no harness owns. */
export function canonicalHarnessId(raw: string | null | undefined): string | null {
  const id = raw?.trim().toLowerCase();
  if (!id || id === "builtin" || SHARED_PLACES.has(id)) return null;
  return HARNESS_ALIASES.get(id) ?? id;
}

export interface ActiveHarnessContext {
  /** The registry agent the thread runs, when its driver is only "acpRegistry". */
  readonly agentId?: string | null | undefined;
  readonly providerSkills?: ReadonlyArray<{ readonly harnessId?: string | undefined }> | null | undefined;
}

/** The harness a thread runs in. A registry thread is named by its agent, else by the one harness its own skills name. */
export function resolveActiveHarness(providerDriver: string | null | undefined, context: ActiveHarnessContext = {}): string | null {
  const driver = canonicalHarnessId(providerDriver);
  if (driver !== "acpregistry" && driver !== "opencode") return driver;
  const agent = canonicalHarnessId(context.agentId);
  if (driver === "acpregistry" && agent) return agent;
  const named = new Set((context.providerSkills ?? []).flatMap((skill) => canonicalHarnessId(skill.harnessId) ?? []));
  // One driver runs both OpenCode versions; the skills it reports tell them apart.
  if (driver === "opencode") return named.has("opencode2") ? "opencode2" : driver;
  return named.size === 1 ? ([...named][0] ?? null) : null;
}

export function skillPlace(skill: Pick<ComposerSkillEntry, "source" | "harnessId">): SkillPlace {
  if (skill.source === "workspace" || skill.source === "goat" || skill.source === "builtIn") return skill.source;
  return canonicalHarnessId(skill.harnessId) ?? skill.source;
}

/** The source and harness part of a skill's key. The harness is encoded, so no name can imitate it. */
export function skillScope(skill: Pick<ComposerSkillEntry, "source" | "harnessId">): string {
  if (skill.source === "goat") return "global";
  if (skill.source === "builtIn") return "builtin";
  const harness = canonicalHarnessId(skill.harnessId);
  if (skill.source === "workspace") return harness ? `catalog:workspace@${encodeURIComponent(harness)}` : "catalog:workspace";
  const place = harness ?? skill.source;
  return isSourceKind(place) ? `catalog:${place}` : `catalog:agents@${encodeURIComponent(place)}`;
}

/** The menu row id, which pins and pick counts are stored under. */
export function skillItemIdForCatalogEntry(skill: Pick<ComposerSkillEntry, "source" | "harnessId" | "name">): string {
  return `skill:${skillScope(skill)}:${skill.name}`;
}

const uniquePlaces = (own: SkillPlace, places: ReadonlyArray<SkillPlace>): SkillPlace[] => [...new Set(places)].filter((place) => place !== own);

/** The other places that offer this same skill. */
export function skillAlternates(skill: Pick<ComposerSkillEntry, "source" | "harnessId" | "alsoIn" | "shadowed" | "alsoInHarnesses">): SkillPlace[] {
  const listed = skill.alsoInHarnesses ?? [];
  const harnesses = listed.flatMap((id) => canonicalHarnessId(id) ?? (id.trim().toLowerCase() === "agents" ? "agents" : []));
  // "agents" next to a harness that travels as "agents" only carries it, unless the host lists the shared folder by name too.
  const carrier = harnesses.some((id) => !isSourceKind(id)) && !harnesses.includes("agents");
  const sources = [...(skill.shadowed ?? []), ...(skill.alsoIn ?? [])].filter((source) => !(carrier && source === "agents"));
  return uniquePlaces(skillPlace(skill), [...harnesses, ...sources]);
}

/** The skill with these other places, in the fields the wire uses. */
export function withAlternates(skill: ComposerSkillEntry, places: ReadonlyArray<SkillPlace>): ComposerSkillEntry {
  const { alsoIn: _alsoIn, shadowed: _shadowed, alsoInHarnesses: _alsoInHarnesses, ...rest } = skill;
  const others = uniquePlaces(skillPlace(skill), places);
  const sources = others.filter(isSourceKind);
  const harnesses = others.filter((place) => place === "agents" || !SHARED_PLACES.has(place));
  return {
    ...rest,
    ...(sources.length > 0 ? { alsoIn: sources, shadowed: sources } : {}),
    ...(harnesses.length > 0 ? { alsoInHarnesses: harnesses } : {}),
  };
}

/** The skill as another of its places offers it. The plugin belonged to the first place, so it does not come along. */
export function skillAtPlace(skill: ComposerSkillEntry, place: SkillPlace): ComposerSkillEntry {
  const alternates = [...skillAlternates(skill), skillPlace(skill)];
  const { pluginName: _pluginName, harnessId: _harnessId, ...rest } = skill;
  const moved: ComposerSkillEntry = isSourceKind(place) ? { ...rest, source: place } : { ...rest, source: "agents", harnessId: place };
  return withAlternates(moved, alternates);
}

export const isZone1Place = (place: SkillPlace, activeHarness: string | null): boolean => SHARED_PLACES.has(place) || place === activeHarness;

/** The harness whose folder holds this path: the dotted folder at most two levels above "skills" or "plugins". */
export function harnessPlaceFromPath(path: string): SkillPlace | null {
  const parts = path.replaceAll("\\", "/").split("/");
  const root = parts.findIndex((part) => part === "skills" || part === "plugins");
  for (const at of [root - 1, root - 2]) {
    const folder = parts[at]?.toLowerCase();
    if (!folder?.startsWith(".") || folder === ".") continue;
    if (folder === ".goat" || folder === ".goat2") return "goat";
    if (folder === ".agents") return "agents";
    if (folder === ".cache" || folder === ".local") return null;
    return canonicalHarnessId(folder === ".config" ? parts[at + 1] : folder.slice(1));
  }
  return null;
}

const SOURCE_LABELS: Readonly<Record<string, string>> = { workspace: "Workspace", goat: "GOAT", agents: "Agents", builtIn: "Built in" };
// Drivers whose kind differs from their harness id, and the one without a driver entry of its own.
const DRIVER_BY_HARNESS: ReadonlyMap<string, string> = new Map([["claude", "claudeAgent"]]);

/** The name of a place. Product names, so they are the same in every language; an unknown harness reads as its id in words. */
export function skillPlaceLabel(place: SkillPlace): string {
  if (Object.hasOwn(SOURCE_LABELS, place)) return SOURCE_LABELS[place] ?? place;
  if (place === "opencode2") return "OpenCode 2";
  const driver = DRIVER_BY_HARNESS.get(place) ?? place;
  if (Object.hasOwn(DRIVERS, driver)) return DRIVERS[driver]?.label ?? place;
  const preset = PRESETS.find((entry) => entry.id === place);
  if (preset) return preset.label;
  return place.split(/[-_. ]/).filter(Boolean).map((word) => word.slice(0, 1).toUpperCase() + word.slice(1)).join(" ") || place;
}
