// Moved to @goat2/client (Cut 3E): changed-file-kind; v1 callers keep this path.
export * from "@goat2/client/changed-file-kind";

import type { PullRequestChangeBreakdown } from "@goat2/contracts";
import type { summarizeChangedFiles } from "@goat2/client/changed-file-kind";
type Assert<T extends true> = T;
export type ContractFitsClient = Assert<
  NonNullable<PullRequestChangeBreakdown> extends ReturnType<typeof summarizeChangedFiles>
    ? true
    : false
>;
