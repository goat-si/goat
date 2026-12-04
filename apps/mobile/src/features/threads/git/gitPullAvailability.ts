/**
 * Pull availability for the phone's Git surfaces (lane goat2_git_sync item 2).
 *
 * GOAT 1 runs `vcs.pull` (`--ff-only`) whenever the branch is behind its upstream
 * (packages/contracts/src/git.ts:129-132, apps/server/src/vcs/GitVcsDriverCore.ts:2348-2515
 * @ 064e2b2814d). A GOAT 2 host serves it only once it advertises `gitPull` on host_status; until
 * then Pull stays visible but disabled with the same hint the web shows, instead of failing on tap.
 */
export const GIT_PULL_UNAVAILABLE_HINT = "Branch is behind upstream. Pull or rebase in a terminal first.";

export type PullLatestRow = {
  readonly description: string;
  readonly disabled: boolean;
};

export function pullLatestRow(input: {
  readonly behindCount: number;
  readonly canWriteSourceControl: boolean;
  readonly busy: boolean;
  readonly isRepo: boolean;
  readonly gitPullSupported: boolean;
}): PullLatestRow {
  if (!input.canWriteSourceControl) {
    return { description: "This connection cannot change source control.", disabled: true };
  }
  if (!input.gitPullSupported) {
    return { description: GIT_PULL_UNAVAILABLE_HINT, disabled: true };
  }
  return {
    description: `${input.behindCount} commit${input.behindCount === 1 ? "" : "s"} behind upstream`,
    disabled: input.busy || !input.isRepo,
  };
}
