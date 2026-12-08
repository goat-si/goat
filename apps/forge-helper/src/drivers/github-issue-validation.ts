import type { IssueCapabilities } from "./github-issue-capabilities.ts";

const object = (value: unknown): value is Record<string, unknown> => value !== null && typeof value === "object" && !Array.isArray(value);

/** Missing issue-specific permissions deny the corresponding operation. */
export function parseIssueCapabilities(value: unknown): IssueCapabilities {
  if (!object(value) || !object(value.viewer) || typeof value.viewer.id !== "string" || !value.viewer.id || value.viewer.id.length > 512 || value.viewer.id.trim() !== value.viewer.id || /\p{Cc}/u.test(value.viewer.id) || !object(value.repository) || typeof value.repository.viewerCanCreateIssues !== "boolean" || !(value.repository.viewerPermission === null || ["ADMIN", "MAINTAIN", "WRITE", "TRIAGE", "READ"].includes(value.repository.viewerPermission as string))) throw new Error("invalid issue permissions");
  const repo = value.repository;
  const writer = ["ADMIN", "MAINTAIN", "WRITE"].includes(repo.viewerPermission as string);
  const issue = repo.issue;
  if (issue !== null && (!object(issue) || typeof issue.viewerCanUpdate !== "boolean" || typeof issue.viewerCanClose !== "boolean" || typeof issue.viewerCanReopen !== "boolean" || !(issue.viewerCanUpdateMetadata === null || typeof issue.viewerCanUpdateMetadata === "boolean"))) throw new Error("invalid issue permissions");
  const issueWriter = writer || repo.viewerPermission === "TRIAGE";
  return { accountId: value.viewer.id, create: repo.viewerCanCreateIssues as boolean, comment: object(issue) && issueWriter, update: object(issue) && issue.viewerCanUpdate === true, close: object(issue) && issue.viewerCanClose === true, reopen: object(issue) && issue.viewerCanReopen === true, metadata: issueWriter || (object(issue) && issue.viewerCanUpdateMetadata === true) };
}

export function parseIssueCandidates(value: unknown): { labels: string[]; assignees: string[]; truncated: boolean } {
  if (!object(value) || !object(value.repository)) throw new Error("invalid issue candidates");
  const parse = (entry: unknown, field: string): { names: string[]; truncated: boolean } => {
    if (!object(entry) || !Array.isArray(entry.nodes) || entry.nodes.length > 30 || !object(entry.pageInfo) || typeof entry.pageInfo.hasNextPage !== "boolean") throw new Error("invalid issue candidates");
    const names = entry.nodes.map((node) => {
      if (!object(node) || typeof node[field] !== "string" || !node[field] || (node[field] as string).length > 256 || (node[field] as string).trim() !== node[field] || /\p{Cc}/u.test(node[field] as string)) throw new Error("invalid issue candidate");
      return node[field] as string;
    });
    if (new Set(names.map((name) => name.toLowerCase())).size !== names.length) throw new Error("duplicate issue candidate");
    return { names, truncated: entry.pageInfo.hasNextPage };
  };
  const labels = parse(value.repository.labels, "name"), assignees = parse(value.repository.assignableUsers, "login");
  return { labels: labels.names, assignees: assignees.names, truncated: labels.truncated || assignees.truncated };
}
