// Issue read shape adapted from T3 Code gitHubIssueJson.ts @1516df5c74da.
// Copyright (c) 2026 T3 Tools Inc. MIT License.
import { ForgeError, type PullRequestKey } from "../protocol.ts";
import { isDeepStrictEqual } from "node:util";

export interface IssueActor { login: string; name: string | null; avatarUrl: string | null }
export interface IssueDetail { host: string; repository: string; number: number; url: string; title: string; state: "open" | "closed"; stateReason: string | null; body: string; bodyTruncated?: true; commentCount: number; author: IssueActor | null; labels: Array<{ name: string; color: string }>; assignees: IssueActor[] }
export type IssueListItem = Omit<IssueDetail, "body" | "bodyTruncated"> & { updatedAt: string };
export interface IssueComment { id: number; url: string; body: string; createdAt: string; author: IssueActor | null; truncated?: true }
export interface IssueCommentPage { items: IssueComment[]; hasOlder: boolean; page: number }
export interface IssueSearchKey extends PullRequestKey { state: "open" | "closed"; query: string; labels: string[]; assignedToMe: boolean; page: number; offset?: number; createdSince?: string; expectedAccountId?: string }
export interface IssueSearchPage { items: IssueListItem[]; hasMore: boolean; incomplete: boolean; nextPage?: number; nextOffset?: number }
export const ISSUE_BODY_BYTES = 4096;
const SEARCH_RESPONSE_BUDGET = 900_000;
export function boundIssueBody(value: string): { body: string; truncated: boolean } {
  const bytes = Buffer.from(value, "utf8");
  if (bytes.length <= ISSUE_BODY_BYTES) return { body: value, truncated: false };
  let end = ISSUE_BODY_BYTES;
  while (end > 0 && ((bytes[end] ?? 0) & 0xc0) === 0x80) end--;
  return { body: bytes.subarray(0, end).toString("utf8"), truncated: true };
}
// T3 GitHubIssueTracker.ts:68-76: quote each term so it cannot add a search qualifier.
export const issueSearchTerm = (value: string): string => `"${value.replaceAll("\\", "\\\\").replaceAll('"', '\\"')}"`;
export function validIssueCreatedSince(value: unknown): value is string {
  if (typeof value !== "string" || !/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}Z$/u.test(value)) return false;
  const time = Date.parse(value);
  return Number.isFinite(time) && new Date(time).toISOString() === `${value.slice(0, -1)}.000Z`;
}
export const validIssueAccountId = (value: unknown): value is string => typeof value === "string" && value.length > 0 && value.length <= 512 && value.trim() === value && !/\p{Cc}/u.test(value);
/** Extract only bounded page numbers from same-endpoint GitHub pagination links. Never follow a supplied URL. */
export function issueCommentLinks(header: string | undefined, endpoint: string): { next: number | null; last: number | null } {
  if (!header) return { next: null, last: null };
  if (header.length > 8192) return fail();
  const expected = new URL(endpoint); let next: number | null = null, last: number | null = null;
  for (const part of header.split(/,\s*(?=<)/u)) {
    const match = /^\s*<([^>]+)>\s*;\s*rel="([^"]+)"\s*$/u.exec(part);
    if (!match) return fail();
    const rel = match[2]; if (rel !== "next" && rel !== "last") continue;
    let url: URL; try { url = new URL(match[1] ?? ""); } catch { return fail(); }
    const pages = url.searchParams.getAll("page"), sizes = url.searchParams.getAll("per_page");
    if (url.origin !== expected.origin || url.pathname !== expected.pathname || url.username || url.password || url.hash || pages.length !== 1 || sizes.length !== 1 || sizes[0] !== "20" || [...url.searchParams.keys()].some((key) => key !== "page" && key !== "per_page") || !/^[1-9][0-9]*$/u.test(pages[0] ?? "")) return fail();
    const page = Number(pages[0]); if (!Number.isSafeInteger(page) || page > 15000) return fail();
    if (rel === "next") { if (next !== null) return fail(); next = page; } else { if (last !== null) return fail(); last = page; }
  }
  return { next, last };
}
const record = (value: unknown): value is Record<string, unknown> => value !== null && typeof value === "object" && !Array.isArray(value);
const text = (value: unknown, max: number): value is string => typeof value === "string" && value.length <= max;
const fail = (): never => { throw new ForgeError("transport"); };
function avatar(value: unknown): string | null {
  if (value === null || value === undefined) return null;
  if (!text(value, 2048)) return fail();
  try { const url = new URL(value); if (url.protocol === "https:" && !url.username && !url.password && url.href.length <= 2048) return url.href; } catch { /* invalid URL */ }
  return fail();
}
function actor(value: unknown): IssueActor {
  if (!record(value) || !text(value.login, 100) || !value.login.trim() || value.name !== null && value.name !== undefined && !text(value.name, 256)) return fail();
  return { login: value.login, name: typeof value.name === "string" ? value.name : null, avatarUrl: avatar(value.avatar_url) };
}
export function parseIssueComments(raw: unknown, key: PullRequestKey & { page: number }): IssueCommentPage {
  if (!Array.isArray(raw) || raw.length > 20) return fail();
  const items = raw.map((item): IssueComment => {
    if (!record(item) || !Number.isSafeInteger(item.id) || (item.id as number) <= 0 || typeof item.body !== "string" || !text(item.created_at, 64) || !Number.isFinite(Date.parse(item.created_at)) || !text(item.html_url, 2048)) return fail();
    try {
      const u = new URL(item.html_url);
      const expected = new URL(`https://${key.host}/${key.repository}/issues/${key.number}`);
      if (u.protocol !== "https:" || u.username || u.password || u.host.toLowerCase() !== expected.host.toLowerCase() || u.pathname.toLowerCase() !== expected.pathname.toLowerCase() || u.search || u.hash !== `#issuecomment-${item.id}`) return fail();
    } catch { return fail(); }
    const body = boundIssueBody(item.body);
    return { id: item.id as number, url: item.html_url, body: body.body, ...(body.truncated ? { truncated: true as const } : {}), createdAt: item.created_at, author: item.user === null ? null : actor(item.user) };
  });
  const result = { items, hasOlder: key.page > 1, page: key.page };
  if (Buffer.byteLength(JSON.stringify(result), "utf8") > SEARCH_RESPONSE_BUDGET) return fail();
  return result;
}
export function parseIssueSearch(raw: unknown, key: IssueSearchKey): IssueSearchPage {
  if (!record(raw) || !Array.isArray(raw.items) || raw.items.length > 30 || !Number.isSafeInteger(raw.total_count) || (raw.total_count as number) < 0 || typeof raw.incomplete_results !== "boolean") return fail();
  const rows = raw.items.map((item): IssueListItem => {
    if (!record(item) || !Number.isSafeInteger(item.number) || (item.number as number) <= 0 || (item.number as number) > 4294967295) return fail();
    if (!text(item.updated_at, 64) || !Number.isFinite(Date.parse(item.updated_at))) return fail();
    const detail = parseGitHubIssue({ ...item, body: null }, { ...key, number: item.number as number });
    if (!key.createdSince && detail.state !== key.state) return fail();
    const { body: _body, bodyTruncated: _truncated, ...row } = detail;
    return { ...row, updatedAt: item.updated_at };
  });
  const offset = key.offset ?? 0; if (!Number.isSafeInteger(offset) || offset < 0 || offset > 29 || offset > rows.length) return fail();
  const items: IssueListItem[] = [];
  for (const row of rows.slice(offset)) {
    if (Buffer.byteLength(JSON.stringify([...items, row]), "utf8") > SEARCH_RESPONSE_BUDGET) break;
    items.push(row);
  }
  if (items.length === 0 && offset < rows.length) return fail();
  const nextOffset = offset + items.length;
  const withinPage = nextOffset < rows.length;
  const nextPage = withinPage ? key.page : key.page < 34 && key.page * 30 < Math.min(raw.total_count as number, 1000) ? key.page + 1 : undefined;
  return { items, hasMore: nextPage !== undefined, incomplete: raw.incomplete_results || (raw.total_count as number) > 1000, ...(nextPage === undefined ? {} : { nextPage }), ...(withinPage ? { nextOffset } : {}) };
}
export function parseGitHubIssue(raw: unknown, key: PullRequestKey): IssueDetail {
  if (!record(raw) || Object.hasOwn(raw, "pull_request") || raw.number !== key.number || !text(raw.html_url, 2048) || !text(raw.title, 1024) || !raw.title.trim() || !["open", "closed"].includes(raw.state as string) || raw.state_reason !== null && raw.state_reason !== undefined && !text(raw.state_reason, 100) || raw.body !== null && typeof raw.body !== "string" || !Number.isSafeInteger(raw.comments) || (raw.comments as number) < 0 || (raw.comments as number) > 4294967295 || !Array.isArray(raw.labels) || raw.labels.length > 100 || !Array.isArray(raw.assignees) || raw.assignees.length > 100) return fail();
  try {
    const url = new URL(raw.html_url), expected = new URL(`https://${key.host}`);
    const parts = url.pathname.split("/").filter(Boolean).map(decodeURIComponent), repo = key.repository.split("/");
    if (url.protocol !== "https:" || url.host.toLowerCase() !== expected.host.toLowerCase() || url.username || url.password || url.search || url.hash || expected.pathname !== "/" || expected.username || expected.password || repo.length !== 2 || parts.length !== 4 || parts[0]?.toLowerCase() !== repo[0]?.toLowerCase() || parts[1]?.toLowerCase() !== repo[1]?.toLowerCase() || parts[2] !== "issues" || parts[3] !== String(key.number)) return fail();
  } catch { return fail(); }
  const labels = raw.labels.map((label) => {
    if (!record(label) || !text(label.name, 256) || !label.name.trim() || typeof label.color !== "string" || !/^[a-f0-9]{6}$/iu.test(label.color)) return fail();
    return { name: label.name, color: label.color };
  });
  const body = boundIssueBody(raw.body === null ? "" : raw.body as string);
  const detail = { host: key.host, repository: key.repository, number: key.number, url: raw.html_url, title: raw.title, state: raw.state as "open" | "closed", stateReason: typeof raw.state_reason === "string" ? raw.state_reason : null, body: body.body, ...(body.truncated ? { bodyTruncated: true as const } : {}), commentCount: raw.comments as number, author: raw.user === null ? null : actor(raw.user), labels, assignees: raw.assignees.map(actor) };
  if (Buffer.byteLength(JSON.stringify(detail), "utf8") > SEARCH_RESPONSE_BUDGET) return fail();
  return detail;
}

