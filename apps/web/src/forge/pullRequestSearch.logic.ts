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

/** Keep malformed repo, org and owner filters in the phrase the host quotes as literal text. */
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

/** Without a repository or organization filter, GitHub's All view is limited to the viewer's involvement. */
export function searchRelationForInvolvement(involvement: PullRequestInvolvement, scoped = false): PullRequestSearchRelation {
  if (involvement === "reviewing") return "review-requested";
  if (involvement === "authored") return "authored";
  return scoped ? "all" : "involved";
}
