// GOAT Artifacts P1-D: how the shell groups artifacts: by machine (this one first), then by project (a project's
// artifacts, then those without one), newest first inside each, as the Artifacts sidebar and the thread sidebar's
// per-project "Artifacts (N)" rows draw them.
import type { ArtifactRecord, MachineRef } from "@goat2/contracts-rs";
import { artifactsScopeKey, type ArtifactsFeed, type ArtifactsScopeStatus } from "../host/artifacts.ts";

export interface ArtifactProjectGroup {
  /** null: artifacts with no project. */
  readonly projectId: string | null;
  readonly title: string | null;
  readonly artifacts: readonly ArtifactRecord[];
}

export interface ArtifactMachineGroup {
  readonly machine: MachineRef | null;
  readonly status: ArtifactsScopeStatus;
  readonly message: string | null;
  readonly projects: readonly ArtifactProjectGroup[];
  readonly count: number;
}

export function matchesArtifactQuery(artifact: ArtifactRecord, query: string): boolean {
  const q = query.trim().toLocaleLowerCase();
  return q === "" || artifact.title.toLocaleLowerCase().includes(q) || artifact.kind.toLocaleLowerCase().includes(q);
}

export function groupArtifacts(
  feed: ArtifactsFeed,
  machines: readonly (MachineRef | null)[],
  projectTitle: (machine: MachineRef | null, projectId: string) => string | null,
  query = "",
): ArtifactMachineGroup[] {
  return machines.map((machine) => {
    const scope = feed.scopes[artifactsScopeKey(machine)];
    const byProject = new Map<string | null, ArtifactRecord[]>();
    for (const artifact of scope?.artifacts ?? []) {
      if (!matchesArtifactQuery(artifact, query)) continue;
      const key = artifact.projectId ?? null;
      const list = byProject.get(key);
      if (list) list.push(artifact); else byProject.set(key, [artifact]);
    }
    const projects: ArtifactProjectGroup[] = [...byProject.entries()]
      .map(([projectId, artifacts]) => ({ projectId, title: projectId === null ? null : projectTitle(machine, projectId), artifacts }))
      .sort((a, b) => (a.projectId === null ? 1 : b.projectId === null ? -1 : (a.title ?? a.projectId).localeCompare(b.title ?? b.projectId)));
    const count = projects.reduce((n, p) => n + p.artifacts.length, 0);
    return { machine, status: scope?.status ?? "loading", message: scope?.message ?? null, projects, count };
  });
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
