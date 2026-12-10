// More recorder scenarios: route tables answer each upstream request by "<METHOD> <path?query>".
// "@ORIGIN@" in a JSON body becomes the loopback origin. Each fixture runs in a fresh helper.
import { createHash } from "node:crypto";
import { deflateRawSync } from "node:zlib";

const A = "a".repeat(40), B = "b".repeat(40), C = "c".repeat(40), D = "d".repeat(40), E = "e".repeat(40);
const PROJECT = "99999999-8888-4777-8666-555555555555";
const VIEWER = "11111111-2222-4333-8444-555555555555";
const REPO = "/coll/proj/_apis/git/repositories/repo";
const PR = `${REPO}/pullRequests/7`;

type Route = [string, number, unknown, string?, { times?: number; headers?: Array<[string, string]> }?];

function entry(name: string, data: Buffer, method: number, offset: number) {
  const body = method === 8 ? deflateRawSync(data) : data;
  const nameBytes = Buffer.from(name);
  const local = Buffer.alloc(30);
  local.writeUInt32LE(0x04034b50, 0); local.writeUInt16LE(20, 4); local.writeUInt16LE(method, 8);
  local.writeUInt32LE(body.length, 18); local.writeUInt32LE(data.length, 22); local.writeUInt16LE(nameBytes.length, 26);
  const central = Buffer.alloc(46);
  central.writeUInt32LE(0x02014b50, 0); central.writeUInt16LE(20, 4); central.writeUInt16LE(20, 6); central.writeUInt16LE(method, 10);
  central.writeUInt32LE(body.length, 20); central.writeUInt32LE(data.length, 24); central.writeUInt16LE(nameBytes.length, 28);
  central.writeUInt32LE(offset, 42);
  return { local: Buffer.concat([local, nameBytes, body]), central: Buffer.concat([central, nameBytes]) };
}

function zip(files: Array<[string, string]>, method: number): Uint8Array {
  const locals: Buffer[] = [], centrals: Buffer[] = [];
  let offset = 0;
  for (const [name, text] of files) {
    const built = entry(name, Buffer.from(text), method, offset);
    locals.push(built.local); centrals.push(built.central); offset += built.local.length;
  }
  const directory = Buffer.concat(centrals);
  const end = Buffer.alloc(22);
  end.writeUInt32LE(0x06054b50, 0); end.writeUInt16LE(files.length, 8); end.writeUInt16LE(files.length, 10);
  end.writeUInt32LE(directory.length, 12); end.writeUInt32LE(offset, 16);
  return new Uint8Array(Buffer.concat([...locals, directory, end]));
}
export const zipStored = (files: Array<[string, string]>) => zip(files, 0);
export const zipDeflated = (files: Array<[string, string]>) => zip(files, 8);

