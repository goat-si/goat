import "../i18n/groups/goatApps.ts";
import { confirmWithDialogFallback } from "../confirmDialog.ts";
import { webT } from "../i18n/index.ts";
import { storesBeforeChange, unsavedInputOfApp } from "./appPages.ts";
import type { AppsApiResult } from "./appsApi.ts";
import { needsConsent, type AppUpdateDiff } from "./appUpdateDiff.ts";
import { goatAppsStore } from "./GoatAppsStore.ts";
import { previewReleaseApp, type ReleasePreview } from "./releaseApi.ts";
import type { CatalogEntry, GoatAppRelease, InstalledGoatApp } from "./types.ts";
import { marksUpdating, useUpdateChecks, type AppUpdateTarget } from "./updateChecks.ts";
import { askForUpdateConsent } from "./updateConsent.ts";

/** Null: the person stays with the version there is. */
type Updated = AppsApiResult<InstalledGoatApp> | null;

/** A change that loads the open pages of an app again, once they stored what was done in them last. */
async function changesPages({ manifest: { id, name } }: InstalledGoatApp, change: () => Promise<Updated>): Promise<Updated> {
  const unsaved = unsavedInputOfApp(id);
  const agrees = (question: "goatApps.update.unsaved" | "goatApps.update.notStored" | "goatApps.permissions.confirmReload") =>
    confirmWithDialogFallback(webT(question, { name }), { initialFocus: "cancel" });
  if (unsaved !== null && !await agrees(unsaved === "yes" ? "goatApps.update.unsaved" : "goatApps.permissions.confirmReload")) return null;
  return storesBeforeChange(id, async (isAllStored) => {
    // The host refused the last change, or the app needs too long for it. It can be an agent's, in another thread than the one that was asked about.
    if (!isAllStored && !await agrees("goatApps.update.notStored")) return null;
    return change();
  });
}

/** One update of an app at a time, whoever in this window began it. */
async function alone(appId: string, update: () => Promise<Updated>): Promise<Updated> {
  if (useUpdateChecks.getState().updating.has(appId)) return null;
  marksUpdating(appId, true);
  try {
    return await update();
  } finally {
    marksUpdating(appId, false);
  }
}

/** Asks about what the previewed version changes, and then takes it. */
async function takes(app: InstalledGoatApp, diff: AppUpdateDiff, change: () => Promise<Updated>): Promise<Updated> {
  if (needsConsent(diff) && !await askForUpdateConsent({ name: app.manifest.name, diff })) return null;
  return changesPages(app, change);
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

/** Takes an app to another version, which loads its open pages again. */
export function updateApp(app: InstalledGoatApp, to: AppUpdateTarget): Promise<Updated> {
  const { id } = app.manifest;
  return alone(id, async () => {
    if (to.kind === "commit_sha") return changesPages(app, () => goatAppsStore.updateSha(id, to.commitSha, true));
    const preview = await offeredRelease(id, app.source.repoUrl ?? "", to);
    if (!preview.ok) return preview;
    const { value } = preview;
    if (!value.updateDiff) return goatAppsStore.refused({ ok: false, code: "release_changed", message: webT("goatApps.update.releaseChanged") });
    return takes(app, value.updateDiff, () => goatAppsStore.updateRelease(id, value));
  });
}

/** Takes an installed app to the version that the person just previewed in the import dialog. */
export function updateFromPreview(app: InstalledGoatApp, diff: AppUpdateDiff, change: () => Promise<Updated>): Promise<Updated> {
  return alone(app.manifest.id, () => takes(app, diff, change));
}

export async function installFromCatalog({ id, repoUrl, pinnedSha, release }: CatalogEntry): Promise<AppsApiResult<InstalledGoatApp>> {
  if (!release) return goatAppsStore.install({ repoUrl, commitSha: pinnedSha });
  const preview = await offeredRelease(id, repoUrl, release);
  return preview.ok ? goatAppsStore.install(preview.value) : preview;
}
