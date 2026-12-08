import type { PullRequestActor, PullRequestSummary } from "@goat2/contracts-rs";

import type { PullRequestActor as V1Actor, PullRequestCheck as V1Check, PullRequestMergeCapabilities } from "../../../../packages/v1/contracts/src/pullRequest.ts";
import type {
  ProviderChangeRequestDetail, ProviderChangeRequestSummary,
} from "../../../../packages/v1/source-control-core/src/server/PullRequestProvider.ts";
import { ForgeError, type PullRequestCheck, type PullRequestDetail, type PullRequestKey } from "../protocol.ts";
import { safeHttpUrl } from "../safeHttpUrl.ts";

// Maps the v1 provider shapes (PullRequestProvider.ts:95-121,202-220 at 25cd07b7) into the
// helper's closed DTOs. Fields are copied by name so a provider's extra runtime keys never cross
// the wire; v1 null means "not reported" and becomes an absent optional field.

function actor(value: V1Actor): PullRequestActor {
  return {
    login: value.login,
    name: value.name,
    avatarUrl: value.avatarUrl,
    ...(value.isBot === undefined ? {} : { isBot: value.isBot }),
  };
}

function check(value: V1Check): PullRequestCheck {
  return {
    name: value.name,
    status: value.status,
    description: value.description,
    url: safeHttpUrl(value.url),
    ...(value.required === undefined ? {} : { required: value.required }),
    ...(value.placeholder === undefined ? {} : { placeholder: value.placeholder }),
  };
}

function mergeCapabilities(value: PullRequestMergeCapabilities): NonNullable<PullRequestDetail["mergeCapabilities"]> {
  return {
    merge: value.merge,
    squash: value.squash,
    rebase: value.rebase,
    ...(value["fast-forward"] === undefined ? {} : { "fast-forward": value["fast-forward"] }),
  };
}

/** The provider must answer for the requested pull request; anything else is a transport failure. */
export function toSummary(
  key: PullRequestKey,
  value: ProviderChangeRequestSummary | ProviderChangeRequestDetail,
  syncedAt: string,
): PullRequestSummary {
  if (value.number !== key.number) throw new ForgeError("transport");
  const safeUrl = safeHttpUrl(value.url);
  if (safeUrl === null) throw new ForgeError("transport");
  const changedFiles = "changedFiles" in value ? value.changedFiles : undefined;
  const labels = "labels" in value && Array.isArray(value.labels)
    ? value.labels.slice(0, 20).flatMap((label: { name: string; color?: string | null }) =>
      label.name.trim() && Buffer.byteLength(label.name, "utf8") <= 512 && !/\p{Cc}/u.test(label.name) &&
      (label.color == null || (typeof label.color === "string" && /^[a-f\d]{6}$/i.test(label.color)))
        ? [{ name: label.name.trim(), color: label.color ?? null }] : [])
    : undefined;
  return {
    host: key.host,
    repository: key.repository,
    number: key.number,
    url: safeUrl,
    state: value.state,
    title: value.title,
    headBranch: value.headBranch,
    baseBranch: value.baseBranch,
    isDraft: value.isDraft ?? false,
    updatedAt: value.updatedAt,
    syncedAt,
    ...(labels === undefined ? {} : { labels }),
    ...(value.author == null ? {} : { author: actor(value.author) }),
    ...(value.additions === undefined ? {} : { additions: value.additions }),
    ...(value.deletions === undefined ? {} : { deletions: value.deletions }),
    ...(changedFiles === undefined ? {} : { changedFiles }),
    ...(value.reviewDecision == null ? {} : { reviewDecision: value.reviewDecision }),
    ...(value.checksState == null ? {} : { checksState: value.checksState }),
    ...(value.mergeability === undefined ? {} : { mergeability: value.mergeability }),
    ...(value.rebaseRequired === undefined ? {} : { rebaseRequired: value.rebaseRequired }),
  } as PullRequestSummary;
}

export function toDetail(key: PullRequestKey, value: ProviderChangeRequestDetail, syncedAt: string): PullRequestDetail {
  return {
    summary: toSummary(key, value, syncedAt),
    ...(value.mergeStateStatus === undefined ? {} : { mergeStateStatus: value.mergeStateStatus }),
    ...(value.behindBy === undefined ? {} : { behindBy: value.behindBy }),
    ...(key.host.toLowerCase() === "github.com" && value.mergeQueueRemoval !== undefined
      ? { mergeQueueRemoval: { id: value.mergeQueueRemoval.id, removedAt: value.mergeQueueRemoval.removedAt, reason: value.mergeQueueRemoval.reason } } : {}),
    body: value.body,
    ...(value.headSha == null ? {} : { headSha: value.headSha }),
    reviewers: value.reviewers.map(actor),
    checks: value.checks.map(check),
    mergeCapabilities: mergeCapabilities(value.mergeCapabilities),
  };
}
