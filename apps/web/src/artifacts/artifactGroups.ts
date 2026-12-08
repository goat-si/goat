// GOAT Artifacts P1-D: lookups over the artifacts feed (a machine's, a project's, a thread's artifacts, one artifact) and
// the list's search and "3 min ago" text. ArtifactsMode.tsx groups one machine's list by project itself (ART-UX).
import type { ArtifactRecord, MachineRef } from "@goat2/contracts-rs";
import { artifactsScopeKey, type ArtifactsFeed } from "../host/artifacts.ts";

export function matchesArtifactQuery(artifact: ArtifactRecord, query: string): boolean {
  const q = query.trim().toLocaleLowerCase();
  return q === "" || artifact.title.toLocaleLowerCase().includes(q) || artifact.kind.toLocaleLowerCase().includes(q);
}

/** A project's artifacts on one machine, newest first. */
export function projectArtifacts(feed: ArtifactsFeed, machine: MachineRef | null, projectId: string): readonly ArtifactRecord[] {
  return (feed.scopes[artifactsScopeKey(machine)]?.artifacts ?? []).filter((a) => a.projectId === projectId);
}

/** A thread's artifacts on one machine, newest first. */
export function threadArtifacts(feed: ArtifactsFeed, machine: MachineRef | null, threadId: string): readonly ArtifactRecord[] {
  return (feed.scopes[artifactsScopeKey(machine)]?.artifacts ?? []).filter((a) => a.threadId === threadId);
}

export function findArtifact(feed: ArtifactsFeed, machine: MachineRef | null, artifactId: string): ArtifactRecord | null {
  return feed.scopes[artifactsScopeKey(machine)]?.artifacts.find((a) => a.artifactId === artifactId) ?? null;
}

/** "3 min ago" in the reader's language. */
export function relativeTime(ms: number, now: number, locale: string): string {
  const seconds = Math.round((ms - now) / 1000);
  const format = new Intl.RelativeTimeFormat(locale, { numeric: "auto" });
  const abs = Math.abs(seconds);
  if (abs < 60) return format.format(seconds, "second");
  if (abs < 3600) return format.format(Math.round(seconds / 60), "minute");
  if (abs < 86_400) return format.format(Math.round(seconds / 3600), "hour");
  return format.format(Math.round(seconds / 86_400), "day");
}
