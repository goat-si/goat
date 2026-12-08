// Issue read shape adapted from T3 Code gitHubIssueJson.ts @1516df5c74da.
// Copyright (c) 2026 T3 Tools Inc. MIT License.
import { ForgeError, type PullRequestKey } from "../protocol.ts";
import { isDeepStrictEqual } from "node:util";

export interface IssueActor { login: string; name: string | null; avatarUrl: string | null }
export interface IssueDetail { host: string; repository: string; number: number; url: string; title: string; state: "open" | "closed"; stateReason: string | null; body: string; commentCount: number; author: IssueActor | null; labels: Array<{ name: string; color: string }>; assignees: IssueActor[] }
export interface IssueComment { id: number; url: string; body: string; createdAt: string; author: IssueActor | null }
export interface IssueCommentPage { items: IssueComment[]; hasOlder: boolean }
export interface IssueSearchKey extends PullRequestKey { state: "open" | "closed"; query: string; labels: string[]; assignedToMe: boolean; page: number }
export interface IssueSearchPage { items: IssueDetail[]; hasMore: boolean; incomplete: boolean }
// T3 GitHubIssueTracker.ts:68-76: quote each term so it cannot add a search qualifier.
export const issueSearchTerm = (value: string): string => `"${value.replaceAll("\\", "\\\\").replaceAll('"', '\\"')}"`;
const record = (value: unknown): value is Record<string, unknown> => value !== null && typeof value === "object" && !Array.isArray(value);
const text = (value: unknown, max: number): value is string => typeof value === "string" && value.length <= max;
const fail = (): never => { throw new ForgeError("transport"); };
function avatar(value: unknown): string | null {
  if (value === null || value === undefined) return null;
  if (!text(value, 2048)) return fail();
  try { const url = new URL(value); if (url.protocol === "https:" && !url.username && !url.password) return url.href; } catch { /* invalid URL */ }
  return fail();
}
function actor(value: unknown): IssueActor {
  if (!record(value) || !text(value.login, 100) || !value.login.trim() || value.name !== null && value.name !== undefined && !text(value.name, 256)) return fail();
  return { login: value.login, name: typeof value.name === "string" ? value.name : null, avatarUrl: avatar(value.avatar_url) };
}
export function parseIssueComments(raw: unknown, key: PullRequestKey & { page: number }): IssueCommentPage {
  if (!Array.isArray(raw) || raw.length > 30) return fail();
  const items = raw.map((item): IssueComment => {
    if (!record(item) || !Number.isSafeInteger(item.id) || (item.id as number) <= 0 || !text(item.body, 65536) || !text(item.created_at, 64) || !Number.isFinite(Date.parse(item.created_at)) || !text(item.html_url, 2048)) return fail();
    try {
      const u = new URL(item.html_url);
      const expected = new URL(`https://${key.host}/${key.repository}/issues/${key.number}`);
      if (u.protocol !== "https:" || u.username || u.password || u.host.toLowerCase() !== expected.host.toLowerCase() || u.pathname.toLowerCase() !== expected.pathname.toLowerCase() || u.search || u.hash !== `#issuecomment-${item.id}`) return fail();
    } catch { return fail(); }
    return { id: item.id as number, url: item.html_url, body: item.body, createdAt: item.created_at, author: item.user === null ? null : actor(item.user) };
  });
  return { items, hasOlder: key.page > 1 };
}
export function parseIssueSearch(raw: unknown, key: IssueSearchKey): IssueSearchPage {
  if (!record(raw) || !Array.isArray(raw.items) || raw.items.length > 30 || !Number.isSafeInteger(raw.total_count) || (raw.total_count as number) < 0 || typeof raw.incomplete_results !== "boolean") return fail();
  const items = raw.items.map((item): IssueDetail => {
    if (!record(item) || !Number.isSafeInteger(item.number) || (item.number as number) <= 0 || (item.number as number) > 4294967295) return fail();
    const detail = parseGitHubIssue(item, { ...key, number: item.number as number });
    if (detail.state !== key.state) return fail();
    return detail;
  });
  return { items, hasMore: key.page < 33 && key.page * 30 < (raw.total_count as number), incomplete: raw.incomplete_results || (raw.total_count as number) > 990 };
}
export function parseGitHubIssue(raw: unknown, key: PullRequestKey): IssueDetail {
  if (!record(raw) || Object.hasOwn(raw, "pull_request") || raw.number !== key.number || !text(raw.html_url, 2048) || !text(raw.title, 1024) || !raw.title.trim() || !["open", "closed"].includes(raw.state as string) || raw.state_reason !== null && raw.state_reason !== undefined && !text(raw.state_reason, 100) || raw.body !== null && !text(raw.body, 65536) || !Number.isSafeInteger(raw.comments) || (raw.comments as number) < 0 || (raw.comments as number) > 4294967295 || !Array.isArray(raw.labels) || raw.labels.length > 100 || !Array.isArray(raw.assignees) || raw.assignees.length > 100) return fail();
  try {
    const url = new URL(raw.html_url), expected = new URL(`https://${key.host}`);
    const parts = url.pathname.split("/").filter(Boolean).map(decodeURIComponent), repo = key.repository.split("/");
    if (url.protocol !== "https:" || url.host.toLowerCase() !== expected.host.toLowerCase() || url.username || url.password || url.search || url.hash || expected.pathname !== "/" || expected.username || expected.password || repo.length !== 2 || parts.length !== 4 || parts[0]?.toLowerCase() !== repo[0]?.toLowerCase() || parts[1]?.toLowerCase() !== repo[1]?.toLowerCase() || parts[2] !== "issues" || parts[3] !== String(key.number)) return fail();
  } catch { return fail(); }
  const labels = raw.labels.map((label) => {
    if (!record(label) || !text(label.name, 256) || !label.name.trim() || typeof label.color !== "string" || !/^[a-f0-9]{6}$/iu.test(label.color)) return fail();
    return { name: label.name, color: label.color };
  });
  return { host: key.host, repository: key.repository, number: key.number, url: raw.html_url, title: raw.title, state: raw.state as "open" | "closed", stateReason: typeof raw.state_reason === "string" ? raw.state_reason : null, body: raw.body === null ? "" : raw.body as string, commentCount: raw.comments as number, author: raw.user === null ? null : actor(raw.user), labels, assignees: raw.assignees.map(actor) };
}

