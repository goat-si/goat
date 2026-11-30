import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";
import type {
  PullRequestCapabilities,
  PullRequestComment,
  PullRequestMergeability,
  PullRequestViewerPermissions,
} from "@goat/contracts";
import { SourceControlProviderKind } from "@goat/contracts";
import {
  PullRequestProviderError,
  type ProviderChangeRequestActivity,
  type ProviderChangeRequestDetail,
  type ProviderRepositoryRef,
  type PullRequestProviderApi,
} from "@goat/source-control-core/server/PullRequestProvider";

import * as OriginCli from "./OriginCli.ts";
import {
  editedAt,
  isThreadComment,
  toProviderChangeRequest,
  toThreads,
} from "./originChangeRequests.ts";
import {
  checksState,
  originActor,
  originActorId,
  originCheck,
  OriginGitRefSchema,
  OriginMergeabilitySchema,
  preparedMergeability,
  OriginCheckRunListSchema,
  OriginCommentListSchema,
  OriginCommitListSchema,
  OriginFileListSchema,
  originFilesPatch,
  OriginPullRequestListSchema,
  OriginPullRequestSchema,
  OriginRepositorySchema,
  OriginReviewListSchema,
  originState,
  type OriginAvatars,
  type OriginPullRequest,
  UNKNOWN_TIME,
} from "./originPullRequests.ts";

const CAPABILITIES: PullRequestCapabilities = {
  diff: true,
  comment: true,
  actions: ["merge", "ready", "draft", "close", "reopen"],
  // Origin merges with a merge commit or a squash; it has no rebase merge.
  mergeMethods: ["merge", "squash"],
  search: false,
  reactions: false,
  review: {
    inlineComment: true,
    reply: true,
    resolve: true,
    verdicts: ["comment", "approve", "request-changes"],
  },
  // Origin can request reviewers, but lists no candidates to pick from.
  reviewers: { request: false, listCandidates: false },
  edit: { changeRequest: true, comment: true },
};

/**
 * Origin reports no per-viewer permission on a pull request, so everything the host can do is
 * offered and Origin explains any refusal itself.
 */
const VIEWER_PERMISSIONS: PullRequestViewerPermissions = {
  actions: CAPABILITIES.actions,
  comment: true,
  resolve: true,
  verdicts: CAPABILITIES.review.verdicts,
  requestReviewers: false,
};

const PAGE_SIZE = 100;
/** Bounds each paged read, so one very long pull request cannot stall its detail. */
const MAX_PAGES = 10;

const unsupported = (operation: string, detail: string) =>
  Effect.fail(
    new PullRequestProviderError({
      provider: SourceControlProviderKind.make("cursor-origin"),
      operation,
      reason: "failed",
      detail,
    }),
  );

