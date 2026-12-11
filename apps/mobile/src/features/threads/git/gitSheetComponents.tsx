import { sourceControlClients } from "@goat2/client-runtime/source-control-clients";
import { SymbolView } from "../../../components/ui/AppSymbol";
import type { ComponentProps } from "react";
import { View } from "react-native";
import { AppText as Text } from "../../../components/ui/AppText";
import { Button } from "../../../components/ui/Button";
import {
  type GitActionThread,
  useGitActionResultNotification,
} from "../../../state/use-vcs-action-state";
import { useThreadSelection } from "../../../state/use-thread-selection";

export function SheetActionButton(props: {
  readonly icon: ComponentProps<typeof SymbolView>["name"];
  readonly label: string;
  readonly disabled?: boolean;
  readonly tone?: "primary" | "secondary" | "danger";
  readonly onPress: () => void;
}) {
  return (
    <View className="flex-1">
      <Button {...props} fullWidth />
    </View>
  );
}

/** A failed Git action's message for a thread (the selected one by default), on a screen that covers its banner. */
export function GitActionFailure(props: { readonly thread?: GitActionThread }) {
  const { selectedThread } = useThreadSelection();
  const { result, dismiss } = useGitActionResultNotification(
    props.thread ??
      (selectedThread === null
        ? null
        : { environmentId: selectedThread.environmentId, threadId: selectedThread.id }),
  );
  if (result?.type !== "error") return null;
  return (
    <View
      accessibilityRole="alert"
      className="gap-1 rounded-[18px] border border-border bg-card px-4 py-3"
    >
      <Text className="font-goat-medium text-sm text-danger-foreground">{result.title}</Text>
      {result.description ? (
        <Text selectable className="text-sm text-foreground-muted">
          {result.description}
        </Text>
      ) : null}
      <Button label="Dismiss" tone="text" onPress={dismiss} />
    </View>
  );
}

export function menuItemIconName(
  icon: "commit" | "push" | "pr",
): ComponentProps<typeof SymbolView>["name"] {
  if (icon === "commit") return "checkmark.circle";
  if (icon === "push") return "arrow.up.circle";
  return "arrow.up.right.circle";
}

export function statusSummary(
  gitStatus: {
    readonly isRepo?: boolean;
    readonly hasWorkingTreeChanges?: boolean;
    readonly workingTree?: { readonly files: readonly { readonly path: string }[] };
    readonly aheadCount?: number;
    readonly behindCount?: number;
    readonly pr?: { readonly state?: string; readonly number?: number } | null;
    readonly sourceControlProvider?: { readonly kind: string } | null;
  } | null,
): string {
  if (!gitStatus) {
    return "Loading branch status\u2026";
  }

  if (!gitStatus.isRepo) {
    return "Not a git repository";
  }

  const parts: string[] = [];
  if (gitStatus.hasWorkingTreeChanges) {
    const fileCount = gitStatus.workingTree?.files.length ?? 0;
    parts.push(`${fileCount} file${fileCount === 1 ? "" : "s"} changed`);
  } else {
    parts.push("Clean");
  }
  if ((gitStatus.aheadCount ?? 0) > 0) {
    parts.push(`${gitStatus.aheadCount} ahead`);
  }
  if ((gitStatus.behindCount ?? 0) > 0) {
    parts.push(`${gitStatus.behindCount} behind`);
  }
  if (gitStatus.pr?.state === "open") {
    const { shortLabel } = sourceControlClients.get(
      gitStatus.sourceControlProvider?.kind,
    ).changeRequest;
    parts.push(`${shortLabel} #${gitStatus.pr.number} open`);
  }

  return parts.join(" \u00b7 ");
}
