import { rememberDraftImage } from "../lib/sentImageHandoff";
import { FilePreviewGallery, useFilePreviewGallery } from "./FilePreviewGallery";
import { composerImageGallery } from "../lib/composerImageGallery";
import { LEGACY_COMPOSER_PREVIEW_DIRECTORY } from "@goat2/contracts/legacyT3Names";
import { SymbolView } from "./ui/AppSymbol";
import {
  classifyAudioDelivery,
  classifyVideoDelivery,
  type AudioInputCapabilitiesLike,
  type VideoInputCapabilitiesLike,
} from "@goat2/client";
import { audioMimeType } from "@goat2/client/audio-mime";
import { imageMimeType } from "@goat2/client/image-mime";
import { videoMimeType } from "@goat2/client/video-mime";
import { useEffect, useMemo, useState } from "react";
import { Image, Pressable, ScrollView, View } from "react-native";

import { AppText as Text } from "./ui/AppText";
import { useSafeGT } from "../i18n/safeGT";
import { PierreEntryIcon } from "./PierreEntryIcon";
import {
  composerAttachmentInlineUri,
  isFileBackedComposerAttachment,
  type DraftComposerAttachment,
  type DraftComposerFileAttachment,
  type DraftComposerImageAttachment,
} from "../lib/composerImages";
import { resolveOwnedComposerAttachmentFileUri } from "../lib/composerAttachmentFiles";
import { VideoAttachmentTile } from "./VideoAttachmentTile";
import { type MediaActionsSource } from "../lib/mediaActionsSource";
import { PresentationSource } from "./ui/NativePresentation";
import type { FilePreviewSource } from "./FilePreviewModal";
import { isPdfFile } from "../lib/filePreview";
import type { EnvironmentId } from "@goat2/contracts";
import {
  retryComposerAttachmentUpload,
  useComposerAttachmentUploadState,
} from "../state/composer-attachment-uploads";
import { loadFileSystem } from "../native/lazyNativeModules";

export interface ComposerAttachmentStripProps {
  readonly environmentId?: EnvironmentId;
  readonly attachments: ReadonlyArray<DraftComposerAttachment>;
  readonly onRemove: (imageId: string) => void;
  readonly onPressPreview?: (source: FilePreviewSource) => void;
  readonly onPressVideo?: (
    attachment: DraftComposerFileAttachment,
    sourceIdentifier: string,
  ) => void;
  readonly onPressDocument?: (attachment: DraftComposerFileAttachment) => void;
  readonly imageSize?: number;
  readonly imageBorderRadius?: number;
  readonly removeButtonPlacement?: "overlay" | "gutter";
  readonly videoInput?: VideoInputCapabilitiesLike | null;
  readonly showVideoDeliveryHint?: boolean;
  readonly audioInput?: AudioInputCapabilitiesLike | null;
  readonly showAudioDeliveryHint?: boolean;
}

type ComposerAttachmentThumbnailProps = {
  readonly environmentId?: EnvironmentId;
  readonly attachment: DraftComposerAttachment;
  readonly size: number;
  readonly borderRadius: number;
  readonly compact?: boolean;
  readonly onPressPreview?: (source: FilePreviewSource) => void;
  readonly onPressVideo?: (
    attachment: DraftComposerFileAttachment,
    sourceIdentifier: string,
  ) => void;
  readonly onPressDocument?: (attachment: DraftComposerFileAttachment) => void;
  readonly videoInput?: VideoInputCapabilitiesLike | null;
  readonly showVideoDeliveryHint?: boolean;
  readonly audioInput?: AudioInputCapabilitiesLike | null;
  readonly showAudioDeliveryHint?: boolean;
};

