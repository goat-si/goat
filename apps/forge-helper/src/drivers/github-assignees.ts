import * as Effect from "effect/Effect";
import * as Schema from "effect/Schema";
import { GraphQL, GraphQLClient, GraphQLGroup } from "effect/graphql";
import * as GitHubGraphQlClient from "../../../../packages/v1/source-control-github/src/server/gitHubGraphQlClient.ts";
import type { GitHubRestInput, GitHubRestResponse } from "../../../../packages/v1/source-control-github/src/server/GitHubRest.ts";
import { safeHttpUrl } from "../safeHttpUrl.ts";
import { WritePreconditionError } from "../pr-writes.ts";

export type RestCall = (input: GitHubRestInput) => Effect.Effect<GitHubRestResponse, unknown>;
export interface AssigneeKey { readonly host: string; readonly repository: string; readonly number: number }
export type GraphqlCall = (input: AssigneeKey & { readonly query?: string; readonly kind?: "detail" | "permission" | "identity"; readonly id?: string }) => Effect.Effect<unknown, unknown>;
export interface AssigneeActor { readonly login: string; readonly name: string | null; readonly avatarUrl: string | null }
export interface AssigneeCandidate extends AssigneeActor { readonly id: string; readonly isAssigned: boolean }

// Uses the same pinned credential, rate-limit scope and bounded GraphQL protocol as the v1 driver.
const AssigneeQuery = GraphQL.query("AssigneeCandidates", {
  document: {
    variables: [{ name: "owner", body: "String!" }, { name: "name", body: "String!" }, { name: "number", body: "Int!" }, { name: "query", body: "String" }],
    selections: [{ name: "repository", body: ["(owner:$", "owner", " name:$", "name", "){assignableUsers(first:100 query:$", "query", "){nodes{id login name avatarUrl}pageInfo{hasNextPage}}pullRequest(number:$", "number", "){assignees(first:100){nodes{id login name avatarUrl}pageInfo{hasNextPage}}}}"] }],
    fragments: [],
  },
  variables: { owner: Schema.String, name: Schema.String, number: Schema.Number, query: Schema.NullOr(Schema.String) },
  result: Schema.Struct({ repository: Schema.Unknown }),
});
const AssigneeDetailQuery = GraphQL.query("PullRequestAssignees", {
  document: {
    variables: [{ name: "owner", body: "String!" }, { name: "name", body: "String!" }, { name: "number", body: "Int!" }],
    selections: [{ name: "repository", body: ["(owner:$", "owner", " name:$", "name", "){pullRequest(number:$", "number", "){assignees(first:100){nodes{login name avatarUrl}pageInfo{hasNextPage}}}}"] }],
    fragments: [],
  },
  variables: { owner: Schema.String, name: Schema.String, number: Schema.Number },
  result: Schema.Struct({ repository: Schema.Unknown }),
});
const AssigneePermissionQuery = GraphQL.query("AssigneePermission", {
  document: { variables: [{ name: "owner", body: "String!" }, { name: "name", body: "String!" }],
    selections: [{ name: "repository", body: ["(owner:$", "owner", " name:$", "name", "){viewerPermission}"] }], fragments: [] },
  variables: { owner: Schema.String, name: Schema.String }, result: Schema.Struct({ repository: Schema.Unknown }),
});
const AssigneeIdentityQuery = GraphQL.query("AssigneeIdentity", {
  document: { variables: [{ name: "id", body: "ID!" }], selections: [{ name: "node", body: ["(id:$", "id", "){__typename ...on User{id login}}"] }], fragments: [] },
  variables: { id: Schema.String }, result: Schema.Struct({ node: Schema.Unknown }),
});

