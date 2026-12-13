import type { ReactNode } from "react";
import { Platform, View } from "react-native";
import Reanimated, {
  Easing,
  FadeIn,
  ReduceMotion,
  useAnimatedStyle,
  useReducedMotion,
  withTiming,
} from "react-native-reanimated";
import { useResolveClassNames } from "uniwind";

import { SymbolView, type AppSymbolName } from "../../../components/ui/AppSymbol";
import { ListRowLayout } from "../../../components/ui/ListRowLayout";
import { RowPressable } from "../../../components/ui/RowPressable";
import { cn } from "../../../lib/cn";
import { MOBILE_MOTION } from "../../../lib/designTokens";

const DISCLOSURE_ROTATION_MS = 150;
const DISCLOSURE_REVEAL_MS = MOBILE_MOTION.exit;
const SECTION_FADE_MS = MOBILE_MOTION.enter;

function buildSafeFadeIn(durationMs: number, delayMs = 0) {
  const base = FadeIn;
  if (!base || typeof base.duration !== "function") return undefined;
  let builder = base.duration(durationMs);
  if (delayMs > 0 && builder && typeof builder.delay === "function") {
    builder = builder.delay(delayMs);
  }
  if (builder && typeof builder.easing === "function" && Easing?.out && Easing?.cubic) {
    builder = builder.easing(Easing.out(Easing.cubic));
  }
  if (builder && typeof builder.reduceMotion === "function" && ReduceMotion?.System !== undefined) {
    builder = builder.reduceMotion(ReduceMotion.System);
  }
  return builder;
}

/**
 * Opt-in, fade-only UI-thread entrance for dedicated Settings sub-page sections.
 * Respects system reduced-motion preferences and avoids vertical layout shifts (DESIGN.md MOTION_INTENSITY: 2).
 */
export function SettingsSectionEntrance(props: {
  readonly children: ReactNode;
  readonly delayMs?: number;
  readonly enabled?: boolean;
}) {
  const reducedMotion = useReducedMotion();
  if (!props.enabled || reducedMotion) {
    return <View>{props.children}</View>;
  }
  const entering = buildSafeFadeIn(SECTION_FADE_MS, Math.min(props.delayMs ?? 0, 120));
  return <Reanimated.View entering={entering}>{props.children}</Reanimated.View>;
}

/**
 * Accessible, UI-thread animated disclosure control for collapsible Settings details.
 *
 * - Keeps collapsed children unmounted so screen readers (VoiceOver / TalkBack) never traverse hidden text.
 * - Drives the chevron rotation entirely on the UI thread via useAnimatedStyle + withTiming, short-circuiting
 *   when useReducedMotion() is enabled (zero React Compiler bailouts, zero JS-thread jank).
 */
export function SettingsDisclosure(props: {
  readonly icon?: AppSymbolName;
  readonly label?: string;
  readonly collapsedLabel?: string;
  readonly expandedLabel?: string;
  readonly description?: string;
  readonly detail?: string;
  readonly expanded: boolean;
  readonly onToggle: () => void;
  readonly disabled?: boolean;
  readonly separated?: boolean;
  readonly children: ReactNode;
}) {
  const reducedMotion = useReducedMotion();
  const rippleStyle = useResolveClassNames("bg-subtle-strong");
  const resolvedLabel = props.expanded
    ? (props.expandedLabel ?? props.label ?? "")
    : (props.collapsedLabel ?? props.label ?? "");

  // Destructure primitives before useAnimatedStyle so the UI worklet closure never captures `props`
  // (which holds non-serializable `children` and `onToggle` closures on real Hermes/Worklets).
  const targetRotation = props.expanded ? "90deg" : "0deg";
  const rotationDuration = reducedMotion ? 0 : DISCLOSURE_ROTATION_MS;
  const chevronStyle = useAnimatedStyle(() => ({
    transform: [
      {
        rotate: withTiming(targetRotation, {
          duration: rotationDuration,
          reduceMotion: ReduceMotion.System,
        }),
      },
    ],
  }));

  const entering = reducedMotion ? undefined : buildSafeFadeIn(DISCLOSURE_REVEAL_MS);

  return (
    <View className={cn(props.separated && "border-t border-border-subtle")}>
      <RowPressable
        accessibilityRole="button"
        accessibilityLabel={[resolvedLabel, props.description, props.detail].filter(Boolean).join(", ")}
        accessibilityState={{ expanded: props.expanded, disabled: Boolean(props.disabled) }}
        disabled={props.disabled}
        onPress={props.onToggle}
        android_ripple={{ color: rippleStyle.backgroundColor }}
        unstable_pressDelay={Platform.OS === "android" ? 50 : undefined}
        className="bg-grouped-card"
      >
        <ListRowLayout
          icon={props.icon}
          label={resolvedLabel}
          description={props.description}
          detail={props.detail}
          disabled={props.disabled}
          accessory={
            <Reanimated.View
              accessibilityElementsHidden
              importantForAccessibility="no-hide-descendants"
              style={chevronStyle}
              className="size-6 items-center justify-center"
            >
              <SymbolView
                name="chevron.right"
                size={15}
                tintColorClassName="accent-chevron"
                type="monochrome"
                weight="semibold"
              />
            </Reanimated.View>
          }
        />
      </RowPressable>
      {props.expanded ? (
        <Reanimated.View entering={entering} className="border-t border-border-subtle">
          {props.children}
        </Reanimated.View>
      ) : null}
    </View>
  );
}
