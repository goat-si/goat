// Skills a person pinned in the `/` and `$` menus (#6316): first in those menus and one click away in the composer footer.
import { useSyncExternalStore } from "react";
import { asRecord } from "../lib/records.ts";
import { createStoredValue } from "../lib/storedValue.ts";
import { collectMarkdownCodeRanges } from "./composerMarkdownCodeContext.ts";
import { scanInlineChips } from "./composerMarkdownLinear.ts";
import type { ComposerSkillTriggerItem } from "./composerSkillSlashSources.ts";

export const COMPOSER_PINNED_SKILLS_MAX = 3;
export const PINNED_SKILLS_MAX = 12;

export interface PinnedSkill {
  /** The skill row's id, which names the source too: two sources can offer a skill of the same name. */
  readonly id: string;
  readonly name: string;
  readonly label: string;
}

export function parsePinnedSkills(raw: unknown): ReadonlyArray<PinnedSkill> {
  if (!Array.isArray(raw)) return [];
  const pins: PinnedSkill[] = [];
  for (const entry of raw) {
    const { id, name, label } = asRecord(entry) ?? {};
    if (typeof id !== "string" || typeof name !== "string" || typeof label !== "string" || id === "" || name === "") continue;
    if (!pins.some((pin) => pin.id === id)) pins.push({ id, name, label });
  }
  return pins.slice(0, PINNED_SKILLS_MAX);
}

export const pinnedSkillStore = createStoredValue<ReadonlyArray<PinnedSkill>>("goat2.composer.pinnedSkills.v1", parsePinnedSkills);

export function usePinnedSkills(): ReadonlyArray<PinnedSkill> {
  return useSyncExternalStore(pinnedSkillStore.subscribe, pinnedSkillStore.get, pinnedSkillStore.get);
}

function parseShowPinnedSkillChips(raw: unknown): boolean {
  return typeof raw === "boolean" ? raw : true;
}

export const showPinnedSkillChipsStore = createStoredValue<boolean>("goat2.composer.showPinnedSkillChips.v1", parseShowPinnedSkillChips);

export function useShowPinnedSkillChips(): boolean {
  return useSyncExternalStore(showPinnedSkillChipsStore.subscribe, showPinnedSkillChipsStore.get, showPinnedSkillChipsStore.get);
}

export function setShowPinnedSkillChips(show: boolean): void {
  showPinnedSkillChipsStore.update(() => show);
}

/** What the last pin or unpin did, for the menu's status line. `count` tells two equal ones apart. */
export interface PinChange {
  readonly result: "pinned" | "unpinned" | "full";
  readonly label: string;
  readonly count: number;
}
let lastChange: PinChange | null = null;
const changeListeners = new Set<() => void>();
const subscribeToChange = (onChange: () => void) => {
  changeListeners.add(onChange);
  return () => { changeListeners.delete(onChange); };
};
const readChange = () => lastChange;

export function useLastPinChange(): PinChange | null {
  return useSyncExternalStore(subscribeToChange, readChange, readChange);
}

/** Pins a skill, or unpins it when it is pinned. "full" changes nothing once PINNED_SKILLS_MAX are pinned. */
export function togglePinnedSkill(skill: Pick<ComposerSkillTriggerItem, "id" | "name" | "displayName">): "pinned" | "unpinned" | "full" {
  let result: "pinned" | "unpinned" | "full" = "full";
  pinnedSkillStore.update((pins) => {
    if (pins.some((pin) => pin.id === skill.id)) {
      result = "unpinned";
      return pins.filter((pin) => pin.id !== skill.id);
    }
    if (pins.length >= PINNED_SKILLS_MAX) return pins;
    result = "pinned";
    return [...pins, { id: skill.id, name: skill.name, label: skill.displayName }];
  });
  lastChange = { result, label: skill.displayName, count: (lastChange?.count ?? 0) + 1 };
  for (const listener of [...changeListeners]) listener();
  return result;
}

