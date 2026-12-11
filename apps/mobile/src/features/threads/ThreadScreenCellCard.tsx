import type { AssetResource, EnvironmentId } from "@goat2/contracts";
import { Image as ExpoImage } from "expo-image";
import { useMemo, useRef, useState } from "react";
import { Pressable, View } from "react-native";

import { FilePreviewGallery, useFilePreviewGallery } from "../../components/FilePreviewGallery";
import type { FilePreviewItem, FilePreviewSource } from "../../components/FilePreviewModal";
import { SymbolView } from "../../components/ui/AppSymbol";
import {
  SurfaceUseIcon,
  type MobileSurfaceUseKind,
} from "../../components/ui/SurfaceUseIcons";
import { AppText as Text } from "../../components/ui/AppText";
import { PresentationSource } from "../../components/ui/NativePresentation";
import { useGT } from "../../i18n/I18nProvider";
import { assetImageSource } from "../../lib/assetImageSource";
import { filePreviewSourceIdentifier } from "../../lib/filePreviewGallery";
import { useAssetUrlState, useRefreshAssetUrl } from "../../state/assets";
import {
  sanitizeScreenCellImageUri,
  type ScreenCellAction,
  type ScreenCellDiagnosticKind,
  type ScreenCellImage,
  type ScreenCellStatus,
  type ScreenCellTimelineModel,
} from "./screenCellPresentation";

const STATUS_BADGE_CLASS: Readonly<
  Record<ScreenCellStatus, { readonly container: string; readonly text: string }>
> = {
  running: {
    container: "bg-adaptive-sky-500-a12-a16",
    text: "text-adaptive-sky-600-400",
  },
  completed: {
    container: "bg-adaptive-emerald-500-a12-a16",
    text: "text-adaptive-emerald-600-400",
  },
  failed: {
    container: "bg-adaptive-rose-500-a12-a16",
    text: "text-adaptive-rose-600-400",
  },
  blocked: {
    container: "bg-adaptive-amber-500-a12-a16",
    text: "text-warning-foreground",
  },
  cancelled: {
    container: "bg-subtle",
    text: "text-foreground-muted",
  },
};

function makeAttachmentResource(
  image: ScreenCellImage,
  index: number,
): Extract<AssetResource, { readonly _tag: "attachment" }> {
  const extension = image.mimeType === "image/jpeg" ? "jpg" : "png";
  return {
    _tag: "attachment",
    attachmentId: image.attachmentId,
    fileName: `screen-${index + 1}.${extension}`,
    mimeType: image.mimeType,
  };
}

function thumbnailAspectRatio(image: ScreenCellImage): number {
  const ratio = image.width / Math.max(1, image.height);
  if (!Number.isFinite(ratio)) return 16 / 10;
  return Math.min(2.2, Math.max(0.75, ratio));
}

function localizedStatusLabel(
  gt: ReturnType<typeof useGT>,
  status: ScreenCellStatus,
): string {
  switch (status) {
    case "running":
      return String(gt("Running"));
    case "completed":
      return String(gt("Completed"));
    case "failed":
      return String(gt("Failed"));
    case "blocked":
      return String(gt("Blocked"));
    case "cancelled":
      return String(gt("Cancelled"));
  }
}

function localizedActionTitle(
  gt: ReturnType<typeof useGT>,
  action: ScreenCellAction,
): string {
  switch (action) {
    case "open":
      return String(gt("Open page"));
    case "observe":
    case "inspect":
      return String(gt("Inspect page"));
    case "input":
      return String(gt("Interact with page"));
    case "launch":
      return String(gt("Launch app"));
    case "click":
      return String(gt("Click"));
    case "type":
      return String(gt("Type"));
    case "navigate":
      return String(gt("Navigate"));
    case "capture":
      return String(gt("Capture screen"));
    case "scroll":
      return String(gt("Scroll"));
    case "mixed":
    case "run":
      return String(gt("Run browser step"));
  }
}

function localizedTargetLabel(
  gt: ReturnType<typeof useGT>,
  model: ScreenCellTimelineModel,
): string | null {
  if (model.targetLabel === null) return null;
  if (model.targetKind === "browser") return String(gt("Browser"));
  if (model.targetKind === "desktop") return String(gt("Desktop"));
  return model.targetLabel;
}

