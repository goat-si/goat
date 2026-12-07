import { WritePreconditionError } from "../pr-writes.ts";

/** Fail closed when the node is not a submitted, dismissible review of the requested PR. */
export function reviewDismissScope(answer: { repository: unknown; node: unknown }): boolean {
  const object = (value: unknown): Record<string, unknown> => value !== null && typeof value === "object" && !Array.isArray(value) ? value as Record<string, unknown> : {};
  const expected = object(object(answer.repository).pullRequest).id;
  const node = object(answer.node);
  return typeof expected === "string" && expected.length > 0 && expected === object(node.pullRequest).id && node.__typename === "PullRequestReview" && (node.state === "APPROVED" || node.state === "CHANGES_REQUESTED");
}

/** No write is issued until the fresh scope check passes; transport failures are never retried. */
export async function dismissGitHubReview(id: string, message: string, readScope: () => Promise<boolean>, write: (id: string, message: string) => Promise<void>): Promise<void> {
  if (!await readScope()) throw new WritePreconditionError();
  await write(id, message);
}
