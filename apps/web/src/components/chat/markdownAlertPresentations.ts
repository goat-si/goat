import {
  InfoIcon,
  LightbulbIcon,
  MessageSquareWarningIcon,
  OctagonAlertIcon,
  StarIcon,
  TriangleAlertIcon,
} from "~/components/solar";

type GithubAlertPresentation = {
  label: string;
  Icon: typeof InfoIcon;
  surfaceClassName: string;
  titleClassName: string;
};

const PRESENTATIONS: Record<string, GithubAlertPresentation> = {
  insight: {
    label: "Insight",
    Icon: StarIcon,
    surfaceClassName: "border-(--border-subtle) bg-(--surface-code-well)",
    titleClassName: "text-info-foreground",
  },
  note: {
    label: "Note",
    Icon: InfoIcon,
    surfaceClassName: "border-(--border-subtle) bg-(--surface-code-well)",
    titleClassName: "text-info-foreground",
  },
  tip: {
    label: "Tip",
    Icon: LightbulbIcon,
    surfaceClassName: "border-(--border-subtle) bg-(--surface-code-well)",
    titleClassName: "text-success-foreground",
  },
  important: {
    label: "Important",
    Icon: MessageSquareWarningIcon,
    surfaceClassName: "border-(--border-subtle) bg-(--surface-code-well)",
    titleClassName: "text-foreground",
  },
  warning: {
    label: "Warning",
    Icon: TriangleAlertIcon,
    surfaceClassName: "border-warning/28 bg-(--surface-code-well)",
    titleClassName: "text-warning-foreground",
  },
  caution: {
    label: "Caution",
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
