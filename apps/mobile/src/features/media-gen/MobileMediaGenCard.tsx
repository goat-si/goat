import { useState, type ComponentProps } from "react";
import { ActivityIndicator, Pressable, View } from "react-native";
import * as Clipboard from "expo-clipboard";
import type { AssetResource, EnvironmentId, ThreadId, TurnItemId } from "@goat/contracts";
import {
  formatMediaDimensions,
  formatMediaDuration,
  formatMediaProviderLabel,
  type MediaGenCardData,
} from "@goat2/client";
import { AppText as Text } from "../../components/ui/AppText";
import { useSafeGT } from "../../i18n/safeGT";
import { ThreadMarkdownImage } from "../threads/ThreadMarkdownImage";
import { ThreadMarkdownVideo } from "../threads/ThreadMarkdownVideo";
import { openMobileMediaGenStudio } from "./events";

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

export function MobileMediaGenCard(props: MobileMediaGenCardProps) {
  const gt = useSafeGT();
  const { data, environmentId, threadId } = props;
  const [copied, setCopied] = useState(false);

  const videoResource = resolveVideoResource(props);
  const imageResource = resolveImageResource(props);
  const providerLabel = formatMediaProviderLabel(data.provider, data.model);
  const dimsLabel = formatMediaDimensions(data.width, data.height);
  const durationLabel = formatMediaDuration(data.durationMs);
  const effectivePath = data.savedPath ?? data.blobPath;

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

  async function handleCopyPath() {
    if (!effectivePath) return;
    await Clipboard.setStringAsync(effectivePath);
    setCopied(true);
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
            <Text className="font-mono text-xs text-foreground-muted" numberOfLines={1}>
              {providerLabel}
            </Text>
          </View>
        ) : null}
      </View>

      {data.status === "running" ? (
        <View className="h-36 items-center justify-center gap-2 bg-card-alt px-4">
          <ActivityIndicator size="small" />
          <Text className="font-sans text-xs text-foreground-muted">{heading}</Text>
        </View>
      ) : data.status === "failed" ? (
        <View className="bg-card-alt px-3 py-3">
          <Text className="font-sans text-xs text-danger-foreground">
            {data.errorMessage ?? gt("Generation failed")}
          </Text>
        </View>
      ) : videoResource ? (
        <View className="bg-card-alt p-2">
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
        </View>
      ) : imageResource ? (
        <View className="bg-card-alt p-2">
          <ThreadMarkdownImage
            environmentId={environmentId}
            resource={imageResource}
            alt={data.prompt ?? props.label}
            onPressPreview={props.onPressPreview ?? noopPreview}
          />
        </View>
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

        {effectivePath ? (
          <Text className="font-mono text-xs text-foreground-muted" numberOfLines={1} selectable>
            {effectivePath}
          </Text>
        ) : null}

        <View className="flex-row flex-wrap gap-1.5 pt-0.5">
          {effectivePath ? (
            <Pressable
              accessibilityRole="button"
              onPress={() => void handleCopyPath()}
              className="rounded-lg border border-border bg-card-alt px-2.5 py-1.5 active:opacity-70"
            >
              <Text className="font-sans text-xs text-foreground">
                {copied ? gt("Copied") : gt("Copy path")}
              </Text>
            </Pressable>
          ) : null}
          <Pressable
            accessibilityRole="button"
            onPress={() =>
              openMobileMediaGenStudio({
                environmentId,
                threadId,
                operation: data.operation,
                prompt: data.prompt,
                model: data.model,
                aspectRatio: data.aspectRatio,
                resolution: data.resolution,
              })
            }
            className="rounded-lg border border-border bg-card-alt px-2.5 py-1.5 active:opacity-70"
          >
            <Text className="font-sans text-xs text-foreground">{gt("Re-roll")}</Text>
          </Pressable>
          {data.status === "completed" ? (
            <Pressable
              accessibilityRole="button"
              onPress={() =>
                openMobileMediaGenStudio({
                  environmentId,
                  threadId,
                  operation: data.kind === "video" ? "generate_video" : "edit_image",
                  prompt: data.prompt,
                  model: data.model,
                  aspectRatio: data.aspectRatio,
                  resolution: data.resolution,
                  referenceImage: effectivePath,
                })
              }
              className="rounded-lg border border-border bg-card-alt px-2.5 py-1.5 active:opacity-70"
            >
              <Text className="font-sans text-xs text-foreground">{gt("Edit")}</Text>
            </Pressable>
          ) : null}
        </View>
      </View>
    </View>
  );
}
