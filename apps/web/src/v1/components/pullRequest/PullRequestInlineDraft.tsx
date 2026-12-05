// Adapted from GOAT 1 PullRequestInlineDraft.tsx @ 916b5ccc1b2.
import { DiffCommentAnnotation } from "../diffs/DiffCommentAnnotation";
import { GOAT2_ENVIRONMENT_ID } from "../../seam/goat2/environment";

export function PullRequestInlineDraft({ path, line, text, onTextChange, onCancel, onComment, editing, moving, stale }: {
  path: string; line: number; text: string; onTextChange: (value: string) => void;
  onCancel: () => void; onComment: (text: string) => void; editing: boolean; moving?: boolean; stale: boolean;
}) {
  return <DiffCommentAnnotation environmentId={GOAT2_ENVIRONMENT_ID} kind="draft" rangeLabel={`${path}:${line}`} text={text} onTextChange={onTextChange} completionScope={null} submitDisabledReason={stale ? "The pull request diff changed; keep this draft and refresh before submitting." : undefined} submitLabel={moving ? "Move comment here" : editing ? "Save comment" : "Add to review"} onCancel={onCancel} onComment={onComment} />;
}
