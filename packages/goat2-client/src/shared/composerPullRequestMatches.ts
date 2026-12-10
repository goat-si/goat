import { visibleThreadPullRequests } from "./threadPullRequests.ts";

// The v1 contract fields (ThreadPullRequestKey, ThreadPullRequestLink) these helpers read; the v1 shim
// (packages/v1/shared/src/composerPullRequestMatches.ts) checks the contract types still fit them.
export interface PullRequestKeyFields {
  readonly host: string;
  readonly repository: string;
  readonly number: number;
}

export interface ComposerPullRequestLinkFields extends PullRequestKeyFields {
  readonly url: string;
  readonly source: string;
  readonly linkedAt: string;
  readonly snapshot: {
    readonly title: string;
    readonly headBranch: string;
    readonly baseBranch: string;
    readonly state: string;
    readonly isDraft: boolean;
    readonly updatedAt: string | null;
  } | null;
}

export interface ComposerPullRequestMatch extends PullRequestKeyFields {
  readonly projectId: string;
  readonly updatedAt: string;
}

/**
 * The repository a project's composer searches: a fork's own origin, unless the server listed the
 * upstream the project's identity selects, as servers did before forks listed their own repository.
 */
export function composerPullRequestRepository(input: {
  readonly own: string | null;
  readonly selected: string | null;
  readonly projectId: string | null;
  readonly listed: ReadonlyArray<{ readonly projectId: string; readonly repository: string }>;
}): string | null {
  if (input.own === null) return null;
  const names = [input.own, input.selected].flatMap((name) =>
    name === null ? [] : [name.trim().toLowerCase()],
  );
  const listed = input.listed.find(
    (entry) =>
      entry.projectId === input.projectId && names.includes(entry.repository.trim().toLowerCase()),
  );
  return listed?.repository ?? input.own;
}

export function withLinkedComposerPullRequestsFirst<
  Entry extends ComposerPullRequestMatch,
  Linked extends ComposerPullRequestMatch & { readonly title: string; readonly headBranch: string },
>(input: {
  readonly matches: ReadonlyArray<Entry>;
  readonly linked: ReadonlyArray<Linked>;
  readonly query: string;
  readonly limit: number;
  readonly keyOf: (entry: Entry | Linked) => string;
}): ReadonlyArray<Entry | Linked> {
  const { keyOf } = input;
  const matchesByKey = new Map(input.matches.map((entry) => [keyOf(entry), entry]));
  const words = input.query.toLowerCase().split(/\s+/u).filter(Boolean);
  const linked = input.linked.flatMap((entry): Array<Entry | Linked> => {
    const match = matchesByKey.get(keyOf(entry));
    if (match !== undefined) return [match];
    const text =
      `#${entry.number} ${entry.title} ${entry.repository} ${entry.headBranch}`.toLowerCase();
    return words.every((word) => text.includes(word)) ? [entry] : [];
  });
  const linkedKeys = new Set(linked.map(keyOf));
  return [...linked, ...input.matches.filter((entry) => !linkedKeys.has(keyOf(entry)))].slice(
    0,
    input.limit,
  );
}

/** A linked pull request as a composer match; fields keep the caller's link and snapshot types. */
export interface ComposerPullRequestFromLink<
  Link extends ComposerPullRequestLinkFields,
  Snapshot extends NonNullable<ComposerPullRequestLinkFields["snapshot"]>,
> {
  readonly projectId: string;
  readonly host: Link["host"];
  readonly repository: Link["repository"];
  readonly number: Link["number"];
  readonly url: Link["url"];
  readonly title: Snapshot["title"];
  readonly headBranch: Snapshot["headBranch"];
  readonly baseBranch: Snapshot["baseBranch"];
  readonly state: Snapshot["state"];
  readonly isDraft: Snapshot["isDraft"];
  readonly updatedAt: NonNullable<Snapshot["updatedAt"]> | Link["linkedAt"];
}

export function composerPullRequestsFromLinks<
  Snapshot extends NonNullable<ComposerPullRequestLinkFields["snapshot"]>,
  Link extends ComposerPullRequestLinkFields & { readonly snapshot: Snapshot | null },
>(
  links: ReadonlyArray<Link & { readonly snapshot: Snapshot | null }>,
  projectId: string,
): Array<ComposerPullRequestFromLink<Link, Snapshot>> {
  return visibleThreadPullRequests(links).flatMap((link) => {
    const snapshot: Snapshot | null = link.snapshot;
    return snapshot === null
      ? []
      : [
          {
            projectId,
            host: link.host,
            repository: link.repository,
            number: link.number,
            url: link.url,
            title: snapshot.title,
            headBranch: snapshot.headBranch,
            baseBranch: snapshot.baseBranch,
            state: snapshot.state,
            isDraft: snapshot.isDraft,
            updatedAt: snapshot.updatedAt ?? link.linkedAt,
          },
        ];
  });
}

export function filterComposerPullRequestMatches<
  Entry extends ComposerPullRequestMatch,
  Linked extends ComposerPullRequestMatch = never,
>(input: {
  readonly entries: ReadonlyArray<Entry>;
  readonly linked?: ReadonlyArray<Linked>;
  readonly projectId: string;
  readonly repository: string;
  readonly query: string;
  readonly limit: number;
  readonly keyOf: (entry: Entry | Linked) => string;
}): ReadonlyArray<Entry | Linked> {
  const repository = input.repository.trim().toLowerCase();
  const { keyOf } = input;
  // Compare numerically so a zero-padded query like "0042" still finds #42.
  const queryNumber = /^\d+$/u.test(input.query) ? Number(input.query) : Number.NaN;
  const isExactMatch = (entry: ComposerPullRequestMatch) => entry.number === queryNumber;
  const matchesQuery = (entry: ComposerPullRequestMatch) =>
    isExactMatch(entry) || String(entry.number).includes(input.query);
  const linked = (input.linked ?? []).filter(matchesQuery);
  const linkedKeys = new Set(linked.map(keyOf));
  const matchingEntries = input.entries.filter(
    (entry) =>
      entry.projectId === input.projectId &&
      entry.repository.trim().toLowerCase() === repository &&
      matchesQuery(entry),
  );
  const uniqueEntries = new Map<string, Entry | Linked>();
  for (const entry of [...matchingEntries, ...linked]) {
    if (!uniqueEntries.has(keyOf(entry))) {
      uniqueEntries.set(keyOf(entry), entry);
    }
  }
  const isLinked = (entry: Entry | Linked) => linkedKeys.has(keyOf(entry));
  const updatedAtMs = (entry: ComposerPullRequestMatch) => Date.parse(entry.updatedAt) || 0;
  // Hermes has no ES2023 array methods, so sort a fresh array.
  return [...uniqueEntries.values()]
    .sort(
      (left, right) =>
        Number(isExactMatch(right)) - Number(isExactMatch(left)) ||
        Number(isLinked(right)) - Number(isLinked(left)) ||
        updatedAtMs(right) - updatedAtMs(left),
    )
    .slice(0, input.limit);
}
