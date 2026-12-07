import assert from "node:assert/strict";
import { test } from "node:test";
import * as Effect from "effect/Effect";
import { listAssigneeCandidates, readAssigneePermission, readAssignees, setAssignees, type GraphqlCall, type RestCall } from "../../src/drivers/github-assignees.ts";
import { isDetail } from "../../src/validation.ts";
import { isMutationMethod, isWriteMethod, isWriteResult, parseWriteRequest, WritePreconditionError } from "../../src/pr-writes.ts";

const key = { host: "github.com", repository: "owner/repo", number: 7 };
const user = (login: string) => ({ login, name: null, avatarUrl: `https://avatars.example/${login}` });
test("writes bind an immutable node ID to a fresh login and reject recycled logins", async () => {
  const writes: Parameters<RestCall>[0][] = [];
  let currentId = "U_original";
  const graphql: GraphqlCall = (input) => {
    const request = input as typeof input & { kind?: string; id?: string };
    if (request.kind === "permission") return Effect.succeed({ repository: { viewerPermission: "WRITE" } });
    if (request.kind === "identity") return Effect.succeed({ node: { __typename: "User", id: "U_original", login: "renamed" } });
    return Effect.succeed({ repository: { assignableUsers: { nodes: [{ ...user("renamed"), id: currentId }], pageInfo: { hasNextPage: false } }, pullRequest: { assignees: { nodes: [], pageInfo: { hasNextPage: false } } } } });
  };
  const rest: RestCall = (input) => { writes.push(input); return Effect.succeed({ status: 200, headers: {}, body: "{}", truncated: false, invalidUtf8: false }); };
  await Effect.runPromise(setAssignees(graphql, rest, { ...key, assignees: ["U_original"], assigned: true }));
  assert.deepEqual(writes[0]?.body, { assignees: ["renamed"] });
  currentId = "U_other";
  await assert.rejects(Effect.runPromise(setAssignees(graphql, rest, { ...key, assignees: ["U_original"], assigned: true })));
  assert.equal(writes.length, 1);
});
test("an unavailable or denied assignment permission refuses before any write", async () => {
  for (const graphql of [() => Effect.fail("unavailable"), () => Effect.succeed({ repository: { viewerPermission: "READ" } })] as GraphqlCall[]) {
    const writes: Parameters<RestCall>[0][] = [];
    const rest: RestCall = (input) => { writes.push(input); return Effect.succeed({ status: 200, headers: {}, body: "{}", truncated: false, invalidUtf8: false }); };
    const result = await Effect.runPromise(Effect.result(setAssignees(graphql, rest, { ...key, assignees: ["U_original"], assigned: true })));
    assert.ok(result._tag === "Failure" && result.failure instanceof WritePreconditionError);
    assert.equal(writes.length, 0);
  }
});
test("assignee permission is denied unless GitHub reports triage or stronger", async () => {
  for (const [permission, allowed] of [["READ", false], ["TRIAGE", true], ["WRITE", true], ["MAINTAIN", true], ["ADMIN", true], [null, false], ["unknown", false]] as const) {
    const graphql: GraphqlCall = () => Effect.succeed({ repository: { viewerPermission: permission } });
    assert.equal(await Effect.runPromise(readAssigneePermission(graphql, key)), allowed);
  }
});
test("assignee helper RPC validates the agreed wire contract", () => {
  const credential = { provider: "github", origin: "https://github.com", account: null, sourceFingerprint: "fixture", value: "fixture" };
  assert.equal(isWriteMethod("pr.assignee_candidates"), true);
  assert.equal(isMutationMethod("pr.assignee_candidates"), false);
  assert.equal(isMutationMethod("pr.set_assignees"), true);
  assert.deepEqual(parseWriteRequest("pr.assignee_candidates", { ...key, cwd: "/repo", credential, query: "ali" }).input, { query: "ali" });
  assert.deepEqual(parseWriteRequest("pr.set_assignees", { ...key, cwd: "/repo", credential, assignees: ["Alice"], assigned: true }).input, { assignees: ["Alice"], assigned: true });
  assert.equal(isWriteResult("pr.assignee_candidates", { candidates: [{ ...user("Alice"), id: "Alice", isAssigned: false }], truncated: false }), true);
});
test("detail wire validation admits optional assignee actors", () => {
  const summary = { host: "github.com", repository: "owner/repo", number: 7, url: "https://github.com/owner/repo/pull/7", state: "open", title: "Title", headBranch: "feature", baseBranch: "main", isDraft: false, updatedAt: null, syncedAt: "2026-01-01T00:00:00Z" };
  assert.equal(isDetail({ summary, assignees: [user("Alice")] }), true);
  assert.equal(isDetail({ summary }), true);
  assert.equal(isDetail({ summary, assignees: [{ login: "Alice" }] }), false);
});
function fake(assignable: ReturnType<typeof user>[], assigned: ReturnType<typeof user>[] = [], hasNextPage = false) {
  const reads: Parameters<GraphqlCall>[0][] = [];
  const writes: Parameters<RestCall>[0][] = [];
  const graphql: GraphqlCall = (input) => {
    reads.push(input);
    if (input.kind === "permission") return Effect.succeed({ repository: { viewerPermission: "WRITE" } });
    if (input.kind === "identity") {
      const found = [...assignable, ...assigned].find((entry) => `U_${entry.login.toLowerCase()}` === input.id);
      return Effect.succeed({ node: found ? { __typename: "User", id: input.id, login: found.login } : null });
    }
    const users = input.query ? assignable.filter((entry) => entry.login.toLowerCase().includes(input.query!.toLowerCase())) : assignable;
    const withIds = (entries: ReturnType<typeof user>[]) => entries.map((entry) => ({ ...entry, id: `U_${entry.login.toLowerCase()}` }));
    return Effect.succeed({ repository: { assignableUsers: { nodes: withIds(users), pageInfo: { hasNextPage } }, pullRequest: { assignees: { nodes: withIds(assigned), pageInfo: { hasNextPage: false } } } } });
  };
  const rest: RestCall = (input) => {
    writes.push(input);
    return Effect.succeed({ status: 200, headers: {}, body: "{}", truncated: false, invalidUtf8: false });
  };
  return { graphql, rest, reads, writes };
}

