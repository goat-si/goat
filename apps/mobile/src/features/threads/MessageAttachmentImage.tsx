import type { SentImageHandoff } from "../../lib/sentImageHandoff";
import type { EnvironmentId } from "@goat2/contracts";
import { Image as ExpoImage } from "expo-image";
import { useContext, useEffect, useMemo, useRef, useState } from "react";
import { Pressable, View } from "react-native";
import { useResolveClassNames } from "uniwind";

import { useFilePreviewGallery } from "../../components/FilePreviewGallery";
import type { FilePreviewSource } from "../../components/FilePreviewModal";
import { AppActivityIndicator } from "../../components/ui/AppActivityIndicator";
import { AppText } from "../../components/ui/AppText";
import { PresentationSource } from "../../components/ui/NativePresentation";
import { assetImageSource } from "../../lib/assetImageSource";
import { filePreviewSourceIdentifier } from "../../lib/filePreviewGallery";
import { useAssetUrlState, useRefreshAssetUrl } from "../../state/assets";
import { ThreadMediaVisibleContext } from "./threadMediaVisibleContext";

const MIN_LONE_ASPECT_RATIO = 0.6;
const MAX_LONE_ASPECT_RATIO = 2.0;
const DEFAULT_LONE_ASPECT_RATIO = 4 / 3;
/**
 * Backoff before each automatic retry of a transient failure (about 5 s in total). Pen over a
 * cellular link often fails the first mint or download and succeeds a moment later, so the
 * error and its Retry button only appear once these are spent.
 */
export const IMAGE_AUTO_RETRY_DELAYS_MS = [600, 1_500, 3_000] as const;

export function clampImageAspectRatio(ratio: number | undefined): number {
  if (ratio === undefined || !Number.isFinite(ratio) || ratio <= 0) {
    return DEFAULT_LONE_ASPECT_RATIO;
  }
  return Math.min(MAX_LONE_ASPECT_RATIO, Math.max(MIN_LONE_ASPECT_RATIO, ratio));
}

function buildRetryImageUri(renewed: string, revision: number): string {
  const hashIndex = renewed.indexOf("#");
  const base = hashIndex < 0 ? renewed : renewed.slice(0, hashIndex);
  const fragment = hashIndex < 0 ? "" : renewed.slice(hashIndex);
  if (/^https?:/i.test(base)) {
    const separator = base.includes("?") ? "&" : "?";
    return `${base}${separator}retry=${Date.now()}-${revision}${fragment}`;
  }
  return renewed;
}

