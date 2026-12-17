import type { ReactNode } from "react";
import { StyleSheet, View } from "react-native";

import { AppText } from "../../components/ui/AppText";

/**
 * The bot sheet's one rhythm, shared by Home and Library: a 44pt section header whose title sits
 * 8pt above its card, radius-16 hairline cards with a 16pt inset, and hairline dividers between rows.
 */
export function MobileBotSectionHeader(props: {
  readonly title: string;
  /** A compact trailing action (MobileBotSectionAction), aligned to the title's baseline. */
  readonly action?: ReactNode;
}) {
  return (
    <View className="mt-2 min-h-[44px] flex-row items-end justify-between gap-3 px-1 android:min-h-[48px]">
      <AppText
        accessibilityRole="header"
        className="shrink pb-2 text-xs font-medium text-foreground-muted"
      >
        {props.title}
      </AppText>
      {props.action}
    </View>
  );
}

/** A grouped card standing on its own in the sheet; `flush` leaves the inset to its rows. */
export function MobileBotCard(props: {
  readonly children: ReactNode;
  readonly flush?: boolean;
  readonly className?: string;
  readonly accessibilityLabel?: string;
  readonly testID?: string;
}) {
  return (
    <View
      testID={props.testID}
      accessibilityLabel={props.accessibilityLabel}
      className={`overflow-hidden rounded-2xl border-border bg-grouped-card ${props.flush ? "" : "px-4 py-3"} ${props.className ?? ""}`}
      style={{ borderWidth: StyleSheet.hairlineWidth }}
    >
      {props.children}
    </View>
  );
}

/** The hairline between two rows of one card; never drawn against the card's own edge. */
export function MobileBotCardDivider() {
  return <View className="bg-border" style={{ height: StyleSheet.hairlineWidth }} />;
}