/** Build inside the GitHub adapter's services; callers provide the same pinned context as other reads. */
export const makeAssigneeGraphql = Effect.gen(function* () {
  const client = yield* GraphQLClient.make(GraphQLGroup.make(AssigneeQuery, AssigneeDetailQuery, AssigneePermissionQuery, AssigneeIdentityQuery).middleware(GitHubGraphQlClient.GitHubGraphQlAuth)).pipe(Effect.provide(GitHubGraphQlClient.layer));
  return (input: AssigneeKey & { readonly query?: string; readonly kind?: "detail" | "permission" | "identity"; readonly id?: string }) => {
    const parts = input.repository.split("/");
    const [owner, name] = parts;
    if (!owner || !name || parts.length !== 2) return Effect.fail(new Error("Invalid GitHub repository"));
    const key = { owner, name, number: input.number };
    const request: Effect.Effect<unknown, unknown, GitHubGraphQlClient.GitHubGraphQlTarget> = input.kind === "detail" ? client.PullRequestAssignees(key) : input.kind === "permission" ? client.AssigneePermission({ owner: key.owner, name: key.name }) : input.kind === "identity" ? client.AssigneeIdentity({ id: input.id ?? "" }) : client.AssigneeCandidates({ ...key, query: input.query ?? null });
    return request.pipe(
      GitHubGraphQlClient.call({ host: input.host, operation: "assigneeCandidates", allowReserve: true }),
    );
  };
});

const loginValid = (value: unknown): value is string => typeof value === "string" && value.length <= 100 && /^[A-Za-z0-9][A-Za-z0-9_-]*(?:\[bot\])?$/u.test(value);
const idValid = (value: unknown): value is string => typeof value === "string" && value.length > 0 && value.length <= 512 && value.trim() === value && !/[\u0000-\u001f\u007f]/u.test(value);
function issuePath(key: AssigneeKey): string | null {
  if (typeof key.host !== "string" || key.host.length === 0 || !Number.isSafeInteger(key.number) || key.number <= 0 || key.number > 2147483647 || typeof key.repository !== "string") return null;
  const parts = key.repository.split("/");
  if (parts.length !== 2 || parts.some((part) => !/^[A-Za-z0-9_.-]+$/u.test(part) || part === "." || part === "..")) return null;
  return `repos/${parts.map(encodeURIComponent).join("/")}/issues/${key.number}`;
}
const record = (value: unknown): Record<string, unknown> => {
  if (typeof value !== "object" || value === null || Array.isArray(value)) throw new Error("Invalid GitHub assignee response");
  return value as Record<string, unknown>;
};
function actor(value: unknown): AssigneeActor {
  const row = record(value);
  if (!loginValid(row.login) || !(row.name === null || typeof row.name === "string") || !(row.avatarUrl === null || typeof row.avatarUrl === "string")) throw new Error("Invalid GitHub assignee");
  return { login: row.login, name: row.name, avatarUrl: safeHttpUrl(row.avatarUrl) };
}
function connection(value: unknown): { nodes: AssigneeActor[]; hasNextPage: boolean } {
  const row = record(value), page = record(row.pageInfo);
  if (!Array.isArray(row.nodes) || row.nodes.length > 100 || typeof page.hasNextPage !== "boolean") throw new Error("Invalid GitHub assignee connection");
  return { nodes: row.nodes.map(actor), hasNextPage: page.hasNextPage };
}
function candidateConnection(value: unknown): { nodes: AssigneeCandidate[]; hasNextPage: boolean } {
  const row = record(value), page = record(row.pageInfo);
  if (!Array.isArray(row.nodes) || row.nodes.length > 100 || typeof page.hasNextPage !== "boolean") throw new Error("Invalid GitHub assignee connection");
  return { nodes: row.nodes.map((entry) => { const id = record(entry).id; if (!idValid(id)) throw new Error("Invalid GitHub assignee id"); return { ...actor(entry), id, isAssigned: false }; }), hasNextPage: page.hasNextPage };
}
function parse(value: unknown): { assigned: AssigneeCandidate[]; assignable: AssigneeCandidate[]; truncated: boolean } {
  const repository = record(record(value).repository);
  const assigned = candidateConnection(record(repository.pullRequest).assignees);
  const assignable = candidateConnection(repository.assignableUsers);
  if (assigned.hasNextPage) throw new Error("Incomplete GitHub assignees");
  return { assigned: assigned.nodes, assignable: assignable.nodes, truncated: assignable.hasNextPage };
}

function fetchCandidates(graphql: GraphqlCall, input: AssigneeKey & { readonly query?: string }) {
  return Effect.gen(function* () {
    if (issuePath(input) === null || (input.query !== undefined && (typeof input.query !== "string" || !input.query || input.query.length > 100 || input.query.trim() !== input.query))) return yield* Effect.fail("bad_request" as const);
    const response = yield* graphql(input);
    try { return parse(response); } catch { return yield* Effect.fail("transport" as const); }
  });
}

