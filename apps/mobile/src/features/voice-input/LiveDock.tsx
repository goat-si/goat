import { useEffect, useState } from "react";
import { Pressable, Text, View } from "react-native";
import { useSafeGT } from "../../i18n/safeGT";
import { LiveGlyph, type LiveGlyphName } from "./LivePresenceOrb";

/** mm:ss, or h:mm:ss after an hour. Digits keep their width. */
export function formatLiveElapsed(ms: number) {
  const total = Math.max(0, Math.floor(ms / 1000));
  const pad = (value: number) => String(value).padStart(2, "0");
  const hours = Math.floor(total / 3600);
  const rest = pad(Math.floor((total % 3600) / 60)) + ":" + pad(total % 60);
  return hours > 0 ? hours + ":" + rest : rest;
}

/** The only timer of a quiet call: one tick a second while the dock is on screen. */
export function useLiveElapsed(startedAtMs: number | undefined) {
  const [now, setNow] = useState(() => Date.now());
  // A wall-clock label has to be refreshed by a timer; it stops with the dock.
  useEffect(() => {
    if (startedAtMs === undefined) return;
    const timer = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(timer);
  }, [startedAtMs]);
  return startedAtMs === undefined ? "" : formatLiveElapsed(now - startedAtMs);
}

function DockButton(props: {
  readonly glyph: LiveGlyphName;
  readonly label: string;
  /** The short word under the circle when the full label does not fit. */
  readonly caption?: string;
  readonly onPress: () => void;
  readonly filled?: boolean;
  readonly disabled?: boolean;
}) {
  return (
    <View className="w-[72px] items-center gap-1">
      <Pressable
        accessibilityRole="button"
        accessibilityLabel={props.label}
        accessibilityState={{ disabled: props.disabled === true }}
        disabled={props.disabled}
        onPress={props.onPress}
        className={
          "size-14 items-center justify-center rounded-full active:opacity-70 " +
          (props.filled ? "bg-primary" : "bg-subtle-strong") +
          (props.disabled ? " opacity-40" : "")
        }
      >
        <LiveGlyph
          name={props.glyph}
          size={23}
          tone={props.filled ? "--color-primary-foreground" : "--color-foreground"}
        />
      </Pressable>
      <Text numberOfLines={1} className="text-xs text-foreground-muted">
        {props.caption ?? props.label}
      </Text>
    </View>
  );
}

/**
 * Status line and four controls in the thumb zone. Every control is neutral; End is the one
 * filled in ink, because ending a call loses nothing and needs no danger hue.
 */
export function LiveDock(props: {
  /** A short panel above the keyboard: only the controls (the call sheet's header shows the status). */
  readonly compact?: boolean;
  readonly glyph: LiveGlyphName;
  readonly label: string;
  readonly hint?: string;
  readonly needsYou: boolean;
  readonly startedAtMs: number | undefined;
  readonly muted: boolean;
  readonly canStop: boolean;
  readonly onMute: () => void;
  readonly onStop: () => void;
  readonly onType: () => void;
  readonly onEnd: () => void;
}) {
  const gt = useSafeGT();
  const elapsed = useLiveElapsed(props.startedAtMs);
  return (
    <View className={props.compact ? "border-t border-border-subtle px-4 pt-2" : "gap-3 border-t border-border-subtle px-4 pt-3"}>
      {props.compact ? null : <View className="min-h-6 flex-row items-center justify-center gap-2">
        {props.needsYou ? <View className="size-1.5 rounded-full bg-attention" /> : null}
        <LiveGlyph name={props.glyph} size={16} />
        <Text
          accessibilityLiveRegion="polite"
          numberOfLines={1}
          className="shrink text-[15px] font-goat-medium text-foreground"
        >
          {props.label}
        </Text>
        {elapsed ? (
          <Text
            style={{ fontVariant: ["tabular-nums"] }}
            className="text-[15px] text-foreground-muted"
          >
            {"· " + elapsed}
          </Text>
        ) : null}
      </View>}
      {props.hint && !props.compact ? (
        <Text className="text-center text-xs text-foreground-muted">{props.hint}</Text>
      ) : null}
      <View className="flex-row items-start justify-evenly">
        <DockButton
          glyph={props.muted ? "micOff" : "mic"}
          label={props.muted ? gt("Unmute") : gt("Mute")}
          onPress={props.onMute}
        />
        <DockButton
          glyph="stop"
          label={gt("Stop speaking")}
          caption={gt("Stop")}
          disabled={!props.canStop}
          onPress={props.onStop}
        />
        <DockButton glyph="keyboard" label={gt("Type")} onPress={props.onType} />
        <DockButton filled glyph="end" label={gt("End")} onPress={props.onEnd} />
      </View>
    </View>
  );
}
