import { useEvent } from "expo";
import { useVideoPlayer, VideoView, type VideoPlayer } from "expo-video";
import { useEffect, useEffectEvent, useMemo, useRef, useState } from "react";
import { Pressable, View } from "react-native";

import { AppActivityIndicator } from "./ui/AppActivityIndicator";
import { AppText } from "./ui/AppText";
import { SymbolView } from "./ui/AppSymbol";
import { VideoThumbnailImage } from "./VideoThumbnailImage";
import { useMediaActions } from "../state/mediaActions";
import { type MediaActionsSource } from "../lib/mediaActionsSource";
import { useMediaVideoPlayback } from "../lib/useMediaVideoPlayback";
import { MediaActionsMenu } from "./MediaActionsMenu";
import { createAudioPlaybackSession } from "../lib/audioSession";
import { useSafeGT } from "../i18n/safeGT";

function applyRestoredPlayback(
  player: VideoPlayer,
  restore: {
    readonly currentTime: number;
    readonly volume: number;
    readonly muted: boolean;
    readonly playbackRate: number;
  },
) {
  // Expo native players expose writable playback properties for restoring a replaced source.
  player.currentTime = restore.currentTime;
  player.volume = restore.volume;
  player.muted = restore.muted;
  player.playbackRate = restore.playbackRate;
}

