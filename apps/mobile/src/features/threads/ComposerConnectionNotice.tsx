import type { EnvironmentConnectionPhase } from "@goat2/client-runtime/connection";
import type { ReactNode } from "react";
import { View } from "react-native";

import { AppActivityIndicator } from "../../components/ui/AppActivityIndicator";
import { SymbolView } from "../../components/ui/AppSymbol";
import { AppText as Text } from "../../components/ui/AppText";

/**
 * Status lines that sit between the floating capsule and the composer. They share ThreadComposer's
 * horizontal inset (px-[12px]) and pill width, so they line up with it and never touch the screen
 * edge. Vertical padding keeps the 8pt rhythm: the capsule floats 2pt above this row and the
 * composer adds 6pt above its pill, so 6pt on top and 2pt below leave 8pt on each side.
 */
export function ComposerStatusInset(props: {
  readonly contentMaxWidth: number | undefined;
  readonly children: ReactNode;
}) {
  return (
    <View testID="composer-status-inset" className="px-[12px] pt-1.5 pb-0.5">
      <View className="w-full gap-1 self-center" style={{ maxWidth: props.contentMaxWidth }}>
        {props.children}
      </View>
    </View>
  );
}

/** Plain secondary text for other composer-slot notices so they share the row's inset and type. */
export function ComposerStatusText(props: { readonly children: string }) {
  return (
    <Text accessibilityLiveRegion="polite" className="px-3 text-xs text-foreground-secondary">
      {props.children}
    </Text>
  );
}

/**
 * The machine behind this thread is unreachable and the screen shows its cached state. A neutral
 * row: a reconnect spinner or an offline glyph, then what happened and what the screen shows.
 */
export function ComposerConnectionNotice(props: {
  readonly machineLabel: string;
  readonly phase: EnvironmentConnectionPhase;
  readonly snapshotAge: string;
}) {
  const reconnecting = props.phase === "connecting" || props.phase === "reconnecting";
  const title = reconnecting
    ? `Reconnecting to ${props.machineLabel}…`
    : `${props.machineLabel} is offline`;
  const detail = `Showing ${props.snapshotAge}`;
  return (
    <View
      accessible
      accessibilityLabel={`${title}. ${detail}`}
      accessibilityLiveRegion="polite"
      className="min-h-[24px] flex-row items-center gap-2 px-3"
    >
      <View className="h-4 w-4 items-center justify-center">
        {reconnecting ? (
          <AppActivityIndicator size="small" colorClassName="accent-icon-muted" />
        ) : (
          <SymbolView
            name="wifi.slash"
            size={12}
            tintColorClassName="accent-icon-muted"
            type="monochrome"
          />
        )}
      </View>
      <Text className="min-w-0 flex-1 text-xs text-foreground-secondary" numberOfLines={2}>
        <Text className="font-goat-medium text-xs text-foreground-secondary">{title}</Text>
        {` · ${detail}`}
      </Text>
    </View>
  );
}