export function ComposerAttachmentThumbnail(props: ComposerAttachmentThumbnailProps) {
  const gt = useSafeGT();
  const upload = useComposerAttachmentUploadState(props.environmentId, props.attachment.id);
  const videoMime =
    props.attachment.type === "file" ? videoMimeType(props.attachment) : null;
  const audioMime =
    props.attachment.type === "file" && videoMime === null ? audioMimeType(props.attachment) : null;
  const videoDelivery =
    props.showVideoDeliveryHint && !props.compact && videoMime !== null
      ? classifyVideoDelivery(props.videoInput ?? null, {
          mimeType: videoMime,
          sizeBytes: props.attachment.sizeBytes,
        })
      : null;
  const audioDelivery =
    props.showAudioDeliveryHint && !props.compact && audioMime !== null
      ? classifyAudioDelivery(props.audioInput ?? null, {
          mimeType: audioMime,
          sizeBytes: props.attachment.sizeBytes,
        })
      : null;
  const showsPathOnlyBadge =
    videoDelivery?.mode === "path-only" || audioDelivery?.mode === "path-only";
  return (
    <View style={{ width: props.size, height: props.size }}>
      <ComposerAttachmentContent {...props} />
      {upload?.status === "failed" ? (
        <View
          pointerEvents="none"
          className="absolute inset-0 border-2 border-danger-foreground"
          style={{ borderRadius: props.borderRadius }}
        />
      ) : null}
      {upload && upload.status !== "ready" ? (
        <Pressable
          accessibilityRole={upload.status === "failed" ? "button" : "text"}
          accessibilityLabel={
            upload.status === "failed"
              ? gt("Retry uploading {name}", { name: props.attachment.name })
              : gt("Uploading {name}, {percent}%", {
                  name: props.attachment.name,
                  percent: Math.floor(upload.progress * 100),
                })
          }
          accessibilityHint={upload.status === "failed" ? upload.reason : undefined}
          disabled={upload.status !== "failed"}
          onPress={() =>
            props.environmentId &&
            retryComposerAttachmentUpload(props.environmentId, props.attachment.id)
          }
          className="absolute bottom-0.5 left-0.5 flex-row items-center gap-0.5 rounded-full bg-black/70 px-1 py-0.5"
        >
          <SymbolView
            name={upload.status === "failed" ? "arrow.clockwise" : "arrow.up"}
            size={props.compact ? 8 : 10}
            tintColor="#ffffff"
            type="monochrome"
          />
          {!props.compact ? (
            <Text className="text-2xs text-white">
              {upload.status === "failed" ? gt("Retry") : `${Math.floor(upload.progress * 100)}%`}
            </Text>
          ) : null}
        </Pressable>
      ) : showsPathOnlyBadge ? (
        <View
          pointerEvents="none"
          className="absolute bottom-0.5 left-0.5 rounded-full bg-black/70 px-1.5 py-0.5"
        >
          <Text className="text-2xs text-white" numberOfLines={1}>
            {gt("Path only")}
          </Text>
        </View>
      ) : null}
    </View>
  );
}

/**
 * Thumbnail URI for a draft image. File-backed previews rebase into the
 * current iOS data container (its UUID changes across installs); the raw
 * persisted URI renders meanwhile, which is correct everywhere but after a
 * container move.
 */
const PREVIEW_CACHE_DIRECTORY = LEGACY_COMPOSER_PREVIEW_DIRECTORY;

/** Fabric re-parses URLs each layout; large data URLs can stall and abort commits. */
const INLINE_PREVIEW_FALLBACK_MAX_CHARS = 256_000;

async function materializeDataUrlPreview(id: string, dataUrl: string): Promise<string | null> {
  const comma = dataUrl.indexOf(",");
  if (comma < 0) return null;
  const { Directory, File, Paths } = await loadFileSystem();
  const mimeType = /^data:([^;,]+)/.exec(dataUrl)?.[1] ?? "image/jpeg";
  const extension = (mimeType.split("/")[1] ?? "jpg").replace("jpeg", "jpg");
  const directory = new Directory(Paths.cache, PREVIEW_CACHE_DIRECTORY);
  directory.create({ idempotent: true, intermediates: true });
  const file = new File(directory, `${id}.${extension}`);
  if (!file.exists) {
    file.create();
    await file.write(dataUrl.slice(comma + 1), { encoding: "base64" });
  }
  return file.uri;
}

async function resolveOwnedComposerPreview(fileUri: string): Promise<string | null> {
  const { Paths } = await loadFileSystem();
  return resolveOwnedComposerAttachmentFileUri(fileUri, Paths.document.uri);
}

