import { Button } from "../ui/button";
import { useWebT } from "../../i18n/index";
import "../../i18n/groups/prDetail";

export function PullRequestStaleInlineDraft({
  text,
  reanchoring,
  canReanchor,
  onReanchor,
  onDiscard,
}: {
  readonly text: string;
  readonly reanchoring: boolean;
  readonly canReanchor: boolean;
  readonly onReanchor: () => void;
  readonly onDiscard: () => void;
}) {
  const t = useWebT();
  return (
    <section aria-label={t("prDetail.staleDraft")} className="shrink-0 border-b px-4 py-2 text-xs">
      <p role="status" className="text-muted-foreground">
        {t(reanchoring ? "prDetail.selectLineForDraft" : "prDetail.reanchorHint")}
      </p>
      <p className="my-2 max-h-24 overflow-auto whitespace-pre-wrap break-words">{text}</p>
      <div className="flex gap-2">
        {!reanchoring ? (
          <Button size="xs" variant="outline" disabled={!canReanchor} onClick={onReanchor}>
            {t("prDetail.reanchorDraft")}
          </Button>
        ) : null}
        <Button size="xs" variant="ghost" onClick={onDiscard}>
          {t("sidebar.row.discardDraft")}
        </Button>
      </div>
    </section>
  );
}
