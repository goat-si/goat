// Seam (lane P3-D): replaces v1 apps/web/src/components/pullRequest/PullRequestMarkdownTextarea.tsx @916b5ccc1b2 for the
// lifted DiffCommentAnnotation. GOAT 2 has no forge completions yet (P3-G), so a review comment is v1's textarea without
// the @ / # suggestion list: v1 draws the same textarea when its completion scope is null (:186-260).
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { EnvironmentId, ProjectId } from "@goat2/contracts";
import { Textarea, type TextareaProps } from "../../../components/ui/textarea";

/** v1 PullRequestCompletionScope (:33-40); GOAT 2 never builds one yet. */
export interface PullRequestCompletionScope {
  readonly environmentId: EnvironmentId;
  readonly projectId: ProjectId;
  readonly repository: string;
  readonly host: string;
  readonly support: unknown;
}

export function PullRequestMarkdownTextarea({
  value,
  onValueChange,
  completionScope: _completionScope,
  ...props
}: Omit<TextareaProps, "value" | "onChange"> & {
  readonly value: string;
  readonly onValueChange: (value: string) => void;
  readonly completionScope: PullRequestCompletionScope | null;
}) {
  return <Textarea {...props} value={value} onChange={(event) => onValueChange(event.target.value)} />;
}
