import {
  InfoIcon,
  LightbulbIcon,
  MessageSquareWarningIcon,
  OctagonAlertIcon,
  StarIcon,
  TriangleAlertIcon,
} from "~/components/solar";
import "../../i18n/groups/threadView.ts";
import type { WebTranslationKey } from "../../i18n/index.ts";

type GithubAlertPresentation = {
  labelKey: WebTranslationKey;
  Icon: typeof InfoIcon;
  surfaceClassName: string;
  titleClassName: string;
};

const PRESENTATIONS: Record<string, GithubAlertPresentation> = {
  insight: {
    labelKey: "threadView.alertInsight",
    Icon: StarIcon,
    surfaceClassName: "border-(--border-subtle) bg-(--surface-code-well)",
    titleClassName: "text-info-foreground",
  },
  note: {
    labelKey: "threadView.alertNote",
    Icon: InfoIcon,
    surfaceClassName: "border-(--border-subtle) bg-(--surface-code-well)",
    titleClassName: "text-info-foreground",
  },
  tip: {
    labelKey: "threadView.alertTip",
    Icon: LightbulbIcon,
    surfaceClassName: "border-(--border-subtle) bg-(--surface-code-well)",
    titleClassName: "text-success-foreground",
  },
  important: {
    labelKey: "threadView.alertImportant",
    Icon: MessageSquareWarningIcon,
    surfaceClassName: "border-(--border-subtle) bg-(--surface-code-well)",
    titleClassName: "text-foreground",
  },
  warning: {
    labelKey: "threadView.alertWarning",
    Icon: TriangleAlertIcon,
    surfaceClassName: "border-warning/28 bg-(--surface-code-well)",
    titleClassName: "text-warning-foreground",
  },
  caution: {
    labelKey: "threadView.alertCaution",
    Icon: OctagonAlertIcon,
    surfaceClassName: "border-destructive/28 bg-(--surface-code-well)",
    titleClassName: "text-destructive-foreground",
  },
};

// GOAT 2 adaptation (P0-03.1, GOAT 1 #3302): ChatMarkdown indexes this table with the rendered data-alert value, so it
// has no prototype; "constructor" or "toString" finds nothing instead of an Object.prototype member.
export const GITHUB_ALERT_PRESENTATIONS: Record<string, GithubAlertPresentation | undefined> = Object.assign(
  Object.create(null) as Record<string, GithubAlertPresentation | undefined>,
  PRESENTATIONS,
);
