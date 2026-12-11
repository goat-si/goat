// GOAT Artifacts P1-D: "open this artifact in the Artifacts destination" from anywhere in the tree (the thread
// sidebar with no thread open, the bot library) without threading a callback through every surface. App.tsx listens,
// switches to mode "artifacts" and, since ART-UX (owner 2026-12-08), puts the artifact's tab in the page's own panel
// (the thread panel's tabs, kept under ARTIFACTS_PAGE_PANEL_ID), which fills the page's main area while open.
import type { MachineRef } from "@goat2/contracts-rs";

export interface ArtifactDestination {
  readonly artifactId: string;
  readonly machine: MachineRef | null;
  /** The tab's title until the record arrives. */
  readonly title?: string | null;
  /** The version to show; absent shows the latest. */
  readonly version?: number | null;
}

/** The right panel key of the Artifacts page's own panel (no thread has this id). */
export const ARTIFACTS_PAGE_PANEL_ID = "goat2-artifacts-page";

/** The tab openArtifactInThreadPanel takes for a destination. */
export function artifactPanelTab(target: ArtifactDestination) {
  return { artifactId: target.artifactId, machine: target.machine, title: target.title ?? target.artifactId, version: target.version ?? null };
}

const listeners = new Set<(target: ArtifactDestination) => void>();
const studioListeners = new Set<() => void>();
const threadListeners = new Set<(threadId: string | null, machine: MachineRef | null) => void>();
const revisionListeners = new Set<(threadId: string | null, machine: MachineRef | null, prompt: string) => void>();

export function requestArtifactRevision(threadId: string | null, machine: MachineRef | null, prompt: string): void {
  for (const listener of revisionListeners) listener(threadId, machine, prompt);
}

export function onRequestArtifactRevision(listener: (threadId: string | null, machine: MachineRef | null, prompt: string) => void): () => void {
  revisionListeners.add(listener);
  return () => { revisionListeners.delete(listener); };
}

export function openArtifactSourceThread(threadId: string | null, machine: MachineRef | null): void {
  for (const listener of threadListeners) listener(threadId, machine);
}

export function onOpenArtifactSourceThread(listener: (threadId: string | null, machine: MachineRef | null) => void): () => void {
  threadListeners.add(listener);
  return () => { threadListeners.delete(listener); };
}

export function openArtifactsStudio(): void {
  for (const listener of studioListeners) listener();
}

export function onOpenArtifactsStudio(listener: () => void): () => void {
  studioListeners.add(listener);
  return () => { studioListeners.delete(listener); };
}

export function openInArtifacts(target: ArtifactDestination): boolean {
  for (const listener of listeners) listener(target);
  return listeners.size > 0;
}

export function onOpenInArtifacts(listener: (target: ArtifactDestination) => void): () => void {
  listeners.add(listener);
  return () => { listeners.delete(listener); };
}