/** Closed helper-wire result with the same identity fence as the GitHub decoder. */
export function isIssueResult(value: unknown, key: PullRequestKey): value is IssueDetail {
  if (!record(value) || Object.keys(value).some((field) => !["host", "repository", "number", "url", "title", "state", "stateReason", "body", "bodyTruncated", "commentCount", "author", "labels", "assignees"].includes(field)) || value.host !== key.host || typeof value.repository !== "string" || value.repository !== key.repository || value.number !== key.number || !Array.isArray(value.labels) || !Array.isArray(value.assignees) || typeof value.body !== "string" || Buffer.byteLength(value.body, "utf8") > ISSUE_BODY_BYTES || (Object.hasOwn(value, "bodyTruncated") && value.bodyTruncated !== true)) return false;
  try {
    const converted = parseGitHubIssue({ number: value.number, html_url: value.url, title: value.title, state: value.state, state_reason: value.stateReason, body: value.body, comments: value.commentCount, user: value.author === null ? null : record(value.author) ? { ...value.author, avatar_url: value.author.avatarUrl } : undefined, labels: value.labels, assignees: value.assignees.map((item: unknown) => record(item) ? { ...item, avatar_url: item.avatarUrl } : item) }, key);
    const { bodyTruncated: _truncated, ...withoutFlag } = value;
    return isDeepStrictEqual(converted, withoutFlag);
  } catch { return false; }
}

