// The v1 contract fields (ThreadPullRequestLink, ThreadLinkedPullRequest) these helpers read; the v1 shim
// (packages/v1/shared/src/threadPullRequests.ts) checks the contract types still fit them.
export interface ThreadPullRequestLinkFields {
  readonly number: number;
  readonly repository: string;
  readonly url: string;
  readonly source: string;
  readonly linkedAt: string;
  readonly snapshot: { readonly title: string; readonly updatedAt: string | null } | null;
}

export interface LinkedPullRequestFields {
  readonly number: number;
  readonly repository: string;
  readonly url: string;
}

/** Tombstones prevent sync from re-adding hidden members. */
export function visibleThreadPullRequests<Link extends { readonly source: string }>(
  links: ReadonlyArray<Link>,
): ReadonlyArray<Link> {
  return links.filter((link) => link.source !== "stack-dismissed");
}

export function threadPullRequestUpdatedAtMs(
  link: Pick<ThreadPullRequestLinkFields, "linkedAt"> & {
    readonly snapshot: { readonly updatedAt: string | null } | null;
  },
): number {
  const value = link.snapshot?.updatedAt ?? link.linkedAt;
  const ms = Date.parse(value);
  return Number.isNaN(ms) ? 0 : ms;
}

export interface ThreadSearchPullRequest {
  readonly number: number;
  readonly title: string | null;
  /** `owner/repo#123` and the pull request URL, matched only by a whole query. */
  readonly references: ReadonlyArray<string>;
}

const SEARCHED_PULL_REQUEST_TITLES = 3;

export interface ThreadPullRequestSearchInput {
  readonly pullRequests?: ReadonlyArray<ThreadPullRequestLinkFields> | undefined;
  readonly linkedPullRequest?: LinkedPullRequestFields | null | undefined;
  readonly branchPullRequest?: LinkedPullRequestFields | null | undefined;
}

/** Pull requests thread search matches by number, title, and reference. */
export function threadSearchPullRequests(
  thread: ThreadPullRequestSearchInput,
): ThreadSearchPullRequest[] {
  const entry = (link: LinkedPullRequestFields, title: string | null): ThreadSearchPullRequest => ({
    number: link.number,
    title,
    references: [`${link.repository}#${link.number}`, link.url],
  });
  const branch = thread.branchPullRequest ? [entry(thread.branchPullRequest, null)] : [];
  if (thread.pullRequests !== undefined && thread.pullRequests.length > 0) {
    // Every pull request matches by number and link, but only the newest few
    // by title: a triage thread linked to dozens would match almost any word.
    const newestFirst = [...visibleThreadPullRequests(thread.pullRequests)].sort(
      (left, right) => threadPullRequestUpdatedAtMs(right) - threadPullRequestUpdatedAtMs(left),
    );
    return branch.concat(
      newestFirst.map((link, index) =>
        entry(link, index < SEARCHED_PULL_REQUEST_TITLES ? (link.snapshot?.title ?? null) : null),
      ),
    );
  }
  return thread.linkedPullRequest ? branch.concat(entry(thread.linkedPullRequest, null)) : branch;
}

export function threadPullRequestSearchTerms(thread: ThreadPullRequestSearchInput): string[] {
  return threadSearchPullRequests(thread).flatMap((pullRequest) => [
    `#${pullRequest.number}`,
    ...pullRequest.references,
    ...(pullRequest.title ? [pullRequest.title] : []),
  ]);
}
