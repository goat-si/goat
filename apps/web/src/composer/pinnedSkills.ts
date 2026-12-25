// Skills a person pinned in the `/` and `$` menus (#6316): first in those menus and one click away in the composer footer.
import { useSyncExternalStore } from "react";
import { asRecord } from "../lib/records.ts";
import { createStoredValue } from "../lib/storedValue.ts";
import type { ComposerSkillTriggerItem } from "./composerSkillSlashSources.ts";

export const PINNED_SKILLS_MAX = 3;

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

/** Pins a skill, or unpins it when it is pinned. "full" changes nothing: three are pinned already. */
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

/** The rows of a menu opened without a query, with the pinned skills it offers in their own group first. */
export function promotePinnedSkills<Row extends MenuRow>(items: ReadonlyArray<Row>, pins: ReadonlyArray<PinnedSkill>, query: string): ReadonlyArray<Row> {
  if (pins.length === 0 || query.trim() !== "") return items;
  const promoted = pins.flatMap((pin) => {
    const row = items.find((item) => item.kind === "skill" && item.id === pin.id);
    return row ? [row] : [];
  });
  if (promoted.length === 0) return items;
  return [...promoted.map((row) => ({ ...row, category: "Pinned" })), ...items.filter((item) => !promoted.includes(item))];
}

/** The pins this thread can use. `offered` is null while its skills are not read yet: then every pin shows. */
export function pinnedSkillsFor(pins: ReadonlyArray<PinnedSkill>, offered: ReadonlyArray<{ readonly id: string }> | null): ReadonlyArray<PinnedSkill> {
  return offered === null ? pins : pins.filter((pin) => offered.some((skill) => skill.id === pin.id));
}

/** Whether the draft names this skill already (`source` is the chip's text, such as `$code-review`). */
export function draftHasSkill(draft: string, source: string): boolean {
  for (let at = draft.indexOf(source); at !== -1; at = draft.indexOf(source, at + 1)) {
    if (!/[\p{L}\p{N}_:-]/u.test(draft.charAt(at + source.length))) return true;
  }
  return false;
}
