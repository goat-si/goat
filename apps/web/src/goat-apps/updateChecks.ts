// What GitHub said about newer versions of the installed apps, as the host heard it, and which one an app is offered.
import { create } from "zustand";
import { OFFICIAL_APPS_CATALOG } from "./catalog.ts";
import { goatAppsStore } from "./GoatAppsStore.ts";
import { checkAppUpdates, type AppUpdateCheck } from "./releaseApi.ts";
import type { CatalogEntry, GoatAppRelease, InstalledGoatApp } from "./types.ts";

/** The host keeps an answer as long. A window that stays open asks again after it, and sooner when there was none. */
const ASKS_AGAIN_MS = 6 * 60 * 60_000;
const ASKS_SOONER_MS = 5 * 60_000;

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

/** What exactly is installed, and from where. */
export const sourceKey = ({ bundleId, source }: InstalledGoatApp) =>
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

/** Whether the stable version in one tag is later than the one in the other. */
function isLater(tag: string, than: string): boolean {
  const numbers = (of: string) => of.replace(/^v/, "").split("-", 1).flatMap((version) => version.split(".").map(Number));
  const before = numbers(than), at = numbers(tag).findIndex((number, index) => number !== before[index]);
  return at >= 0 && (numbers(tag)[at] ?? 0) > (before[at] ?? 0);
}

export function offeredUpdate(app: InstalledGoatApp, checks: UpdateChecksState): AppUpdateTarget | null {
  const check = updateCheckOf(app, checks), own = catalogUpdate(app);
  if (check?.state === "available" && check.release) {
    // GOAT knows the file of its own entry. Only a later release goes before it.
    return own?.kind === "release" && !isLater(check.release.tag, own.tag) ? own : { kind: "release", ...check.release };
  }
  // Without a later release the catalog is right: its entry is newer than each commit it offers it for. A warning or a skip stands.
  return !check || check.state === "unknown" || check.state === "current" ? own : null;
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
export async function checkForUpdates({ appIds, force }: { readonly appIds?: readonly string[] | undefined; readonly force: boolean }): Promise<readonly Result[]> {
  const { generation } = goatAppsStore;
  const asked = goatAppsStore.getSnapshot().installed.filter((app) => isCheckable(app) && (appIds?.includes(app.manifest.id) ?? true));
  const ids = asked.map((app) => app.manifest.id);
  if (ids.length === 0) return [];
  if (force) useUpdateChecks.setState(({ checking }) => ({ checking: changed(checking, ids, true), outcome: null }));
  const res = await checkAppUpdates({ appIds: ids, force });
  if (generation !== goatAppsStore.generation) return [];
  const sources = new Map(asked.map((app) => [app.manifest.id, sourceKey(app)]));
  const news = (res.ok ? res.value.updates : []).flatMap((update) => {
    const of = sources.get(update.appId);
    return of === undefined ? [] : [[update.appId, { ...update, of, isAskedFor: force }] as const];
  });
  // A repository without a release is an answer too.
  const hasFailed = !res.ok || news.some(([, { state, error }]) => state === "unknown" && error !== "release_not_found");
  useUpdateChecks.setState(({ results, checking, outcome }) => ({
    // Without an answer nobody knows any more whether a version is the newest one.
    results: new Map([...[...results].filter(([id, { state }]) => res.ok || state !== "current" || !ids.includes(id)), ...news]),
    ...(force && { checking: changed(checking, ids, false) }),
    outcome: force ? (hasFailed ? "failed" : "found") : outcome,
  }));
  return news.map(([, result]) => result);
}

/** Until when each version needs no other look, in this session with the host. */
let quiet = { generation: -1, until: new Map<string, number>() };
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
    if (quiet.generation !== generation) quiet = { generation, until: new Map() };
    const now = Date.now(), { until } = quiet;
    const due = installed.filter((app) => isCheckable(app) && (until.get(sourceKey(app)) ?? 0) <= now);
    if (due.length === 0) return;
    for (const app of due) until.set(sourceKey(app), now + ASKS_SOONER_MS);
    void checkForUpdates({ appIds: due.map((app) => app.manifest.id), force: false }).then((checks) => {
      for (const { of, state, error } of checks) if (state !== "unknown" || error === "release_not_found") until.set(of, now + ASKS_AGAIN_MS);
    });
  });
}

let session = goatAppsStore.generation;
// Another account or host has other apps.
goatAppsStore.subscribe(() => {
  if (session === goatAppsStore.generation) return;
  session = goatAppsStore.generation;
  useUpdateChecks.setState(NOTHING);
});
