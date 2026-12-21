import { useEffect, useState, type ComponentProps } from "react";
import { AccessibilityInfo, Pressable, View } from "react-native";
import Animated, {
  cancelAnimation,
  FadeIn,
  ReduceMotion,
  useAnimatedStyle,
  useSharedValue,
  withRepeat,
  withSequence,
  withTiming,
} from "react-native-reanimated";
import type { AssetResource, EnvironmentId, ThreadId, TurnItemId } from "@goat2/contracts";
import type { Goat2PenConnectionTarget } from "@goat2/client-runtime/connection";
import {
  formatMediaDimensions,
  formatMediaDuration,
  mediaAspect,
  type MediaGenCardData,
} from "@goat2/client";
import { AppText as Text } from "../../components/ui/AppText";
import { useSafeGT } from "../../i18n/safeGT";
import { useOptionalScreenActive as useScreenActive } from "../../lib/routeFocusContext";
import { ThreadMarkdownImage } from "../threads/ThreadMarkdownImage";
import { ThreadMarkdownVideo } from "../threads/ThreadMarkdownVideo";
import { openMobileMediaStudio, updateMobileMediaStudioDraft } from "./events";
import { fetchMobileMediaLibrary } from "./api";
import { useEnvironments } from "../../state/environments";
import { isGoat2PenTarget } from "../settings/SettingsRouteScreen.logic";
import { formatMobileMediaModelLabel, sanitizeMobileMediaError } from "./displayFormat";
import { MEDIA_STUDIO_MOTION, mediaTimingConfig } from "./motion";

export interface MobileMediaGenCardProps {
  readonly environmentId: EnvironmentId;
  readonly threadId: ThreadId;
  readonly itemId: TurnItemId;
  readonly index: number;
  readonly label: string;
  readonly data: MediaGenCardData;
  readonly onPressPreview?: ComponentProps<typeof ThreadMarkdownImage>["onPressPreview"];
  readonly onPlaybackStart?: (() => void) | undefined;
}

type VideoAssetResource = Extract<AssetResource, { readonly _tag: "attachment" | "media-file" }>;

function resolveVideoResource(props: MobileMediaGenCardProps): VideoAssetResource | null {
  const { data, threadId } = props;
  if (data.status !== "completed" || data.kind !== "video") return null;
  if (data.attachmentId) {
    return { _tag: "attachment", attachmentId: data.attachmentId };
  }
  if (data.savedPath) {
    return { _tag: "media-file", threadId, path: data.savedPath };
  }
  return null;
}

type ImageAssetResource = ComponentProps<typeof ThreadMarkdownImage>["resource"];

function resolveImageResource(props: MobileMediaGenCardProps): ImageAssetResource | null {
  const { data, threadId, itemId, index } = props;
  if (data.status !== "completed" || data.kind !== "image") return null;
  if (data.attachmentId) {
    return { _tag: "attachment", attachmentId: data.attachmentId };
  }
  return { _tag: "tool-output-image", threadId, itemId, index };
}

const noopPreview: ComponentProps<typeof ThreadMarkdownImage>["onPressPreview"] = () => {};

function CardRunningPlaceholder({
  heading,
  aspectRatio,
}: {
  readonly heading: string;
  readonly aspectRatio: number;
}) {
  const [reduceMotion, setReduceMotion] = useState(true);
  const pulse = useSharedValue<number>(MEDIA_STUDIO_MOTION.shimmerMinOpacity);

  useEffect(() => {
    let active = true;
    const query = AccessibilityInfo?.isReduceMotionEnabled;
    if (typeof query === "function") {
      void query().then(
        (enabled) => {
          if (active) setReduceMotion(Boolean(enabled));
        },
        () => {
          if (active) setReduceMotion(false);
        },
      );
    }
    const sub = AccessibilityInfo?.addEventListener?.("reduceMotionChanged", (enabled) => {
      if (active) setReduceMotion(Boolean(enabled));
    });
    return () => {
      active = false;
      sub?.remove?.();
    };
  }, []);

  const screenActive = useScreenActive();
  const shouldAnimate = screenActive && !reduceMotion;

  useEffect(() => {
    if (!shouldAnimate) {
      cancelAnimation(pulse);
      pulse.set(MEDIA_STUDIO_MOTION.shimmerMinOpacity);
      return;
    }
    const timing = mediaTimingConfig(MEDIA_STUDIO_MOTION.shimmerHalfCycleMs);
    pulse.set(
      withRepeat(
        withSequence(
          withTiming(MEDIA_STUDIO_MOTION.shimmerMaxOpacity, timing),
          withTiming(MEDIA_STUDIO_MOTION.shimmerMinOpacity, timing),
        ),
        -1,
        false,
      ),
    );
    return () => {
      cancelAnimation(pulse);
    };
  }, [pulse, shouldAnimate]);

  const shimmerStyle = useAnimatedStyle(() => ({
    opacity: pulse.value,
  }));

  return (
    <View
      className="w-full justify-end overflow-hidden bg-card-alt px-3.5 py-3"
      style={{ aspectRatio: Math.max(0.75, Math.min(2, aspectRatio)) }}
    >
      <Animated.View pointerEvents="none" className="absolute inset-0 bg-card" style={shimmerStyle} />
      <Text className="font-sans text-xs text-foreground-muted">{heading}</Text>
    </View>
  );
}

