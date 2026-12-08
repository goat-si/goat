// GitHub issue mutation shapes adapted from T3 Code GitHubIssueTracker.ts:414-491 @1516df5c74da.
// Copyright (c) 2026 T3 Tools Inc. MIT License.
import * as Effect from "effect/Effect";
import * as Result from "effect/Result";
import type { RestCall } from "./github-assignees.ts";
export class IssueWritePreconditionError extends Error {}

type Context = { host: string; repository: string };
type Metadata = { labels?: string[]; assignees?: string[] };
export type IssueWrite =
  | ({ kind: "create"; title: string; body: string } & Metadata)
  | { kind: "comment"; number: number; body: string }
  | { kind: "state"; number: number; state: "open" | "closed"; stateReason?: "completed" | "not_planned" | "reopened" }
  | ({ kind: "update"; number: number; title?: string; body?: string } & Metadata);
type Permission = (input: IssueWrite) => Effect.Effect<boolean, unknown>;
const object = (value: unknown): value is Record<string, unknown> => value !== null && typeof value === "object" && !Array.isArray(value);
const id = (value: unknown): value is number => typeof value === "number" && Number.isSafeInteger(value) && value > 0 && value <= 2147483647;
const safeId = (value: unknown): value is number => typeof value === "number" && Number.isSafeInteger(value) && value > 0;
const bounded = (value: unknown, max: number): value is string => typeof value === "string" && value.length <= max;
const title = (value: unknown): value is string => bounded(value, 1024) && value.trim().length > 0;
const body = (value: unknown): value is string => bounded(value, 65536);
const names = (value: unknown, max: number): value is string[] => Array.isArray(value) && value.length <= 30 && value.every((item) => bounded(item, max) && item.trim() === item && item.length > 0 && !/\p{Cc}/u.test(item)) && new Set(value.map((item: string) => item.toLowerCase())).size === value.length;
const readJson = (response: { status: number; body: string; truncated: boolean; invalidUtf8: boolean }, status: number): unknown => {
  if (response.status !== status || response.truncated || response.invalidUtf8 || response.body.length > 262144) throw new Error("invalid issue response");
  return JSON.parse(response.body) as unknown;
};
function path(context: Context): string | null {
  if (typeof context.host !== "string" || !context.host || typeof context.repository !== "string") return null;
  const parts = context.repository.split("/");
  if (parts.length !== 2 || parts.some((part) => !/^[A-Za-z0-9_.-]+$/u.test(part) || part === "." || part === "..")) return null;
  return `repos/${parts.map(encodeURIComponent).join("/")}/issues`;
}
export function validIssueWrite(input: IssueWrite): boolean {
  if (!object(input)) return false;
  const metadata = input.kind === "create" || input.kind === "update";
  if (metadata && ((input.labels !== undefined && !names(input.labels, 256)) || (input.assignees !== undefined && !names(input.assignees, 100)))) return false;
  switch (input.kind) {
    case "create": return title(input.title) && body(input.body);
    case "comment": return id(input.number) && body(input.body) && input.body.trim().length > 0;
    case "state": return id(input.number) && ((input.state === "open" && (input.stateReason === undefined || input.stateReason === "reopened")) || (input.state === "closed" && (input.stateReason === undefined || input.stateReason === "completed" || input.stateReason === "not_planned")));
    case "update": return id(input.number) && (input.title !== undefined || input.body !== undefined || input.labels !== undefined || input.assignees !== undefined) && (input.title === undefined || title(input.title)) && (input.body === undefined || body(input.body));
    default: return false;
  }
}
function sameNames(expected: string[] | undefined, value: unknown, field: string): boolean {
  if (expected === undefined) return true;
  if (!Array.isArray(value)) return false;
  const actual = value.map((item) => object(item) && typeof item[field] === "string" ? (item[field] as string).toLowerCase() : null);
  return actual.length === expected.length && new Set(actual).size === actual.length && actual.every((item) => item !== null && expected.some((name) => name.toLowerCase() === item));
}