export function isIssueCommentPage(value: unknown, key: PullRequestKey & { page: number }): value is IssueCommentPage {
  if (!record(value) || Object.keys(value).some((field) => !["items", "hasOlder", "page"].includes(field)) || !Array.isArray(value.items) || !Number.isSafeInteger(value.page) || (value.page as number) < 1 || (value.page as number) > 15000 || key.page !== 0 && key.page !== value.page) return false;
  try {
    if (value.items.some((item: unknown) => !record(item) || Object.keys(item).some((field) => !["id", "url", "body", "truncated", "createdAt", "author"].includes(field)) || typeof item.body !== "string" || Buffer.byteLength(item.body, "utf8") > ISSUE_BODY_BYTES || (Object.hasOwn(item, "truncated") && item.truncated !== true))) return false;
    const raw = value.items.map((item: unknown) => record(item) ? { id: item.id, html_url: item.url, body: item.body, created_at: item.createdAt, user: item.author === null ? null : record(item.author) ? { ...item.author, avatar_url: item.author.avatarUrl } : undefined } : item);
    const original = { ...value, items: value.items.map((item: unknown) => { const { truncated: _truncated, ...rest } = item as Record<string, unknown>; return rest; }) };
    return isDeepStrictEqual(parseIssueComments(raw, { ...key, page: value.page as number }), original);
  } catch { return false; }
}
export function isIssueSearchPage(value: unknown, key: IssueSearchKey): value is IssueSearchPage {
  if (!record(value) || Object.keys(value).some((field) => !["items", "hasMore", "incomplete", "nextPage", "nextOffset"].includes(field)) || !Array.isArray(value.items) || value.items.length > 30 || typeof value.hasMore !== "boolean" || typeof value.incomplete !== "boolean") return false;
  if (value.hasMore !== Object.hasOwn(value, "nextPage") || value.nextPage !== undefined && (!Number.isSafeInteger(value.nextPage) || (value.nextPage as number) < key.page || (value.nextPage as number) > Math.min(key.page + 1, 34)) || value.nextOffset !== undefined && (!Number.isSafeInteger(value.nextOffset) || (value.nextOffset as number) < 1 || (value.nextOffset as number) > 29 || value.nextPage !== key.page || (value.nextOffset as number) !== (key.offset ?? 0) + value.items.length) || value.nextPage === key.page && value.nextOffset === undefined) return false;
  return value.items.every((item: unknown) => {
    if (!record(item) || Object.hasOwn(item, "body") || !text(item.updatedAt, 64) || !Number.isFinite(Date.parse(item.updatedAt)) || (!key.createdSince && item.state !== key.state) || !Number.isSafeInteger(item.number)) return false;
    const { updatedAt: _updated, ...rest } = item;
    return isIssueResult({ ...rest, body: "" }, { ...key, number: item.number as number });
  });
}
