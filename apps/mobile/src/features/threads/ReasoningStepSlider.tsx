import { effortStepFraction } from "@goat2/client-runtime/model-traits";
import * as Haptics from "expo-haptics";
import { useEffectEvent, useState } from "react";
import { View } from "react-native";
import { Gesture, GestureDetector } from "react-native-gesture-handler";

import { AppText as Text } from "../../components/ui/AppText";
import { cn } from "../../lib/cn";

const THUMB_SIZE = 30;
// The 1pt hairline border plus a 1pt gap keeps the thumb inside the groove.
const THUMB_INSET = 2;
const LABEL_WIDTH = 64;

// Under-track labels only: the title above the slider keeps the provider's full step name.
const SHORT_STEP_LABELS: Readonly<Record<string, string>> = {
  Medium: "Med",
  "Extra High": "Extra",
  Minimal: "Min",
};

export function shortStepLabel(label: string, stepCount: number): string {
  return stepCount >= 5 ? (SHORT_STEP_LABELS[label] ?? label) : label;
}

/**
 * The effort slider: a recessed groove whose elevated thumb snaps between the model's steps, with
 * the step names underneath. A dimmed slider keeps the track for Persistent (the step is kept, not shown);
 * zero steps draw the quiet Off track for models without reasoning levels.
 */
export function ReasoningStepSlider(props: {
  readonly label: string;
  readonly steps: ReadonlyArray<{
    readonly id: string;
    readonly label: string;
    readonly isDefault?: boolean | undefined;
  }>;
  readonly index: number;
  readonly disabled: boolean;
  readonly dimmed?: boolean;
  readonly showLabels?: boolean;
  /** The step under the finger while dragging, null when the drag ends. */
  readonly onPreview: (index: number | null) => void;
  readonly onCommit: (index: number) => void;
}) {
  const [width, setWidth] = useState(0);
  const [dragIndex, setDragIndex] = useState<number | null>(null);
  const count = props.steps.length;
  const inert = props.disabled || count === 0;
  const shown = dragIndex ?? props.index;
  const quiet = (props.dimmed === true && dragIndex === null) || count === 0;
  const travel = Math.max(0, width - THUMB_SIZE - THUMB_INSET * 2);
  const stopOffset = (index: number) => travel * effortStepFraction(index, count);
  const stopCenter = (index: number) => THUMB_INSET + THUMB_SIZE / 2 + stopOffset(index);
  const indexAt = (x: number) =>
    travel === 0
      ? props.index
      : Math.min(
          count - 1,
          Math.max(0, Math.round(((x - THUMB_INSET - THUMB_SIZE / 2) / travel) * (count - 1))),
        );
  // A dimmed slider commits even its current step: that tap leaves Persistent.
  const commit = (index: number) => {
    if (inert || (index === props.index && !props.dimmed)) return;
    props.onCommit(index);
  };
  const preview = useEffectEvent((x: number) => {
    const next = indexAt(x);
    if (next === dragIndex) return;
    void Haptics.selectionAsync().catch(() => undefined);
    setDragIndex(next);
    props.onPreview(next);
  });
  const finish = useEffectEvent((x: number, success: boolean) => {
    setDragIndex(null);
    props.onPreview(null);
    if (success) commit(indexAt(x));
  });
  const tapped = useEffectEvent((x: number) => {
    const next = indexAt(x);
    if (next !== props.index || props.dimmed) void Haptics.selectionAsync().catch(() => undefined);
    commit(next);
  });
  // oxlint-disable-next-line react/capitalized-calls -- Gesture factories, not React components.
  const pan = Gesture.Pan()
    .enabled(!inert)
    .activeOffsetX([-6, 6])
    .failOffsetY([-14, 14])
    .runOnJS(true)
    .onStart((event) => preview(event.x))
    .onUpdate((event) => preview(event.x))
    .onFinalize((event, success) => finish(event.x, success));
  // oxlint-disable-next-line react/capitalized-calls -- Gesture factories, not React components.
  const tap = Gesture.Tap()
    .enabled(!inert)
    .runOnJS(true)
    .onEnd((event, success) => {
      if (success) tapped(event.x);
    });

  // oxlint-disable-next-line react/capitalized-calls -- Gesture factories, not React components.
  const gesture = Gesture.Race(pan, tap);
  const labelLeft = (index: number) =>
    Math.min(
      Math.max(0, stopCenter(index) - LABEL_WIDTH / 2),
      Math.max(0, width - LABEL_WIDTH),
    );
  const labelAlign = (index: number) =>
    index === 0 && count > 1 ? "text-left" : index === count - 1 && count > 1 ? "text-right" : "text-center";

  return (
    <View className="gap-0.5">
      <GestureDetector gesture={gesture}>
        <View
          collapsable={false}
          accessible
          accessibilityRole="adjustable"
          accessibilityLabel={props.label}
          accessibilityValue={{
            min: 0,
            max: Math.max(0, count - 1),
            now: shown,
            text:
              (props.steps[shown]?.label ?? "Off") +
              (props.steps[shown]?.isDefault ? " · Default" : ""),
          }}
          accessibilityState={{ disabled: inert }}
          accessibilityActions={[{ name: "increment" }, { name: "decrement" }]}
          onAccessibilityAction={({ nativeEvent }) => {
            if (nativeEvent.actionName === "increment") commit(Math.min(count - 1, props.index + 1));
            if (nativeEvent.actionName === "decrement") commit(Math.max(0, props.index - 1));
          }}
          // 5pt above and below the 34pt groove make the touch target 44pt tall.
          className="w-full py-[5px]"
        >
          <View
            onLayout={(event) => setWidth(event.nativeEvent.layout.width)}
            className={cn(
              "h-[34px] w-full justify-center overflow-hidden rounded-full border border-border bg-subtle-strong",
              props.disabled && count > 0 && "opacity-60",
            )}
          >
            {width > 0 ? (
              <>
                {quiet ? null : (
                  <View
                    className="absolute inset-y-0 left-0 rounded-full bg-primary"
                    style={{ width: THUMB_SIZE + THUMB_INSET + stopOffset(shown) }}
                  />
                )}
                {props.steps.map((step, index) => (
                  <View
                    key={step.id}
                    className={cn(
                      "absolute size-1 rounded-full",
                      !quiet && index < shown
                        ? "bg-primary-foreground opacity-60"
                        : "bg-foreground-tertiary opacity-70",
                    )}
                    style={{ left: stopCenter(index) - 3 }}
                  />
                ))}
                <View
                  className="absolute rounded-full border border-black/10 bg-white shadow-md"
                  style={{
                    left: THUMB_INSET - 1 + stopOffset(shown),
                    width: THUMB_SIZE,
                    height: THUMB_SIZE,
                    opacity: quiet ? 0.4 : 1,
                  }}
                />
              </>
            ) : null}
          </View>
        </View>
      </GestureDetector>
      {props.showLabels !== false && width > 0 && count > 0 ? (
        <View className="h-4 w-full" importantForAccessibility="no-hide-descendants" accessibilityElementsHidden>
          {props.steps.map((step, index) => (
            <Text
              key={step.id}
              numberOfLines={1}
              className={cn(
                "absolute text-3xs",
                labelAlign(index),
                !quiet && index === shown
                  ? "font-goat-semibold text-foreground"
                  : "text-foreground-tertiary",
              )}
              style={{ left: labelLeft(index), width: LABEL_WIDTH }}
            >
              {shortStepLabel(step.label, count)}
            </Text>
          ))}
        </View>
      ) : null}
    </View>
  );
}
