import { Platform, View } from "react-native";

import { SymbolView, type AppSymbolName } from "../../../components/ui/AppSymbol";
import { AppText as Text } from "../../../components/ui/AppText";
import { Button } from "../../../components/ui/Button";
import { ListRowLayout } from "../../../components/ui/ListRowLayout";
import { cn } from "../../../lib/cn";
import { MOBILE_SHAPE } from "../../../lib/designTokens";
import { SettingsStatusPill } from "./SettingsStatusPill";

export { SettingsStatusPill };

/**
 * Unified read-only Settings row backed by ListRowLayout (consistent min-h-14, px-4, py-3,
 * 22/24px icon slot, and Dynamic Type stacking).
 */
export function SettingsInfoRow(props: {
  readonly icon?: AppSymbolName;
  readonly label: string;
  readonly description?: string;
  readonly value?: string;
  readonly statusLabel?: string;
  readonly statusTone?: "neutral" | "emphasis" | "danger";
  readonly separated?: boolean;
}) {
  return (
    <View className={cn("bg-grouped-card", props.separated && "border-t border-border-subtle")}>
      <ListRowLayout
        icon={props.icon}
        label={props.label}
        description={props.description}
        detail={props.value}
        accessory={
          props.statusLabel ? (
            <SettingsStatusPill label={props.statusLabel} tone={props.statusTone} />
          ) : undefined
        }
      />
    </View>
  );
}

/**
 * Structured loading skeleton matching SettingsSection's grouped card geometry (UX-STATE-01).
 * Uses neutral tonal bars (zero shimmer jank) and exposes a polite accessibility label.
 */
export function SettingsSkeletonSection(props: {
  readonly title?: string;
  readonly rows?: number;
  readonly label: string;
}) {
  const count = Math.max(1, props.rows ?? 2);
  return (
    <View className="gap-2" accessibilityLabel={props.label} accessibilityState={{ busy: true }}>
      {props.title ? (
        <Text
          textRole="footnote"
          className={cn(
            "font-goat-medium text-foreground-muted",
            Platform.OS === "android" ? "px-4" : "px-2",
          )}
        >
          {props.title}
        </Text>
      ) : null}
      <View
        className="overflow-hidden border-continuous bg-grouped-card"
        style={{
          borderRadius:
            Platform.OS === "android" ? MOBILE_SHAPE.group.android : MOBILE_SHAPE.group.ios,
        }}
      >
        {Array.from({ length: count }, (_, index) => (
          <View
            key={index}
            className={cn(
              "min-h-14 flex-row items-center gap-3 px-4 py-3.5",
              index > 0 && "border-t border-border-subtle",
            )}
          >
            <View className="size-6 rounded-full bg-subtle" />
            <View className="min-w-0 flex-1 gap-2">
              <View className={cn("h-3.5 rounded-full bg-subtle", index % 2 === 0 ? "w-2/5" : "w-1/2")} />
              <View className="h-3 w-3/4 rounded-full bg-subtle" />
            </View>
          </View>
        ))}
        <View className="border-t border-border-subtle px-4 py-2.5">
          <Text textRole="footnote" className="text-foreground-muted">
            {props.label}
          </Text>
        </View>
      </View>
    </View>
  );
}

/**
 * Unified empty-state grouped card (UX-STATE-01: explains why the state exists and names the next action).
 */
export function SettingsEmptySection(props: {
  readonly icon?: AppSymbolName;
  readonly title: string;
  readonly detail: string;
  readonly actionLabel?: string;
  readonly onAction?: () => void;
}) {
  return (
    <View
      className="gap-3 overflow-hidden border-continuous bg-grouped-card p-5"
      style={{
        borderRadius:
          Platform.OS === "android" ? MOBILE_SHAPE.group.android : MOBILE_SHAPE.group.ios,
      }}
    >
      <View className="flex-row items-center gap-2.5">
        {props.icon ? (
          <SymbolView
            name={props.icon}
            size={20}
            tintColorClassName="accent-icon-muted"
            type="monochrome"
            weight="regular"
          />
        ) : null}
        <Text textRole="headline" className="min-w-0 flex-1 font-goat-semibold text-foreground">
          {props.title}
        </Text>
      </View>
      <Text textRole="footnote" className="leading-normal text-foreground-muted">
        {props.detail}
      </Text>
      {props.actionLabel && props.onAction ? (
        <View className="pt-1 self-start">
          <Button tone="primary" label={props.actionLabel} onPress={props.onAction} />
        </View>
      ) : null}
    </View>
  );
}

/**
 * Unified recoverable error banner for Settings screens (UX-STATE-01: exposes retry, 44pt+ touch target).
 */
export function SettingsErrorNotice(props: {
  readonly message: string;
  readonly retryLabel?: string;
  readonly onRetry?: () => void;
  readonly disabled?: boolean;
}) {
  return (
    <View className="gap-3 rounded-2xl border border-danger-border bg-danger px-4 py-3.5">
      <View className="flex-row items-start gap-2.5">
        <View className="pt-0.5">
          <SymbolView
            name="exclamationmark.triangle"
            size={16}
            tintColorClassName="accent-danger-foreground"
            type="monochrome"
            weight="regular"
          />
        </View>
        <Text
          selectable
          textRole="footnote"
          accessibilityRole="alert"
          accessibilityLiveRegion="polite"
          className="min-w-0 flex-1 font-goat-medium text-danger-foreground"
        >
          {props.message}
        </Text>
      </View>
      {props.retryLabel && props.onRetry ? (
        <View className="self-start">
          <Button
            tone="secondary"
            label={props.retryLabel}
            disabled={props.disabled}
            onPress={props.onRetry}
          />
        </View>
      ) : null}
    </View>
  );
}