const azPr = (n: number, extra: Record<string, unknown> = {}) => ({
  pullRequestId: n, title: `Change ${n}`, description: "Body", status: "active", isDraft: false, mergeStatus: "succeeded",
  createdBy: { displayName: "Bob", uniqueName: "bob@example.test" }, reviewers: [], sourceRefName: "refs/heads/feature",
  targetRefName: "refs/heads/main", creationDate: "2026-01-01T00:00:00Z", lastMergeSourceCommit: { commitId: A },
  url: `@ORIGIN@${REPO}/pullRequests/${n}`,
  repository: { id: "r-id", name: "repo", project: { id: PROJECT, name: "proj" } },
  _links: { web: { href: `@ORIGIN@/coll/proj/_git/repo/pullrequest/${n}` } }, ...extra,
});
const viewer = { authenticatedUser: { id: VIEWER, descriptor: "Microsoft.IdentityModel.Claims.ClaimsIdentity;x", providerDisplayName: "Me", properties: { Account: { "$value": "me@example.test" } } } };
const iterations = { value: [{ id: 1, sourceRefCommit: { commitId: C }, commonRefCommit: { commitId: B } }, { id: 2, sourceRefCommit: { commitId: A }, commonRefCommit: { commitId: B } }] };
const changes = { changeEntries: [
  { changeType: "edit", item: { path: "/a.txt", objectId: C, originalObjectId: D, gitObjectType: "blob" } },
  { changeType: "add", item: { path: "/b.txt", objectId: E, gitObjectType: "blob" } },
  { changeType: "delete", sourceServerItem: "/gone.txt", item: { objectId: B, originalObjectId: B } },
] };
const policies = { value: [
  { status: "approved", context: { buildId: 41, buildDefinitionName: "CI" }, configuration: { isBlocking: true, isEnabled: true, url: "https://dev.example/coll/proj/_apis/policy/configurations/3", type: { id: "0609b952-1397-4640-95ec-e00a01b2c241", displayName: "Build" } } },
  { status: "queued", context: { isExpired: true, buildId: 42 }, configuration: { isBlocking: true, type: { id: "0609b952-1397-4640-95ec-e00a01b2c241" }, settings: { displayName: "Nightly" } } },
  { status: "rejected", configuration: { isBlocking: false, type: { id: "cbdc66da-9728-4af8-aada-9a5a32e4a226" }, settings: { statusName: "lint" } } },
  { status: "approved", configuration: { type: { id: "fa4e907d-c16b-4a4c-9dfa-4916e5d171ab", displayName: "Minimum reviewers" } } },
] };
const detailRoutes = (labels: unknown): Route[] => [
  [`^GET ${PR}\\?`, 200, azPr(7, { reviewers: [{ displayName: "Ann", uniqueName: "ann@example.test" }], autoCompleteSetBy: { displayName: "Bob" }, completionOptions: { mergeStrategy: "squash" } })],
  [`^GET ${PR}/iterations\\?`, 200, iterations],
  [`^GET ${PR}/iterations/2/changes\\?`, 200, changes],
  ["^GET /coll/proj/_apis/policy/evaluations\\?", 200, policies],
  [`^GET ${PR}/labels\\?`, 200, labels],
];
const scopeHash = createHash("sha256").update(JSON.stringify(["scope", "", "open", "all"])).digest("hex");

const bbBase = "/2.0/repositories/acme/web/pullrequests/7";
const bbPr = (extra: Record<string, unknown> = {}) => ({
  id: 7, title: "Change 7", description: "Body", state: "OPEN", created_on: "2026-01-01T00:00:00.123456+00:00", updated_on: "2026-01-02T00:00:00+00:00",
  author: { nickname: "ann", display_name: "Ann", uuid: "{a}", links: { avatar: { href: "https://avatars.example/ann.png" } } },
  source: { branch: { name: "feature" }, commit: { hash: "abcdef0" }, repository: { full_name: "acme/web" } }, destination: { branch: { name: "main" } },
  reviewers: [{ display_name: "Bo", nickname: "bo", uuid: "{b}" }],
  participants: [{ user: { nickname: "bo", display_name: "Bo" }, role: "REVIEWER", approved: true, state: "approved", participated_on: "2026-01-03T00:00:00+00:00" }],
  links: { html: { href: "@ORIGIN@/acme/web/pull-requests/7" } }, ...extra,
});
const bbDetailRoutes = (pr = bbPr()): Route[] => [
  [`^GET ${bbBase}\\?fields`, 200, pr],
  [`^GET ${bbBase}/diffstat\\?pagelen=50`, 200, { values: [{ lines_added: 3, lines_removed: 1 }, { lines_added: 2 }], next: "@ORIGIN@/2.0/repositories/acme/web/pullrequests/7/diffstat?page=2" }],
  [`^GET ${bbBase}/diffstat\\?page=2`, 200, { values: [{ lines_removed: 4 }] }],
  [`^GET ${bbBase}/conflicts`, 200, { values: [{ path: "a.txt" }] }],
  [`^GET ${bbBase}/statuses`, 200, { values: [
    { key: "ci", name: "build", state: "INPROGRESS", url: "https://ci.example/1" },
    { key: "ci", name: "build", state: "SUCCESSFUL", url: "https://ci.example/2" },
    { key: "lint", name: "build", state: "FAILED", description: "2 errors" },
    { key: "deploy", state: "STOPPED" },
  ] }],
  ["^GET /2.0/user/workspaces/acme/permissions/repositories\\?q=", 200, { values: [{ permission: "read" }] }],
];
const bbTimelineRoutes: Route[] = [
  [`^GET ${bbBase}\\?fields`, 200, bbPr()],
  [`^GET ${bbBase}/comments\\?pagelen=50`, 200, { values: [
    { id: 11, content: { raw: "Root note" }, user: { nickname: "bo" }, created_on: "2026-01-02T00:00:00+00:00", inline: { path: "src/a.rs", to: 4 }, links: { html: { href: "https://bitbucket.example/c/11" } } },
    { id: 12, content: { raw: "Reply" }, user: { display_name: "Cy" }, created_on: "2026-01-02T01:00:00+00:00", parent: { id: 11 } },
    { id: 13, content: { raw: "General" }, user: { nickname: "ann" }, created_on: "2026-01-01T12:00:00+00:00", resolution: null },
    { id: 14, content: { raw: "Old side" }, created_on: "2026-01-01T13:00:00+00:00", inline: { path: "src/b.rs", from: 2, outdated: true }, resolution: { type: "resolved" } },
    { id: 15, content: { raw: "" }, created_on: "2026-01-01T13:00:00+00:00" },
  ] }],
  [`^GET ${bbBase}/commits\\?pagelen=50`, 200, { values: [
    { hash: "2222222222222222222222222222222222222222", message: "Second\n\nbody", date: "2026-01-02T00:00:00+00:00", author: { raw: "Ann <ann@example.test>", user: { nickname: "ann" } } },
  ], next: "@ORIGIN@/2.0/repositories/acme/web/pullrequests/7/commits?page=2" }],
  [`^GET ${bbBase}/commits\\?page=2`, 200, { values: [
    { hash: "bbbbbbb111111111111111111111111111111111", message: "First", date: "2026-01-01T00:00:00+00:00", author: { raw: "Bo <bo@example.test>" } },
  ] }],
];