function LoadedMediaVideo(props: {
  readonly uri: string;
  readonly resolvePlaybackUri?: () => Promise<string | null>;
  readonly playRequested: boolean;
  readonly paused: boolean;
  readonly visible: boolean;
  readonly onPlaybackStart?: () => void;
}) {
  const gt = useSafeGT();
  const [attempt, setAttempt] = useState(0);
  // Expo's Android player also reports completed playback as idle.
  const [loadState, setLoadState] = useState<"pending" | "complete" | "error">("pending");
  const player = useVideoPlayer(null, (player) => {
    player.staysActiveInBackground = false;
    player.bufferOptions = { preferredForwardBufferDuration: 5 };
  });
  const playback = useMemo(() => createAudioPlaybackSession(player, true), [player]);
  const { active, fullscreen, createPlayRequest, onFullscreenEnter, onFullscreenExit } =
    useMediaVideoPlayback(player, props, playback);
  const previousPlaybackRequested = useRef(false);
  const onPlaybackStart = useEffectEvent(() => props.onPlaybackStart?.());
  useEffect(() => {
    const subscription = player.addListener("playingChange", ({ isPlaying }) => {
      if (isPlaying && !active.current && !fullscreen.current) playback.pause();
      else playback.playingChanged(isPlaying);
    });
    const requested = player.addListener("playbackRequestedChange", ({ isPlaybackRequested }) => {
      const wasPlaybackRequested = previousPlaybackRequested.current;
      previousPlaybackRequested.current = isPlaybackRequested;
      if (!isPlaybackRequested) {
        if (playback.requested) playback.pause();
      } else if (!active.current && !fullscreen.current) playback.pause();
      else {
        if (!wasPlaybackRequested) onPlaybackStart();
        playback.playingChanged(true);
      }
    });
    const ended = player.addListener("playToEnd", () => playback.pause());
    const failed = player.addListener("statusChange", ({ status }) => {
      if (status === "error") playback.pause();
    });
    return () => {
      subscription.remove();
      requested.remove();
      ended.remove();
      failed.remove();
      playback.pause();
      previousPlaybackRequested.current = false;
    };
  }, [active, fullscreen, player, playback]);
  const { status } = useEvent(player, "statusChange", { status: player.status });
  const { isPlaying } = useEvent(player, "playingChange", { isPlaying: player.playing });
  const wasPlaying = useRef(props.playRequested);
  const automaticRetryUsed = useRef(false);
  const latestAtLoad = useRef(props.uri);
  const loadedUri = useRef<string | null>(null);
  const nextUri = useRef<string | null>(null);
  const pendingRestore = useRef<{
    currentTime: number;
    playing: boolean;
    volume: number;
    muted: boolean;
    playbackRate: number;
  } | null>(null);
  const rememberPlayback = useEffectEvent(() => {
    if (pendingRestore.current === null) {
      pendingRestore.current = {
        currentTime: Number.isFinite(player.currentTime) ? player.currentTime : 0,
        playing: wasPlaying.current,
        volume: Number.isFinite(player.volume) ? player.volume : 1,
        muted: player.muted,
        playbackRate:
          Number.isFinite(player.playbackRate) && player.playbackRate > 0 ? player.playbackRate : 1,
      };
    }
  });
  useEffect(() => {
    const subscription = player.addListener("playingChange", ({ isPlaying }) => {
      if (player.status !== "error" && pendingRestore.current === null)
        wasPlaying.current = isPlaying;
    });
    return () => subscription.remove();
  }, [player]);
  const loadSource = useEffectEvent(async (signal: AbortSignal) => {
    const playIfUninterrupted = createPlayRequest();
    const adoptedUri = nextUri.current;
    nextUri.current = null;
    const uri =
      adoptedUri ?? (props.resolvePlaybackUri ? await props.resolvePlaybackUri() : props.uri);
    if (signal.aborted) return;
    if (uri === null) throw new Error("Video unavailable");
    const restore = pendingRestore.current;
    playback.pause();
    previousPlaybackRequested.current = false;
    await player.replaceAsync({ uri, contentType: "progressive" });
    if (signal.aborted) return;
    loadedUri.current = uri;
    latestAtLoad.current = props.uri;
    if (restore !== null) {
      applyRestoredPlayback(player, restore);
      pendingRestore.current = null;
    }
    if (restore?.playing ?? props.playRequested) await playIfUninterrupted();
  });

  useEffect(() => {
    if (loadState !== "complete") return;
    if (status === "error") {
      rememberPlayback();
      if (!props.resolvePlaybackUri || automaticRetryUsed.current) return;
      automaticRetryUsed.current = true;
      setLoadState("pending");
      setAttempt((value) => value + 1);
    } else if (
      !isPlaying &&
      props.uri !== latestAtLoad.current &&
      props.uri !== loadedUri.current
    ) {
      rememberPlayback();
      nextUri.current = props.uri;
      setLoadState("pending");
      setAttempt((value) => value + 1);
    }
  }, [isPlaying, loadState, props.uri, props.resolvePlaybackUri, status]);

  useEffect(() => {
    const controller = new AbortController();
    // oxlint-disable-next-line react/set-state-in-effect -- Starting a native media load publishes pending before its async result.
    setLoadState("pending");
    // A renewed signature is used on Retry, not as a reason to reset the native player.
    void loadSource(controller.signal).then(
      () => {
        if (!controller.signal.aborted) setLoadState("complete");
      },
      () => {
        if (!controller.signal.aborted) setLoadState("error");
      },
    );
    return () => controller.abort();
    // oxlint-disable-next-line react/exhaustive-effect-dependencies -- A play request or Retry (attempt) reloads the source into the same player.
  }, [player, props.playRequested, attempt]);

  return (
    <View collapsable={false} style={{ flex: 1 }}>
      <VideoView
        player={player}
        style={{ width: "100%", height: "100%" }}
        surfaceType="textureView"
        nativeControls
        contentFit="contain"
        fullscreenOptions={{ enable: true }}
        onFullscreenEnter={onFullscreenEnter}
        onFullscreenExit={onFullscreenExit}
        allowsPictureInPicture={false}
      />
      {loadState === "error" || (loadState === "complete" && status === "error") ? (
        <View className="absolute inset-0 items-center justify-center gap-2 bg-black px-4">
          <AppText className="text-center text-sm text-white/80">{gt("Video unavailable")}</AppText>
          <Pressable
            accessibilityRole="button"
            accessibilityLabel={gt("Retry video")}
            onPress={() => {
              rememberPlayback();
              setLoadState("pending");
              setAttempt((value) => value + 1);
            }}
            className="min-h-11 justify-center px-4"
          >
            <AppText className="text-sm text-white">{gt("Retry")}</AppText>
          </Pressable>
        </View>
      ) : loadState === "pending" || status === "loading" ? (
        <View pointerEvents="none" className="absolute inset-0 items-center justify-center">
          <AppActivityIndicator color="#ffffff" accessibilityLabel={gt("Loading video")} />
        </View>
      ) : null}
    </View>
  );
}

const MIN_INLINE_VIDEO_ASPECT_RATIO = 9 / 16;
const MAX_INLINE_VIDEO_ASPECT_RATIO = 16 / 9;
const DEFAULT_INLINE_VIDEO_ASPECT_RATIO = 16 / 9;
const MAX_INLINE_VIDEO_WIDTH = 480;
const MAX_INLINE_VIDEO_HEIGHT = 360;

export function clampVideoAspectRatio(ratio: number | null | undefined): number {
  if (ratio === null || ratio === undefined || !Number.isFinite(ratio) || ratio <= 0) {
    return DEFAULT_INLINE_VIDEO_ASPECT_RATIO;
  }
  return Math.min(MAX_INLINE_VIDEO_ASPECT_RATIO, Math.max(MIN_INLINE_VIDEO_ASPECT_RATIO, ratio));
}

export function resolveInlineVideoMaxWidth(aspectRatio: number): number {
  return Math.min(MAX_INLINE_VIDEO_WIDTH, Math.round(MAX_INLINE_VIDEO_HEIGHT * aspectRatio));
}

