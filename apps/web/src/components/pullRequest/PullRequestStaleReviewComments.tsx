import { CardPreview } from "../../CardPreview.tsx";
import { Button } from "../ui/button";
import type { PendingReviewComment } from "./pullRequestReviewStore";
import { useWebT } from "../../i18n/index";
import "../../i18n/groups/prDetail";

export function PullRequestStaleReviewComments({
  comments,
  moving,
  canMove,
  onMove,
  onCancel,
}: {
  readonly comments: readonly PendingReviewComment[];
  readonly moving: boolean;
  readonly canMove: boolean;
  readonly onMove: (comment: PendingReviewComment) => void;
  readonly onCancel: () => void;
}) {
  const t = useWebT();
  if (comments.length === 0) return null;
  return (
    <div className="max-h-48 shrink-0 overflow-auto border-b px-4 py-2 text-xs">
      {moving ? (
        <div className="flex items-center justify-between gap-2">
          <span role="status">{t("prDetail.selectLineForComment")}</span>
          <Button size="xs" variant="ghost" onClick={onCancel}>
            {t("prDetail.cancelMove")}
          </Button>
        </div>
      ) : (
        <>
          <p className="text-muted-foreground">{t("prDetail.staleComments")}</p>
          {comments.map((comment) => (
            <div key={comment.id} className="flex items-center justify-between gap-2">
              <span className="min-w-0 whitespace-pre-wrap break-words">
                {comment.path} · <CardPreview text={comment.body} />
              </span>
              <Button
                size="xs"
                variant="outline"
                disabled={!canMove}
                onClick={() => onMove(comment)}
              >
                {t("prDetail.moveComment")}
              </Button>
            </div>
          ))}
        </>
      )}
    </div>
  );
}