export const extraScenarios = [
  // Azure DevOps
  { provider: "azure-devops", name: "pr-list-authored-paged", method: "pr.list", list: true, listParams: { involvement: "authored", limit: 2 }, routes: [
    ["^GET /coll/_apis/connectionData\\?", 200, viewer],
    [`^GET ${REPO}/pullrequests\\?`, 200, { value: [azPr(9, { closedDate: "2026-01-03T00:00:00Z", status: "completed" }), azPr(8, { creationDate: "2026-01-02T00:00:00Z", labels: [{ name: "bug" }] }), { broken: true }, azPr(7)] }],
  ] },
  { provider: "azure-devops", name: "pr-list-cursor", method: "pr.list", list: true, listParams: { limit: 2, cursor: { updatedBefore: "2026-01-02T00:00:00Z", delivered: 2, seenAt: [8], scopeHash } }, routes: [
    [`^GET ${REPO}/pullrequests\\?`, 200, { value: [azPr(8, { creationDate: "2026-01-02T00:00:00Z" }), azPr(6, { creationDate: "2026-01-02T00:00:00Z" })] }],
  ] },
  { provider: "azure-devops", name: "pr-list-query-unavailable", method: "pr.list", list: true, listParams: { query: "fix" }, noRequest: true, expect: "unavailable" },
  { provider: "azure-devops", name: "pr-detail-full", method: "pr.detail", routes: detailRoutes({ value: [{ name: "bug" }, { name: " " }] }) },
  { provider: "azure-devops", name: "pr-detail-labels-fail", method: "pr.detail", routes: [...detailRoutes({}).slice(0, 4), [`^GET ${PR}/labels\\?`, 500, { message: "x" }]] },
  { provider: "azure-devops", name: "pr-merge-hold-label", method: "pr.merge_hold", write: true, input: {}, routes: detailRoutes({ value: [{ name: "Do Not Merge" }] }) },
  { provider: "azure-devops", name: "pr-capabilities", method: "pr.capabilities", write: true, input: {}, routes: [...detailRoutes({ value: [] }), ["^GET /coll/_apis/connectionData\\?", 200, viewer]] },
  { provider: "azure-devops", name: "pr-routing-identity", method: "pr.routing_identity", write: true, input: {}, routes: [["^GET /coll/_apis/connectionData\\?", 200, viewer]] },
  { provider: "azure-devops", name: "pr-routing-identity-anonymous", method: "pr.routing_identity", write: true, input: {}, expect: "unavailable", routes: [["^GET /coll/_apis/connectionData\\?", 200, { authenticatedUser: { id: "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa" } }]] },
  { provider: "azure-devops", name: "pr-timeline-threads", method: "pr.timeline", routes: [
    [`^GET ${PR}\\?`, 200, azPr(7)],
    [`^GET ${PR}/threads\\?`, 200, { value: [
      { id: 5, threadContext: { filePath: "/src/a.rs" }, comments: [{ id: 1, content: "Inline", author: { displayName: "Ann", uniqueName: "ann@example.test" }, publishedDate: "2026-01-02T00:00:00Z" }, { id: 2, content: "Policy", commentType: "system", publishedDate: "2026-01-02T00:00:00Z" }] },
      { id: 6, comments: [{ id: 1, content: "General", publishedDate: "2026-01-01T00:00:00Z" }, { id: 2, content: "  ", publishedDate: "2026-01-01T00:00:00Z" }] },
      { id: 7, isDeleted: true, comments: [{ id: 1, content: "Gone", publishedDate: "2026-01-01T00:00:00Z" }] },
    ] }],
  ] },
  { provider: "azure-devops", name: "pr-submit-review-approve", method: "pr.submit_review", write: true, input: { verdict: "approve", body: "", comments: [], expectedHeadSha: A }, routes: [
    ["^GET /coll/_apis/connectionData\\?", 200, viewer], [`^GET ${PR}\\?`, 200, azPr(7)], [`^GET ${PR}/iterations\\?`, 200, iterations],
    [`^PUT ${PR}/reviewers/${VIEWER}\\?`, 200, { vote: 10 }],
  ] },
  { provider: "azure-devops", name: "pr-submit-review-stale-head", method: "pr.submit_review", write: true, input: { verdict: "request-changes", body: "", comments: [], expectedHeadSha: C }, expect: "write_precondition", routes: [
    ["^GET /coll/_apis/connectionData\\?", 200, viewer], [`^GET ${PR}\\?`, 200, azPr(7)], [`^GET ${PR}/iterations\\?`, 200, iterations],
  ] },
  { provider: "azure-devops", name: "pr-submit-review-comment", method: "pr.submit_review", write: true, input: { verdict: "comment", body: "Looks fine", comments: [] }, routes: [
    [`^POST ${PR}/threads\\?`, 200, { id: 9 }],
  ] },
  { provider: "azure-devops", name: "pr-submit-review-both", method: "pr.submit_review", write: true, input: { verdict: "approve", body: "And a note", comments: [] }, noRequest: true, expect: "write_precondition" },
  { provider: "azure-devops", name: "pr-run-action-merge", method: "pr.run_action", write: true, input: { action: "merge", mergeMethod: "squash", headSha: A }, routes: [
    [`^GET ${PR}\\?`, 200, azPr(7)], [`^GET ${PR}/iterations\\?`, 200, iterations], [`^PATCH ${PR}\\?`, 200, azPr(7, { status: "completed" })],
  ] },
  { provider: "azure-devops", name: "pr-run-action-ready", method: "pr.run_action", write: true, input: { action: "ready" }, routes: [[`^PATCH ${PR}\\?`, 200, azPr(7)]] },
  { provider: "azure-devops", name: "pr-run-action-close-guarded", method: "pr.run_action", write: true, input: { action: "close", headSha: A }, noRequest: true, expect: "write_precondition" },
  { provider: "azure-devops", name: "pr-update-maintainer-edits", method: "pr.update", write: true, input: { maintainerCanModify: true }, noRequest: true, expect: "result_unknown" },
  { provider: "azure-devops", name: "pr-update-comment-unsupported", method: "pr.update_comment", write: true, input: { commentId: "5:1", kind: "issue-comment", body: "x" }, noRequest: true, expect: "result_unknown" },
  { provider: "azure-devops", name: "pr-diff-blobs", method: "pr.diff", routes: [
    [`^GET ${PR}\\?`, 200, azPr(7)], [`^GET ${PR}/iterations\\?`, 200, iterations], [`^GET ${PR}/iterations/2/changes\\?`, 200, changes],
    [`^POST ${REPO}/blobs\\?`, 200, zipStored([[D, "one\ntwo\nthree\n"], [C, "one\n2\nthree\nfour\n"], [E, "new file\n"], [B, "gone\n"]]), "application/zip"],
  ] },
  { provider: "azure-devops", name: "pr-diff-blobs-deflated", method: "pr.diff", routes: [
    [`^GET ${PR}\\?`, 200, azPr(7)], [`^GET ${PR}/iterations\\?`, 200, iterations], [`^GET ${PR}/iterations/2/changes\\?`, 200, changes],
    [`^POST ${REPO}/blobs\\?`, 200, zipDeflated([[D, "alpha\nbeta\n".repeat(20)], [C, "alpha\nBETA\n".repeat(20)], [E, "x"], [B, "y\n"]]), "application/zip"],
  ] },
  { provider: "azure-devops", name: "pr-diff-cursor-page", method: "pr.diff", extra: { cursor: "1:1" }, routes: [
    [`^GET ${PR}\\?`, 200, azPr(7)], [`^GET ${PR}/iterations\\?`, 200, iterations], [`^GET ${PR}/iterations/1/changes\\?`, 200, changes],
    [`^POST ${REPO}/blobs\\?`, 404, {}],
    [`^GET ${REPO}/items\\?path=%2Fb.txt`, 200, { content: "new\n", contentMetadata: { isBinary: false } }],
    [`^GET ${REPO}/items\\?path=%2Fgone.txt`, 404, {}],
  ] },
  { provider: "azure-devops", name: "pr-diff-commit-not-found", method: "pr.diff", extra: { commit: "abcdef1" }, expect: "not_found", routes: [
    [`^GET ${PR}\\?`, 200, azPr(7)], [`^GET ${PR}/threads\\?`, 200, { value: [] }],
  ] },
  { provider: "azure-devops", name: "pr-diff-path-unavailable", method: "pr.diff", extra: { path: "a.txt" }, noRequest: true, expect: "unavailable" },
  { provider: "azure-devops", name: "pr-diff-file-contents", method: "pr.diff_file_contents", extra: { changeType: "change", oldPath: "a.txt", newPath: "a.txt" }, routes: [
    [`^GET ${PR}\\?`, 200, azPr(7)], [`^GET ${PR}/iterations\\?`, 200, iterations], [`^GET ${PR}/iterations/2/changes\\?`, 200, changes],
    [`^POST ${REPO}/blobs\\?`, 200, zipStored([[D, "old\n"], [C, "new\n"], [E, "x\n"], [B, "y\n"]]), "application/zip"],
    [`^GET ${REPO}/items\\?path=%2Fa.txt&versionDescriptor.versionType=commit&versionDescriptor.version=${B}`, 200, { content: "old\n", contentMetadata: { isBinary: false } }],
    [`^GET ${REPO}/items\\?path=%2Fa.txt&versionDescriptor.versionType=commit&versionDescriptor.version=${A}`, 200, { content: "new\n", contentMetadata: { isBinary: false } }],
  ] },
  { provider: "azure-devops", name: "forge-providers", method: "forge.providers", providers: true, noRequest: true },
  { provider: "azure-devops", name: "pr-get-503-retry-after", routes: [[`^GET ${PR}\\?`, 503, { message: "slow down" }, "application/json", { headers: [["retry-after", "120"]] }]], expect: "rate_limited" },
  { provider: "azure-devops", name: "pr-checkout-info-unavailable", method: "pr.checkout_info", noRequest: true, expect: "unavailable" },
  // Bitbucket
  { provider: "bitbucket", name: "pr-detail-full", method: "pr.detail", routes: bbDetailRoutes() },
  { provider: "bitbucket", name: "pr-capabilities", method: "pr.capabilities", write: true, input: {}, routes: bbDetailRoutes() },
  { provider: "bitbucket", name: "pr-merge-hold-description", method: "pr.merge_hold", write: true, input: {}, routes: bbDetailRoutes(bbPr({ description: "Intro\n\n> HOLD until the release" })) },
  { provider: "bitbucket", name: "pr-routing-identity-unavailable", method: "pr.routing_identity", write: true, input: {}, noRequest: true, expect: "unavailable" },
  { provider: "bitbucket", name: "pr-reviewer-candidates", method: "pr.reviewer_candidates", write: true, input: {}, routes: [
    [`^GET ${bbBase}$`, 200, bbPr()],
    ["^GET /2.0/workspaces/acme/members\\?pagelen=50", 200, { values: [
      { user: { nickname: "ann", display_name: "Ann", uuid: "{a}" } }, { user: { nickname: "bo", uuid: "{b}" } },
      { user: { display_name: "Cy", uuid: "{c}", links: { avatar: { href: "https://avatars.example/cy.png" } } } }, { user: { nickname: "nobody" } },
    ], next: "@ORIGIN@/2.0/workspaces/acme/members?page=2" }],
  ] },
  { provider: "bitbucket", name: "pr-timeline-full", method: "pr.timeline", routes: bbTimelineRoutes },
  { provider: "bitbucket", name: "pr-diff-commit", method: "pr.diff", extra: { commit: "bbbbbbb" }, routes: [
    ...bbTimelineRoutes,
    ["^GET /2.0/repositories/acme/web/diff/bbbbbbb111111111111111111111111111111111", 200, "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1 +1 @@\n-1\n+2\n", "text/plain"],
  ] },
  { provider: "bitbucket", name: "pr-diff-file-contents-unavailable", method: "pr.diff_file_contents", extra: { changeType: "change", oldPath: "a", newPath: "a" }, noRequest: true, expect: "unavailable" },
  { provider: "bitbucket", name: "pr-checkout-info-unsupported", method: "pr.checkout_info", noRequest: true, expect: "checkout_unsupported" },
  { provider: "bitbucket", name: "pr-request-reviewers", method: "pr.request_reviewers", write: true, input: { reviewers: [{ id: "{c}", kind: "user" }], requested: true }, routes: [
    [`^GET ${bbBase}$`, 200, bbPr()], [`^PUT ${bbBase}$`, 200, bbPr()],
  ] },
  { provider: "bitbucket", name: "pr-submit-review-inline", method: "pr.submit_review", write: true, input: { verdict: "request-changes", body: "Overall", comments: [
    { body: "Fix this", path: "src/a.rs", position: { kind: "added", newLine: 3 } },
    { body: "Was fine", path: "src/a.rs", position: { kind: "context", oldLine: 2, newLine: 2, side: "left" } },
  ] }, routes: [[`^POST ${bbBase}/comments$`, 201, { id: 1 }], [`^POST ${bbBase}/request-changes$`, 200, {}]] },
  { provider: "bitbucket", name: "pr-run-action-merge-rebase", method: "pr.run_action", write: true, input: { action: "merge", mergeMethod: "rebase" }, routes: [[`^POST ${bbBase}/merge$`, 200, bbPr({ state: "MERGED" })]] },
  { provider: "bitbucket", name: "pr-run-action-reopen-unavailable", method: "pr.run_action", write: true, input: { action: "reopen" }, noRequest: true, expect: "result_unknown" },
  { provider: "bitbucket", name: "forge-providers", method: "forge.providers", providers: true, routes: [["^GET /2.0/user", 200, { nickname: "me", display_name: "Me" }]] },
  { provider: "bitbucket", name: "forge-providers-401", method: "forge.providers", providers: true, routes: [["^GET /2.0/user", 401, {}]] },
  { provider: "bitbucket", name: "pr-get-429-retry-after", routes: [[`^GET ${bbBase}\\?fields`, 429, {}, "application/json", { headers: [["retry-after", "120"]] }]], expect: "rate_limited" },
  // A renamed repository: v1 follows same-origin GET redirects (BitbucketApi.ts MAX_REDIRECTS = 3).
  { provider: "bitbucket", name: "pr-get-redirect-same-origin", routes: [
    [`^GET ${bbBase}\\?fields`, 301, {}, "application/json", { headers: [["location", "/2.0/repositories/acme/renamed/pullrequests/7?fields=%2Bclosed_on"]] }],
    ["^GET /2.0/repositories/acme/renamed/pullrequests/7\\?fields", 200, bbPr()],
  ] },
  { provider: "bitbucket", name: "pr-get-redirect-loop", expect: "transport", routes: [
    ["^GET /2.0/repositories/acme/", 302, {}, "application/json", { headers: [["location", "/2.0/repositories/acme/web/pullrequests/7?fields=%2Bclosed_on"]] }],
  ] },
];