function localizedDiagnosticMessage(
  gt: ReturnType<typeof useGT>,
  model: ScreenCellTimelineModel,
): string | null {
  if (model.diagnosticNote === null) return null;
  if (model.diagnosticIsCustom || model.diagnosticKind === null) {
    return model.diagnosticNote;
  }
  const kind: ScreenCellDiagnosticKind = model.diagnosticKind;
  switch (kind) {
    case "deadline":
      return String(gt("Step timed out before finishing."));
    case "resource_exhausted":
      return String(gt("Step reached its resource limit."));
    case "blocked":
      return String(gt("Step was blocked by permissions or focus."));
    case "failed":
      return String(gt("Step could not be completed."));
    case "cancelled":
      return String(gt("Step was cancelled."));
  }
}

async function runWithCleanup(action: () => Promise<void>, cleanup: () => void) {
  try {
    await action();
  } finally {
    cleanup();
  }
}

function ScreenCellThumbnailTile(props: {
  readonly environmentId: EnvironmentId;
  readonly image: ScreenCellImage;
  readonly index: number;
  readonly onPressPreview?: (source: FilePreviewSource) => void;
  readonly onToggleInlinePreview: (selection: {
    readonly index: number;
    readonly uri: string;
    readonly image: ScreenCellImage;
    readonly resource: Extract<AssetResource, { readonly _tag: "attachment" }>;
  }) => void;
}) {
  const gt = useGT();
  const withGallery = useFilePreviewGallery();
  const resource = useMemo(
    () => makeAttachmentResource(props.image, props.index),
    [props.image, props.index],
  );
  const sourceIdentifier = filePreviewSourceIdentifier({
    kind: "image",
    environmentId: props.environmentId,
    resource,
  });
  const assetState = useAssetUrlState(props.environmentId, resource);
  const refreshAssetUrl = useRefreshAssetUrl(props.environmentId, resource);
  const retryInFlight = useRef(false);
  const [tileState, setTileState] = useState<{
    readonly attachmentId: string;
    readonly imageError: boolean;
    readonly retrying: boolean;
    readonly overrideUri: string | null;
    readonly attempt: number;
  }>({
    attachmentId: props.image.attachmentId,
    imageError: false,
    retrying: false,
    overrideUri: null,
    attempt: 0,
  });

  const current =
    tileState.attachmentId === props.image.attachmentId
      ? tileState
      : {
          attachmentId: props.image.attachmentId,
          imageError: false,
          retrying: false,
          overrideUri: null,
          attempt: 0,
        };

  const rawUri =
    current.overrideUri ?? (assetState._tag === "Success" ? assetState.url : null);
  const safeUri = sanitizeScreenCellImageUri(rawUri);
  const hasUnsafeUri = rawUri !== null && safeUri === null;
  const isLoading =
    !current.imageError &&
    !hasUnsafeUri &&
    safeUri === null &&
    (assetState._tag === "Loading" || current.retrying);
  const hasError =
    current.imageError ||
    hasUnsafeUri ||
    (safeUri === null && assetState._tag === "Failure");

  const aspectRatio = thumbnailAspectRatio(props.image);
  const captureName = String(gt("Screen capture {index}", { index: props.index + 1 }));

  const handleRetry = async () => {
    if (retryInFlight.current) return;
    const targetAttachmentId = props.image.attachmentId;
    const nextAttempt = current.attempt + 1;
    retryInFlight.current = true;
    setTileState({
      attachmentId: targetAttachmentId,
      imageError: false,
      retrying: true,
      overrideUri: null,
      attempt: nextAttempt,
    });
    await runWithCleanup(
      async () => {
        try {
          const refreshed = await refreshAssetUrl();
          const validRefreshed = sanitizeScreenCellImageUri(refreshed);
          setTileState((prev) =>
            prev.attachmentId === targetAttachmentId
              ? {
                  attachmentId: targetAttachmentId,
                  imageError: validRefreshed === null,
                  retrying: false,
                  overrideUri: validRefreshed,
                  attempt: nextAttempt,
                }
              : prev,
          );
        } catch {
          setTileState((prev) =>
            prev.attachmentId === targetAttachmentId
              ? {
                  attachmentId: targetAttachmentId,
                  imageError: true,
                  retrying: false,
                  overrideUri: null,
                  attempt: nextAttempt,
                }
              : prev,
          );
        }
      },
      () => {
        retryInFlight.current = false;
      },
    );
  };

  if (isLoading) {
    return (
      <View
        accessibilityRole="progressbar"
        accessibilityState={{ busy: true }}
        accessibilityLabel={String(
          gt("Loading screen capture {index}", { index: props.index + 1 }),
        )}
        className="h-24 min-w-[112px] max-w-[160px] items-center justify-center rounded-lg border border-border-subtle bg-subtle"
        style={{ aspectRatio }}
      >
        <SymbolView
          name="photo"
          size={18}
          tintColorClassName="accent-foreground-muted"
          type="monochrome"
        />
      </View>
    );
  }

  if (hasError || safeUri === null) {
    return (
      <View
        accessibilityRole="alert"
        className="min-h-[96px] min-w-[136px] max-w-[180px] items-center justify-center gap-1.5 rounded-lg border border-border-subtle bg-subtle px-2.5 py-2"
      >
        <View className="flex-row items-center gap-1">
          <SymbolView
            name="exclamationmark.triangle"
            size={13}
            tintColorClassName="accent-foreground-muted"
            type="monochrome"
          />
          <Text className="text-center text-xs text-foreground-muted">
            {gt("Preview unavailable")}
          </Text>
        </View>
        <Pressable
          accessibilityRole="button"
          accessibilityLabel={String(
            gt("Retry screen capture {index}", { index: props.index + 1 }),
          )}
          accessibilityState={{ disabled: current.retrying, busy: current.retrying }}
          disabled={current.retrying}
          onPress={() => {
            void handleRetry();
          }}
          className="min-h-[44px] min-w-[44px] flex-row items-center justify-center gap-1.5 rounded-lg border border-border bg-card px-3 active:opacity-70"
        >
          <SymbolView
            name="arrow.clockwise"
            size={13}
            tintColorClassName="accent-foreground"
            type="monochrome"
          />
          <Text className="font-goat-medium text-xs text-foreground">
            {current.retrying ? gt("Retrying...") : gt("Retry")}
          </Text>
        </Pressable>
      </View>
    );
  }

  return (
    <PresentationSource identifier={sourceIdentifier}>
      <Pressable
        accessibilityRole="imagebutton"
        accessibilityLabel={String(
          gt("Open screen capture {index}", { index: props.index + 1 }),
        )}
        onPress={() => {
          if (props.onPressPreview) {
            props.onPressPreview(
              withGallery({
                kind: "image",
                environmentId: props.environmentId,
                resource,
                name: captureName,
                mimeType: props.image.mimeType,
                sourceIdentifier,
                actionsSource: {
                  name: captureName,
                  mimeType: props.image.mimeType,
                  environmentId: props.environmentId,
                  resource,
                },
              }),
            );
          } else {
            props.onToggleInlinePreview({
              index: props.index,
              uri: safeUri,
              image: props.image,
              resource,
            });
          }
        }}
        className="h-24 min-h-[44px] min-w-[44px] max-w-[160px] overflow-hidden rounded-lg border border-border bg-subtle active:opacity-80"
        style={{ aspectRatio }}
      >
        <ExpoImage
          key={`${props.image.attachmentId}:${current.attempt}`}
          source={assetImageSource(props.environmentId, resource, safeUri)}
          contentFit="cover"
          cachePolicy="memory-disk"
          accessible={false}
          style={{ width: "100%", height: "100%" }}
          onError={() => {
            setTileState((prev) => ({
              attachmentId: props.image.attachmentId,
              imageError: true,
              retrying: false,
              overrideUri: prev.attachmentId === props.image.attachmentId ? prev.overrideUri : null,
              attempt: prev.attachmentId === props.image.attachmentId ? prev.attempt : 0,
            }));
          }}
        />
      </Pressable>
    </PresentationSource>
  );
}

