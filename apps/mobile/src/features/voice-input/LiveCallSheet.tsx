import type { LiveActivity, LiveTimelineItem } from "@goat2/client/live-transcript";
import { useState } from "react";
import { Pressable, ScrollView, Text, useWindowDimensions, View } from "react-native";
import { Gesture, GestureDetector } from "react-native-gesture-handler";
import { useKeyboardState } from "react-native-keyboard-controller";
import { runOnJS, type SharedValue } from "react-native-reanimated";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { useSafeGT } from "../../i18n/safeGT";
import {
  deriveLiveSheetPresentation,
  LIVE_PANEL_CONTROLS_MIN_HEIGHT,
  LIVE_PANEL_STATIC_SCROLL_HEIGHT,
} from "../../lib/adaptive-viewport";
import { useAdaptiveViewport, useWindowDetailFrame } from "../../native/adaptive-layout-context";
import type { LiveErrorCause, LiveTarget } from "../../state/liveCall";
import { liveNow } from "../../state/liveTimeline";
import { formatLiveElapsed, LiveDock } from "./LiveDock";
import {
  LiveGlyph,
  LivePresenceOrb,
  type LiveGlyphName,
  type LiveVisualState,
} from "./LivePresenceOrb";
import { LiveThreadPreviewSheet } from "./LiveThreadPreviewSheet";
import { LiveTranscriptList } from "./LiveTranscriptList";

export type LiveSheetMode = "consent" | "error" | "call" | "ended";
type Recovery = "retry" | "reconnect" | "settings" | "close";

/** What happened, and the one step that helps. The raw host message is never the headline. */
function useErrorCopy(cause: LiveErrorCause | undefined): { message: string; recovery: Recovery } {
  const gt = useSafeGT();
  switch (cause) {
    case "mic_denied":
      return { message: gt("Microphone access is off."), recovery: "settings" };
    case "mic_busy":
      return { message: gt("The microphone is in use somewhere else."), recovery: "retry" };
    case "host_offline":
      return { message: gt("Can't reach this computer."), recovery: "retry" };
    case "disconnected":
      return {
        message: gt("The call dropped. Your conversation is still here."),
        recovery: "reconnect",
      };
    case "limit":
      return { message: gt("The call reached its time limit and ended."), recovery: "retry" };
    case "host_outdated":
      return { message: gt("That computer needs a GOAT update to use Live."), recovery: "close" };
    case "not_allowed":
      return {
        message: gt("This phone isn't allowed to use voice on that computer."),
        recovery: "close",
      };
    case "setup_needed":
      return {
        message: gt(
          "No Live Voice provider is configured on this computer. Add an API key (ElevenLabs, OpenAI, Gemini, or Grok) or install a local speech model in Settings.",
        ),
        recovery: "close",
      };
    default:
      return { message: gt("Couldn't start the call."), recovery: "retry" };
  }
}

function HeaderButton(props: {
  readonly glyph: LiveGlyphName;
  readonly label: string;
  readonly onPress: () => void;
}) {
  return (
    <Pressable
      accessibilityRole="button"
      accessibilityLabel={props.label}
      onPress={props.onPress}
      className="size-11 items-center justify-center rounded-full active:opacity-70"
    >
      <LiveGlyph name={props.glyph} size={22} />
    </Pressable>
  );
}

function Action(props: {
  readonly label: string;
  readonly onPress: () => void;
  readonly primary?: boolean;
}) {
  return (
    <Pressable
      accessibilityRole="button"
      onPress={props.onPress}
      className={
        "h-14 justify-center rounded-full px-6 active:opacity-70 " +
        (props.primary ? "bg-primary" : "bg-subtle-strong")
      }
    >
      <Text
        className={
          "text-base font-goat-medium " +
          (props.primary ? "text-primary-foreground" : "text-foreground")
        }
      >
        {props.label}
      </Text>
    </Pressable>
  );
}

/**
 * The expanded call. The words get the space: a header, the transcript, and a dock in the thumb
 * zone. Chrome is neutral; hue appears only on the needs-you dot and on an error.
 *
 * On a phone it covers the window. On a tablet, an unfolded foldable or a spanned dual-screen
 * window it is a non-modal panel at the trailing edge of the selected detail, on one side of any
 * fold, so the list and the thread stay usable while talking.
 */