/** Caller supplies a freshly read capability bound to the same pinned credential. */
export function writeGitHubIssue(rest: RestCall, context: Context, input: IssueWrite, permission: Permission) {
  return Effect.gen(function* () {
    const prefix = path(context);
    if (!prefix || !validIssueWrite(input)) return yield* Effect.fail(new IssueWritePreconditionError("invalid issue request"));
    const admission = yield* Effect.result(permission(input));
    if (Result.isFailure(admission) || !admission.success) return yield* Effect.fail(new IssueWritePreconditionError("issue write not permitted"));
    if (input.kind !== "create") {
      const existing = yield* Effect.result(rest({ host: context.host, operation: "issueVerify", method: "GET", path: `${prefix}/${input.number}`, maxResponseBytes: 262144 }));
      if (Result.isFailure(existing)) return yield* Effect.fail(new IssueWritePreconditionError("issue verification failed"));
      let value: unknown;
      try { value = readJson(existing.success, 200); } catch { return yield* Effect.fail(new IssueWritePreconditionError("issue verification failed")); }
      if (!object(value) || value.number !== input.number || Object.hasOwn(value, "pull_request")) return yield* Effect.fail(new IssueWritePreconditionError("issue verification failed"));
    }
    const mutation = input.kind === "create" ? { operation: "issueCreate", method: "POST" as const, path: prefix, body: { title: input.title, body: input.body, ...(input.labels === undefined ? {} : { labels: input.labels }), ...(input.assignees === undefined ? {} : { assignees: input.assignees }) } }
      : input.kind === "comment" ? { operation: "issueComment", method: "POST" as const, path: `${prefix}/${input.number}/comments`, body: { body: input.body } }
        : input.kind === "state" ? { operation: "issueState", method: "PATCH" as const, path: `${prefix}/${input.number}`, body: { state: input.state, ...(input.stateReason === undefined ? {} : { state_reason: input.stateReason }) } }
          : { operation: "issueUpdate", method: "PATCH" as const, path: `${prefix}/${input.number}`, body: { ...(input.title === undefined ? {} : { title: input.title }), ...(input.body === undefined ? {} : { body: input.body }), ...(input.labels === undefined ? {} : { labels: input.labels }), ...(input.assignees === undefined ? {} : { assignees: input.assignees }) } };
    const result = yield* Effect.result(rest({ host: context.host, ...mutation }));
    if (Result.isFailure(result)) return yield* Effect.fail(new Error("issue write outcome unknown"));
    let value: unknown;
    try { value = readJson(result.success, input.kind === "create" || input.kind === "comment" ? 201 : 200); } catch { return yield* Effect.fail(new Error("issue write outcome unknown")); }
    if (!object(value)) return yield* Effect.fail(new Error("issue write outcome unknown"));
    if (input.kind === "comment") {
      if (!safeId(value.id)) return yield* Effect.fail(new Error("issue write outcome unknown"));
      return {};
    }
    if (!id(value.number) || (input.kind !== "create" && value.number !== input.number)) return yield* Effect.fail(new Error("issue write outcome unknown"));
    if (input.kind === "update" && ((input.title !== undefined && value.title !== input.title) || (input.body !== undefined && value.body !== input.body && !(input.body === "" && value.body === null)))) return yield* Effect.fail(new Error("issue write outcome unknown"));
    if ((input.kind === "create" || input.kind === "update") && (!sameNames(input.labels, value.labels, "name") || !sameNames(input.assignees, value.assignees, "login"))) return yield* Effect.fail(new Error("issue write outcome unknown"));
    if (input.kind === "state" && (value.state !== input.state || (input.stateReason !== undefined && value.state_reason !== input.stateReason))) return yield* Effect.fail(new Error("issue write outcome unknown"));
    if (input.kind === "create") {
      try {
        if (typeof value.html_url !== "string") throw new Error("invalid URL");
        const url = new URL(value.html_url), expected = new URL(`https://${context.host}`);
        if (url.protocol !== "https:" || url.host.toLowerCase() !== expected.host.toLowerCase() || url.username || url.password || url.search || url.hash || url.pathname.toLowerCase() !== `/${context.repository}/issues/${value.number}`.toLowerCase()) throw new Error("invalid URL");
        return { number: value.number, url: url.href };
      } catch { return yield* Effect.fail(new Error("issue write outcome unknown")); }
    }
    return {};
  });
}
