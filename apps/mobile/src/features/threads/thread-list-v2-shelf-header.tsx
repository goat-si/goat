import { memo } from "react";
import { useSafeGT, type SafeGTFn } from "../../i18n/safeGT";
import { ThreadListV2Section } from "./thread-list-v2-section";

type ThreadListV2ShelfHeaderProps = {
  readonly count: number;
  readonly disabled?: boolean;
  readonly expanded: boolean;
  readonly onToggle: () => void;
  readonly pane?: "screen" | "sidebar";
};

type ShelfKind = "working" | "snoozed" | "settled";

function shelfLabel(kind: ShelfKind, gt: SafeGTFn): string {
  switch (kind) {
    case "working":
      return gt("Working");
    case "snoozed":
      return gt("Snoozed");
    case "settled":
      return gt("Settled");
  }
}

function shelfAccessibilityLabel(kind: ShelfKind, count: number, gt: SafeGTFn): string {
  switch (kind) {
    case "working":
      return gt("{count, plural, one {# working thread} other {# working threads}}", { count });
    case "snoozed":
      return gt("{count, plural, one {# snoozed thread} other {# snoozed threads}}", { count });
    case "settled":
      return gt("{count, plural, one {# settled thread} other {# settled threads}}", { count });
  }
}

function shelfAccessibilityHint(kind: ShelfKind, expanded: boolean, gt: SafeGTFn): string {
  switch (kind) {
    case "working":
      return expanded ? gt("Collapses the working threads.") : gt("Expands the working threads.");
    case "snoozed":
      return expanded ? gt("Collapses the snoozed threads.") : gt("Expands the snoozed threads.");
    case "settled":
      return expanded ? gt("Collapses the settled threads.") : gt("Expands the settled threads.");
  }
}

function ThreadListV2ShelfHeader(
  props: ThreadListV2ShelfHeaderProps & { readonly kind: ShelfKind },
) {
  const gt = useSafeGT();
  const label = shelfLabel(props.kind, gt);
  return (
    <ThreadListV2Section
      label={props.expanded ? label : `${label} (${props.count})`}
      pane={props.pane}
      tone={props.kind === "snoozed" ? "snoozed" : "default"}
      disclosure={{
        expanded: props.expanded,
        disabled: props.disabled,
        onToggle: props.onToggle,
        accessibilityLabel: shelfAccessibilityLabel(props.kind, props.count, gt),
        accessibilityHint: shelfAccessibilityHint(props.kind, props.expanded, gt),
      }}
    />
  );
}

export const ThreadListV2WorkingShelfHeader = memo(function ThreadListV2WorkingShelfHeader(
  props: ThreadListV2ShelfHeaderProps,
) {
  return <ThreadListV2ShelfHeader {...props} kind="working" />;
});

export const ThreadListV2SnoozedShelfHeader = memo(function ThreadListV2SnoozedShelfHeader(
  props: ThreadListV2ShelfHeaderProps,
) {
  return <ThreadListV2ShelfHeader {...props} kind="snoozed" />;
});

export const ThreadListV2SettledShelfHeader = memo(function ThreadListV2SettledShelfHeader(
  props: ThreadListV2ShelfHeaderProps,
) {
  return <ThreadListV2ShelfHeader {...props} kind="settled" />;
});