export function LiveCallSheet(props: {
  readonly mode: LiveSheetMode;
  readonly target: LiveTarget;
  readonly computer: string | null;
  readonly items: readonly LiveTimelineItem[];
  readonly state: LiveVisualState;
  readonly status: { readonly glyph: LiveGlyphName; readonly label: string };
  readonly needsYou: boolean;
  readonly errorCause?: LiveErrorCause;
  readonly startedAtMs?: number;
  readonly endedAtMs?: number;
  readonly muted: boolean;
  readonly speaker: boolean;
  readonly level: SharedValue<number>;
  readonly animate: boolean;
  readonly onCollapse: () => void;
  readonly onStart: () => void;
  readonly onOpenSettings: () => void;
  readonly onMute: () => void;
  readonly onSpeaker: () => void;
  readonly onStop: () => void;
  readonly onType: () => void;
  readonly onEnd: () => void;
  readonly onClose: () => void;
  readonly onOpenThread: (target: LiveTarget) => void;
  readonly onDecide?: (requestId: string, approve: boolean) => void;
}) {
  const gt = useSafeGT();
  const insets = useSafeAreaInsets();
  const { height } = useWindowDimensions();
  const viewport = useAdaptiveViewport();
  const detail = useWindowDetailFrame();
  // The panel ends above a soft keyboard (typing in the thread beside it) so its dock stays reachable.
  const keyboardHeight = useKeyboardState((keyboard) => (keyboard.isVisible ? keyboard.height : 0));
  const presentation = viewport ? deriveLiveSheetPresentation({ viewport, detail, keyboardHeight }) : null;
  const panel = presentation?.kind === "panel" ? presentation : null;
  // A short window with the keyboard up: the header and the controls keep the room, the words wait.
  const tight = panel !== null && panel.height < LIVE_PANEL_CONTROLS_MIN_HEIGHT;
  // The consent, error and ended steps put their words and (possibly wrapped) actions in a scroll
  // whenever a panel is short enough to clip them, not only below the call controls' minimum.
  const scrolls = tight || (panel !== null && props.mode !== "call" && panel.height < LIVE_PANEL_STATIC_SCROLL_HEIGHT);
  const { mode, target, items } = props;
  const [preview, setPreview] = useState<LiveTarget | null>(null);
  const error = useErrorCopy(props.errorCause);
  const compact = (panel ? panel.height : height - insets.top - insets.bottom) < 540;
  const collapse = props.onCollapse;
  // oxlint-disable-next-line react/capitalized-calls -- Gesture Handler builder.
  const swipe = Gesture.Pan()
    .activeOffsetY(12)
    .onEnd((event) => {
      if (event.translationY > 72 || event.velocityY > 650) runOnJS(collapse)();
    });
  const second = [props.computer, target.botId ? null : gt("Sent to the thread")]
    .filter((part) => part)
    .join(" · ");
  const open = (to: NonNullable<LiveActivity["target"]>) =>
    setPreview({
      environmentId: target.environmentId,
      threadId: to.threadId as LiveTarget["threadId"],
      title: to.title,
    });
  const transcript = (
    <LiveTranscriptList
      items={items}
      now={liveNow}
      onOpen={open}
      onDecide={mode === "call" ? props.onDecide : undefined}
      empty={
        mode === "call" ? (
          <View className="flex-1 items-center justify-center gap-3 px-6">
            {compact ? null : (
              <LivePresenceOrb size={96} state={props.state} level={props.level} animate={props.animate} />
            )}
            <Text className="text-base font-goat-medium text-foreground">{gt("Say something")}</Text>
            <Text className="text-center text-sm leading-5 text-foreground-muted">
              {gt("What threads are running right now?")}
            </Text>
            <Text className="text-center text-sm leading-5 text-foreground-muted">
              {gt("How far along is this thread?")}
            </Text>
          </View>
        ) : null
      }
    />
  );
  const disclosure = (
    <Text
      lineBreakStrategyIOS="hangul-word"
      style={{ textAlign: "left" }}
      className="text-base leading-6 text-foreground-muted"
    >
      {target.botId
        ? gt(
            "Live voice shares recent chat context with the voice provider. Your speech may be sent directly to this chat.",
          )
        : gt(
            "On this computer, voice follows the thread you open. Recent messages go to the voice provider. Speech can be sent as chat messages.",
          )}
    </Text>
  );
  const dock = (
    <LiveDock
      compact={tight}
      glyph={props.status.glyph}
      label={props.status.label}
      hint={props.state === "muted" ? gt("Turn the mic on to talk.") : undefined}
      needsYou={props.needsYou}
      startedAtMs={props.startedAtMs}
      muted={props.muted}
      canStop={props.state === "speaking"}
      onMute={props.onMute}
      onStop={props.onStop}
      onType={props.onType}
      onEnd={props.onEnd}
    />
  );
  const staticDock = (
    <View className="gap-3 border-t border-border-subtle px-4 pt-3">
      {mode === "error" ? (
        <View className="flex-row items-center justify-center gap-2 px-2">
          <LiveGlyph name="alert" size={18} tone="--color-danger-foreground" />
          <Text accessibilityRole="alert" className="shrink text-[15px] text-danger-foreground">
            {error.message}
          </Text>
        </View>
      ) : mode === "ended" ? (
        <Text className="text-center text-[15px] text-foreground-muted">
          {gt("Call ended · {elapsed}", {
            elapsed: formatLiveElapsed((props.endedAtMs ?? 0) - (props.startedAtMs ?? 0)),
          })}
        </Text>
      ) : null}
      <View className="flex-row flex-wrap items-center justify-center gap-3">
        {mode === "consent" ? (
          <Action primary label={gt("Start call")} onPress={props.onStart} />
        ) : mode === "ended" ? (
          <Action primary label={gt("Call again")} onPress={props.onStart} />
        ) : error.recovery === "settings" ? (
          <>
            <Action primary label={gt("Open Settings")} onPress={props.onOpenSettings} />
            <Action label={gt("Try again")} onPress={props.onStart} />
          </>
        ) : error.recovery === "close" ? null : (
          <Action
            primary
            label={error.recovery === "reconnect" ? gt("Reconnect") : gt("Try again")}
            onPress={props.onStart}
          />
        )}
        <Action label={gt("Close")} onPress={props.onClose} />
      </View>
    </View>
  );
  return (
    <View
      testID={panel ? "live-call-panel" : "live-call-sheet"}
      className={
        panel
          ? "absolute overflow-hidden rounded-3xl border border-border bg-screen shadow-md"
          : "absolute inset-0 bg-screen"
      }
      accessibilityViewIsModal={panel === null}
      onAccessibilityEscape={mode === "ended" ? props.onClose : collapse}
      style={
        panel
          ? { left: panel.x, top: panel.y, width: panel.width, height: panel.height, paddingTop: 4, paddingBottom: tight ? 4 : 12 }
          : {
              paddingTop: insets.top,
              paddingBottom: insets.bottom + 12,
              paddingLeft: insets.left,
              paddingRight: insets.right,
            }
      }
    >
      <GestureDetector gesture={swipe}>
        <View className="h-[52px] flex-row items-center gap-1 px-2">
          {mode === "ended" ? (
            <View className="size-11" />
          ) : (
            <HeaderButton glyph="down" label={gt("Minimize call")} onPress={collapse} />
          )}
          <View className="min-w-0 flex-1">
            <Text numberOfLines={1} className="text-base font-goat-medium text-foreground">
              {target.title}
            </Text>
            {tight && mode === "call" ? (
              <Text accessibilityLiveRegion="polite" numberOfLines={1} className="text-xs text-foreground-muted">
                {props.status.label}
              </Text>
            ) : second ? (
              <Text numberOfLines={1} className="text-xs text-foreground-muted">
                {second}
              </Text>
            ) : null}
          </View>
          {mode === "call" ? (
            <HeaderButton
              glyph={props.speaker ? "volume" : "volumeOff"}
              label={props.speaker ? gt("Silence replies") : gt("Speak replies")}
              onPress={props.onSpeaker}
            />
          ) : (
            <View className="size-11" />
          )}
        </View>
      </GestureDetector>
      {scrolls ? (
        // Above a keyboard in a short window: the disclosure, the words and every action stay
        // reachable by scrolling instead of being clipped by the panel. Taps reach the controls
        // while the keyboard stays up (one tap mutes or ends the call).
        <ScrollView
          testID="live-call-tight-scroll"
          className="flex-1"
          keyboardShouldPersistTaps="handled"
          contentContainerClassName="grow justify-end gap-3 pt-1"
        >
          {mode === "consent" ? <View className="px-6">{disclosure}</View> : null}
          {mode === "call" ? dock : staticDock}
        </ScrollView>
      ) : mode === "consent" ? (
        <View className="flex-1 items-center justify-center gap-5 px-6">
          {compact ? null : (
            <LivePresenceOrb size={96} state="consent" level={props.level} animate={false} />
          )}
          {disclosure}
        </View>
      ) : (
        transcript
      )}
      {scrolls ? null : mode === "call" ? dock : staticDock}
      {preview ? (
        <LiveThreadPreviewSheet
          target={preview}
          computer={props.computer}
          onClose={() => setPreview(null)}
          onOpen={() => {
            setPreview(null);
            props.onOpenThread(preview);
          }}
        />
      ) : null}
    </View>
  );
}
