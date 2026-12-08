// Adapted from v1 apps/server/src/pullRequest/PullRequestService.ts:1520-1632,3590-3651
// and withListedCommit.ts:8-58. All provider calls use the adapter's credential-bound executor.
import type { PullRequestThreadCommentsResult } from "../../../../packages/v1/contracts/src/pullRequest.ts";
import type * as Effect from "effect/Effect";
import type { PullRequestProviderApi, PullRequestProviderError } from "../../../../packages/v1/source-control-core/src/server/PullRequestProvider.ts";
import { parseDiffFilePaths } from "../../../../packages/v1/source-control-core/src/server/diffFileRevisions.ts";
import { ForgeError, type CredentialSnapshot, type PullRequestKey } from "../protocol.ts";
import type { DiffKey, ContentsKey } from "../pr-reads.ts";
import { checkoutInfo } from "../checkout-info.ts";

type Execute = <A>(effect: Effect.Effect<A, PullRequestProviderError>, key: PullRequestKey, credential: CredentialSnapshot, signal: AbortSignal) => Promise<A>;
export function prReaders(api: PullRequestProviderApi, execute: Execute) {
  const checkout = async (key: PullRequestKey, credential: CredentialSnapshot, signal: AbortSignal) => {
    const ref = credential.provider === "gitlab" ? `refs/merge-requests/${key.number}/head`
      : credential.provider === "github" || credential.provider === "forgejo" ? `refs/pull/${key.number}/head` : null;
    if (ref === null) throw new ForgeError("checkout_unsupported");
    return checkoutInfo(key, await execute(api.getChangeRequest(key), key, credential, signal), ref);
  };
  const timeline = async (key: PullRequestKey, credential: CredentialSnapshot, signal: AbortSignal) => {
    const value = await execute(api.getChangeRequestActivity(key), key, credential, signal);
    const complete = async <T extends (typeof value.reviewThreads)[number] | NonNullable<typeof value.overviewThreads>[number]>(thread: T): Promise<T> => {
      let cursor = thread.nextCommentsCursor;
      if (!cursor || !api.getReviewThreadComments) return thread;
      const seen = new Set<string>(), comments = [...thread.comments];
      let hidden = 0;
      while (cursor) {
        if (seen.has(cursor) || seen.size >= 100) throw new ForgeError("payload_too_large");
        seen.add(cursor);
        const page: PullRequestThreadCommentsResult = await execute(api.getReviewThreadComments({ ...key, threadId: thread.id, cursor }), key, credential, signal);
        comments.push(...page.comments.filter((c) => !comments.some((old) => old.id === c.id)));
        hidden += page.hiddenCount ?? 0;
        cursor = page.nextCursor ?? undefined;
      }
      if (comments.length + hidden < (thread.commentCount ?? 0)) throw new ForgeError("transport");
      const { nextCommentsCursor: _cursor, ...rest } = thread;
      return { ...rest, comments } as unknown as T;
    };
    const reviewThreads = [];
    for (const thread of value.reviewThreads) reviewThreads.push(await complete(thread));
    const overviewThreads = [];
    for (const thread of value.overviewThreads ?? []) overviewThreads.push(await complete(thread));
    return { ...value, reviewThreads, ...(value.overviewThreads === undefined ? {} : { overviewThreads }) };
  };
  const scopedCommit = async <T extends DiffKey | ContentsKey>(key: T, credential: CredentialSnapshot, signal: AbortSignal): Promise<T> => {
    if (key.commit === undefined) return key;
    const wanted = key.commit.toLowerCase();
    if (!/^[0-9a-f]{7,64}$/u.test(wanted)) throw new ForgeError("not_found");
    const matches = (await timeline(key, credential, signal)).commits.filter((item) => item.oid.toLowerCase().startsWith(wanted));
    const [match] = matches;
    if (matches.length !== 1 || !match) throw new ForgeError("not_found");
    return { ...key, commit: match.oid };
  };
  const diff = async (input: DiffKey, credential: CredentialSnapshot, signal: AbortSignal) => {
    if (!api.capabilities.diff || (input.path !== undefined && api.capabilities.withheldFileDiff !== true)) throw new ForgeError("unavailable");
    const key = await scopedCommit(input, credential, signal);
    const { cursor: _cursor, ...withoutCursor } = key;
    return execute(api.getDiff(key.path === undefined ? key : withoutCursor), key, credential, signal);
  };
  const contents = async (input: ContentsKey, credential: CredentialSnapshot, signal: AbortSignal) => {
    if (!api.capabilities.diff || !api.getDiffFileContents) throw new ForgeError("unavailable");
    const key = await scopedCommit(input, credential, signal);
    let cursor: string | undefined;
    const seen = new Set<string>();
    for (;;) {
      if (cursor && (seen.has(cursor) || seen.size >= 100)) throw new ForgeError("payload_too_large");
      if (cursor) seen.add(cursor);
      const slice = api.getDiffFilePaths
        ? await execute(api.getDiffFilePaths({ ...key, ...(cursor ? { cursor } : {}) }), key, credential, signal)
        : await execute(api.getDiff({ ...key, ...(cursor ? { cursor } : {}) }), key, credential, signal).then((d) => ({ files: parseDiffFilePaths(d.patch).map((f) => ({ oldPath: f.oldPath ?? f.newPath ?? "", newPath: f.newPath ?? f.oldPath ?? "" })), nextCursor: d.nextCursor }));
      if (slice.files.some((file) => file.oldPath === key.oldPath && file.newPath === key.newPath)) return execute(api.getDiffFileContents(key), key, credential, signal);
      if (!slice.nextCursor) throw new ForgeError("not_found");
      cursor = slice.nextCursor;
    }
  };
  return { timeline, diff, contents, checkout };
}