/** Closed helper-wire result with the same identity fence as the GitHub decoder. */
export function isIssueResult(value: unknown, key: PullRequestKey): value is IssueDetail {
  if (!record(value) || Object.keys(value).some((field) => !["host", "repository", "number", "url", "title", "state", "stateReason", "body", "commentCount", "author", "labels", "assignees"].includes(field)) || value.host !== key.host || typeof value.repository !== "string" || value.repository !== key.repository || value.number !== key.number || !Array.isArray(value.labels) || !Array.isArray(value.assignees)) return false;
  try {
    const converted = parseGitHubIssue({ number: value.number, html_url: value.url, title: value.title, state: value.state, state_reason: value.stateReason, body: value.body, comments: value.commentCount, user: value.author === null ? null : record(value.author) ? { ...value.author, avatar_url: value.author.avatarUrl } : undefined, labels: value.labels, assignees: value.assignees.map((item: unknown) => record(item) ? { ...item, avatar_url: item.avatarUrl } : item) }, key);
    return isDeepStrictEqual(converted, value);
  } catch { return false; }
}

export function isIssueCommentPage(value: unknown, key: PullRequestKey & { page: number }): value is IssueCommentPage {
  if (!record(value) || Object.keys(value).some((field) => !["items", "hasOlder"].includes(field)) || !Array.isArray(value.items)) return false;
  try {
    const raw = value.items.map((item: unknown) => record(item) ? { id: item.id, html_url: item.url, body: item.body, created_at: item.createdAt, user: item.author === null ? null : record(item.author) ? { ...item.author, avatar_url: item.author.avatarUrl } : undefined } : item);
    return isDeepStrictEqual(parseIssueComments(raw, key), value);
  } catch { return false; }
}
export function isIssueSearchPage(value: unknown, key: IssueSearchKey): value is IssueSearchPage {
  if (!record(value) || Object.keys(value).some((field) => !["items", "hasMore", "incomplete"].includes(field)) || !Array.isArray(value.items) || value.items.length > 30 || typeof value.hasMore !== "boolean" || key.page === 33 && value.hasMore || typeof value.incomplete !== "boolean") return false;
  return value.items.every((item: unknown) => record(item) && item.state === key.state && Number.isSafeInteger(item.number) && isIssueResult(item, { ...key, number: item.number as number }));
}
