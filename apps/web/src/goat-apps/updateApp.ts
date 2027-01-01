import "../i18n/groups/goatApps.ts";
import { confirmWithDialogFallback } from "../confirmDialog.ts";
import { webT } from "../i18n/index.ts";
import { storesBeforeChange, unsavedInputOfApp } from "./appPages.ts";
import { goatAppsStore } from "./GoatAppsStore.ts";
import type { InstalledGoatApp } from "./types.ts";

/** Takes an app to another commit, which loads its open pages again. Null: the person stays with the version there is. */
export async function updateApp({ manifest: { id, name } }: InstalledGoatApp, commitSha: string) {
  const unsaved = unsavedInputOfApp(id);
  const agrees = (question: "goatApps.update.unsaved" | "goatApps.permissions.confirmReload") => confirmWithDialogFallback(webT(question, { name }), { initialFocus: "cancel" });
  if (unsaved !== null && !await agrees(unsaved === "yes" ? "goatApps.update.unsaved" : "goatApps.permissions.confirmReload")) return null;
  return storesBeforeChange(id, async (isAllStored) => {
    // The host refused the last change, or the app needs too long for it. Who agreed to lose something knows that already.
    if (!isAllStored && unsaved !== "yes" && !await agrees("goatApps.permissions.confirmReload")) return null;
    return goatAppsStore.updateSha(id, commitSha, true);
  });
}
