// Adapted from GOAT 1 PullRequestReviewerPicker.tsx @ 916b5ccc1b2; reads and writes use the GOAT 2 seam.
import { useContext, useEffect, useState } from "react";
import { hostReviewerQuery, reviewerCandidateView, type ReviewerTruncation } from "@goat2/client/pull-request-reviewers";
import { CheckIcon, UserPlusIcon } from "../solar";
import type { PullRequestReviewerCandidate } from "@goat2/contracts";
import { PullRequestCandidatePicker } from "./PullRequestCandidatePicker";
import { PullRequestPeopleContext } from "./PullRequestPeopleContext";
import { useWebT } from "../../i18n/index";
import "../../i18n/groups/prDetail";

const TRUNCATED_LABELS: Record<ReviewerTruncation, (t: ReturnType<typeof useWebT>, error: string | null) => string> = {
  unsearchable: (t) => t("prDetail.reviewersUnsearchable"),
  searchable: (t) => t("prDetail.reviewersSearchable"),
  "search-failed": (t, error) => t("prDetail.reviewersSearchFailed", { error: error ?? "" }),
  "search-truncated": (t) => t("prDetail.reviewersSearchTruncated"),
};
function CandidateActor({ candidate }: { candidate: PullRequestReviewerCandidate }) {
  const [failed, setFailed] = useState<string | null>(null);
  return <span className="flex min-w-0 flex-1 items-center gap-1.5">{candidate.avatarUrl && candidate.avatarUrl !== failed ? <img aria-hidden alt="" src={candidate.avatarUrl} loading="lazy" className="size-4 shrink-0 rounded-full bg-muted object-cover" onError={() => setFailed(candidate.avatarUrl)} /> : <span aria-hidden className="flex size-4 shrink-0 items-center justify-center rounded-full bg-muted text-3xs font-medium text-muted-foreground">{[...candidate.login][0]?.toUpperCase()}</span>}<span className="truncate font-medium text-foreground">{candidate.name ? `${candidate.name} (@${candidate.login})` : candidate.login}</span></span>;
}
export function PullRequestReviewerPicker() {
  const t = useWebT();
  const people = useContext(PullRequestPeopleContext);
  const [open, setOpen] = useState(false), [query, setQuery] = useState(""), [debouncedQuery, setDebouncedQuery] = useState("");
  const allowed = people?.reviewerAllowed === true && !people.reviewerUnavailable;
  const scopeKey = people?.scopeKey, version = people?.version;
  // ratchet-allow react-effect-hooks -- v1 debounces the reviewer search before querying truncated candidate lists.
  useEffect(() => { const timer = window.setTimeout(() => setDebouncedQuery(query.trim()), 250); return () => window.clearTimeout(timer); }, [query]);
  // ratchet-allow react-effect-hooks -- v1 reads reviewer candidates while the picker is open and refreshes on scope changes.
  useEffect(() => { if (open && allowed) void people?.loadReviewers(); }, [open, allowed, scopeKey, version]);
  const searchInput = { loaded: people?.reviewers ?? null, searchable: people?.reviewerSearchable === true, query, debouncedQuery };
  const hostQuery = hostReviewerQuery(searchInput);
  // ratchet-allow react-effect-hooks -- v1 searches the host only after its truncated local list cannot answer.
  useEffect(() => { if (open && allowed && hostQuery) void people?.loadReviewers(hostQuery); }, [open, allowed, scopeKey, version, hostQuery]);
  if (!people) return null;
  const view = reviewerCandidateView({ ...searchInput, search: { data: people.searchQuery === hostQuery ? people.search : null, isPending: people.searchQuery === hostQuery && people.searchLoading, error: people.searchQuery === hostQuery ? people.searchError : null } });
  return <PullRequestCandidatePicker icon={<UserPlusIcon className="size-3.5" />} label={t("prDetail.requestReview")} allowed={allowed} disabledReason={people.reviewerDisabledReason} open={open} onOpenChange={setOpen} query={query} onQueryChange={setQuery} searchLabel={t("prDetail.searchReviewers")} isPending={(people.reviewerLoading && people.reviewers === null) || view.searchPending} error={people.reviewers === null ? people.reviewerError : view.candidates.length === 0 ? view.searchError : null} candidates={view.candidates} emptyLabel={t("prDetail.noReviewers")} noMatchLabel={t("prDetail.noReviewerMatch")} errorLabel={t("prDetail.reviewersReadError")} truncated={view.truncation !== null} truncatedLabel={view.truncation === null ? "" : TRUNCATED_LABELS[view.truncation](t, view.searchError)} candidateKey={(candidate) => `${candidate.kind}:${candidate.id}`} disabled={people.pending || people.blocked} onSelect={(candidate) => void people.requestReviewer(candidate)}>{(candidate) => <><CandidateActor candidate={candidate} />{candidate.kind === "team" ? <span className="shrink-0 text-muted-foreground">{t("prDetail.team")}</span> : null}{candidate.isRequested ? <CheckIcon aria-label={t("prDetail.alreadyAsked")} className="size-3.5 shrink-0" /> : null}</>}</PullRequestCandidatePicker>;
}
