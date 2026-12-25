// Shown under a field whose saved text changed while the person was writing: nothing is replaced until they choose.
import { Button } from "../components/ui/button";
import { useWebT } from "../i18n/index.ts";

export function KeptTextChanged({ disabled = false, onUseNew, onReplace }: {
  readonly disabled?: boolean;
  readonly onUseNew: () => void;
  /** Left out where the form's own save button replaces the new version. */
  readonly onReplace?: (() => void) | undefined;
}) {
  const t = useWebT();
  return (
    <div role="status" data-kept-text-changed="" className="flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
      <span className="min-w-0 flex-1 basis-48">{t("common.keptTextChanged")}</span>
      <Button type="button" size="xs" variant="outline" disabled={disabled} onClick={onUseNew}>{t("common.keptTextUseNew")}</Button>
      {onReplace ? <Button type="button" size="xs" variant="outline" disabled={disabled} onClick={onReplace}>{t("common.keptTextReplace")}</Button> : null}
    </div>
  );
}
