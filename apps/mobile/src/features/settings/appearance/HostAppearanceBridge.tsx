// Puts the focused machine's appearance into AppearancePreferencesProvider (its theme colors and layout slots) and
// shows an agent theme review as a banner: Keep or Undo before the host's deadline, or the host puts the previous look
// back by itself. Mounted inside navigation so the provider never loads session state at startup.
import type {
  MobileHostAppearance as ClientAppearanceSettings,
  MobileThemeReview as AppearanceThemeReview,
} from "../../../lib/hostAppearance";
import { useEffect, useState } from "react";
import { Pressable, View } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import { AppText as Text } from "../../../components/ui/AppText";
import { useSafeGT } from "../../../i18n/safeGT";
import { useAppActive } from "../../../lib/appState";
import { useAppearancePreferences } from "./AppearancePreferencesProvider";
import { useHostAppearance } from "./useHostAppearance";

/** Seconds left on a review, 0..15. */
export function reviewSecondsLeft(review: AppearanceThemeReview, now: number): number {
  const deadline = Date.parse(review.expiresAt);
  return Number.isFinite(deadline) ? Math.max(0, Math.min(15, Math.ceil((deadline - now) / 1000))) : 0;
}

/** The name the banner shows: the agent theme it applied, or a layout change. */
export function reviewSubject(settings: ClientAppearanceSettings, review: AppearanceThemeReview): string | null {
  const theme = settings.environmentTheme;
  return theme && review.applied.themeId === theme.id ? theme.label : null;
}

export function HostAppearanceReviewBanner(props: {
  readonly settings: ClientAppearanceSettings;
  readonly review: AppearanceThemeReview;
  readonly onKeep: () => void;
  readonly onUndo: () => void;
}) {
  const gt = useSafeGT();
  const insets = useSafeAreaInsets();
  const [now, setNow] = useState(() => Date.now());
  const appActive = useAppActive();
  const seconds = reviewSecondsLeft(props.review, now);
  const expired = seconds <= 0;
  // oxlint-disable-next-line goat/react-effect-budget -- ticks the review countdown only while active and before expiry.
  useEffect(() => {
    if (!appActive || expired) return;
    setNow(Date.now());
    const id = setInterval(() => setNow(Date.now()), 500);
    return () => clearInterval(id);
  }, [appActive, expired]);
  const name = reviewSubject(props.settings, props.review) ?? gt("The layout change");
  return (
    <View
      pointerEvents="box-none"
      testID="host-appearance-review"
      className="absolute inset-x-3"
      style={{ top: insets.top + 8 }}
    >
      <View
        accessibilityRole="alert"
        className="flex-row items-center gap-3 rounded-2xl border border-composer-border bg-card px-3 py-2.5"
      >
        <View className="flex-1 gap-0.5">
          <Text className="text-sm font-semibold text-foreground">{gt("Keep this look?")}</Text>
          <Text className="text-xs text-foreground-secondary">
            {gt("{name} goes back in {seconds}s unless you keep it.", { name, seconds })}
          </Text>
        </View>
        <Pressable
          testID="host-appearance-undo"
          accessibilityRole="button"
          onPress={props.onUndo}
          className="min-h-11 items-center justify-center rounded-lg border border-composer-border px-3.5 py-2 active:opacity-75"
        >
          <Text className="text-xs font-goat-semibold text-foreground">{gt("Undo")}</Text>
        </Pressable>
        <Pressable
          testID="host-appearance-keep"
          accessibilityRole="button"
          onPress={props.onKeep}
          className="min-h-11 items-center justify-center rounded-lg bg-primary px-3.5 py-2 active:opacity-75"
        >
          <Text className="text-xs font-goat-semibold text-primary-foreground">{gt("Keep")}</Text>
        </Pressable>
      </View>
    </View>
  );
}

export function HostAppearanceBridge() {
  const { settings, act } = useHostAppearance();
  const { setHostAppearance, syncHostTheme = true } = useAppearancePreferences();
  // oxlint-disable-next-line goat/react-effect-budget -- hands the host value to the provider above navigation.
  useEffect(() => {
    setHostAppearance(settings, act);
  }, [settings, act, setHostAppearance]);
  const review = settings?.themeReview;
  if (!syncHostTheme || !settings || !review) return null;
  return (
    <HostAppearanceReviewBanner
      settings={settings}
      review={review}
      onKeep={() => void act({ kind: "keep", generation: review.generation })}
      onUndo={() => void act({ kind: "revert", generation: review.generation })}
    />
  );
}
