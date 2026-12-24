// Adapted from GOAT 1 PullRequestLabelPicker.tsx @ 916b5ccc1b2; GOAT 2 serializes writes per scope.
import { useContext, useEffect, useState } from "react";
import type { PullRequestLabelCandidate } from "@goat2/contracts-rs";
import { CheckIcon, TagIcon } from "../solar";
import { PullRequestCandidatePicker } from "./PullRequestCandidatePicker";
import { PullRequestPeopleContext } from "./PullRequestPeopleContext";
import { useWebT } from "../../i18n/index";
import "../../i18n/groups/prDetail";

function matches(candidate: PullRequestLabelCandidate, query: string): boolean {
  if (query.length === 0) return true;
  const needle = query.toLowerCase();
  return candidate.name.toLowerCase().includes(needle) || (candidate.description ?? "").toLowerCase().includes(needle);
}
function labelColor(color: string | null): string | null { const hex = color?.trim().replace(/^#/, "") ?? ""; return /^[0-9a-fA-F]{6}$/.test(hex) ? `#${hex}` : null; }
export function PullRequestLabelPicker() {
  const t = useWebT();
  const people = useContext(PullRequestPeopleContext);
  const [open, setOpen] = useState(false), [query, setQuery] = useState("");
  const allowed = people?.labelAllowed === true && !people.labelUnavailable;
  const scopeKey = people?.scopeKey, version = people?.version;
  // ratchet-allow react-effect-hooks -- v1 loads label candidates on opening and refreshes after PR changes.
  useEffect(() => { if (open && allowed && !people?.uncertain) void people?.loadLabels(); }, [open, allowed, scopeKey, version]);
  if (!people) return null;
  const candidates = (people.labels?.candidates ?? []).map((entry) => ({ ...entry, isApplied: people.overlays[entry.name] ?? entry.isApplied })).filter((entry) => matches(entry, query));
  return <PullRequestCandidatePicker icon={<TagIcon className="size-3.5" />} label={t("prDetail.changeLabels")} allowed={allowed} disabledReason={people.labelDisabledReason} open={open} onOpenChange={setOpen} query={query} onQueryChange={setQuery} searchLabel={t("prDetail.searchLabels")} isPending={people.labelLoading && people.labels === null} error={people.labels === null ? people.labelError : null} candidates={candidates} emptyLabel={t("prDetail.noLabels")} noMatchLabel={t("prDetail.noLabelMatch")} errorLabel={t("prDetail.labelsReadError")} truncated={people.labels?.truncated === true} truncatedLabel={t("prDetail.labelsTruncated")} candidateKey={(candidate) => candidate.name} disabled={people.uncertain || people.blocked || !!people.labelError} onSelect={(candidate) => people.toggleLabel(candidate.name, !candidate.isApplied)}>{(candidate) => { const dot = labelColor(candidate.color), uncertain = people.uncertain && people.overlays[candidate.name] !== undefined; return <><span aria-hidden className="size-2 shrink-0 rounded-full bg-muted-foreground" {...(dot ? { style: { backgroundColor: dot } } : {})} /><span className="min-w-0 flex-1 truncate">{candidate.name}{candidate.description ? <span className="text-muted-foreground"> · {candidate.description}</span> : null}</span>{uncertain ? <span className="text-muted-foreground">{t("prDetail.outcomeUncertain")}</span> : candidate.isApplied ? <CheckIcon aria-label={t("prDetail.applied")} className="size-3.5 shrink-0" /> : null}</>; }}</PullRequestCandidatePicker>;
}
