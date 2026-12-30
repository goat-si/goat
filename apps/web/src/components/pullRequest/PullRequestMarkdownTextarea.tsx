import type { EnvironmentId, ProjectId } from "@goat2/contracts";
import { Textarea, type TextareaProps } from "../ui/textarea";

/** Accepted for compatibility with diff comments. This textarea has no mention or issue suggestions. */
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