test("candidate search is server-side, bounded, and includes matching existing assignees", async () => {
  const f = fake([user("Alice"), user("Bob")], [user("alice"), user("Former")], true);
  assert.deepEqual(await Effect.runPromise(listAssigneeCandidates(f.graphql, { ...key, query: "ali" })), {
    candidates: [{ id: "U_alice", login: "Alice", name: null, avatarUrl: "https://avatars.example/Alice", isAssigned: true }], truncated: true,
  });
  assert.deepEqual(f.reads, [{ ...key, query: "ali" }]);
  const former = await Effect.runPromise(listAssigneeCandidates(f.graphql, { ...key, query: "form" }));
  assert.equal(former.candidates[0]?.id, "U_former");
  assert.equal(former.candidates[0]?.isAssigned, true);
});

test("detail assignees use the existing actor shape and reject incomplete lists", async () => {
  const calls: Parameters<GraphqlCall>[0][] = [];
  const detail: GraphqlCall = (input) => { calls.push(input); return Effect.succeed({ repository: { pullRequest: { assignees: { nodes: [user("Alice")], pageInfo: { hasNextPage: false } } } } }); };
  assert.deepEqual(await Effect.runPromise(readAssignees(detail, key)), [{ login: "Alice", name: null, avatarUrl: "https://avatars.example/Alice" }]);
  assert.deepEqual(calls, [{ ...key, kind: "detail" }]);
  const incomplete: GraphqlCall = () => Effect.succeed({ repository: { pullRequest: { assignees: { nodes: [], pageInfo: { hasNextPage: true } } } } });
  await assert.rejects(Effect.runPromise(readAssignees(incomplete, key)));
});

test("add and remove revalidate each login with fresh server-side searches before one scoped write", async () => {
  for (const assigned of [true, false]) {
    const f = fake([user("Alice"), user("Bob")], [user("Former")]);
    const names = assigned ? ["U_alice", "U_bob"] : ["U_former", "U_bob"];
    await Effect.runPromise(setAssignees(f.graphql, f.rest, { ...key, assignees: names, assigned }));
    assert.deepEqual(f.reads.filter((read) => read.kind === undefined).map((read) => read.query), assigned ? ["Alice", "Bob"] : ["Former", "Bob"]);
    assert.deepEqual(f.writes, [{ host: "github.com", operation: "setAssignees", method: assigned ? "POST" : "DELETE", path: "repos/owner/repo/issues/7/assignees", body: { assignees: assigned ? ["Alice", "Bob"] : ["Former", "Bob"] } }]);
  }
});

test("invalid or unverified IDs cannot trigger mutation", async () => {
  for (const change of [
    { assignees: ["Mallory"], assigned: true }, { assignees: ["U_alice", "U_alice"], assigned: true },
    { assignees: [], assigned: true }, { assignees: ["../Alice"], assigned: false },
    { assignees: ["Alice"], assigned: "yes" }, { repository: "owner/../repo", assignees: ["Alice"], assigned: true },
    { number: 0, assignees: ["Alice"], assigned: true },
  ]) {
    const f = fake([user("Alice")]);
    await assert.rejects(Effect.runPromise(setAssignees(f.graphql, f.rest, { ...key, ...change } as Parameters<typeof setAssignees>[2])));
    assert.equal(f.writes.length, 0);
  }
});

test("a missing candidate fails with the write precondition type", async () => {
  const f = fake([]);
  const result = await Effect.runPromise(Effect.result(setAssignees(f.graphql, f.rest, { ...key, assignees: ["Missing"], assigned: true })));
  assert.equal(result._tag, "Failure");
  if (result._tag === "Failure") assert.ok(result.failure instanceof WritePreconditionError);
  assert.equal(f.writes.length, 0);
});

test("malformed GraphQL answers and errors fail closed, and uncertain writes are never retried", async () => {
  for (const answer of [null, { repository: null }, { repository: { pullRequest: null } }, { repository: { assignableUsers: { nodes: [null], pageInfo: { hasNextPage: false } }, pullRequest: { assignees: { nodes: [], pageInfo: { hasNextPage: false } } } } }]) {
    const f = fake([user("Alice")]);
    const graphql: GraphqlCall = (input) => input.kind === "permission" ? Effect.succeed({ repository: { viewerPermission: "WRITE" } })
      : input.kind === "identity" ? Effect.succeed({ node: { __typename: "User", id: "U_alice", login: "Alice" } }) : Effect.succeed(answer);
    await assert.rejects(Effect.runPromise(setAssignees(graphql, f.rest, { ...key, assignees: ["U_alice"], assigned: true })));
    assert.equal(f.writes.length, 0);
  }
  const f = fake([user("Alice")]);
  const rest: RestCall = (input) => { f.writes.push(input); return Effect.fail("uncertain"); };
  await assert.rejects(Effect.runPromise(setAssignees(f.graphql, rest, { ...key, assignees: ["U_alice"], assigned: true })));
  assert.equal(f.writes.length, 1);
});
