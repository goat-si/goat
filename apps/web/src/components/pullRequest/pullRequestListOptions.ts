import { msg, useMessages } from "gt-react";
import type { PullRequestInvolvement, PullRequestListState } from "@goat/contracts";
import {
  CalendarArrowDownIcon,
  CalendarArrowUpIcon,
  ClockIcon,
  EyeIcon,
  LayersIcon,
  ListChecksIcon,
  MaximizeIcon as Maximize2Icon,
  MinimizeIcon as Minimize2Icon,
  PenLineIcon,
  UserLockIcon,
} from "~/components/solar";

import type { PullRequestFilterOption } from "./PullRequestListFilters";
import type { PullRequestListSort } from "./pullRequestListPreferences";
import { PullRequestGlyph } from "./pullRequestIcons";

const INVOLVEMENT_TABS = [
  { value: "all", label: msg("All"), Icon: LayersIcon },
  { value: "reviewing", label: msg("Reviewing"), Icon: EyeIcon },
  { value: "authored", label: msg("Authored"), Icon: PenLineIcon },
] as const satisfies ReadonlyArray<PullRequestFilterOption<PullRequestInvolvement>>;

const STATE_TABS = [
  { value: "all", label: msg("All"), Icon: LayersIcon },
  { value: "open", label: msg("Open"), Icon: PullRequestGlyph.pullRequest },
  { value: "closed", label: msg("Closed"), Icon: PullRequestGlyph.closed },
  { value: "merged", label: msg("Merged"), Icon: PullRequestGlyph.merged },
] as const satisfies ReadonlyArray<PullRequestFilterOption<PullRequestListState>>;

export const SORT_OPTIONS = [
  { value: "ready", label: msg("Merge readiness"), Icon: ListChecksIcon },
  { value: "blocked", label: msg("Blocked on me"), Icon: UserLockIcon },
  { value: "updated", label: msg("Recently updated"), Icon: ClockIcon },
  { value: "newest", label: msg("Newest shown"), Icon: CalendarArrowDownIcon },
  { value: "oldest", label: msg("Oldest shown"), Icon: CalendarArrowUpIcon },
  { value: "largest", label: msg("Largest shown"), Icon: Maximize2Icon },
  { value: "smallest", label: msg("Smallest shown"), Icon: Minimize2Icon },
] as const satisfies ReadonlyArray<PullRequestFilterOption<PullRequestListSort>>;

export function usePullRequestListOptions() {
  const m = useMessages();
  const translate = <Value extends string>(option: PullRequestFilterOption<Value>) => ({
    ...option,
    label: m(option.label),
  });
  return {
    involvementOptions: INVOLVEMENT_TABS.map(translate),
    stateOptions: STATE_TABS.map(translate),
    sortOptions: SORT_OPTIONS.map(translate),
  };
}