function useComposerImagePreviewUri(attachment: DraftComposerImageAttachment): string | null {
  const { id, fileUri, previewUri } = attachment;
  const [rebased, setRebased] = useState<{ fileUri: string; uri: string } | null>(null);
  const [materialized, setMaterialized] = useState<{ id: string; uri: string | null } | null>(null);
  // Bytes held in the draft win over a previewUri file, which older builds left in a picker cache
  // folder that the stale temp sweep empties after a day.
  const inlineSource = composerAttachmentInlineUri(attachment) ?? previewUri;
  const inlinePreview = fileUri === undefined && inlineSource.startsWith("data:");
  useEffect(() => {
    if (fileUri === undefined) return;
    let cancelled = false;
    void resolveOwnedComposerPreview(fileUri).then((owned) => {
      if (!cancelled && owned !== null && owned !== previewUri) setRebased({ fileUri, uri: owned });
    });
    return () => {
      cancelled = true;
    };
  }, [fileUri, previewUri]);
  useEffect(() => {
    if (!inlinePreview) return;
    let cancelled = false;
    void materializeDataUrlPreview(id, inlineSource)
      .then((uri) => {
        if (!cancelled && uri !== null) setMaterialized({ id, uri });
      })
      .catch((error: unknown) => {
        console.warn("[composer-attachments] could not cache an image preview", error);
        if (!cancelled) setMaterialized({ id, uri: null });
      });
    return () => {
      cancelled = true;
    };
  }, [id, inlinePreview, inlineSource]);
  if (fileUri !== undefined && rebased?.fileUri === fileUri) return rebased.uri;
  if (fileUri !== undefined) return previewUri.startsWith("data:") ? fileUri : previewUri;
  if (inlinePreview) {
    if (materialized?.id !== id) return null;
    return (
      materialized.uri ??
      (inlineSource.length <= INLINE_PREVIEW_FALLBACK_MAX_CHARS ? inlineSource : null)
    );
  }
  return previewUri;
}

function ComposerImageAttachment(
  props: ComposerAttachmentThumbnailProps & { readonly attachment: DraftComposerImageAttachment },
) {
  const { attachment } = props;
  const withGallery = useFilePreviewGallery();
  const style = { width: props.size, height: props.size, borderRadius: props.borderRadius };
  const previewUri = useComposerImagePreviewUri(attachment);
  const sourceIdentifier = `draft-image:${attachment.id}`;
  return (
    <PresentationSource identifier={sourceIdentifier}>
      <Pressable
        accessibilityRole="imagebutton"
        accessibilityLabel={`Open ${attachment.name}`}
        disabled={!props.onPressPreview}
        onPress={() =>
          props.onPressPreview?.(
            withGallery(
              isFileBackedComposerAttachment(attachment)
                ? { kind: "image", attachment, name: attachment.name, sourceIdentifier }
                : {
                    kind: "image",
                    uri: attachment.dataUrl ?? attachment.previewUri,
                    name: attachment.name,
                    sourceIdentifier,
                  },
            ),
          )
        }
      >
        <Image
          source={previewUri === null ? undefined : { uri: previewUri }}
          style={style}
          className="bg-subtle"
          resizeMode="cover"
          onLoad={({ nativeEvent: { source } }) => {
            if (props.environmentId && previewUri !== null) {
              rememberDraftImage(props.environmentId, attachment.id, {
                uri: previewUri,
                aspectRatio: source.width / source.height,
              });
            }
          }}
        />
      </Pressable>
    </PresentationSource>
  );
}

function ComposerAttachmentContent(props: ComposerAttachmentThumbnailProps) {
  const { attachment } = props;
  // The document picker types every pick as a plain file, so a picture arrives here as one.
  if (attachment.type === "image" || imageMimeType(attachment) !== null) {
    const { source: _droppedSource, ...rest } = attachment;
    return (
      <ComposerImageAttachment
        {...props}
        attachment={
          attachment.type === "image"
            ? attachment
            : { ...rest, type: "image", previewUri: attachment.fileUri }
        }
      />
    );
  }
  if (videoMimeType(attachment) !== null) {
    return (
      <ComposerVideoAttachment
        {...props}
        attachment={attachment}
        onPressVideo={props.onPressVideo}
      />
    );
  }
  return <ComposerFileAttachment {...props} attachment={attachment} />;
}

