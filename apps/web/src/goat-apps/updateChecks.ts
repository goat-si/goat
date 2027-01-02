// What GitHub said about newer versions of the installed apps, as the host heard it, and which one an app is offered.
import { create } from "zustand";
import { OFFICIAL_APPS_CATALOG } from "./catalog.ts";
import { goatAppsStore } from "./GoatAppsStore.ts";
import { checkAppUpdates, type AppUpdateCheck } from "./releaseApi.ts";
import type { CatalogEntry, GoatAppRelease, InstalledGoatApp } from "./types.ts";

/** The host keeps an answer as long. A window that stays open asks again after it. */
const ASKS_AGAIN_MS = 6 * 60 * 60_000;

export type AppUpdateTarget =
  | { readonly kind: "commit_sha"; readonly commitSha: string }
  | ({ readonly kind: "release" } & GoatAppRelease);

interface Result extends AppUpdateCheck {
  /** What was installed when the host was asked. The answer says nothing about any other version. */
  readonly of: string;
  /** The person asked, and wants to read that there is nothing new too. */
  readonly isAskedFor: boolean;
}

interface UpdateChecksState {
  readonly results: ReadonlyMap<string, Result>;
  /** Apps that the person asked about and waits for. */
  readonly checking: ReadonlySet<string>;
  /** Why the last check that the person asked for has no answer, or what it found. */
  readonly outcome: "found" | "failed" | null;
  /** Apps whose update is under way, from its preview on. */
  readonly updating: ReadonlySet<string>;
}

const NOTHING: UpdateChecksState = { results: new Map(), checking: new Set(), outcome: null, updating: new Set() };
export const useUpdateChecks = create<UpdateChecksState>()(() => NOTHING);

const officialEntry = (id: string): CatalogEntry | undefined => OFFICIAL_APPS_CATALOG.find((entry) => entry.id === id);

/** Whether GitHub can have a newer version: of an app from a release, and of one that GOAT itself offers. */
export function isCheckable({ manifest, source }: InstalledGoatApp): boolean {
  if (source.kind === "local" || source.kind === "local_dir") return false;
  return source.kind === "github_release" || officialEntry(manifest.id) !== undefined;
}

const sourceKey = ({ bundleId, source }: InstalledGoatApp) =>
  JSON.stringify([source.kind, source.repoUrl?.toLowerCase(), source.commitSha, source.releaseTag, source.assetSha256, bundleId]);

export function updateCheckOf(app: InstalledGoatApp, { results }: UpdateChecksState): Result | undefined {
  const result = results.get(app.manifest.id);
  return result?.of === sourceKey(app) ? result : undefined;
}

/** What the catalog has for who still runs an earlier commit of it. Files that the person changed win over new ones, and a fork may not have them. */
function catalogUpdate({ manifest, source, remix }: InstalledGoatApp): AppUpdateTarget | null {
  const entry = officialEntry(manifest.id);
  if (!entry || source.kind === "github_release" || !entry.formerShas.includes(source.commitSha ?? "")) return null;
  if (source.repoUrl?.toLowerCase() !== entry.repoUrl.toLowerCase() || remix?.modifiedFiles.length) return null;
  return entry.release ? { kind: "release", ...entry.release } : { kind: "commit_sha", commitSha: entry.pinnedSha };
}

export function offeredUpdate(app: InstalledGoatApp, checks: UpdateChecksState): AppUpdateTarget | null {
  const check = updateCheckOf(app, checks);
  if (check?.state === "available" && check.release) return { kind: "release", ...check.release };
  const own = catalogUpdate(app);
  // Without an answer the catalog is right. A commit of the catalog can also be newer than the last release.
  return !check || check.state === "unknown" || (check.state === "current" && own?.kind === "commit_sha") ? own : null;
}

export function goatAppHasDeviation(app: InstalledGoatApp, checks: UpdateChecksState): boolean {
  return Boolean(
    app.remix?.active ||
    offeredUpdate(app, checks) ||
    updateCheckOf(app, checks)?.state === "digest_changed_warning" ||
    app.permissions.network ||
    (app.notGranted && app.notGranted.length > 0) ||
    (app.manifest.level === 2 && app.sidecarConsentAccepted === false),
  );
}

const changed = (set: ReadonlySet<string>, ids: readonly string[], on: boolean) =>
  on ? new Set([...set, ...ids]) : new Set([...set].filter((id) => !ids.includes(id)));

export function marksUpdating(appId: string, on: boolean): void {
  useUpdateChecks.setState(({ updating }) => ({ updating: changed(updating, [appId], on) }));
}

/** Without `appIds`: every app that can have one. `force`: the person asked. */
export async function checkForUpdates({ appIds, force }: { readonly appIds?: readonly string[] | undefined; readonly force: boolean }): Promise<void> {
  const { generation } = goatAppsStore;
  const asked = goatAppsStore.getSnapshot().installed.filter((app) => isCheckable(app) && (appIds?.includes(app.manifest.id) ?? true));
  const ids = asked.map((app) => app.manifest.id);
  if (ids.length === 0) return;
  if (force) useUpdateChecks.setState(({ checking }) => ({ checking: changed(checking, ids, true), outcome: null }));
  const res = await checkAppUpdates({ appIds: ids, force });
  if (generation !== goatAppsStore.generation) return;
  const sources = new Map(asked.map((app) => [app.manifest.id, sourceKey(app)]));
  const news = (res.ok ? res.value.updates : []).flatMap((update) => {
    const of = sources.get(update.appId);
    return of === undefined ? [] : [[update.appId, { ...update, of, isAskedFor: force }] as const];
  });
  useUpdateChecks.setState(({ results, checking, outcome }) => ({
    results: new Map([...results, ...news]),
    ...(force && { checking: changed(checking, ids, false) }),
    outcome: force ? (res.ok ? "found" : "failed") : outcome,
  }));
}

/** What was asked for without a word to the person, in this session with the host. */
let quiet = { generation: -1, at: 0, sources: new Set<string>() };
let isQueued = false;

/** Asks once about each installed version, and again after hours, while somebody looks at the apps. */
export function ensureUpdatesChecked(): void {
  if (isQueued) return;
  isQueued = true;
  queueMicrotask(() => {
    isQueued = false;
    const { loaded, installed } = goatAppsStore.getSnapshot();
    if (!loaded) return;
    const { generation } = goatAppsStore;
    if (quiet.generation !== generation || Date.now() - quiet.at > ASKS_AGAIN_MS) quiet = { generation, at: Date.now(), sources: new Set() };
    const unseen = installed.filter((app) => isCheckable(app) && !quiet.sources.has(sourceKey(app)));
    if (unseen.length === 0) return;
    for (const app of unseen) quiet.sources.add(sourceKey(app));
    void checkForUpdates({ appIds: unseen.map((app) => app.manifest.id), force: false });
  });
}

let session = goatAppsStore.generation;
// Another account or host has other apps.
goatAppsStore.subscribe(() => {
  if (session === goatAppsStore.generation) return;
  session = goatAppsStore.generation;
  useUpdateChecks.setState(NOTHING);
});
