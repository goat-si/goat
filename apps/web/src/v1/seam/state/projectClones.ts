// Bridge for v1 state/projectClones.ts @ 916b5ccc1b2: the local host owns clone snapshots.
import { useSyncExternalStore } from "react";
import { ProjectId, type EnvironmentId, type ProjectCloneSnapshot, type ScopedProjectRef } from "@goat/contracts";
import type { ProjectCloneSnapshot as HostClone } from "@goat2/contracts-rs";
import { scopedProjectKey } from "@goat/client-runtime/environment";
import { GOAT2_ENVIRONMENT_ID } from "../goat2/environment";

export type CloneSnapshot = ProjectCloneSnapshot & { readonly cloneId: string; readonly errorReason: string | null };
let clones: ReadonlyArray<CloneSnapshot> = [];
let silenceVersion = 0;
const silenced = new Set<string>();
const holds: ReadonlySet<string> = new Set();
const listeners = new Set<() => void>();
const subscribe = (listener: () => void) => { listeners.add(listener); return () => { listeners.delete(listener); }; };
const emit = () => { for (const listener of listeners) listener(); };
export function setHostProjectClones(next: ReadonlyArray<HostClone>) {
  clones = next.map((clone) => ({ ...clone, projectId: ProjectId.make(clone.projectId ?? clone.cloneId), repository: null }));
  emit();
}
export function useEnvironmentProjectClones(environmentId: EnvironmentId): ReadonlyArray<CloneSnapshot> {
  const snapshot = useSyncExternalStore(subscribe, () => clones, () => clones);
  return environmentId === GOAT2_ENVIRONMENT_ID ? snapshot : EMPTY;
}
const EMPTY: ReadonlyArray<CloneSnapshot> = [];
export function useProjectClone(ref: ScopedProjectRef | null): CloneSnapshot | null {
  const snapshot = useSyncExternalStore(subscribe, () => clones, () => clones);
  return ref?.environmentId === GOAT2_ENVIRONMENT_ID ? snapshot.find((clone) => clone.projectId === ref.projectId) ?? null : null;
}
export function findHostProjectClone(id: string): CloneSnapshot | undefined { return clones.find((clone) => clone.cloneId === id || clone.projectId === id); }
export function useProjectCloneToastSilenceVersion() { return useSyncExternalStore(subscribe, () => silenceVersion, () => silenceVersion); }
export function useProjectCloneToastHolds() { return holds; }
export function isProjectCloneToastSilenced(ref: ScopedProjectRef) { return silenced.has(scopedProjectKey(ref)); }
export function silenceProjectCloneToasts(ref: ScopedProjectRef) { if (!silenced.has(scopedProjectKey(ref))) { silenced.add(scopedProjectKey(ref)); silenceVersion++; emit(); } }
export function clearProjectCloneStateForTests() { clones = []; silenced.clear(); silenceVersion++; emit(); }

export { formatCloneFailureMessage } from "../goat2/projectCloneFormatting";
