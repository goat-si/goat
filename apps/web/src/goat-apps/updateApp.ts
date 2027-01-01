import "../i18n/groups/goatApps.ts";
import { confirmWithDialogFallback } from "../confirmDialog.ts";
import { webT } from "../i18n/index.ts";
import { storesBeforeChange, unsavedInputOfApp } from "./appPages.ts";
import { goatAppsStore } from "./GoatAppsStore.ts";
import type { InstalledGoatApp } from "./types.ts";

/** Takes an app to another commit, which loads its open pages again. Null: the person stays with the version there is. `begins`: nobody is asked any more. */
export async function updateApp({ manifest: { id, name } }: InstalledGoatApp, commitSha: string, begins: () => void) {
  const unsaved = unsavedInputOfApp(id);
  const question = unsaved === "yes" ? webT("goatApps.update.unsaved", { name }) : webT("goatApps.permissions.confirmReload", { name });
  if (unsaved !== null && !await confirmWithDialogFallback(question, { initialFocus: "cancel" })) return null;
  begins();
  return storesBeforeChange(id, () => goatAppsStore.updateSha(id, commitSha, unsaved !== null));
}
