// Adapted from GOAT 1 PullRequestReviewerPicker.tsx @ 916b5ccc1b2; reads and writes use the GOAT 2 seam.
import { useContext, useEffect, useState } from "react";
import { hostReviewerQuery, reviewerCandidateView, type ReviewerTruncation } from "@goat2/client-runtime/pull-request-reviewers";
import { CheckIcon, UserPlusIcon } from "../solar";
import type { PullRequestReviewerCandidate } from "@goat2/contracts";
import { PullRequestCandidatePicker } from "./PullRequestCandidatePicker";
import { PullRequestPeopleContext } from "./PullRequestPeopleContext";

const TRUNCATED_LABELS: Record<ReviewerTruncation, (error: string | null) => string> = {
  unsearchable: () => "This repository has more people with access than are listed here. Ask for the rest on the host.",
  searchable: () => "This repository has more people with access than are listed here. Search to find them.",
  "search-failed": (error) => `Only the people already listed are matched: the host search failed. ${error ?? ""}`,
  "search-truncated": () => "More people match than the host returned. Keep typing to narrow it down.",
};
function CandidateActor({ candidate }: { candidate: PullRequestReviewerCandidate }) {
  const [failed, setFailed] = useState<string | null>(null);
  return <span className="flex min-w-0 flex-1 items-center gap-1.5">{candidate.avatarUrl && candidate.avatarUrl !== failed ? <img aria-hidden alt="" src={candidate.avatarUrl} loading="lazy" className="size-4 shrink-0 rounded-full bg-muted object-cover" onError={() => setFailed(candidate.avatarUrl)} /> : <span aria-hidden className="flex size-4 shrink-0 items-center justify-center rounded-full bg-muted text-3xs font-medium text-muted-foreground">{[...candidate.login][0]?.toUpperCase()}</span>}<span className="truncate font-medium text-foreground">{candidate.name ? `${candidate.name} (@${candidate.login})` : candidate.login}</span></span>;
}
export function PullRequestReviewerPicker() {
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
  return <PullRequestCandidatePicker icon={<UserPlusIcon className="size-3.5" />} label="Request a review" allowed={allowed} disabledReason={people.reviewerDisabledReason} open={open} onOpenChange={setOpen} query={query} onQueryChange={setQuery} searchLabel="Search people with access" isPending={(people.reviewerLoading && people.reviewers === null) || view.searchPending} error={people.reviewers === null ? people.reviewerError : view.candidates.length === 0 ? view.searchError : null} candidates={view.candidates} emptyLabel="Nobody else has access to this repository." noMatchLabel="Nobody with access matches that." errorLabel="The people with access could not be read." truncated={view.truncation !== null} truncatedLabel={view.truncation === null ? "" : TRUNCATED_LABELS[view.truncation](view.searchError)} candidateKey={(candidate) => `${candidate.kind}:${candidate.id}`} disabled={people.pending || people.blocked} onSelect={(candidate) => void people.requestReviewer(candidate)}>{(candidate) => <><CandidateActor candidate={candidate} />{candidate.kind === "team" ? <span className="shrink-0 text-muted-foreground">team</span> : null}{candidate.isRequested ? <CheckIcon aria-label="Already asked" className="size-3.5 shrink-0" /> : null}</>}</PullRequestCandidatePicker>;
}