export function MessageAttachmentImage(props: {
  readonly environmentId: EnvironmentId;
  readonly attachmentId: string;
  readonly name: string;
  readonly mimeType: string;
  readonly className: string;
  /** Fill an explicitly sized parent cell (e.g. a 2/3/4+ collage slot). */
  readonly fill?: boolean;
  readonly naturalAspectRatio?: boolean;
  readonly handoff?: SentImageHandoff;
  readonly onImageLoad?: (image: SentImageHandoff) => void;
  readonly onPressPreview: (source: FilePreviewSource) => void;
}) {
  const withGallery = useFilePreviewGallery();
  const resource = useMemo(
    () => ({
      _tag: "attachment" as const,
      attachmentId: props.attachmentId,
      fileName: props.name,
      mimeType: props.mimeType,
    }),
    [props.attachmentId, props.name, props.mimeType],
  );
  const sourceIdentifier = filePreviewSourceIdentifier({
    kind: "image",
    environmentId: props.environmentId,
    resource,
  });
  const visible = useContext(ThreadMediaVisibleContext);
  const assetState = useAssetUrlState(props.environmentId, resource, undefined, {
    priority: visible ? "high" : "low",
    mediaKind: "image",
  });
  const refreshAssetUrl = useRefreshAssetUrl(props.environmentId, resource);
  const activeIdentityRef = useRef<string | null>(null);
  useEffect(() => {
    activeIdentityRef.current = sourceIdentifier;
    return () => {
      activeIdentityRef.current = null;
    };
  }, [sourceIdentifier]);

  const [autoRetry, setAutoRetry] = useState<{
    readonly id: string;
    /** Automatic retries started for this identity; capped by IMAGE_AUTO_RETRY_DELAYS_MS. */
    readonly used: number;
    readonly inFlight: boolean;
  }>({ id: sourceIdentifier, used: 0, inFlight: false });
  const [retryState, setRetryState] = useState<{
    readonly id: string;
    readonly retrying: boolean;
    readonly revision: number;
    readonly overrideUri: string | null;
  }>({ id: sourceIdentifier, retrying: false, revision: 0, overrideUri: null });
  const [decodeFailure, setDecodeFailure] = useState<{
    readonly id: string;
    readonly uri: string;
    readonly revision: number;
    readonly failed: boolean;
  }>({ id: sourceIdentifier, uri: "", revision: 0, failed: false });
  const [measuredRatio, setMeasuredRatio] = useState<{
    readonly id: string;
    readonly ratio: number;
  } | null>(null);
  const imageStyle = useResolveClassNames(props.className);

  const isRetrying = retryState.id === sourceIdentifier && retryState.retrying;
  const retryRevision = retryState.id === sourceIdentifier ? retryState.revision : 0;
  const overrideUri = retryState.id === sourceIdentifier ? retryState.overrideUri : null;
  const autoRetryUsed = autoRetry.id === sourceIdentifier ? autoRetry.used : 0;
  const autoRetryInFlight = autoRetry.id === sourceIdentifier && autoRetry.inFlight;
  const uri = assetState._tag === "Success" ? assetState.url : null;
  const assetFailureReason = assetState._tag === "Failure" ? assetState.reason : null;
  const activeUri = overrideUri ?? uri ?? props.handoff?.uri ?? null;
  const mintFailed =
    assetState._tag === "Failure" && overrideUri === null && props.handoff === undefined;
  const decodeFailed =
    activeUri !== null &&
    decodeFailure.id === sourceIdentifier &&
    decodeFailure.uri === activeUri &&
    decodeFailure.revision === retryRevision &&
    decodeFailure.failed;
  // Only "failed" can be transient; disconnected, missing access and unavailable tool images are final.
  const retryableFailure =
    !isRetrying &&
    ((mintFailed && assetFailureReason === "failed") ||
      (decodeFailed && (assetFailureReason === null || assetFailureReason === "failed")));
  const autoRetrying =
    retryableFailure && (autoRetryInFlight || autoRetryUsed < IMAGE_AUTO_RETRY_DELAYS_MS.length);
  const isFailed = (mintFailed || decodeFailed) && !autoRetrying;
  const autoRetryDelay =
    retryableFailure && !autoRetryInFlight
      ? (IMAGE_AUTO_RETRY_DELAYS_MS[autoRetryUsed] ?? null)
      : null;
  const autoRetryContextRef = useRef({ refreshAssetUrl, retryRevision });
  useEffect(() => {
    autoRetryContextRef.current = { refreshAssetUrl, retryRevision };
  });
  useEffect(() => {
    if (autoRetryDelay === null) return;
    const requestId = sourceIdentifier;
    const attempt = autoRetryUsed + 1;
    const timer = setTimeout(() => {
      if (activeIdentityRef.current !== requestId) return;
      const context = autoRetryContextRef.current;
      setAutoRetry({ id: requestId, used: attempt, inFlight: true });
      const settleWithoutUrl = () => {
        if (activeIdentityRef.current !== requestId) return;
        setAutoRetry({ id: requestId, used: attempt, inFlight: false });
      };
      void context.refreshAssetUrl().then((renewed) => {
        if (renewed === null) {
          settleWithoutUrl();
          return;
        }
        if (activeIdentityRef.current !== requestId) return;
        const nextRevision = context.retryRevision + 1;
        const nextUri = buildRetryImageUri(renewed, nextRevision);
        setDecodeFailure({ id: requestId, uri: nextUri, revision: nextRevision, failed: false });
        setRetryState({
          id: requestId,
          retrying: false,
          revision: nextRevision,
          overrideUri: nextUri,
        });
        setAutoRetry({ id: requestId, used: attempt, inFlight: false });
      }, settleWithoutUrl);
    }, autoRetryDelay);
    return () => clearTimeout(timer);
  }, [autoRetryDelay, autoRetryUsed, sourceIdentifier]);
  const naturalRatio = props.naturalAspectRatio
    ? clampImageAspectRatio(
        measuredRatio?.id === sourceIdentifier ? measuredRatio.ratio : props.handoff?.aspectRatio,
      )
    : undefined;
  const ratioStyle = naturalRatio !== undefined ? { aspectRatio: naturalRatio } : undefined;
  const containerStyle = props.fill
    ? { flex: 1 as const }
    : ratioStyle
      ? { width: "100%" as const }
      : undefined;

  const handleRetry = () => {
    if (isRetrying) return;
    const requestId = sourceIdentifier;
    const currentRevision = retryRevision;
    setRetryState({
      id: requestId,
      retrying: true,
      revision: currentRevision,
      overrideUri,
    });
    void refreshAssetUrl().then(
      (renewed) => {
        if (activeIdentityRef.current !== requestId) return;
        if (renewed !== null) {
          const nextRevision = currentRevision + 1;
          const nextUri = buildRetryImageUri(renewed, nextRevision);
          // A successful manual retry earns a fresh automatic retry budget.
          setAutoRetry({ id: requestId, used: 0, inFlight: false });
          setDecodeFailure({ id: requestId, uri: nextUri, revision: nextRevision, failed: false });
          setRetryState({
            id: requestId,
            retrying: false,
            revision: nextRevision,
            overrideUri: nextUri,
          });
          return;
        }
        setRetryState({
          id: requestId,
          retrying: false,
          revision: currentRevision,
          overrideUri,
        });
        if (activeUri !== null) {
          setDecodeFailure({
            id: requestId,
            uri: activeUri,
            revision: currentRevision,
            failed: true,
          });
        }
      },
      () => {
        if (activeIdentityRef.current !== requestId) return;
        setRetryState({
          id: requestId,
          retrying: false,
          revision: currentRevision,
          overrideUri,
        });
        if (activeUri !== null) {
          setDecodeFailure({
            id: requestId,
            uri: activeUri,
            revision: currentRevision,
            failed: true,
          });
        }
      },
    );
  };

  if (isFailed) {
    return (
      <View
        className={`${props.className} items-center justify-center gap-0.5 px-2 py-1.5`}
        style={ratioStyle}
        accessibilityRole="alert"
      >
        <AppText className="text-center text-xs text-foreground-muted" numberOfLines={1}>
          Image unavailable
        </AppText>
        <Pressable
          accessibilityRole="button"
          accessibilityLabel={`Retry ${props.name}`}
          disabled={isRetrying}
          onPress={handleRetry}
          className="min-h-11 items-center justify-center px-3"
        >
          <AppText className="text-xs font-goat-medium text-foreground">
            {isRetrying ? "Retrying…" : "Retry"}
          </AppText>
        </Pressable>
      </View>
    );
  }

  if (activeUri === null || autoRetrying) {
    return (
      <View
        className={`${props.className} items-center justify-center`}
        style={ratioStyle}
        accessibilityLabel={`Loading ${props.name}`}
      >
        {props.handoff ? (
          <ExpoImage
            source={{ uri: props.handoff.uri }}
            cachePolicy="memory"
            style={ratioStyle ? [imageStyle, ratioStyle] : imageStyle}
            contentFit="cover"
          />
        ) : (
          <AppActivityIndicator />
        )}
      </View>
    );
  }

  const imageSource =
    overrideUri !== null
      ? assetImageSource(props.environmentId, resource, overrideUri)
      : uri !== null
        ? assetImageSource(props.environmentId, resource, uri)
        : { uri: props.handoff?.uri };

  return (
    <PresentationSource identifier={sourceIdentifier} style={containerStyle}>
      <Pressable
        accessibilityRole="imagebutton"
        accessibilityLabel={`Open ${props.name}`}
        style={containerStyle}
        onPress={() =>
          props.onPressPreview(
            withGallery({
              kind: "image",
              environmentId: props.environmentId,
              resource,
              name: props.name,
              sourceIdentifier,
              actionsSource: {
                name: props.name,
                mimeType: props.mimeType,
                environmentId: props.environmentId,
                resource,
              },
            }),
          )
        }
      >
        <ExpoImage
          key={`${sourceIdentifier}:${retryRevision}`}
          source={imageSource}
          placeholder={props.handoff ? { uri: props.handoff.uri } : undefined}
          placeholderContentFit="cover"
          cachePolicy="memory-disk"
          style={ratioStyle ? [imageStyle, ratioStyle] : imageStyle}
          contentFit="cover"
          onLoad={(event) => {
            setDecodeFailure({
              id: sourceIdentifier,
              uri: activeUri,
              revision: retryRevision,
              failed: false,
            });
            const { width, height } = event.source;
            if (width > 0 && height > 0) {
              const ratio = width / height;
              if (props.naturalAspectRatio) {
                setMeasuredRatio({ id: sourceIdentifier, ratio });
              }
              if (props.handoff) {
                props.onImageLoad?.({
                  uri: props.handoff.uri,
                  aspectRatio: ratio,
                });
              }
            }
          }}
          onError={() => {
            // The backoff effect above retries retryable decode failures before showing the error.
            setDecodeFailure({
              id: sourceIdentifier,
              uri: activeUri,
              revision: retryRevision,
              failed: true,
            });
          }}
        />
      </Pressable>
    </PresentationSource>
  );
}
