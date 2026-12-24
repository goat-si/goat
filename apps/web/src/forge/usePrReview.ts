import { useEffect, useState } from "react";
import { useShallow } from "zustand/react/shallow";
import type { PullRequestDiffRevision, PullRequestPermissionsResult, PullRequestRef, PullRequestReviewVerdict } from "@goat2/contracts-rs";
import { useWebT } from "../i18n/index.ts";
import { newId } from "../host/client.ts";
import { sameReviewRevision, usePullRequestReviewStore, type PendingReviewComment } from "../components/pullRequest/pullRequestReviewStore";
import type { PullRequestReviewControls } from "../components/pullRequest/PullRequestReviewContext";
import type { ForgePort } from "./forgePort.ts";
import type { usePrDiscussion } from "./usePrDiscussion.ts";
import { sourceControlClients } from "@goat2/client/runtime/sourceControlClients";
import { localizeForgeError } from "./localizeForgeError.ts";

// The stable port changes advertised methods when its version changes.
function supportsReviewAtVersion(port: ForgePort, version: number): boolean {
  return Number.isFinite(version) && port.supportsPrMethod?.("pull_request_submit_review") === true && !!port.submitPrReview;
}
export function usePrReview({ port, scopeKey, cwd, threadId, reference, headSha, summaryUrl, permissions, visible, version, discussion }: {
  port: ForgePort; scopeKey: string; cwd: string | null; threadId: string | null; reference: PullRequestRef; headSha: string | undefined;
  summaryUrl: string | undefined; permissions: PullRequestPermissionsResult | null; visible: boolean; version: number; discussion: ReturnType<typeof usePrDiscussion>;
}): PullRequestReviewControls {
  const t = useWebT();
  const [revisionSnapshot, setRevisionSnapshot] = useState<{ scope: string; revision: PullRequestDiffRevision } | null>(null);
  const [error, setError] = useState<string | null>(null);
  // This review scope's groups: drafts of other pull requests do not re-render this panel.
  const scoped = usePullRequestReviewStore(useShallow((state) => Object.values(state.groups).filter((group) => group.scope === scopeKey)));
  // ratchet-allow react-effect-hooks -- v1 verifies review drafts against the current diff revision before submission.
  useEffect(() => {
    if (!visible || !cwd || !port.supportsPullRequestDiff?.() || !port.getPullRequestDiff || !port.supportsPrMethod?.("pull_request_submit_review")) return;
    let cancelled = false; setError(null);
    void port.getPullRequestDiff({ cwd, pullRequest: reference, ...(threadId ? { threadId } : {}) }).then((page) => {
      if (cancelled) return;
      if (!page.revision) { setRevisionSnapshot(null); setError(t("pullRequestPanel.reviewMissingRevision")); return; }
      setRevisionSnapshot({ scope: scopeKey, revision: page.revision });
    }).catch((failure: unknown) => { if (!cancelled) { setRevisionSnapshot(null); setError(failure instanceof Error ? localizeForgeError(failure.message) : t("pullRequestPanel.reviewVerifyFailed")); } });
    return () => { cancelled = true; };
  }, [port, scopeKey, cwd, threadId, reference.host, reference.repository, reference.number, visible, version]);
  const revision = revisionSnapshot?.scope === scopeKey ? revisionSnapshot.revision : null;
  const validRevision = revision !== null && !!headSha && revision.headSha === headSha;
  const active = revision ? scoped.find((group) => sameReviewRevision(group.revision, revision)) : undefined;
  const comments = active?.comments ?? [];
  const stale = scoped.flatMap((group) => !validRevision || !revision || !sameReviewRevision(group.revision, revision) ? group.comments : []);
  const working = validRevision ? active?.working ?? null : null;
  const staleWorking = scoped.flatMap((group) => group.working && (!validRevision || !revision || !sameReviewRevision(group.revision, revision)) ? [group.working] : []);
  const staleSummaries = scoped.flatMap((group) => group.summary && (!validRevision || !revision || !sameReviewRevision(group.revision, revision)) ? [{ revision: group.revision, body: group.summary }] : []);
  const verdicts = (["comment", "approve", "request-changes"] as const).filter((verdict) => permissions?.capabilities.review.verdicts.includes(verdict) && permissions.viewerPermissions.verdicts.includes(verdict));
  const enabled = supportsReviewAtVersion(port, version) && !discussion.unavailable.includes("pull_request_submit_review");
  const definition = summaryUrl ? sourceControlClients.findByChangeRequestUrl(summaryUrl) : undefined;
  // The current host explicitly refuses revision-pinned reviews outside GitHub.
  const revisionReviewsSupported = definition?.kind === "github";
  const mutable = enabled && validRevision && revisionReviewsSupported && !discussion.uncertain;
  const draftsAllowed = comments.length === 0 || (permissions?.capabilities.review.inlineComment === true && permissions.viewerPermissions.comment === true && (permissions.capabilities.review.rangeComment === true || comments.every((comment) => !comment.startPosition)));
  const requestChangesSummaryRequired = definition?.reviewSummaryRequired("request-changes") ?? true;
  const canRecover = scoped.some((group) => group.summary.length > 0 || group.comments.length > 0 || !!group.working);
  return {
    revision: validRevision && revisionReviewsSupported ? revision : null, pending: discussion.pending, blocked: discussion.uncertain, verdicts: enabled ? verdicts : [], canRecover, canSubmitReview: enabled && verdicts.length > 0, comments, stale, working, staleWorking, staleSummaries, draftsAllowed, summary: active?.summary ?? "", error: error ?? (!revisionReviewsSupported && summaryUrl ? t("pullRequestPanel.reviewProviderUnsupported") : revision && headSha && !validRevision ? t("pullRequestPanel.reviewHeadChanged") : null),
    requestChangesSummaryRequired,
    canInline: mutable && verdicts.length > 0 && permissions?.capabilities.review.inlineComment === true && permissions.viewerPermissions.comment === true,
    canRange: permissions?.capabilities.review.rangeComment === true,
    add: (draft) => { if (!mutable || !revision || !verdicts.length || !permissions?.capabilities.review.inlineComment || !permissions.viewerPermissions.comment) return false; usePullRequestReviewStore.getState().add(scopeKey, { ...draft, id: newId(), sourceRevision: revision }); return true; },
    edit: (draft, body) => usePullRequestReviewStore.getState().edit(scopeKey, draft.sourceRevision, draft.id, body),
    remove: (draft) => usePullRequestReviewStore.getState().remove(scopeKey, draft.sourceRevision, draft.id),
    setSummary: (body) => { if (revision) usePullRequestReviewStore.getState().setSummary(scopeKey, revision, body); },
    setWorking: (workRevision, draft) => usePullRequestReviewStore.getState().setWorking(scopeKey, workRevision, draft),
    move: (draft, body) => !!(mutable && revision && sameReviewRevision(draft.sourceRevision, revision) && permissions?.capabilities.review.inlineComment && permissions.viewerPermissions.comment && (!draft.startPosition || permissions.capabilities.review.rangeComment)) && usePullRequestReviewStore.getState().move(scopeKey, draft, body, newId()),
    discardSummary: (oldRevision) => usePullRequestReviewStore.getState().setSummary(scopeKey, oldRevision, ""),
    submit: async (verdict: PullRequestReviewVerdict) => {
      if (!mutable || !revision || !headSha || stale.length || working || staleWorking.length || staleSummaries.length || !draftsAllowed || !verdicts.includes(verdict) || discussion.pending || (verdict === "request-changes" && requestChangesSummaryRequired && !(active?.summary ?? "").trim())) return false;
      const submitted: ReadonlyArray<PendingReviewComment> = comments.map((comment) => ({ ...comment }));
      const body = active?.summary ?? "";
      const result = await discussion.review({ expectedHeadSha: headSha, revision, verdict, body, comments: submitted.map(({ id: _id, sourceRevision: _revision, ...comment }) => comment) });
      if (result) usePullRequestReviewStore.getState().settle(scopeKey, revision, submitted, body);
      return result;
    },
  };
}
