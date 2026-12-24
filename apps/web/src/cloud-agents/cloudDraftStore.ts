// The new thread's cloud choice, outside React because the composer's Send, the second row and the panel all read it. It is off for
// every new draft: a start can cost money, so a person turns it on each time. It is small on purpose. It loads with the composer.
import { useSyncExternalStore } from "react";
import { subscribeNewThreadDraft, readNewThreadDraft } from "../newThreadDraft.ts";
import type { CloudChoices } from "./cloudSpawn.ts";
import type { CloudTarget } from "./cloudTargets.ts";

export interface CloudDraft {
  /** null: the thread runs on a machine of the mesh, as always. */
  readonly target: CloudTarget | null;
  readonly choices: CloudChoices;
  /** A person chose to start without the project's repository. */
  readonly withoutRepository: boolean;
  /** The check a person chose to start in spite of (cloudCheck.ts checkKey): its repository could not be verified. */
  readonly startAnyway: string | null;
  readonly panelOpen: boolean;
  /** An earlier start has no known outcome. The panel asks whether this one is meant as another. */
  readonly openStart: boolean;
}

const NO_CHOICES: CloudChoices = { model: null, effort: null, vmPreset: null, operatingSystem: null, limit: "" };
const OFF: CloudDraft = { target: null, choices: NO_CHOICES, withoutRepository: false, startAnyway: null, panelOpen: false, openStart: false };
let state = OFF;
let generation = readNewThreadDraft().generation;
const listeners = new Set<() => void>();

function set(next: CloudDraft) {
  if (next === state) return;
  state = next;
  for (const listener of [...listeners]) listener();
}

// A draft begun anew starts on a machine again.
subscribeNewThreadDraft(() => {
  const next = readNewThreadDraft().generation;
  if (next === generation) return;
  generation = next;
  resetCloudDraft();
});

export const readCloudDraft = (): CloudDraft => state;
export function resetCloudDraft(): void { set(OFF); }
/** Another account answers for other repositories and offers other machines, so what was accepted for the last one is gone. */
export function pickCloudTarget(target: CloudTarget | null): void {
  set({ ...OFF, target, panelOpen: state.panelOpen });
}
export function changeCloudDraft(patch: Partial<Omit<CloudDraft, "target">>): void { set({ ...state, ...patch }); }
export function changeCloudChoices(patch: Partial<CloudChoices>): void { set({ ...state, choices: { ...state.choices, ...patch } }); }

const subscribe = (listener: () => void) => { listeners.add(listener); return () => { listeners.delete(listener); }; };
export function useCloudDraft(): CloudDraft { return useSyncExternalStore(subscribe, readCloudDraft, readCloudDraft); }