export const make = Effect.gen(function* () {
  const cli = yield* OriginCli.OriginCli;

  const fail = (operation: string) => (error: OriginCli.OriginCliError) =>
    new PullRequestProviderError({
      provider: SourceControlProviderKind.make("cursor-origin"),
      operation,
      reason: error.reason === "invalid-response" ? "failed" : error.reason,
      ...(error.retryAt === undefined ? {} : { retryAt: error.retryAt }),
      detail: error.detail,
      cause: error,
    });

  // Each read executes in its own request fiber; the helper owns caching.
  const repositorySettings = (
    (key: string) => {
      const [cwd = "", repository = ""] = key.split("\n");
      return recover(
        cli.api(
          { cwd, operation: "getRepository", path: OriginCli.originRepositoryPath(repository) },
          OriginRepositorySchema,
        ),
        null,
      );
    }
  );
  const getRepositorySettings = (cwd: string, repository: string) =>
    repositorySettings(`${cwd}\n${repository}`);

  const pullPath = (repository: string, number: number, suffix = "") =>
    `${OriginCli.originRepositoryPath(repository)}/pulls/${number}${suffix}`;

  const getPull = (input: ProviderRepositoryRef & { readonly number: number }) =>
    cli.api({ cwd: input.cwd, operation: "getPullRequest", path: pullPath(input.repository, input.number) }, OriginPullRequestSchema);
  const forgetPull = (_input: ProviderRepositoryRef & { readonly number: number }) => Effect.void;
  const withPull = Effect.fn("OriginPullRequestProvider.withPull")(function* <A>(
    input: ProviderRepositoryRef & { readonly number: number },
    dependents: (pullRequest: OriginPullRequest) => Effect.Effect<A, OriginCli.OriginCliError>,
  ) {
    const pullRequest = yield* getPull(input);
    return [pullRequest, yield* dependents(pullRequest)] as const;
  });

  /** Reads every page of a list endpoint, up to `MAX_PAGES`. */
  const readPages = Effect.fn("OriginPullRequestProvider.readPages")(function* <
    S extends Schema.Codec<
      { readonly nextPageToken?: string | null | undefined },
      unknown,
      never,
      never
    >,
    A,
  >(
    input: { readonly cwd: string; readonly operation: string; readonly path: string },
    schema: S,
    items: (page: S["Type"]) => ReadonlyArray<A> | null | undefined,
  ) {
    const all: A[] = [];
    const tokens = new Set<string>();
    let token: string | null | undefined;
    for (let page = 0; page < MAX_PAGES; page++) {
      const query = new URLSearchParams({
        pageSize: String(PAGE_SIZE),
        ...(token ? { pageToken: token } : {}),
      });
      const result = yield* cli.api({ ...input, path: `${input.path}?${query}` }, schema);
      all.push(...(items(result) ?? []));
      token = result.nextPageToken;
      if (!token) return { items: all, truncated: false };
      // A page token seen before would only read the same pages again.
      if (tokens.has(token)) return { items: all, truncated: true };
      tokens.add(token);
    }
    return { items: all, truncated: true };
  });

  // Read checks within the current lease.
  const checkRuns = (
    (key: string) => {
      const [cwd = "", repository = "", sha = ""] = key.split("\n");
      return readPages(
        {
          cwd,
          operation: "listChecks",
          path: `${OriginCli.originRepositoryPath(repository)}/commits/${encodeURIComponent(sha)}/check-runs`,
        },
        OriginCheckRunListSchema,
        (page) => page.checkRuns,
      ).pipe(
        Effect.map((page) => ({ checks: page.items.map(originCheck), truncated: page.truncated })),
      );
    }
  );
  const listChecks = (
    input: ProviderRepositoryRef & { readonly sha: string | null | undefined },
  ) =>
    input.sha
      ? checkRuns(`${input.cwd}\n${input.repository}\n${input.sha}`)
      : Effect.succeed({ checks: [], truncated: false });

  const readPatch = (cwd: string, path: string) =>
    readPages({ cwd, operation: "getDiff", path }, OriginFileListSchema, (page) => page.files).pipe(
      Effect.map((page) => ({
        patch: originFilesPatch(page.items),
        // Origin leaves out the hunks of files too large to show.
        truncated: page.truncated || page.items.some((file) => file.patch == null),
        nextCursor: null,
      })),
    );
  const versionKey = (pullRequest: OriginPullRequest) => {
    const head = pullRequest.version?.headSha ?? pullRequest.head.sha;
    const base = pullRequest.version?.baseSha ?? pullRequest.base.sha;
    return head && base ? `${base}...${head}` : null;
  };
  // Keyed by `cwd, repository, number, base...head` for a pull request's patch, or by
  // `cwd, repository, , commit` for one commit's.
  const patches = (
    (key: string) => {
      const [cwd = "", repository = "", number = "", commits = ""] = key.split("\n");
      if (number === "")
        return readPatch(
          cwd,
          `${OriginCli.originRepositoryPath(repository)}/commits/${encodeURIComponent(commits)}/files`,
        ).pipe(Effect.map((patch) => ({ ...patch, pinned: true })));
      // `/files` always answers for the newest version, so a push during the read must not be
      // kept under the version the key names.
      return readPatch(cwd, pullPath(repository, Number(number), "/files")).pipe(
        Effect.flatMap((patch) =>
          recover(
            cli
              .api(
                { cwd, operation: "getPullRequest", path: pullPath(repository, Number(number)) },
                OriginPullRequestSchema,
              )
              .pipe(Effect.map(versionKey)),
            null,
          ).pipe(Effect.map((version) => ({ ...patch, pinned: version === commits }))),
        ),
      );
    }
  );

  // Read the base tip within the current lease.
  const baseTips = (
    (key: string) => {
      const [cwd = "", repository = "", branch = ""] = key.split("\n");
      return cli
        .api(
          {
            cwd,
            operation: "getBaseTip",
            path: `${OriginCli.originRepositoryPath(repository)}/git/ref/${encodeURIComponent(`heads/${branch}`)}`,
          },
          OriginGitRefSchema,
        )
        .pipe(Effect.map((ref) => ref.object?.sha ?? null));
    }
  );

  // Read mergeability within the current lease.
  const mergeabilities = (
    (key: string) => {
      const [cwd = "", repository = "", number = "", head = ""] = key.split("\n");
      return cli
        .api(
          {
            cwd,
            operation: "getMergeability",
            path: pullPath(
              repository,
              Number(number),
              `/mergeability?${new URLSearchParams({ expectedHeadSha: head })}`,
            ),
          },
          OriginMergeabilitySchema,
        )
        .pipe(
          Effect.map((answer): PullRequestMergeability =>
            // A head pushed since the key was made answers for other commits.
            answer.headSha && answer.headSha !== head
              ? "unknown"
              : (answer.blockers ?? []).some((blocker) => blocker.kind === "merge_conflict")
                ? "conflicting"
                : answer.verdict === "mergeable"
                  ? "mergeable"
                  : "unknown",
          ),
        );
    }
  );

  /**
   * Origin prepares a merge for every version, against the base as it stood then. While that is
   * still the base's tip, the prepared merge is the answer, for one ref read; once the base has
   * moved, only `/mergeability` knows.
   */
  const mergeabilityOf = (
    input: ProviderRepositoryRef & { readonly number: number },
    pullRequest: OriginPullRequest,
  ): Effect.Effect<PullRequestMergeability, OriginCli.OriginCliError> => {
    if (originState(pullRequest) !== "open" || !pullRequest.head.sha)
      return Effect.succeed("unknown");
    return recover(
      baseTips(`${input.cwd}\n${input.repository}\n${pullRequest.base.ref}`),
      null,
    ).pipe(
      // Without the base's tip there is nothing to judge a merge against.
      Effect.flatMap((tip) =>
        tip === null
          ? Effect.succeed("unknown" as const)
          : tip ===
              (pullRequest.version?.potentialMergeCommit?.baseSha ?? pullRequest.version?.baseSha)
            ? Effect.succeed(preparedMergeability(pullRequest))
            : recover(
                mergeabilities(
                  `${input.cwd}\n${input.repository}\n${input.number}\n${pullRequest.head.sha}\n${tip}\n${pullRequest.base.ref}`,
                ),
                "unknown",
              ),
      ),
    );
  };

  // No CLI enrichment: REST actors have no verified avatar URL.
  const avatarsFor = (_cwd: string, _actors: ReadonlyArray<Parameters<typeof originActorId>[0]>, _args: ReadonlyArray<string>): Effect.Effect<OriginAvatars> => Effect.succeed(new Map());
  const viewArgs = (_input: { readonly repository: string; readonly number: number }, _fields: string): ReadonlyArray<string> => [];

  // Nothing reads a write's answer, so it is not decoded: a body this version cannot read must not
  // turn a write that landed into a failure the user retries.
  const write = (
    input: { readonly cwd: string },
    operation: string,
    method: "POST" | "PATCH",
    path: string,
    body: unknown,
  ) =>
    cli
      .api({ cwd: input.cwd, operation, method, path, body }, Schema.Unknown)
      .pipe(Effect.asVoid, Effect.mapError(fail(operation)));

  const recover = <A>(
    read: Effect.Effect<A, OriginCli.OriginCliError>,
    fallback: A,
    keepNotFound = false,
  ) =>
    read.pipe(
      Effect.catchIf(
        (error) =>
          error.reason !== "rate-limited" &&
          error.reason !== "unauthenticated" &&
          !(keepNotFound && error.reason === "not-found"),
        () => Effect.succeed(fallback),
      ),
    );

  // Origin merges a stacked pull request together with every open one below it, which the panel
  // does not show, so those merges are left to Origin.
  const refuseStackedMerge = Effect.fn("OriginPullRequestProvider.refuseStackedMerge")(function* (
    input: ProviderRepositoryRef & { readonly number: number },
  ) {
    const read = (number: number) =>
      getPull({ ...input, number }).pipe(Effect.mapError(fail("runAction")));
    const parent = (yield* read(input.number)).stack?.parentPullRequest?.number;
    if (parent == null) return;
    if (originState(yield* read(Number(parent))) !== "open") return;
    return yield* unsupported(
      "runAction",
      `This pull request is stacked on #${parent}. Merge #${parent} first, or merge the stack on Cursor Origin.`,
    );
  });

  const provider: PullRequestProviderApi = {
    kind: SourceControlProviderKind.make("cursor-origin"),
    capabilities: CAPABILITIES,

    // Lists remain gated until a snapshot-bound email-valued viewer exists.
    getViewer: () => Effect.fail(new PullRequestProviderError({
      provider: SourceControlProviderKind.make("cursor-origin"), operation: "getViewer",
      reason: "missing-tool", detail: "Cursor Origin viewer unavailable.",
    })),
    listChangeRequests: () => unsupported("listChangeRequests", "Cursor Origin viewer unavailable."),

    // One read: linked threads poll this, and the full detail costs four.
    getChangeRequestSummary: (input) =>
      getPull(input).pipe(
        Effect.map((pullRequest) => {
          const summary = toProviderChangeRequest(pullRequest);
          return {
            number: summary.number,
            title: summary.title,
            url: summary.url,
            headBranch: summary.headBranch,
            baseBranch: summary.baseBranch,
            state: summary.state,
            isDraft: summary.isDraft,
            closedAt: summary.closedAt ?? null,
            mergedAt: summary.mergedAt ?? null,
            updatedAt: summary.updatedAt,
            author: summary.author,
            additions: summary.additions,
            deletions: summary.deletions,
            changedFiles: pullRequest.changedFiles ?? 0,
          };
        }),
        Effect.mapError(fail("getChangeRequestSummary")),
      ),

    getChangeRequestChecks: (input) =>
      withPull(input, (pullRequest) => listChecks({ ...input, sha: pullRequest.head.sha })).pipe(
        Effect.map(([pullRequest, { checks }]) => ({ state: originState(pullRequest), checks })),
        Effect.mapError(fail("getChangeRequestChecks")),
      ),

    getChangeRequest: Effect.fn("OriginPullRequestProvider.getChangeRequest")(
      function* (input) {
        const [[pullRequest, [checkRead, mergeability]], repository] = yield* Effect.all(
          [
            withPull(input, (pullRequest) =>
              Effect.all(
                [
                  recover(listChecks({ ...input, sha: pullRequest.head.sha }), {
                    checks: [],
                    truncated: false,
                  }),
                  mergeabilityOf(input, pullRequest),
                ],
                { concurrency: "unbounded" },
              ),
            ),
            getRepositorySettings(input.cwd, input.repository),
          ],
          { concurrency: "unbounded" },
        );
        const { checks, truncated } = checkRead;
        const rollup = checksState(checks);
        const detail: ProviderChangeRequestDetail = {
          ...toProviderChangeRequest(pullRequest),
          mergeability,
          // Checks past the last page read are unknown, so all-green ones read are not a pass.
          checksState: truncated && rollup === "passing" ? "pending" : rollup,
          headSha: pullRequest.head.sha ?? null,
          body: pullRequest.body ?? "",
          changedFiles: pullRequest.changedFiles ?? 0,
          reviewers: [],
          checks,
          mergeCapabilities: {
            merge: repository?.allowMergeCommit ?? true,
            squash: repository?.allowSquashMerge ?? true,
            rebase: false,
          },
          viewerPermissions: VIEWER_PERMISSIONS,
        };
        return detail;
      },
      Effect.mapError(fail("getChangeRequest")),
    ),

    getChangeRequestActivity: (input) => {
      // A part that cannot be read shows as empty and truncated rather than failing the rest.
      const part = (operation: string, suffix: string) => ({
        cwd: input.cwd,
        operation,
        path: pullPath(input.repository, input.number, suffix),
      });
      const unread = { items: [], truncated: true };
      return Effect.all(
        [
          recover(
            readPages(
              part("listComments", "/comments"),
              OriginCommentListSchema,
              (page) => page.comments,
            ),
            unread,
            true,
          ),
          recover(
            readPages(
              part("listReviews", "/reviews"),
              OriginReviewListSchema,
              (page) => page.reviews,
            ),
            unread,
            true,
          ),
          recover(
            readPages(
              part("listCommits", "/commits"),
              OriginCommitListSchema,
              (page) => page.commits,
            ),
            unread,
            true,
          ),
          // The detail is read alongside, so this is usually its cached answer.
          recover(getPull(input), null),
        ],
        { concurrency: 4 },
      ).pipe(
        Effect.flatMap(([comments, reviews, commits, pullRequest]) =>
          avatarsFor(
            input.cwd,
            [
              ...comments.items.map((comment) => comment.author),
              ...reviews.items.map((review) => review.author),
            ],
            viewArgs(input, "author,reviews,comments"),
          ).pipe(
            Effect.map(
              (avatars) =>
                [comments, reviews, commits, avatars, pullRequest?.head.sha ?? null] as const,
            ),
          ),
        ),
        Effect.mapError(fail("getChangeRequestActivity")),
        Effect.map(
          ([comments, reviews, commits, avatars, headSha]): ProviderChangeRequestActivity => {
            const discussion: PullRequestComment[] = comments.items
              .filter((comment) => !isThreadComment(comment))
              .map((comment) => ({
                id: comment.id,
                kind: "issue-comment",
                author: originActor(comment.author, avatars),
                body: comment.body ?? "",
                createdAt: comment.createdAt,
                editedAt: editedAt(comment),
                url: null,
                path: null,
                reviewState: null,
              }));
            const reviewComments: PullRequestComment[] = reviews.items.map((review) => ({
              id: review.id,
              kind: "review",
              author: originActor(review.author, avatars),
              body: review.body ?? "",
              createdAt: review.submittedAt,
              url: null,
              path: null,
              reviewState: review.dismissal?.dismissedAt
                ? "DISMISSED"
                : review.verdict === "approve"
                  ? "APPROVED"
                  : review.verdict === "request_changes"
                    ? "CHANGES_REQUESTED"
                    : "COMMENTED",
            }));
            const all = [...discussion, ...reviewComments].toSorted((left, right) =>
              left.createdAt.localeCompare(right.createdAt),
            );
            return {
              comments: all,
              commentCount: all.length,
              commentsTruncated: comments.truncated || reviews.truncated,
              reviewThreadsTruncated: comments.truncated,
              reviewThreads: toThreads(comments.items, avatars, headSha),
              commits: commits.items.map((commit) => ({
                oid: commit.sha,
                messageHeadline: commit.commit.message.split("\n")[0] ?? "",
                committedDate:
                  commit.commit.committer?.date ?? commit.commit.author?.date ?? UNKNOWN_TIME,
                ...(commit.stats?.additions == null ? {} : { additions: commit.stats.additions }),
                ...(commit.stats?.deletions == null ? {} : { deletions: commit.stats.deletions }),
              })),
            };
          },
        ),
      );
    },

    getViewerPermissions: () => Effect.succeed(VIEWER_PERMISSIONS),

    // Patch reads are scoped to the caller.
    getDiff: (input) =>
      (input.commit === undefined
        ? getPull(input).pipe(
            Effect.flatMap((pullRequest) => {
              const version = versionKey(pullRequest);
              return version
                ? patches(
                    `${input.cwd}\n${input.repository}\n${input.number}\n${version}`,
                  )
                : readPatch(input.cwd, pullPath(input.repository, input.number, "/files"));
            }),
          )
        : patches(`${input.cwd}\n${input.repository}\n\n${input.commit}`)
      ).pipe(
        Effect.map(({ patch, truncated, nextCursor }) => ({ patch, truncated, nextCursor })),
        Effect.mapError(fail("getDiff")),
      ),

    listReviewerCandidates: () =>
      unsupported("listReviewerCandidates", "Cursor Origin does not list reviewer candidates."),
    setReviewerRequest: () =>
      unsupported(
        "setReviewerRequest",
        "Requesting reviewers is not supported for Cursor Origin yet.",
      ),
    setReaction: () =>
      unsupported("setReaction", "Reactions are not supported for Cursor Origin yet."),

    runAction: (input) => {
      const path = pullPath(input.repository, input.number);
      const action = (() => {
        switch (input.action) {
          case "merge":
            return refuseStackedMerge(input).pipe(
              Effect.andThen(
                write(input, "runAction", "POST", `${path}/merge`, {
                  mergeMethod: input.mergeMethod === "squash" ? "squash" : "merge",
                }),
              ),
            );
          case "close":
            return write(input, "runAction", "PATCH", path, { state: "closed" });
          case "reopen":
            return write(input, "runAction", "PATCH", path, { state: "open" });
          case "ready":
            return write(input, "runAction", "PATCH", path, { draft: false });
          case "draft":
            return write(input, "runAction", "PATCH", path, { draft: true });
          default:
            return null;
        }
      })();
      return action === null
        ? unsupported("runAction", `Cursor Origin does not support ${input.action}.`)
        : action.pipe(
            Effect.ensuring(forgetPull(input)),
            // A merge moves its base, which every other pull request into it compares against.
            Effect.ensuring(input.action === "merge" ? Effect.void : Effect.void),
          );
    },

    updateChangeRequest: (input) =>
      write(input, "updateChangeRequest", "PATCH", pullPath(input.repository, input.number), {
        ...(input.title === undefined ? {} : { title: input.title }),
        ...(input.body === undefined ? {} : { body: input.body }),
      }).pipe(Effect.ensuring(forgetPull(input))),

    comment: (input) =>
      write(input, "comment", "POST", pullPath(input.repository, input.number, "/comments"), {
        body: input.body,
      }).pipe(Effect.ensuring(forgetPull(input))),

    updateComment: (input) =>
      write(
        input,
        "updateComment",
        "PATCH",
        `${OriginCli.originRepositoryPath(input.repository)}/pulls/comments/${encodeURIComponent(input.commentId)}`,
        { body: input.body },
      ).pipe(Effect.ensuring(forgetPull(input))),

    submitReview: (input) =>
      write(input, "submitReview", "POST", pullPath(input.repository, input.number, "/reviews"), {
        verdict: input.verdict === "request-changes" ? "request_changes" : input.verdict,
        body: input.body,
        comments: input.comments.map((comment) => {
          const side =
            comment.position.kind === "deleted"
              ? "left"
              : comment.position.kind === "added"
                ? "right"
                : comment.position.side;
          const line =
            comment.position.kind === "deleted"
              ? comment.position.oldLine
              : comment.position.kind === "added"
                ? comment.position.newLine
                : side === "left"
                  ? comment.position.oldLine
                  : comment.position.newLine;
          return {
            body: comment.body,
            inline: { path: comment.path, side, startLine: line, endLine: line },
          };
        }),
      }).pipe(Effect.ensuring(forgetPull(input))),

    replyToThread: (input) =>
      write(input, "replyToThread", "POST", pullPath(input.repository, input.number, "/comments"), {
        body: input.body,
        threadId: input.threadId,
      }).pipe(Effect.ensuring(forgetPull(input))),

    setThreadResolution: (input) =>
      write(
        input,
        "setThreadResolution",
        "PATCH",
        `${OriginCli.originRepositoryPath(input.repository)}/pulls/threads/${encodeURIComponent(input.threadId)}`,
        { resolved: input.resolved },
      ).pipe(Effect.ensuring(forgetPull(input))),
  };

  return provider;
});
