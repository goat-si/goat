import {
  LEGACY_WORKTREE_BRANCH_PREFIX,
  LEGACY_WORKTREE_LONG_BRANCH_PREFIX,
} from "@goat/contracts/legacyT3Names";
import { WORKTREE_BRANCH_PREFIX } from "./git.ts";

// Ignore generated worktree prefixes while preserving searches by their hex token.
const TEMP_BRANCH_PREFIXES = `(?:${WORKTREE_BRANCH_PREFIX}|${LEGACY_WORKTREE_BRANCH_PREFIX}|${LEGACY_WORKTREE_LONG_BRANCH_PREFIX})`;
export const WORKTREE_BRANCH_PREFIX_PATTERN = new RegExp(
  `^(?:${TEMP_BRANCH_PREFIXES}/(?=\\S)|${TEMP_BRANCH_PREFIXES}-(?=[0-9a-f]{8}$))`,
);
export const FLAT_BRANCH_QUERY_PREFIX_PATTERN = new RegExp(
  `(^| )${TEMP_BRANCH_PREFIXES}-(?=[0-9a-f]{1,8}(?: |$))`,
  "g",
);

export function searchableBranch(branch: string | null | undefined): string | null {
  return branch ? branch.replace(WORKTREE_BRANCH_PREFIX_PATTERN, "") : null;
}

let lastFieldQuery: { readonly query: string; readonly fieldQuery: string } | undefined;

// Strip pull request prefixes and the worktree prefix so queries match the stored fields.
export function threadFieldQuery(normalizedQuery: string): string {
  if (lastFieldQuery?.query !== normalizedQuery) {
    lastFieldQuery = {
      query: normalizedQuery,
      fieldQuery: normalizedQuery
        .replace(/^(?:pr|pull request|pull)\s*(?=#?\d)/, "")
        .replace(/^#\s*/, "")
        .replace(WORKTREE_BRANCH_PREFIX_PATTERN, "")
        .replace(FLAT_BRANCH_QUERY_PREFIX_PATTERN, "$1"),
    };
  }
  return lastFieldQuery.fieldQuery;
}

export function splitContextQueryTokens<Range>(input: {
  readonly tokens: ReadonlyArray<string>;
  readonly fillerOptional: boolean;
  readonly fillerWords: ReadonlySet<string>;
  readonly projectTitle: string | null | undefined;
  readonly environmentLabel: string | null | undefined;
  readonly holds: (text: string, token: string) => ReadonlyArray<Range> | undefined;
}): {
  readonly words: number;
  readonly projectRanges: Array<Range>;
  readonly rest: Array<string>;
} {
  const projectRanges: Array<Range> = [];
  const rest: Array<string> = [];
  let words = 0;
  for (const token of input.tokens) {
    if (input.fillerOptional && input.fillerWords.has(token)) continue;
    words++;
    const inProject = input.projectTitle ? input.holds(input.projectTitle, token) : undefined;
    if (inProject) projectRanges.push(...inProject);
    else if (!input.environmentLabel || !input.holds(input.environmentLabel, token)) {
      rest.push(token);
    }
  }
  return { words, projectRanges, rest };
}
