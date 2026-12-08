import { expect, it, vi } from "vitest";
import type { ForgePort } from "./forgePort.ts";
import { recheckIssueCreate } from "./issueCreateRecheck.ts";

const repository = { title: "web", cwd: "/repo", host: "github.com", repository: "acme/web" };
const attempt = { state: "unknown" as const, title: "Bug", accountId: "viewer-1", startedAt: Date.parse("2026-12-08T12:02:00Z") };
const row = { host: "github.com", repository: "acme/web", number: 7, url: "https://github.com/acme/web/issues/7", title: "Bug", state: "closed" as const, stateReason: null, commentCount: 0, author: null, labels: [], assignees: [], updatedAt: "2026-12-08T12:02:00Z" };
const withSearch = (searchIssues: ReturnType<typeof vi.fn>) => ({ searchIssues }) as unknown as ForgePort;

it("finds a matching created issue and uses a bounded, account-pinned time window", async () => {
  const search = vi.fn().mockResolvedValue({ items: [row], hasMore: true, nextPage: 2, incomplete: false });
  expect(await recheckIssueCreate(withSearch(search), "/repo", repository, attempt)).toEqual({ kind: "found", issue: row });
  expect(search).toHaveBeenCalledWith({ cwd: "/repo", input: { state: "open", query: "", labels: [], assignedToMe: false, page: 1, createdSince: "2026-12-08T12:00:00Z", expectedAccountId: "viewer-1", expectedHost: "github.com", expectedRepository: "acme/web" } });
});

it("only establishes absence for a complete, unpaginated targeted search", async () => {
  expect(await recheckIssueCreate(withSearch(vi.fn().mockResolvedValue({ items: [], hasMore: false, incomplete: false })), "/repo", repository, attempt)).toEqual({ kind: "absent" });
  expect(await recheckIssueCreate(withSearch(vi.fn().mockResolvedValue({ items: [], hasMore: true, nextPage: 2, incomplete: false })), "/repo", repository, attempt)).toEqual({ kind: "unknown" });
  expect(await recheckIssueCreate(withSearch(vi.fn().mockResolvedValue({ items: [row], hasMore: false, incomplete: true })), "/repo", repository, attempt)).toEqual({ kind: "unknown" });
  expect(await recheckIssueCreate(withSearch(vi.fn().mockRejectedValue(new Error("offline"))), "/repo", repository, attempt)).toEqual({ kind: "unknown" });
  expect(await recheckIssueCreate(withSearch(vi.fn().mockResolvedValue({ items: [{ ...row, repository: "other/repo" }], hasMore: false, incomplete: false })), "/repo", repository, attempt)).toEqual({ kind: "unknown" });
});
