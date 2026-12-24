import {
  GitMergeIcon,
  GitPullRequestArrowIcon,
  GitPullRequestClosedIcon,
  GitPullRequestDraftIcon,
  LayersIcon,
  LinkIcon as Link2Icon,
  UnlinkIcon as Unlink2Icon,
  TriangleAlertIcon,
} from "~/components/solar";
import type { PullRequestState } from "@goat2/contracts";
import { webT, type WebTranslationKey } from "../../i18n/index";

export const PullRequestGlyph = {
  pullRequest: GitPullRequestArrowIcon,
  reopen: GitPullRequestArrowIcon,
  draft: GitPullRequestDraftIcon,
  closed: GitPullRequestClosedIcon,
  merged: GitMergeIcon,
  conflicting: TriangleAlertIcon,
  stack: LayersIcon,
  link: Link2Icon,
  unlink: Unlink2Icon,
} as const;

export type PullRequestGlyphIcon = (typeof PullRequestGlyph)[keyof typeof PullRequestGlyph];

export interface PullRequestStatePresentation {
  /** For renders: t(labelKey) follows a language change. */
  readonly labelKey: WebTranslationKey;
  readonly label: string;
  readonly toneClassName: string;
  readonly Icon: PullRequestGlyphIcon;
}

export const PULL_REQUEST_STATE_PRESENTATION = {
  open: {
    labelKey: "threadPr.state.open",
    get label() { return webT("threadPr.state.open"); },
    toneClassName: "text-pr-open",
    Icon: PullRequestGlyph.pullRequest,
  },
  draft: {
    labelKey: "threadPr.state.draft",
    get label() { return webT("threadPr.state.draft"); },
    toneClassName: "text-muted-foreground",
    Icon: PullRequestGlyph.draft,
  },
  closed: {
    labelKey: "threadPr.state.closed",
    get label() { return webT("threadPr.state.closed"); },
    toneClassName: "text-pr-closed",
    Icon: PullRequestGlyph.closed,
  },
  merged: {
    labelKey: "threadPr.state.merged",
    get label() { return webT("threadPr.state.merged"); },
    toneClassName: "text-pr-merged",
    Icon: PullRequestGlyph.merged,
  },
} as const satisfies Record<PullRequestState | "draft", PullRequestStatePresentation>;
