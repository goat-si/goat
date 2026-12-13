import type { ReactNode } from "react";
import Animated, { ReduceMotion, withTiming } from "react-native-reanimated";
import { ComposerActionButton } from "./ComposerToolbar";
import { useSafeGT } from "../i18n/safeGT";
import { openLiveCall, useLiveCall, type LiveTarget } from "../state/liveCall";

function morph() {
  "worklet";
  const timing = { duration: 145, reduceMotion: ReduceMotion.System };
  return {
    initialValues: { opacity: 0.5, transform: [{ scale: 0.82 }] },
    animations: { opacity: withTiming(1, timing), transform: [{ scale: withTiming(1, timing) }] },
  };
}

/** Only the glyph slot changes. Preserve the composer's send menu and long press. */
export function LivePrimaryAction(props: {
  readonly target: LiveTarget | null;
  readonly disabled: boolean;
  readonly size: "large" | "regular";
  readonly children: ReactNode;
}) {
  const call = useLiveCall();
  const gt = useSafeGT();
  const target = props.target;
  return (
    <Animated.View key={target ? "live" : "send"} entering={morph}>
      {target ? (
        <ComposerActionButton
          size={props.size}
          accessibilityLabel={call ? gt("Open live voice") : gt("Start live voice")}
          icon="waveform"
          variant="primary"
          disabled={!call && props.disabled}
          onPress={() => openLiveCall(target)}
        />
      ) : (
        props.children
      )}
    </Animated.View>
  );
}
