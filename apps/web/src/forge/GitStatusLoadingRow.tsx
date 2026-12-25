import { Spinner } from "../components/ui/spinner";
import { useWebT } from "../i18n/index.ts";

/** The Version Control section's one row while the host reads the repository's status (V1GitActionsControl.tsx). */
export function GitStatusLoadingRow() {
  const t = useWebT();
  return (
    <div role="status" data-git-status-loading="" className="mx-2 my-2 flex items-center gap-2 text-xs text-muted-foreground">
      <Spinner aria-hidden className="size-3.5 shrink-0" />
      <span>{t("forge.statusLoading")}</span>
    </div>
  );
}
