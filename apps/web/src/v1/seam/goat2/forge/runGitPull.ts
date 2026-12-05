import { localizeHostError } from "../../../../i18n/hostErrors";
import { webT } from "../../../../i18n/index";
import { toastManager } from "../../../components/ui/toast";
import type { ForgePort } from "./forgePort";

export async function runGitPull(
  pull: NonNullable<ForgePort["pullGit"]>,
  input: Parameters<NonNullable<ForgePort["pullGit"]>>[0],
  setBusy: (busy: boolean) => void,
  reload: () => void,
): Promise<void> {
  setBusy(true);
  try {
    const result = await pull(input);
    toastManager.add({ type: "success", title: result.status === "pulled" ? webT("forge.pulledRef", { ref: result.refName }) : webT("forge.alreadyUpToDate") });
    reload();
  } catch (error: unknown) {
    toastManager.add({ type: "error", title: webT("forge.pullFailed"), description: error instanceof Error ? localizeHostError(error.message) : webT("forge.unableToPull") });
  } finally {
    setBusy(false);
  }
}