interface MediaVideoPlayerProps {
  readonly uri: string | null;
  readonly resolvePlaybackUri?: () => Promise<string | null>;
  readonly name: string;
  readonly thumbnailKey: string;
  readonly thumbnailVisible?: boolean;
  readonly visible?: boolean;
  readonly unavailable?: boolean;
  readonly onRetry?: () => void;
  readonly expanded?: boolean;
  readonly autoPlay?: boolean;
  readonly paused?: boolean;
  readonly onPlaybackStart?: () => void;
  readonly actionsSource?: MediaActionsSource;
}

function MediaVideoPlayerContent(props: MediaVideoPlayerProps) {
  const gt = useSafeGT();
  const mediaActions = useMediaActions(props.actionsSource);
  const [playbackUri, setPlaybackUri] = useState<string | null>(props.expanded ? props.uri : null);
  const [inlineAspectRatio, setInlineAspectRatio] = useState(DEFAULT_INLINE_VIDEO_ASPECT_RATIO);
  // Keep an opened player mounted while signing or reconnecting temporarily has no usable URL.
  if (playbackUri === null && props.expanded && props.uri !== null) setPlaybackUri(props.uri);

  return (
    <View
      collapsable={false}
      className="overflow-hidden rounded-[10px] bg-black"
      style={
        props.expanded
          ? { flex: 1 }
          : {
              width: "100%",
              maxWidth: resolveInlineVideoMaxWidth(inlineAspectRatio),
              aspectRatio: inlineAspectRatio,
            }
      }
    >
      {playbackUri ? (
        <LoadedMediaVideo
          uri={props.uri ?? playbackUri}
          resolvePlaybackUri={props.resolvePlaybackUri}
          playRequested={!props.expanded || props.autoPlay === true}
          paused={(props.paused ?? false) || mediaActions.sharing}
          visible={props.visible ?? true}
          onPlaybackStart={props.onPlaybackStart}
        />
      ) : (
        <View className="flex-1">
          <MediaActionsMenu media={mediaActions} inModal={props.expanded} style={{ flex: 1 }}>
            <Pressable
              accessibilityRole="button"
              accessibilityLabel={gt("Play {name}", { name: props.name })}
              accessibilityHint={
                mediaActions.actions.length > 0
                  ? gt("Touch and hold for media actions")
                  : undefined
              }
              accessibilityState={{ disabled: props.uri === null || props.unavailable === true }}
              // Stays pressable so the long-press menu still opens on a failed or unsigned tile.
              onPress={() => {
                if (props.uri !== null && !props.unavailable) {
                  props.onPlaybackStart?.();
                  setPlaybackUri(props.uri);
                }
              }}
              className={
                props.unavailable && props.onRetry
                  ? "flex-1 items-center justify-center px-4 pb-12"
                  : "flex-1 items-center justify-center px-4"
              }
            >
              {!props.unavailable ? (
                <VideoThumbnailImage
                  cacheKey={props.thumbnailKey}
                  source={props.thumbnailVisible === false ? null : props.uri}
                  contentFit="contain"
                  onAspectRatio={(ratio) => setInlineAspectRatio(clampVideoAspectRatio(ratio))}
                />
              ) : null}
              {props.unavailable ? (
                <AppText className="text-center text-sm text-white/80">
                  {gt("Video unavailable")}
                </AppText>
              ) : props.uri === null ? (
                <AppActivityIndicator color="#ffffff" accessibilityLabel={gt("Loading video")} />
              ) : (
                <View className="size-12 items-center justify-center rounded-full bg-black/60">
                  <SymbolView name="play" size={28} tintColor="#ffffff" type="monochrome" />
                </View>
              )}
              {props.uri !== null && !props.unavailable ? (
                <AppText
                  className="absolute right-2 bottom-2 max-w-[75%] rounded bg-black/60 px-2 py-1 text-right text-xs text-white"
                  numberOfLines={1}
                >
                  {props.name}
                </AppText>
              ) : null}
            </Pressable>
          </MediaActionsMenu>
          {props.unavailable && props.onRetry ? (
            <View className="absolute inset-x-0 bottom-3 items-center">
              <Pressable
                accessibilityRole="button"
                accessibilityLabel={gt("Retry video")}
                onPress={() => props.onRetry?.()}
                className="min-h-11 justify-center px-4"
              >
                <AppText className="text-sm text-white">{gt("Retry")}</AppText>
              </Pressable>
            </View>
          ) : null}
        </View>
      )}
    </View>
  );
}

export function MediaVideoPlayer(props: MediaVideoPlayerProps) {
  return <MediaVideoPlayerContent key={props.thumbnailKey} {...props} />;
}
