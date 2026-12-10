// Moved from packages/v1 client-runtime goatBot/pullRequestChips.ts (Cut 2B): a bot work row's pull request chips,
// shared by the web bot home and the phone.

/** The fields of a work row's pull request (the channel's bot row pull request) a chip reads. */
export interface BotRowPullRequestChipInput {
  readonly repository: string;
  readonly number: number;
  /** Absent until the host has been read once. */
  readonly state?: "open" | "merged" | "closed" | undefined;
}

export interface GoatBotRowPullRequestChip {
  readonly key: string;
  readonly number: number;
  readonly state: "open" | "merged" | "closed" | "unknown";
  /** "#42", or "goat#42" when the row's pull requests span repositories. */
  readonly text: string;
  readonly stateLabel: "Open" | "Merged" | "Closed" | "State unknown";
  readonly accessibleName: string;
}

const STATE_LABEL = {
  open: "Open",
  merged: "Merged",
  closed: "Closed",
  unknown: "State unknown",
} as const;

/**
 * A work row's pull request chips, the first `visible` in the server's order, and how many more
 * the task has. A missing state was never read or is no longer refreshed: it reads "state unknown".
 */
export function goatBotRowPullRequests(
  row: {
    readonly pullRequests?: ReadonlyArray<BotRowPullRequestChipInput>;
    readonly pullRequestsOmitted?: number;
  },
  visible: number,
): {
  readonly chips: ReadonlyArray<GoatBotRowPullRequestChip>;
  readonly more: number;
  readonly moreLabel: string | null;
} {
  const pullRequests = row.pullRequests ?? [];
  const repositories = [...new Set(pullRequests.map((item) => item.repository))];
  const shortName = (repository: string) => repository.slice(repository.lastIndexOf("/") + 1);
  // Two repositories sharing a short name keep their full names, so no two chips read alike.
  const label = (repository: string) =>
    repositories.length < 2
      ? ""
      : repositories.filter((other) => shortName(other) === shortName(repository)).length > 1
        ? repository
        : shortName(repository);
  const chips = pullRequests
    .slice(0, Math.max(0, visible))
    .map((item): GoatBotRowPullRequestChip => {
      const state = item.state ?? "unknown";
      return {
        key: `${item.repository}#${item.number}`,
        number: item.number,
        state,
        text: `${label(item.repository)}#${item.number}`,
        stateLabel: STATE_LABEL[state],
        accessibleName: `Pull request ${item.repository}#${item.number}, ${STATE_LABEL[state].toLowerCase()}`,
      };
    });
  const more = pullRequests.length - chips.length + (row.pullRequestsOmitted ?? 0);
  return { chips, more, moreLabel: more > 0 ? `+${more} more` : null };
}
