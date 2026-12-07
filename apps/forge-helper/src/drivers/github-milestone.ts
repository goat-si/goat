import * as Effect from "effect/Effect";
import { WritePreconditionError } from "../pr-writes.ts";
import type { GraphqlCall, RestCall, AssigneeKey } from "./github-assignees.ts";
import type { GitHubRestResponse } from "../../v1/packages/source-control-github/src/server/GitHubRest.ts";
import { gitHubApiUrls } from "../../v1/packages/source-control-github/src/server/GitHubRequestPolicy.ts";

export interface Milestone { readonly number: number; readonly title: string; readonly description: string | null; readonly dueOn: string | null }

function paths(key: AssigneeKey): { repository: string; issue: string } | null {
  if (typeof key.host !== "string" || !key.host || typeof key.repository !== "string" || !Number.isSafeInteger(key.number) || key.number <= 0 || key.number > 2147483647) return null;
  const parts = key.repository.split("/");
  if (parts.length !== 2 || parts.some((part) => !/^[A-Za-z0-9_.-]+$/u.test(part) || part === "." || part === "..")) return null;
  const repository = `repos/${parts.map(encodeURIComponent).join("/")}`;
  return { repository, issue: `${repository}/issues/${key.number}` };
}
function record(value: unknown): Record<string, unknown> {
  if (typeof value !== "object" || value === null || Array.isArray(value)) throw new Error("Invalid milestone response");
  return value as Record<string, unknown>;
}
function parseMilestone(value: unknown): Milestone {
  const row = record(value);
  if (!Number.isSafeInteger(row.number) || (row.number as number) <= 0 || (row.number as number) > 4294967295 || typeof row.title !== "string" ||
      !(row.description === null || typeof row.description === "string") || !(row.due_on === null || typeof row.due_on === "string")) throw new Error("Invalid milestone");
  return { number: row.number as number, title: row.title, description: row.description, dueOn: row.due_on };
}
function json(answer: GitHubRestResponse): unknown {
  if (answer.status < 200 || answer.status >= 300 || answer.truncated || answer.invalidUtf8) throw new Error("Invalid milestone response");
  return JSON.parse(answer.body) as unknown;
}
function current(value: unknown, key: AssigneeKey, issue: string): Milestone | null {
  const row = record(value);
  if (row.number !== key.number || typeof row.url !== "string") throw new Error("Invalid issue identity");
  const actual = new URL(row.url);
  const expected = new URL(`${gitHubApiUrls(key.host).rest}/${issue}`);
  if (actual.protocol !== "https:" || actual.username || actual.password || actual.search || actual.hash ||
      actual.origin !== expected.origin || actual.pathname.toLowerCase() !== expected.pathname.toLowerCase()) throw new Error("Invalid issue URL");
  if (!Object.hasOwn(row, "milestone")) throw new Error("Missing milestone");
  return row.milestone === null ? null : parseMilestone(row.milestone);
}

export function readMilestone(rest: RestCall, key: AssigneeKey) {
  return Effect.gen(function* () {
    const path = paths(key);
    if (!path) return yield* Effect.fail("bad_request" as const);
    const answer = yield* rest({ host: key.host, operation: "readMilestone", method: "GET", path: path.issue });
    try { return { current: current(json(answer), key, path.issue) }; } catch { return yield* Effect.fail("transport" as const); }
  });
}

export function listMilestoneCandidates(rest: RestCall, key: AssigneeKey) {
  return Effect.gen(function* () {
    const { milestones, truncated } = yield* readOpenMilestones(rest, key);
    const selected = yield* readMilestone(rest, key);
    return { candidates: milestones.map((item) => ({ ...item, isCurrent: item.number === selected.current?.number })),
      truncated };
  });
}

function readOpenMilestones(rest: RestCall, key: AssigneeKey) {
  return Effect.gen(function* () {
    const path = paths(key);
    if (!path) return yield* Effect.fail("bad_request" as const);
    const answer = yield* rest({ host: key.host, operation: "milestoneCandidates", method: "GET", path: `${path.repository}/milestones?state=open&per_page=50&page=1` });
    try {
      const data = json(answer);
      if (!Array.isArray(data) || data.length > 50 || data.some((item) => record(item).state !== "open")) throw new Error("Invalid open milestone list");
      return { milestones: data.map(parseMilestone), truncated: /(?:^|,)\s*<[^>]+>\s*;[^,]*\brel\s*=\s*"?next"?(?:\s*;[^,]*)?(?:,|$)/iu.test(answer.headers.link ?? "") };
    } catch { return yield* Effect.fail("transport" as const); }
  });
}

export function readMilestonePermission(graphql: GraphqlCall, input: AssigneeKey) {
  return Effect.gen(function* () {
    if (!paths(input)) return yield* Effect.fail("bad_request" as const);
    const answer = yield* graphql({ host: input.host, repository: input.repository, number: input.number, kind: "permission" });
    try { return ["WRITE", "MAINTAIN", "ADMIN"].includes(String(record(record(answer).repository).viewerPermission)); }
    catch { return yield* Effect.fail("transport" as const); }
  });
}

export function setMilestone(graphql: GraphqlCall, rest: RestCall, input: AssigneeKey & { readonly milestone: number | null }) {
  return Effect.gen(function* () {
    const path = paths(input);
    if (!path || !(input.milestone === null || (Number.isSafeInteger(input.milestone) && input.milestone > 0 && input.milestone <= 4294967295))) return yield* Effect.fail("bad_request" as const);
    const permission = yield* Effect.result(readMilestonePermission(graphql, input));
    if (permission._tag === "Failure" || !permission.success) return yield* Effect.fail(new WritePreconditionError());
    if (input.milestone !== null) {
      const candidates = yield* Effect.result(readOpenMilestones(rest, input));
      if (candidates._tag === "Failure" || !candidates.success.milestones.some((item) => item.number === input.milestone)) return yield* Effect.fail(new WritePreconditionError());
    }
    const answer = yield* rest({ host: input.host, operation: "setMilestone", method: "PATCH", path: path.issue, body: { milestone: input.milestone } });
    try {
      const selected = current(json(answer), input, path.issue);
      if ((selected?.number ?? null) !== input.milestone) throw new Error("Milestone was not changed");
    } catch { return yield* Effect.fail("transport" as const); }
    return {};
  });
}
