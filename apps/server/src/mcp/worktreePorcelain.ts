interface WorktreeRecord {
  readonly path: string;
  readonly head: string | null;
  readonly branch: string | null;
  readonly bare: boolean;
  readonly prunable: boolean;
}

/** Parses `git worktree list --porcelain -z`: one record per worktree, each ended by an empty field. */
export function parseWorktreeRecords(stdout: string): ReadonlyArray<WorktreeRecord> {
  return stdout.split("\0\0").flatMap((record) => {
    const fields = record.split("\0");
    const worktree = fields.find((field) => field.startsWith("worktree "));
    if (worktree === undefined) return [];
    const branch = fields.find((field) => field.startsWith("branch "))?.slice("branch ".length);
    return [
      {
        path: worktree.slice("worktree ".length),
        head: fields.find((field) => field.startsWith("HEAD "))?.slice("HEAD ".length) ?? null,
        branch: branch?.startsWith("refs/heads/") ? branch.slice("refs/heads/".length) : null,
        bare: fields.includes("bare"),
        prunable: fields.some((field) => field.startsWith("prunable")),
      },
    ];
  });
}

/** Counts `git status --porcelain=v1 -z` entries; a rename or copy carries its source as an extra field. */
export function countStatusEntries(stdout: string): number {
  const records = stdout.split("\0").filter(Boolean);
  let count = 0;
  for (let index = 0; index < records.length; index++) {
    count++;
    if (/^[RC]|^.[RC]/.test(records[index] ?? "")) index++;
  }
  return count;
}
