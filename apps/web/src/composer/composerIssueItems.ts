import { normalizeTriggerQuery, scoreWeightedFields } from "./composerTriggerSearch.ts";

export interface ComposerIssueSuggestion {
  readonly number: number;
  readonly title: string;
  readonly url: string;
  readonly state: "open" | "closed";
}

/** Keep issue identity distinct from PRs, even when their numbers coincide. */
export function buildIssueItems(issues: readonly ComposerIssueSuggestion[], query: string) {
  const q = normalizeTriggerQuery(query);
  return issues.flatMap((issue) => {
    const score = scoreWeightedFields(q, [
      { value: String(issue.number), exactBase: 0, prefixBase: 2, includesBase: 6 },
      { value: issue.title, exactBase: 10, prefixBase: 12, boundaryBase: 14, includesBase: 16, fuzzyBase: 100, boundaryMarkers: [" ", "-", "_", "/", ":"] },
    ]);
    return score === null ? [] : [{ score, item: { id: `issue:${issue.number}`, kind: "issue" as const, category: "Issues" as const, number: issue.number, title: issue.title, url: issue.url, state: issue.state, label: `#${issue.number} ${issue.title}`, description: issue.url } }];
  }).sort((a, b) => Number(a.item.state === "closed") - Number(b.item.state === "closed") || a.score - b.score || b.item.number - a.item.number).map(({ item }) => item);
}
