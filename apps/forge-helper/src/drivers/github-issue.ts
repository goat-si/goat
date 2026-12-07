// Issue read shape adapted from T3 Code gitHubIssueJson.ts @1516df5c74da.
// Copyright (c) 2026 T3 Tools Inc. MIT License.
import { ForgeError, type PullRequestKey } from "../protocol.ts";
import { isDeepStrictEqual } from "node:util";

export interface IssueActor { login: string; name: string | null; avatarUrl: string | null }
export interface IssueDetail { host: string; repository: string; number: number; url: string; title: string; state: "open" | "closed"; stateReason: string | null; body: string; commentCount: number; author: IssueActor | null; labels: Array<{ name: string; color: string }>; assignees: IssueActor[] }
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
