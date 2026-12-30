import { SourceControlProviderKind } from "./sourceControl.ts";
import * as Exit from "effect/Exit";
import * as Rpc from "effect/rpc/Rpc";
import * as Schema from "effect/Schema";
import { describe, expect, it } from "vite-plus/test";

import {
  PullRequestActionInput,
  PullRequestDetail,
  PullRequestDiffInput,
  PullRequestDiffResult,
  PullRequestListResult,
  PullRequestMergeCapabilities,
} from "./pullRequest.ts";
import { WS_METHODS, WsRpcGroup } from "./rpc.ts";

const decodeDiffRequest = Schema.decodeUnknownSync(Schema.toCodecJson(PullRequestDiffInput));
const decodeDiffResult = Schema.decodeUnknownSync(PullRequestDiffResult);
const { patch, truncated, nextCursor } = PullRequestDiffResult.fields;
const decodeLegacyDiffResult = Schema.decodeUnknownSync(
  Schema.Struct({ patch, truncated, nextCursor }),
);
const decodeDetailExit = Schema.decodeUnknownSync(
  Schema.toCodecJson(Rpc.exitSchema(WsRpcGroup.requests.get(WS_METHODS.pullRequestsDetail)!)),
);
const decodeDetail = (value: unknown): PullRequestDetail => {
  const exit = decodeDetailExit({ _tag: "Success", value });
  if (!Exit.isSuccess(exit)) throw new Error("expected a successful exit");
  return exit.value as PullRequestDetail;
};

const ENTRY = {
  provider: SourceControlProviderKind.make("github"),
  host: "github.com",
  projectId: "project-1" as PullRequestListResult["entries"][number]["projectId"],
  projectTitle: "t3code",
  repository: "goat-si/goat",
  number: 1,
  title: "Add a pull requests page",
  url: "https://github.com/goat-si/goat/pull/1",
  author: { login: "octocat", name: null, avatarUrl: null },
  headBranch: "feat/page",
  baseBranch: "main",
  state: "open" as const,
  isDraft: false,
  mergeability: "mergeable" as const,
  additions: 1,
  deletions: 0,
  createdAt: "2026-07-01T00:00:00Z",
  updatedAt: "2026-07-02T00:00:00Z",
  viewerReviewRequested: false,
  labels: [{ name: "backend", color: null }],
};

const baseCapabilities = {
  diff: true,
  comment: true,
  actions: [],
  mergeMethods: [],
  search: true,
  review: { inlineComment: true, reply: true, resolve: true, verdicts: [] },
  reviewers: { request: true, listCandidates: true },
};
const baseDetail = {
  ...ENTRY,
  workspaceRoot: "/workspace/sample-repo",
  body: "",
  changedFiles: 1,
  mergedAt: null,
  closedAt: null,
  reviewers: [],
  checks: [],
  mergeCapabilities: { merge: true, squash: true, rebase: true },
  capabilities: baseCapabilities,
  viewerPermissions: {
    actions: [],
    verdicts: [],
    comment: true,
    resolve: true,
    requestReviewers: true,
  },
};

describe("PullRequest wire codecs and cross-version compatibility", () => {
  it("round-trips PullRequestListResult through the RPC JSON codec", () => {
    const listResult: PullRequestListResult = {
      viewers: { "github.com": "bilal" },
      providers: [
        {
          host: "github.com",
          kind: SourceControlProviderKind.make("github"),
          searchesOnHost: true,
          projectCount: 1,
          configured: true,
          detail: null,
        },
      ],
      entries: [ENTRY],
      errors: [],
      truncated: false,
      nextCursors: { "github.com goat-si/goat": "2026-07-02T00:00:00Z|1|1" },
    };
    const codec = Schema.toCodecJson(PullRequestListResult);
    expect(Schema.decodeSync(codec)(Schema.encodeUnknownSync(codec)(listResult))).toStrictEqual(
      listResult,
    );
  });

  it("drops unknown capabilities, merge methods, and auto-merge methods from newer servers", () => {
    const decoded = decodeDetail({
      ...baseDetail,
      autoMergeEnabled: true,
      autoMergeMethod: "train",
      capabilities: {
        ...baseCapabilities,
        actions: ["close", "archive", "merge"],
        mergeMethods: ["squash", "semi-linear", "merge"],
        updateMethods: ["rebase", "fast-forward", "merge"],
        review: { ...baseCapabilities.review, verdicts: ["request-changes", "block", "approve"] },
      },
      viewerPermissions: {
        actions: ["close", "archive", "merge"],
        verdicts: ["request-changes", "block", "approve"],
        updateMethods: ["rebase", "fast-forward", "merge"],
        comment: true,
        resolve: true,
        requestReviewers: true,
      },
    });
    expect(decoded.capabilities.actions).toEqual(["close", "merge"]);
    expect(decoded.capabilities.mergeMethods).toEqual(["squash", "merge"]);
    expect(decoded.capabilities.review.verdicts).toEqual(["request-changes", "approve"]);
    expect(Object.hasOwn(decoded, "autoMergeMethod")).toBe(false);
  });

  it("keeps mergeQueueRemoval, fast-forward merge refusal, and exact diff paths compatible across peers", () => {
    const removal = { id: "RMQE_1", removedAt: "2026-07-02T00:00:00Z", reason: "CI failed" };
    const { mergeQueueRemoval: _addedField, ...fieldsBeforeRemovals } = PullRequestDetail.fields;
    const decodeBeforeRemovals = Schema.decodeUnknownSync(
      Schema.toCodecJson(Schema.Struct(fieldsBeforeRemovals)),
    );
    const encoded = JSON.parse(JSON.stringify({ ...baseDetail, mergeQueueRemoval: removal }));
    expect(Object.hasOwn(decodeBeforeRemovals(encoded), "mergeQueueRemoval")).toBe(false);

    const { "fast-forward": _added, ...capFieldsBefore } = PullRequestMergeCapabilities.fields;
    const decodeCapsBefore = Schema.decodeUnknownSync(Schema.Struct(capFieldsBefore));
    const decodeActionBefore = Schema.decodeUnknownSync(
      Schema.Struct({
        ...PullRequestActionInput.fields,
        mergeMethod: Schema.optional(Schema.Literals(["merge", "squash", "rebase"])),
      }),
    );
    expect(
      Object.hasOwn(
        decodeCapsBefore({ merge: false, squash: false, rebase: false, "fast-forward": true }),
        "fast-forward",
      ),
    ).toBe(false);
    expect(() =>
      decodeActionBefore({
        projectId: "p1",
        repository: "acme/web",
        number: 1,
        action: "merge",
        mergeMethod: "fast-forward",
      }),
    ).toThrow();

    const file = {
      projectId: "project-1",
      repository: "goat-si/goat",
      number: 1,
      path: "docs/spaced name ",
      revision: { baseSha: "b".repeat(40), headSha: "a".repeat(40) },
    };
    expect(decodeDiffRequest(file)).toEqual(file);
    expect(() => decodeDiffRequest({ ...file, path: "" })).toThrow();
    const page = { patch: "diff", truncated: true, nextCursor: "2" };
    expect(decodeDiffResult(page)).toEqual(page);
    expect(decodeLegacyDiffResult({ ...page, withheldFilesReadable: true })).toEqual(page);
  });
});