/** A bounded server-side search, plus assigned users who may no longer be assignable. */
export function listAssigneeCandidates(graphql: GraphqlCall, input: AssigneeKey & { readonly query?: string }) {
  return Effect.gen(function* () {
    const data = yield* fetchCandidates(graphql, input);
    const assigned = new Set(data.assigned.map((user) => user.id));
    const candidates = new Map<string, AssigneeCandidate>();
    for (const user of [...data.assignable, ...data.assigned]) {
      const id = user.id;
      if (!candidates.has(id)) candidates.set(id, { ...user, isAssigned: assigned.has(id) });
    }
    const query = input.query?.toLowerCase();
    return { candidates: [...candidates.values()].filter((user) => query === undefined || user.login.toLowerCase().includes(query) || user.name?.toLowerCase().includes(query)), truncated: data.truncated };
  });
}

/** A complete current-assignee list in the same shape as pull-request reviewers. */
export function readAssignees(graphql: GraphqlCall, input: AssigneeKey) {
  return Effect.gen(function* () {
    if (issuePath(input) === null) return yield* Effect.fail("bad_request" as const);
    const response = yield* graphql({ host: input.host, repository: input.repository, number: input.number, kind: "detail" });
    try {
      const assigned = connection(record(record(record(response).repository).pullRequest).assignees);
      if (assigned.hasNextPage) throw new Error("Incomplete GitHub assignees");
      return assigned.nodes;
    } catch { return yield* Effect.fail("transport" as const); }
  });
}

/** Null or an unrecognized permission never grants assignment. */
export function readAssigneePermission(graphql: GraphqlCall, input: AssigneeKey) {
  return Effect.gen(function* () {
    if (issuePath(input) === null) return yield* Effect.fail("bad_request" as const);
    const response = yield* graphql({ host: input.host, repository: input.repository, number: input.number, kind: "permission" });
    try {
      const permission = record(record(response).repository).viewerPermission;
      return typeof permission === "string" && ["TRIAGE", "WRITE", "MAINTAIN", "ADMIN"].includes(permission);
    } catch { return yield* Effect.fail("transport" as const); }
  });
}

/** Revalidate every ID against a fresh server-side search, then send one mutation. */
export function setAssignees(graphql: GraphqlCall, rest: RestCall, input: AssigneeKey & { readonly assignees: readonly string[]; readonly assigned: boolean }) {
  return Effect.gen(function* () {
    const issue = issuePath(input);
    if (issue === null || typeof input.assigned !== "boolean" || !Array.isArray(input.assignees) || input.assignees.length < 1 || input.assignees.length > 25 || !input.assignees.every(idValid) || new Set(input.assignees).size !== input.assignees.length) return yield* Effect.fail("bad_request" as const);
    const permission = yield* Effect.result(readAssigneePermission(graphql, input));
    if (permission._tag === "Failure" || !permission.success) return yield* Effect.fail(new WritePreconditionError());
    const names: string[] = [];
    for (const id of input.assignees) {
      const identity = yield* graphql({ host: input.host, repository: input.repository, number: input.number, kind: "identity", id });
      let login: string;
      try {
        const node = record(record(identity).node);
        if (node.__typename !== "User" || node.id !== id || !loginValid(node.login)) return yield* Effect.fail(new WritePreconditionError());
        login = node.login;
      } catch { return yield* Effect.fail(new WritePreconditionError()); }
      const data = yield* fetchCandidates(graphql, { host: input.host, repository: input.repository, number: input.number, query: login });
      const pool = input.assigned ? data.assignable : [...data.assignable, ...data.assigned];
      const match = pool.find((candidate) => candidate.id === id && candidate.login.toLowerCase() === login.toLowerCase());
      if (!match) return yield* Effect.fail(new WritePreconditionError());
      names.push(match.login);
    }
    const result = yield* rest({ host: input.host, operation: "setAssignees", method: input.assigned ? "POST" : "DELETE", path: `${issue}/assignees`, body: { assignees: names } });
    if (result.status < 200 || result.status >= 300) return yield* Effect.fail("transport" as const);
    return {};
  });
}
