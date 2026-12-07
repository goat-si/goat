// Cross-repository search on the full-screen Pull Requests list (lane L5, docs/design/forge-cross-repo-search.md).
import type { PullRequestInvolvement, PullRequestSearchRelation } from "@goat2/contracts-rs";

/** Workspace: one list per workspace project (today). GitHub: one search across every repository. */
export type PullRequestListScope = "workspace" | "github";

export interface ParsedPullRequestSearchText {
  readonly query?: string;
  readonly repositories?: ReadonlyArray<string>;
  readonly organizations?: ReadonlyArray<string>;
}

const REPOSITORY = /^[A-Za-z0-9._-]+\/[A-Za-z0-9._-]+$/u;
const ORGANIZATION = /^[A-Za-z0-9][A-Za-z0-9-]{0,38}$/u;

/**
 * Splits the search box into `repo:owner/name` and `org:login` filters and the free text the host
 * matches as one phrase. A token that is not a valid repository or login stays in the text, so the host
 * quotes it rather than reading it as a qualifier.
 */
export function parsePullRequestSearchText(text: string): ParsedPullRequestSearchText {
  const repositories: string[] = [];
  const organizations: string[] = [];
  const words: string[] = [];
  for (const word of text.trim().split(/\s+/u).filter(Boolean)) {
    const lower = word.toLowerCase();
    const value = word.slice(word.indexOf(":") + 1);
    if (lower.startsWith("repo:") && REPOSITORY.test(value)) {
      if (!repositories.some((repository) => repository.toLowerCase() === value.toLowerCase()) && repositories.length < 25) repositories.push(value);
    } else if ((lower.startsWith("org:") || lower.startsWith("owner:")) && ORGANIZATION.test(value)) {
      if (!organizations.some((organization) => organization.toLowerCase() === value.toLowerCase()) && organizations.length < 10) organizations.push(value);
    } else words.push(word);
  }
  const query = words.join(" ").slice(0, 200).trim();
  return {
    ...(query ? { query } : {}),
    ...(repositories.length ? { repositories } : {}),
    ...(organizations.length ? { organizations } : {}),
  };
}

/**
 * The involvement control in GitHub scope. All means every pull request in the named repositories or
 * organizations, and without them everything involving the viewer, never all of GitHub.
 */
export function searchRelationForInvolvement(involvement: PullRequestInvolvement, scoped = false): PullRequestSearchRelation {
  if (involvement === "reviewing") return "review-requested";
  if (involvement === "authored") return "authored";
  return scoped ? "all" : "involved";
}
