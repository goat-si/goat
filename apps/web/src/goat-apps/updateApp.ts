import "../i18n/groups/goatApps.ts";
import { confirmWithDialogFallback } from "../confirmDialog.ts";
import { webT } from "../i18n/index.ts";
import { storesBeforeChange, unsavedInputOfApp } from "./appPages.ts";
import type { AppsApiResult } from "./appsApi.ts";
import { isComparedWith, needsConsent, type AppUpdateDiff } from "./appUpdateDiff.ts";
import { goatAppsStore } from "./GoatAppsStore.ts";
import { previewReleaseApp, type ReleasePreview } from "./releaseApi.ts";
import type { CatalogEntry, GoatAppRelease, InstalledGoatApp } from "./types.ts";
import { marksUpdating, sourceKey, useUpdateChecks, type AppUpdateTarget } from "./updateChecks.ts";
import { askForUpdateConsent } from "./updateConsent.ts";

/** Null: the person stays with the version there is. */
type Updated = AppsApiResult<InstalledGoatApp> | null;

/** A change that loads the open pages of an app again, once they stored what was done in them last. */
async function changesPages({ manifest: { id, name } }: InstalledGoatApp, isSameHost: () => boolean, change: () => Promise<Updated>): Promise<Updated> {
  const unsaved = unsavedInputOfApp(id);
  const agrees = (question: "goatApps.update.unsaved" | "goatApps.update.notStored" | "goatApps.permissions.confirmReload") =>
    confirmWithDialogFallback(webT(question, { name }), { initialFocus: "cancel" });
  if (unsaved !== null && !await agrees(unsaved === "yes" ? "goatApps.update.unsaved" : "goatApps.permissions.confirmReload")) return null;
  return storesBeforeChange(id, async (isAllStored) => {
    // The host refused the last change, or the app needs too long for it. It can be an agent's, in another thread than the one that was asked about.
    if (!isAllStored && !await agrees("goatApps.update.notStored")) return null;
    return isSameHost() ? change() : null;
  });
}

/** One update of an app at a time, whoever in this window began it. What a person agreed to is for the host it was asked about. */
async function alone(appId: string, update: (isSameHost: () => boolean) => Promise<Updated>): Promise<Updated> {
  if (useUpdateChecks.getState().updating.has(appId)) return null;
  const { generation } = goatAppsStore;
  const isSameHost = () => generation === goatAppsStore.generation;
  marksUpdating(appId, true);
  try {
    return await update(isSameHost);
  } finally {
    if (isSameHost()) marksUpdating(appId, false);
  }
}

/** Asks about what the previewed version changes, and then takes it. */
async function takes(app: InstalledGoatApp, diff: AppUpdateDiff | undefined, isSameHost: () => boolean, change: () => Promise<Updated>): Promise<Updated> {
  if (diff && needsConsent(diff) && !await askForUpdateConsent({ name: app.manifest.name, diff })) return null;
  return changesPages(app, isSameHost, change);
}

/** The release exactly as it was offered. Its author may have replaced the file since. */
async function offeredRelease(appId: string, repoUrl: string, { tag, assetName, assetSha256 }: GoatAppRelease): Promise<AppsApiResult<ReleasePreview>> {
  const { generation } = goatAppsStore;
  const preview = await previewReleaseApp({ repoUrl, tag, assetName });
  if (generation !== goatAppsStore.generation) return { ok: false, code: "aborted", message: "Request aborted." };
  if (!preview.ok) return goatAppsStore.refused(preview);
  const { value } = preview;
  if (value.assetSha256 === assetSha256 && value.manifest.id === appId) return preview;
  return goatAppsStore.refused({ ok: false, code: "release_changed", message: webT("goatApps.update.releaseChanged") });
}

/** Somebody chose another version since the person saw this one. */
function refusesOther() {
  void goatAppsStore.refresh();
  return goatAppsStore.refused({ ok: false, code: "app_changed", message: webT("goatApps.update.releaseChanged") } as const);
}

/** Takes an app to another version, which loads its open pages again. */
export function updateApp(app: InstalledGoatApp, to: AppUpdateTarget): Promise<Updated> {
  const { id } = app.manifest;
  return alone(id, async (isSameHost) => {
    if (to.kind === "commit_sha") return changesPages(app, isSameHost, async () => {
      const now = goatAppsStore.getSnapshot().installed.find((each) => each.manifest.id === id);
      return now && sourceKey(now) === sourceKey(app) ? goatAppsStore.updateSha(id, to.commitSha, true) : refusesOther();
    });
    const preview = await offeredRelease(id, app.source.repoUrl ?? "", to);
    if (!preview.ok) return preview;
    const { value } = preview;
    if (!value.updateDiff) return goatAppsStore.refused({ ok: false, code: "release_changed", message: webT("goatApps.update.releaseChanged") });
    if (!isComparedWith(app, value.updateDiff)) return refusesOther();
    return takes(app, value.updateDiff, isSameHost, () => goatAppsStore.updateRelease(id, value));
  });
}

/** Takes an installed app to the version that the person just previewed in the import dialog. An older host gives no diff. */
export function updateFromPreview(app: InstalledGoatApp, diff: AppUpdateDiff | undefined, change: () => Promise<Updated>): Promise<Updated> {
  return alone(app.manifest.id, (isSameHost) => takes(app, diff, isSameHost, change));
}

export async function installFromCatalog({ id, repoUrl, pinnedSha, release }: CatalogEntry): Promise<AppsApiResult<InstalledGoatApp>> {
  if (!release) return goatAppsStore.install({ repoUrl, commitSha: pinnedSha });
  const preview = await offeredRelease(id, repoUrl, release);
  if (!preview.ok) return preview;
  if (!preview.value.updateDiff) return goatAppsStore.install(preview.value);
  // Another window installed it meanwhile.
  void goatAppsStore.refresh();
  return { ok: false, code: "app_changed", message: "" };
}
