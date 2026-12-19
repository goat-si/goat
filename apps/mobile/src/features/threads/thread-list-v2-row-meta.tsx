import type { EnvironmentProject, EnvironmentThreadShell } from "@goat2/client-runtime/state/shell";
import { threadOriginLabel } from "@goat2/client-runtime/state/models";
import { View } from "react-native";

import { AppActivityIndicator } from "../../components/ui/AppActivityIndicator";
import { AppText as Text } from "../../components/ui/AppText";
import { SymbolView, type AppSymbolName } from "../../components/ui/AppSymbol";
import { cn } from "../../lib/cn";
import { useThreadListRowVisible } from "./thread-list-row-visibility";
import type { ThreadListV2Status } from "./threadListV2";
import { folderName } from "./thread-list-v2-label";

interface StatusLabel {
  readonly label: string;
  readonly icon: AppSymbolName;
  readonly className: string;
  readonly iconTintClassName: string;
}
/**
 * Row status words. Needs-you states (Input, Request) share the needs-you signal, running work stays
 * muted ink, and a finished row shows no status word at all: unread is the title's weight (INV-08).
 */
export const STATUS_LABEL_BY_STATUS: Partial<Record<ThreadListV2Status, StatusLabel>> = {
  approval: {
    label: "Approval",
    icon: "exclamationmark.shield",
    className: "text-warning-foreground",
    iconTintClassName: "accent-warning-foreground",
  },
  input: {
    label: "Input",
    icon: "questionmark.bubble",
    className: "text-focus",
    iconTintClassName: "accent-focus",
  },
  request: {
    label: "Request",
    icon: "person.crop.circle",
    className: "text-focus",
    iconTintClassName: "accent-focus",
  },
  working: {
    label: "Working",
    icon: "circle.dashed",
    className: "text-foreground-muted",
    iconTintClassName: "accent-foreground-muted",
  },
  waiting: {
    label: "Waiting",
    icon: "circle.dashed.inset.filled",
    className: "text-foreground-muted",
    iconTintClassName: "accent-foreground-muted",
  },
  failed: {
    label: "Failed",
    icon: "exclamationmark.circle",
    className: "text-danger-foreground",
    iconTintClassName: "accent-danger-foreground",
  },
  limited: {
    label: "Limited",
    icon: "exclamationmark.circle",
    className: "text-warning-foreground",
    iconTintClassName: "accent-warning-foreground",
  },
};

const SPINNER_SIZE = 13;
// The native small indicator is 20pt; scaled, it matches the 13pt status icons.
const SPINNER_SCALE = SPINNER_SIZE / 20;

/** The working status icon: a native indicator, animated off the JS thread like the system's own. */
export function ThreadListV2WorkingSpinner(props: { readonly tintClassName: string }) {
  const animating = useThreadListRowVisible();
  return (
    <View
      style={{
        width: SPINNER_SIZE,
        height: SPINNER_SIZE,
        alignItems: "center",
        justifyContent: "center",
      }}
    >
      <AppActivityIndicator
        accessibilityElementsHidden
        animating={animating}
        importantForAccessibility="no"
        size="small"
        colorClassName={props.tintClassName}
        style={{ transform: [{ scale: SPINNER_SCALE }] }}
      />
    </View>
  );
}

export function ThreadListV2WorktreeGlyph(props: {
  readonly thread: Pick<EnvironmentThreadShell, "worktreePath">;
  readonly tintClassName: string;
}) {
  if (!props.thread.worktreePath?.trim()) return null;
  return (
    <View accessibilityElementsHidden importantForAccessibility="no-hide-descendants">
      <SymbolView
        name="arrow.triangle.branch"
        size={11}
        type="monochrome"
        tintColorClassName={props.tintClassName}
      />
    </View>
  );
}

/** The folder beside the project mark, followed by the launcher it came via. */
export function ThreadListV2RowOrigin(props: {
  readonly thread: Pick<EnvironmentThreadShell, "source">;
  readonly project: Pick<EnvironmentProject, "workspaceRoot" | "title"> | null;
  readonly className: string;
}) {
  const folder = folderName(props.project?.workspaceRoot) ?? props.project?.title ?? null;
  const text = [folder, threadOriginLabel(props.thread.source)].filter(Boolean).join(" · ");
  return (
    <Text className={cn("min-w-0 text-xs", props.className)} numberOfLines={1}>
      {text}
    </Text>
  );
}
