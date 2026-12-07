import { WritePreconditionError } from "../pr-writes.ts";
type CommentKind = "issue-comment" | "review-comment";
type CommentScope = { readonly belongs: boolean; readonly authored: boolean };
type GraphQlWrite = (kind: CommentKind, id: string) => Promise<void>;

/** Reject absent, wrong-kind, foreign-PR, and non-author subjects. */
export function commentDeleteScope(answer: { viewer: unknown; repository: unknown; node: unknown }, kind: CommentKind): CommentScope {
  const object = (value: unknown): Record<string, unknown> => value !== null && typeof value === "object" && !Array.isArray(value) ? value as Record<string, unknown> : {};
  const viewer = object(answer.viewer), repository = object(answer.repository), node = object(answer.node);
  const expected = object(repository.pullRequest).id;
  const actual = object(kind === "issue-comment" ? node.issuePullRequest : node.reviewPullRequest).id;
  const author = object(node.author).login;
  return {
    belongs: typeof expected === "string" && expected.length > 0 && expected === actual && node.__typename === (kind === "issue-comment" ? "IssueComment" : "PullRequestReviewComment"),
    authored: typeof viewer.login === "string" && viewer.login.length > 0 && typeof author === "string" && viewer.login.toLowerCase() === author.toLowerCase(),
  };
}

/** Check scope and authorship before one mutation. A write failure is never replayed here. */
export async function deleteGitHubComment(
  comment: { readonly id: string; readonly kind: CommentKind },
  readScope: () => Promise<CommentScope>,
  write: GraphQlWrite,
): Promise<void> {
  const scope = await readScope();
  if (!scope.belongs || !scope.authored) throw new WritePreconditionError();
  await write(comment.kind, comment.id);
}