export interface ScreenCellLiveViewAction {
  readonly active: boolean;
  readonly kind: "browser" | "desktop";
  readonly onOpenLiveView: () => void;
}

/**
 * Mobile timeline card for a projected GOAT 2 `screen_cell` entry.
 * Displays a sanitized title, target site/app/engine label, localized status badge,
 * tabular duration, diagnostic banner when failed/blocked, and up to 4 screen captures.
 */
export function ThreadScreenCellCard(props: {
  readonly environmentId: EnvironmentId;
  readonly model: ScreenCellTimelineModel;
  readonly onPressPreview?: (source: FilePreviewSource) => void;
  readonly liveView?: ScreenCellLiveViewAction;
}) {
  const gt = useGT();
  const [inlinePreview, setInlinePreview] = useState<{
    readonly index: number;
    readonly uri: string;
    readonly image: ScreenCellImage;
    readonly resource: Extract<AssetResource, { readonly _tag: "attachment" }>;
  } | null>(null);

  const title = props.model.usesActionFallbackTitle
    ? localizedActionTitle(gt, props.model.action)
    : props.model.title;
  const targetLabel = localizedTargetLabel(gt, props.model);
  const statusLabel = localizedStatusLabel(gt, props.model.status);
  const badgeClasses = STATUS_BADGE_CLASS[props.model.status];
  const diagnosticText = localizedDiagnosticMessage(gt, props.model);
  const showDiagnosticBanner =
    diagnosticText !== null &&
    (props.model.status === "failed" ||
      props.model.status === "blocked" ||
      props.model.status === "cancelled");

  const galleryItems = useMemo<readonly FilePreviewItem[]>(
    () =>
      props.model.images.map((image, index) => {
        const resource = makeAttachmentResource(image, index);
        const name = String(gt("Screen capture {index}", { index: index + 1 }));
        return {
          kind: "image",
          environmentId: props.environmentId,
          resource,
          name,
          mimeType: image.mimeType,
          sourceIdentifier: filePreviewSourceIdentifier({
            kind: "image",
            environmentId: props.environmentId,
            resource,
          }),
        };
      }),
    [gt, props.environmentId, props.model.images],
  );

  const targetSurface: MobileSurfaceUseKind =
    props.model.targetKind === "site" || props.model.targetKind === "browser"
      ? "browser"
      : props.model.targetKind === "phone"
        ? "phone"
        : "computer";

  const diagnosticBannerClasses =
    props.model.status === "failed"
      ? {
          container: "border-danger-border bg-danger",
          text: "text-danger-foreground",
          icon: "exclamationmark.circle" as const,
          iconTint: "accent-danger-foreground",
        }
      : props.model.status === "blocked"
        ? {
            container: "border-warning-border bg-warning",
            text: "text-warning-foreground",
            icon: "exclamationmark.triangle" as const,
            iconTint: "accent-warning-foreground",
          }
        : {
            container: "border-border-subtle bg-subtle",
            text: "text-foreground-muted",
            icon: "slash.circle" as const,
            iconTint: "accent-foreground-muted",
          };

  return (
    <View className="ml-7 pb-1.5">
      <View className="gap-2.5 rounded-xl border border-border-subtle bg-card p-3">
        <View className="flex-row items-start justify-between gap-2">
          <View className="min-w-0 flex-1 gap-0.5">
            <Text numberOfLines={2} className="font-goat-medium text-sm text-foreground">
              {title}
            </Text>
            {targetLabel !== null || props.model.activityLabel !== null ? (
              <View className="mt-0.5 flex-row items-center self-start gap-1.5 rounded-md border border-border-subtle bg-subtle px-2 py-0.5">
                {props.model.status === "running" ? (
                  <View className="h-1.5 w-1.5 rounded-full bg-foreground" />
                ) : null}
                <SurfaceUseIcon
                  surface={targetSurface}
                  size={13}
                  colorClassName="accent-foreground-muted"
                />
                {targetLabel !== null ? (
                  <Text
                    numberOfLines={1}
                    className="shrink font-goat-medium text-xs text-foreground"
                  >
                    {targetLabel}
                  </Text>
                ) : null}
                {targetLabel !== null && props.model.activityLabel !== null ? (
                  <Text className="text-xs text-foreground-tertiary">·</Text>
                ) : null}
                {props.model.activityLabel !== null ? (
                  <Text numberOfLines={1} className="shrink-0 text-xs text-foreground-muted">
                    {props.model.activityLabel}
                  </Text>
                ) : null}
              </View>
            ) : null}
          </View>

          <View className="shrink-0 flex-row items-center gap-1.5">
            {props.model.durationLabel !== null ? (
              <Text className="text-xs tabular-nums text-foreground-tertiary">
                {props.model.durationLabel}
              </Text>
            ) : null}
            <View className={`rounded-full px-2.5 py-0.5 ${badgeClasses.container}`}>
              <Text className={`font-goat-medium text-xs ${badgeClasses.text}`}>
                {statusLabel}
              </Text>
            </View>
          </View>
        </View>

        {showDiagnosticBanner ? (
          <View
            accessibilityRole={
              props.model.status === "failed" || props.model.status === "blocked"
                ? "alert"
                : "text"
            }
            className={`flex-row items-start gap-2 rounded-lg border px-2.5 py-2 ${diagnosticBannerClasses.container}`}
          >
            <SymbolView
              name={diagnosticBannerClasses.icon}
              size={14}
              tintColorClassName={diagnosticBannerClasses.iconTint}
              type="monochrome"
            />
            <Text className={`min-w-0 flex-1 text-xs ${diagnosticBannerClasses.text}`}>
              {diagnosticText}
            </Text>
          </View>
        ) : null}

        {props.liveView?.active ? (
          <Pressable
            accessibilityRole="button"
            accessibilityLabel={String(gt("Open live view"))}
            onPress={props.liveView.onOpenLiveView}
            className="min-h-[44px] flex-row items-center justify-between gap-2 rounded-lg border border-border bg-subtle px-3 py-2 active:opacity-75"
          >
            <View className="flex-row items-center gap-2">
              <View className="h-2 w-2 rounded-full bg-adaptive-emerald-600-400" />
              <SurfaceUseIcon
                surface={props.liveView.kind === "browser" ? "browser" : "computer"}
                size={14}
                colorClassName="accent-foreground"
              />
              <Text className="font-goat-medium text-xs text-foreground">
                {gt("Open live view")}
              </Text>
            </View>
            <SymbolView
              name="chevron.right"
              size={12}
              tintColorClassName="accent-foreground-muted"
              type="monochrome"
            />
          </Pressable>
        ) : null}

        {props.model.images.length > 0 ? (
          <FilePreviewGallery value={galleryItems}>
            <View className="flex-row flex-wrap gap-2">
              {props.model.images.map((image, index) => (
                <ScreenCellThumbnailTile
                  key={image.attachmentId}
                  environmentId={props.environmentId}
                  image={image}
                  index={index}
                  onPressPreview={props.onPressPreview}
                  onToggleInlinePreview={(selection) => {
                    setInlinePreview((prev) =>
                      prev?.image.attachmentId === selection.image.attachmentId ? null : selection,
                    );
                  }}
                />
              ))}
            </View>
          </FilePreviewGallery>
        ) : null}

        {inlinePreview !== null && props.onPressPreview === undefined ? (
          <View className="gap-2 rounded-lg border border-border-subtle bg-subtle p-2">
            <View className="flex-row items-center justify-between gap-2">
              <Text className="font-goat-medium text-xs text-foreground">
                {gt("Screen capture {index}", { index: inlinePreview.index + 1 })}
              </Text>
              <Pressable
                accessibilityRole="button"
                accessibilityLabel={String(gt("Close screen capture preview"))}
                onPress={() => setInlinePreview(null)}
                className="min-h-[44px] min-w-[44px] items-center justify-center rounded-lg active:opacity-70"
              >
                <SymbolView
                  name="xmark"
                  size={14}
                  tintColorClassName="accent-foreground-muted"
                  type="monochrome"
                />
              </Pressable>
            </View>
            <View
              className="w-full overflow-hidden rounded-md border border-border bg-card"
              style={{ aspectRatio: thumbnailAspectRatio(inlinePreview.image) }}
            >
              <ExpoImage
                source={assetImageSource(
                  props.environmentId,
                  inlinePreview.resource,
                  inlinePreview.uri,
                )}
                contentFit="contain"
                cachePolicy="memory-disk"
                accessible={false}
                style={{ width: "100%", height: "100%" }}
              />
            </View>
          </View>
        ) : null}
      </View>
    </View>
  );
}
