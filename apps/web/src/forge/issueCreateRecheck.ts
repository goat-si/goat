import type { IssueListItem } from "@goat2/contracts-rs";
import type { ForgePort } from "./forgePort.ts";
import type { IssueRepository } from "./IssueWriteControls.tsx";
import type { captureUnknownIssueCreate } from "./issueCreateGuard.ts";

type Attempt = NonNullable<ReturnType<typeof captureUnknownIssueCreate>>;
export type IssueRecheck = { kind: "found"; issue: IssueListItem } | { kind: "absent" } | { kind: "unknown" };

/** A single bounded search; an unexamined page can never prove absence. */
export async function recheckIssueCreate(port: ForgePort, cwd: string, repository: IssueRepository, attempt: Attempt): Promise<IssueRecheck> {
  if (!port.searchIssues || !attempt.title || !attempt.startedAt || !attempt.accountId) return { kind: "unknown" };
  try {
    const createdSince = new Date(Math.floor((attempt.startedAt - 120_000) / 1000) * 1000).toISOString().replace(".000Z", "Z");
    const result = await port.searchIssues({ cwd, input: { state: "open", query: "", labels: [], assignedToMe: false, page: 1, createdSince, expectedAccountId: attempt.accountId, expectedHost: repository.host, expectedRepository: repository.repository } });
    if (result.incomplete || result.items.length > 30 || result.hasMore !== (result.nextPage !== undefined) || (result.nextPage !== undefined && result.nextPage !== 1 && result.nextPage !== 2) || (result.nextPage === 1 && result.nextOffset === undefined) || (result.nextOffset !== undefined && (result.nextPage !== 1 || result.nextOffset < 1 || result.nextOffset !== result.items.length))) return { kind: "unknown" };
    for (const issue of result.items) {
      if (!Number.isSafeInteger(issue.number) || issue.number < 1 || issue.number > 4294967295 || typeof issue.title !== "string" || !issue.title.trim() || issue.host.toLowerCase() !== repository.host.toLowerCase() || issue.repository.toLowerCase() !== repository.repository.toLowerCase()) return { kind: "unknown" };
      const url = new URL(issue.url), expected = new URL(`https://${repository.host}/${repository.repository}/issues/${issue.number}`);
      if (url.protocol !== "https:" || url.origin.toLowerCase() !== expected.origin.toLowerCase() || url.pathname.toLowerCase() !== expected.pathname.toLowerCase() || url.username || url.password || url.search || url.hash) return { kind: "unknown" };
    }
    const match = result.items.find((issue) => issue.title.trim() === attempt.title?.trim());
    if (match) return { kind: "found", issue: match };
    return result.hasMore ? { kind: "unknown" } : { kind: "absent" };
  } catch { return { kind: "unknown" }; }
}