function ComposerFileAttachment(
  props: ComposerAttachmentThumbnailProps & { readonly attachment: DraftComposerFileAttachment },
) {
  const { attachment } = props;
  const style = { width: props.size, height: props.size, borderRadius: props.borderRadius };
  const canPreview = isPdfFile(attachment) && props.onPressPreview !== undefined;
  const sourceIdentifier = `draft-file:${attachment.id}`;
  const onPressDocument = props.onPressDocument;
  const upload = useComposerAttachmentUploadState(props.environmentId, attachment.id);
  const audioMime = audioMimeType(attachment);
  const showsAudioPathOnly =
    props.showAudioDeliveryHint &&
    !props.compact &&
    audioMime !== null &&
    classifyAudioDelivery(props.audioInput ?? null, {
      mimeType: audioMime,
      sizeBytes: attachment.sizeBytes,
    }).mode === "path-only";
  const showsBottomBadge =
    (upload !== undefined && upload.status !== "ready") || showsAudioPathOnly;
  return (
    <>
      <PresentationSource identifier={sourceIdentifier}>
        <Pressable
          accessibilityRole="button"
          accessibilityLabel={`Open ${attachment.name}`}
          disabled={!canPreview && onPressDocument === undefined}
          onPress={() =>
            canPreview
              ? props.onPressPreview?.({
                  kind: "pdf",
                  name: attachment.name,
                  attachment,
                  sourceIdentifier,
                })
              : onPressDocument?.(attachment)
          }
          className={
            props.compact
              ? "items-center justify-center bg-subtle"
              : `items-center justify-center gap-1 bg-subtle px-2${showsBottomBadge ? " pb-4" : ""}`
          }
          style={style}
        >
          <PierreEntryIcon path={attachment.name} kind="file" size={props.compact ? 15 : 22} />
          {!props.compact ? (
            <Text className="w-full text-center text-2xs text-foreground" numberOfLines={1}>
              {attachment.name}
            </Text>
          ) : null}
        </Pressable>
      </PresentationSource>
    </>
  );
}

function ComposerVideoAttachment(props: {
  readonly attachment: DraftComposerFileAttachment;
  readonly size: number;
  readonly borderRadius: number;
  readonly compact?: boolean;
  readonly onPressVideo?: (
    attachment: DraftComposerFileAttachment,
    sourceIdentifier: string,
  ) => void;
}) {
  const { attachment, onPressVideo } = props;
  const sourceIdentifier = `draft:${attachment.id}`;
  const style = { width: props.size, height: props.size, borderRadius: props.borderRadius };
  const actionsSource = useMemo<MediaActionsSource>(
    () => ({
      name: attachment.name,
      mimeType: videoMimeType(attachment) ?? attachment.mimeType,
      sourceIdentifier,
      attachment,
    }),
    [attachment, sourceIdentifier],
  );

  return (
    <VideoAttachmentTile
      name={attachment.name}
      sourceIdentifier={sourceIdentifier}
      thumbnailSource={attachment}
      compact={props.compact}
      disabled={onPressVideo === undefined}
      onPress={() => onPressVideo?.(attachment, sourceIdentifier)}
      actionsSource={actionsSource}
      style={style}
    />
  );
}

export function ComposerAttachmentStrip(props: ComposerAttachmentStripProps) {
  const gallery = useMemo(() => composerImageGallery(props.attachments), [props.attachments]);
  const size = props.imageSize ?? 72;
  const radius = props.imageBorderRadius ?? 16;
  const removeButtonPlacement = props.removeButtonPlacement ?? "overlay";
  const removeButtonGutter = removeButtonPlacement === "gutter" ? 10 : 0;

  if (props.attachments.length === 0) {
    return null;
  }

  return (
    <FilePreviewGallery value={gallery}>
      <ScrollView
        horizontal
        showsHorizontalScrollIndicator={false}
        keyboardShouldPersistTaps="always"
        className="grow-0"
      >
        <View className="flex-row gap-2.5">
          {props.attachments.map((attachment) => (
            <View
              key={attachment.id}
              className="relative"
              style={{
                paddingTop: removeButtonGutter,
                paddingRight: removeButtonGutter,
              }}
            >
              <ComposerAttachmentThumbnail
                environmentId={props.environmentId}
                attachment={attachment}
                size={size}
                borderRadius={radius}
                onPressPreview={props.onPressPreview}
                onPressVideo={props.onPressVideo}
                onPressDocument={props.onPressDocument}
                videoInput={props.videoInput}
                showVideoDeliveryHint={props.showVideoDeliveryHint}
                audioInput={props.audioInput}
                showAudioDeliveryHint={props.showAudioDeliveryHint}
              />
              <Pressable
                accessibilityRole="button"
                accessibilityLabel={`Remove ${attachment.name}`}
                className="absolute h-[22px] w-[22px] items-center justify-center rounded-[11px] bg-black/55"
                style={{
                  top: removeButtonPlacement === "gutter" ? 0 : 4,
                  right: removeButtonPlacement === "gutter" ? 0 : 4,
                }}
                hitSlop={6}
                onPress={() => props.onRemove(attachment.id)}
              >
                <SymbolView
                  name="xmark"
                  size={9}
                  tintColor="#ffffff"
                  type="monochrome"
                  weight="bold"
                />
              </Pressable>
            </View>
          ))}
        </View>
      </ScrollView>
    </FilePreviewGallery>
  );
}