export function MobileMediaGenCard(props: MobileMediaGenCardProps) {
  const gt = useSafeGT();
  const { data, environmentId, threadId } = props;
  const { environments } = useEnvironments();

  const videoResource = resolveVideoResource(props);
  const imageResource = resolveImageResource(props);
  const providerLabel = formatMobileMediaModelLabel(data.provider, data.model);
  const dimsLabel = formatMediaDimensions(data.width, data.height);
  const durationLabel = formatMediaDuration(data.durationMs);
  const effectivePath = data.savedPath ?? data.blobPath;
  const cardAspect = data.aspectRatio ? mediaAspect(data.aspectRatio) : 16 / 9;

  const heading =
    data.status === "failed"
      ? gt("Generation failed")
      : data.status === "interrupted"
        ? gt("Generation interrupted")
        : data.status === "running"
          ? data.kind === "video"
            ? gt("Generating video…")
            : data.operation === "edit_image"
              ? gt("Editing image…")
              : gt("Generating image…")
          : data.kind === "video"
            ? gt("Generated video")
            : data.operation === "edit_image"
              ? gt("Edited image")
              : gt("Generated image");

  async function openFromCard(intent: "edit" | "reuse") {
    const environment = environments.find((entry) => entry.environmentId === environmentId);
    let item;
    if (intent === "edit" && data.attachmentId && environment && isGoat2PenTarget(environment)) {
      try {
        const page = await fetchMobileMediaLibrary(
          environment.entry.target as Goat2PenConnectionTarget,
          { attachmentId: data.attachmentId, threadId },
        );
        item = page.items[0];
      } catch {
        // A missing library item still permits a prompt-only draft.
      }
    }
    updateMobileMediaStudioDraft(environmentId, (draft) => ({ ...draft, references: [], maskPath: null }));
    openMobileMediaStudio({
      environmentId,
      ...(item ? { item, intent } : {}),
      ...(data.prompt ? { prompt: data.prompt } : {}),
      ...(data.model ? { model: data.model } : {}),
      ...(data.aspectRatio ? { aspectRatio: data.aspectRatio } : {}),
      mode: item && intent === "edit" ? "edit" : data.kind === "video" ? "video" : "image",
    });
  }

  return (
    <View
      testID={`mobile-media-gen-card-${data.kind}`}
      className="mb-2 w-full overflow-hidden rounded-[16px] border border-border bg-card"
    >
      <View className="flex-row items-center justify-between gap-2 border-b border-border-subtle px-3 py-2">
        <Text className="flex-1 font-goat-semibold text-xs text-foreground" numberOfLines={1}>
          {heading}
        </Text>
        {providerLabel ? (
          <View className="rounded-md border border-border-subtle bg-card-alt px-1.5 py-0.5">
            <Text className="font-sans text-xs text-foreground-muted" numberOfLines={1}>
              {providerLabel}
            </Text>
          </View>
        ) : null}
      </View>

      {data.status === "running" ? (
        <CardRunningPlaceholder heading={heading} aspectRatio={cardAspect} />
      ) : data.status === "failed" || data.status === "interrupted" ? (
        <View className="bg-card-alt px-3 py-3">
          <Text className="font-sans text-xs text-foreground">
            {sanitizeMobileMediaError(data.errorMessage, heading, gt)}
          </Text>
        </View>
      ) : videoResource ? (
        <Animated.View
          entering={FadeIn.duration(MEDIA_STUDIO_MOTION.crossfadeMs).reduceMotion(ReduceMotion.System)}
          className="bg-card-alt p-2"
        >
          <ThreadMarkdownVideo
            environmentId={environmentId}
            source={{
              type: "media",
              mimeType: data.mimeType ?? "video/mp4",
              environmentId,
              resource: videoResource,
              name: effectivePath ?? props.label,
            }}
            onPlaybackStart={props.onPlaybackStart}
          />
        </Animated.View>
      ) : imageResource ? (
        <Animated.View
          entering={FadeIn.duration(MEDIA_STUDIO_MOTION.crossfadeMs).reduceMotion(ReduceMotion.System)}
          className="bg-card-alt p-2"
        >
          <ThreadMarkdownImage
            environmentId={environmentId}
            resource={imageResource}
            alt={data.prompt ?? props.label}
            onPressPreview={props.onPressPreview ?? noopPreview}
          />
        </Animated.View>
      ) : null}

      <View className="gap-2 px-3 py-2.5">
        <View className="flex-row flex-wrap gap-1.5">
          {dimsLabel ? (
            <View className="rounded-md border border-border-subtle bg-card-alt px-1.5 py-0.5">
              <Text className="font-mono text-xs text-foreground-muted">{dimsLabel}</Text>
            </View>
          ) : null}
          {durationLabel ? (
            <View className="rounded-md border border-border-subtle bg-card-alt px-1.5 py-0.5">
              <Text className="font-mono text-xs text-foreground-muted">{durationLabel}</Text>
            </View>
          ) : null}
          {data.aspectRatio ? (
            <View className="rounded-md border border-border-subtle bg-card-alt px-1.5 py-0.5">
              <Text className="font-mono text-xs text-foreground-muted">{data.aspectRatio}</Text>
            </View>
          ) : null}
          {data.referenceCount > 0 ? (
            <View className="rounded-md border border-border-subtle bg-card-alt px-1.5 py-0.5">
              <Text className="font-sans text-xs text-foreground-muted">
                {gt("{count} refs", { count: data.referenceCount })}
              </Text>
            </View>
          ) : null}
          {data.keyframeCount > 0 ? (
            <View className="rounded-md border border-border-subtle bg-card-alt px-1.5 py-0.5">
              <Text className="font-sans text-xs text-foreground-muted">
                {gt("{count} keyframes", { count: data.keyframeCount })}
              </Text>
            </View>
          ) : null}
          {data.hasAudio ? (
            <View className="rounded-md border border-border-subtle bg-card-alt px-1.5 py-0.5">
              <Text className="font-sans text-xs text-foreground-muted">{gt("Audio")}</Text>
            </View>
          ) : null}
          {data.transparentBackground ? (
            <View className="rounded-md border border-border-subtle bg-card-alt px-1.5 py-0.5">
              <Text className="font-sans text-xs text-foreground-muted">{gt("Alpha")}</Text>
            </View>
          ) : null}
        </View>

        {data.prompt ? (
          <Text className="font-sans text-xs leading-4 text-foreground" numberOfLines={3}>
            {data.prompt}
          </Text>
        ) : null}

        <View className="flex-row flex-wrap gap-1.5 pt-0.5">
          <Pressable
            accessibilityRole="button"
            hitSlop={6}
            onPress={() => {
              void openFromCard("reuse");
            }}
            className="rounded-lg border border-border bg-card-alt px-3 py-2 active:opacity-70"
          >
            <Text className="font-sans text-xs text-foreground">{gt("Reuse")}</Text>
          </Pressable>
          {data.status === "completed" ? (
            <Pressable
              accessibilityRole="button"
              hitSlop={6}
              onPress={() => {
                void openFromCard("edit");
              }}
              className="rounded-lg border border-border bg-card-alt px-3 py-2 active:opacity-70"
            >
              <Text className="font-sans text-xs text-foreground">{gt("Edit")}</Text>
            </Pressable>
          ) : null}
        </View>
      </View>
    </View>
  );
}
