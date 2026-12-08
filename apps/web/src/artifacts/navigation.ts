// GOAT Artifacts P1-D: "open this artifact in the Artifacts destination" from anywhere in the tree (the thread
// sidebar, the right panel's viewer) without threading a callback through every surface. App.tsx listens and
// switches to mode "artifacts" with the artifact selected.
import type { MachineRef } from "@goat2/contracts-rs";

export interface ArtifactDestination {
  readonly artifactId: string;
  readonly machine: MachineRef | null;
}

const listeners = new Set<(target: ArtifactDestination) => void>();

export function openInArtifacts(target: ArtifactDestination): boolean {
  for (const listener of listeners) listener(target);
  return listeners.size > 0;
}

export function onOpenInArtifacts(listener: (target: ArtifactDestination) => void): () => void {
  listeners.add(listener);
  return () => { listeners.delete(listener); };
}