/** Alt+P, by key code (Option+P types a letter on macOS), and never while an input method composes. */
export function isPinShortcut(event: KeyboardEvent): boolean {
  return event.code === "KeyP" && event.altKey && !event.metaKey && !event.ctrlKey && !event.shiftKey && !event.isComposing && event.keyCode !== 229;
}

interface MenuRow { readonly id: string; readonly kind: string; readonly category: string }

/** The rows of a menu opened without a query (or bare `/skill:`), with pinned skills in their own group first. */
export function promotePinnedSkills<Row extends MenuRow>(items: ReadonlyArray<Row>, pins: ReadonlyArray<PinnedSkill>, query: string): ReadonlyArray<Row> {
  const trimmed = query.trim().toLowerCase();
  if (pins.length === 0 || (trimmed !== "" && trimmed !== "skill:")) return items;
  const promoted = pins.flatMap((pin) => {
    const row = items.find((item) => item.kind === "skill" && item.id === pin.id);
    return row ? [row] : [];
  });
  if (promoted.length === 0) return items;
  return [...promoted.map((row) => ({ ...row, category: "Pinned" })), ...items.filter((item) => !promoted.includes(item))];
}

/** Up to 3 pinned skills this thread can use as composer chips. `offered` is null while its skills are unread. */
export function pinnedSkillsFor(pins: ReadonlyArray<PinnedSkill>, offered: ReadonlyArray<{ readonly id: string }> | null): ReadonlyArray<PinnedSkill> {
  const available = offered === null ? pins : pins.filter((pin) => offered.some((skill) => skill.id === pin.id));
  return available.slice(0, COMPOSER_PINNED_SKILLS_MAX);
}

/** Exact non-code token spans of `source` (e.g. `$code-review`) using a single O(N) scan. */
export function findSkillTokenRanges(text: string, source: string): Array<{ readonly start: number; readonly end: number }> {
  if (!source) return [];
  const codeRanges = collectMarkdownCodeRanges(text);
  const ranges: Array<{ readonly start: number; readonly end: number }> = [];
  let codeIdx = 0;
  for (const match of scanInlineChips(text)) {
    const skillSource = match.captures[5];
    if (skillSource !== source) continue;
    const start = match.index + match.full.length - skillSource.length;
    while (codeIdx < codeRanges.length && (codeRanges[codeIdx]?.end ?? 0) <= start) codeIdx += 1;
    const code = codeRanges[codeIdx];
    if (code && code.start <= start && start < code.end) continue;
    ranges.push({ start, end: start + skillSource.length });
  }
  return ranges;
}

/** Whether plain draft text names this skill as a standalone inline skill token. */
export function draftHasSkill(draft: string, source: string): boolean {
  return findSkillTokenRanges(draft, source).length > 0;
}

/** Removes standalone occurrences of `source` (and one adjacent space) from plain draft text. */
export function removeSkillFromDraftText(draft: string, source: string): string {
  const ranges = findSkillTokenRanges(draft, source);
  if (ranges.length === 0) return draft;
  let next = draft;
  for (let i = ranges.length - 1; i >= 0; i -= 1) {
    const range = ranges[i];
    if (!range) continue;
    const before = range.start > 0 ? next.charAt(range.start - 1) : "";
    const after = next.charAt(range.end);
    const hasSpaceAfter = after === " ";
    const hasSpaceBefore = before === " ";
    const spaceAfterIsEnd = hasSpaceAfter && (range.end + 1 === next.length || next.charAt(range.end + 1) === "\n");
    const removeFrom = hasSpaceBefore && (!hasSpaceAfter || spaceAfterIsEnd) ? range.start - 1 : range.start;
    const removeTo = hasSpaceAfter ? range.end + 1 : range.end;
    next = next.slice(0, removeFrom) + next.slice(removeTo);
  }
  return next;
}
