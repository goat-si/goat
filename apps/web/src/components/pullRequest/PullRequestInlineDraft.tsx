// Adapted from GOAT 1 PullRequestInlineDraft.tsx @ 916b5ccc1b2.
import { DiffCommentAnnotation } from "../diffs/DiffCommentAnnotation";
import { GOAT2_ENVIRONMENT_ID } from "../../environment";
import { useWebT } from "../../i18n/index";
import "../../i18n/groups/prDetail";

export function PullRequestInlineDraft({ path, line, text, onTextChange, onCancel, onComment, editing, moving, stale }: {
  path: string; line: number; text: string; onTextChange: (value: string) => void;
  onCancel: () => void; onComment: (text: string) => void; editing: boolean; moving?: boolean; stale: boolean;
}) {
  const t = useWebT();
  return <DiffCommentAnnotation environmentId={GOAT2_ENVIRONMENT_ID} kind="draft" rangeLabel={`${path}:${line}`} text={text} onTextChange={onTextChange} completionScope={null} submitDisabledReason={stale ? t("prDetail.staleDraftSubmit") : undefined} submitLabel={t(moving ? "prDetail.moveCommentHere" : editing ? "prDetail.saveComment" : "prDetail.addToReview")} onCancel={onCancel} onComment={onComment} />;
}
