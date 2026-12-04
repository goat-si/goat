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
    toastManager.add({ type: "success", title: result.status === "pulled" ? `Pulled ${result.refName}` : "Already up to date" });
    reload();
  } catch (error: unknown) {
    toastManager.add({ type: "error", title: "Git pull failed", description: error instanceof Error ? error.message : "Unable to pull." });
  } finally {
    setBusy(false);
  }
}
