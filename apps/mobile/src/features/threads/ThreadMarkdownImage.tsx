import { useAtomValue } from "@effect/atom-react";
import * as Data from "effect/Data";
import * as Effect from "effect/Effect";
import { AsyncResult, Atom } from "effect/reactivity";
import {
  MISSING_FILE_ACCESS_MESSAGE,
  TOOL_IMAGE_UNAVAILABLE_MESSAGE,
} from "@goat2/client-runtime/state/assets";
import type { AssetResource, EnvironmentId } from "@goat2/contracts";
import { Image } from "expo-image";
import {
  createContext,
  useContext,
  useEffect,
  useEffectEvent,
  useId,
  useRef,
  useState,
} from "react";
import { fetch } from "expo/fetch";
import { parse, SvgAst, type JsxAST } from "react-native-svg";
import { Pressable, StyleSheet, View, type ViewStyle } from "react-native";

import { AppActivityIndicator } from "../../components/ui/AppActivityIndicator";
import { useFilePreviewGallery } from "../../components/FilePreviewGallery";
import { runWithFinally } from "../../lib/asyncFinally";
import { AppText as Text } from "../../components/ui/AppText";
import type { FilePreviewSource } from "../../components/FilePreviewModal";
import { MediaActionsMenu } from "../../components/MediaActionsMenu";
import { PresentationSource } from "../../components/ui/NativePresentation";
import { useMediaActions } from "../../state/mediaActions";
import type { MediaActionsSource } from "../../lib/mediaActionsSource";
import { useAssetUrlState, useRefreshAssetUrl } from "../../state/assets";
import { WorkspaceMutationIdContext } from "./workspaceMutationIdContext";
import { ThreadMediaVisibleContext } from "./threadMediaVisibleContext";
import { filePreviewSourceIdentifier } from "../../lib/filePreviewGallery";
import { assetImageCacheKey } from "../../lib/assetImageSource";
import { routedActionsSource, useEnvironmentMediaUri } from "../../lib/environmentMediaUri";
import {
  MARKDOWN_IMAGE_MAX_WIDTH,
  type MarkdownImageDisplaySize,
  resolveMarkdownImageDisplaySize,
  resolveSvgImageSize,
} from "./markdownImageSize";

/** Use known feed width immediately; later image measurement would move already-positioned rows. */
export const MarkdownImageAvailableWidthContext = createContext(0);

type ImageSize = { readonly width: number; readonly height: number };

const MAX_SVG_XML_BYTES = 2 * 1024 * 1024;

class SvgLoadError extends Data.TaggedError("SvgLoadError")<{ readonly cause: unknown }> {}

async function readSvgXml(uri: string, signal: AbortSignal): Promise<string> {
  if (uri.startsWith("data:image/svg+xml")) {
    const comma = uri.indexOf(",");
    if (comma < 0) throw new Error("SVG data URI has no content");
    const content = decodeURIComponent(uri.slice(comma + 1));
    const xml = uri.slice(0, comma).includes(";base64")
      ? new TextDecoder().decode(
          Uint8Array.from(atob(content), (character) => character.charCodeAt(0)),
        )
      : content;
    if (xml.length > MAX_SVG_XML_BYTES) {
      throw new Error("SVG exceeds inline preview size limit");
    }
    return xml;
  }
  // expo/fetch, not the runtime HttpClient: it is the one that reads file:// URIs.
  const response = await fetch(uri, { signal });
  if (!response.ok && !(response.status === 0 && uri.startsWith("file://")))
    throw new Error(`SVG request failed: ${response.status}`);
  const contentLength = Number(response.headers?.get?.("content-length") ?? "0");
  if (Number.isFinite(contentLength) && contentLength > MAX_SVG_XML_BYTES) {
    throw new Error("SVG exceeds inline preview size limit");
  }
  const xml = await response.text();
  if (xml.length > MAX_SVG_XML_BYTES) {
    throw new Error("SVG exceeds inline preview size limit");
  }
  return xml;
}

type SvgDocument = { readonly ast: JsxAST; readonly size: ImageSize | null };

// Feed rows unmount as they scroll away. Only parsed documents outlive their
// readers (for the row that scrolls back); a failed load is dropped with its last
// reader so the next mount fetches again.
const parsedSvgDocumentAtom = Atom.family((_uri: string) =>
  Atom.make<SvgDocument | null>(null).pipe(
    Atom.setIdleTTL(60_000),
    Atom.withLabel("mobile:thread-markdown-svg-parsed"),
  ),
);

const svgDocumentAtom = Atom.family((uri: string) =>
  Atom.make((get) => {
    const parsed = parsedSvgDocumentAtom(uri);
    const cached = get(parsed);
    if (cached !== null) return Effect.succeed(cached);
    return Effect.tryPromise({
      try: async (signal): Promise<SvgDocument> => {
        const xml = await readSvgXml(uri, signal);
        signal.throwIfAborted();
        const ast = parse(xml);
        if (!ast) throw new Error("SVG has no root element");
        return { ast, size: resolveSvgImageSize(ast.props) };
      },
      catch: (cause) => new SvgLoadError({ cause }),
    }).pipe(Effect.tap((document) => Effect.sync(() => get.set(parsed, document))));
  }).pipe(Atom.withLabel("mobile:thread-markdown-svg")),
);

export function ThreadMarkdownImageView(props: {
  readonly uri: string | null;
  readonly sourceKey: string;
  readonly sourceIdentifier?: string;
  readonly cacheKey?: string | undefined;
  readonly unavailable: boolean;
  readonly unavailableDetail?: string | undefined;
  readonly alt: string | null;
  readonly knownSize?: { readonly width: number; readonly height: number } | undefined;
  readonly format?: "svg";
  readonly actionsSource?: MediaActionsSource;
  readonly onPressPreview: (source: FilePreviewSource) => void;
  readonly onRetry?: () => Promise<string | null>;
}) {
  const withGallery = useFilePreviewGallery();
  const localSourceIdentifier = useId();
  const sourceIdentifier = props.sourceIdentifier || localSourceIdentifier;
  const mediaActions = useMediaActions(props.actionsSource);
  const contextWidth = useContext(MarkdownImageAvailableWidthContext);
  const [measuredWidth, setMeasuredWidth] = useState(0);
  const availableWidth =
    measuredWidth > 0 && contextWidth > 0
      ? Math.min(contextWidth, measuredWidth)
      : contextWidth || measuredWidth;
  const [decoded, setDecoded] = useState<{
    sourceKey: string;
    size: { width: number; height: number };
  } | null>(null);
  const decodedSize = decoded?.sourceKey === props.sourceKey ? decoded.size : null;
  const [failure, setFailure] = useState({ uri: props.uri, failed: false });
  if (failure.uri !== props.uri) setFailure({ uri: props.uri, failed: false });
  const [retrying, setRetrying] = useState(false);
  const retryInFlight = useRef(false);
  const [retry, setRetry] = useState<{
    source: string | null;
    sourceKey: string;
    uri: string;
    revision: number;
  } | null>(null);
  const hasRetriedUri =
    retry !== null && retry.source === props.uri && retry.sourceKey === props.sourceKey;
  const uri = hasRetriedUri ? retry.uri : props.uri;
  const retryImage = async () => {
    if (retryInFlight.current) return;
    retryInFlight.current = true;
    setRetrying(true);
    const onRetry = props.onRetry;
    const fallbackUri = props.uri;
    const nextRevision = (retry?.revision ?? 0) + 1;
    await runWithFinally(
      async () => {
        let renewed: string | null = fallbackUri;
        try {
          if (onRetry) {
            renewed = await onRetry();
          }
        } catch {
          // Keep the failed image and its retry action available after a signing failure.
          return;
        }
        if (renewed !== null) {
          const hash = renewed.indexOf("#");
          const base = hash < 0 ? renewed : renewed.slice(0, hash);
          const fragment = hash < 0 ? "" : renewed.slice(hash);
          const isPenSynthetic = /^https?:\/\/pen\.invalid(?:\/|$)/i.test(base);
          const retryUri =
            /^https?:/i.test(base) && !isPenSynthetic
              ? `${base}${base.includes("?") ? "&" : "?"}retry=${Date.now()}-${nextRevision}${fragment}`
              : renewed;
          setRetry({
            source: props.uri,
            sourceKey: props.sourceKey,
            uri: retryUri,
            revision: nextRevision,
          });
          setFailure({ uri: props.uri, failed: false });
        }
      },
      () => {
        retryInFlight.current = false;
        setRetrying(false);
      },
    );
  };

  const sourceSize = decodedSize ?? props.knownSize ?? null;
  const displaySize: MarkdownImageDisplaySize | null =
    sourceSize === null || availableWidth <= 0
      ? null
      : resolveMarkdownImageDisplaySize({
          sourceWidth: sourceSize.width,
          sourceHeight: sourceSize.height,
          availableWidth,
        });
  const failed =
    (!hasRetriedUri && props.unavailable) ||
    (uri !== null && failure.uri === props.uri && failure.failed);
  const canRetry = props.onRetry !== undefined || props.uri !== null;
  const placeholderWidth: ViewStyle["width"] =
    availableWidth > 0 ? Math.min(availableWidth, MARKDOWN_IMAGE_MAX_WIDTH) : "100%";
  const frameStyle: ViewStyle = displaySize ?? { width: placeholderWidth, aspectRatio: 16 / 9 };

  return (
    <View
      onLayout={(event) => setMeasuredWidth(event.nativeEvent.layout.width)}
      style={{ alignSelf: "stretch", gap: 6 }}
    >
      {uri === null || failed ? (
        <MediaActionsMenu media={mediaActions}>
          <Pressable
            accessibilityRole={failed && canRetry ? "button" : "imagebutton"}
            accessibilityLabel={
              failed && canRetry ? "Retry image" : (props.alt ?? "Markdown image")
            }
            accessibilityState={{ disabled: retrying, busy: retrying }}
            disabled={retrying}
            onPress={failed && canRetry ? () => void retryImage() : undefined}
            accessibilityHint={
              mediaActions.actions.length > 0 ? "Touch and hold for media actions" : undefined
            }
            className="items-center justify-center rounded-[10px] border border-border bg-md-code-bg"
            style={frameStyle}
          >
            {failed ? (
              <Text className="px-3 text-center text-xs text-foreground-muted">
                {retrying
                  ? "Retrying image…"
                  : `${props.unavailableDetail ? `Image unavailable. ${props.unavailableDetail}` : "Image unavailable"}${canRetry ? " · Tap to retry" : ""}`}
              </Text>
            ) : (
              <AppActivityIndicator />
            )}
          </Pressable>
        </MediaActionsMenu>
      ) : (
        <PresentationSource identifier={sourceIdentifier} style={{ alignSelf: "flex-start" }}>
          <MediaActionsMenu media={mediaActions}>
            <Pressable
              accessibilityRole="imagebutton"
              accessibilityLabel={props.alt ?? "Markdown image"}
              accessibilityHint={
                mediaActions.actions.length > 0 ? "Touch and hold for media actions" : undefined
              }
              onPress={() =>
                props.onPressPreview(
                  withGallery({
                    kind: "image",
                    uri: uri!,
                    name: props.actionsSource?.name ?? props.alt ?? "Image",
                    sourceIdentifier,
                    actionsSource: props.actionsSource,
                  }),
                )
              }
              style={{ alignSelf: "flex-start" }}
            >
              <View
                className="items-center justify-center overflow-hidden rounded-[10px] border border-border bg-md-code-bg"
                style={frameStyle}
              >
                <ThreadMarkdownImageRequest
                  key={`${props.sourceKey}:${retry?.revision ?? 0}`}
                  uri={uri}
                  cacheKey={
                    props.cacheKey && hasRetriedUri
                      ? `${props.cacheKey}:r${retry.revision}`
                      : props.cacheKey
                  }
                  format={props.format}
                  onLoad={(size) =>
                    setDecoded((current) =>
                      current?.sourceKey === props.sourceKey
                        ? current
                        : { sourceKey: props.sourceKey, size },
                    )
                  }
                  onError={() => setFailure({ uri: props.uri, failed: true })}
                />
              </View>
            </Pressable>
          </MediaActionsMenu>
        </PresentationSource>
      )}
      {props.alt ? (
        <Text selectable className="text-xs text-foreground-muted">
          {props.alt}
        </Text>
      ) : null}
    </View>
  );
}

function ThreadMarkdownImageRequest(props: {
  readonly uri: string;
  readonly cacheKey: string | undefined;
  readonly onLoad: (sourceSize: { width: number; height: number }) => void;
  readonly onError: () => void;
  readonly format?: "svg";
}) {
  const [loaded, setLoaded] = useState(false);

  return (
    <>
      {props.format === "svg" ? (
        <ThreadMarkdownSvg
          uri={props.uri}
          onLoad={(size) => {
            setLoaded(true);
            if (size) props.onLoad(size);
          }}
          onError={props.onError}
        />
      ) : (
        <Image
          source={{ uri: props.uri, cacheKey: props.cacheKey }}
          contentFit="contain"
          cachePolicy="memory-disk"
          accessible={false}
          onLoad={(event) => {
            setLoaded(true);
            props.onLoad(event.source);
          }}
          onError={props.onError}
          style={{ width: "100%", height: "100%", opacity: loaded ? 1 : 0 }}
        />
      )}
      {loaded ? null : (
        <View
          pointerEvents="none"
          style={[StyleSheet.absoluteFill, { alignItems: "center", justifyContent: "center" }]}
        >
          <Text className="text-xs text-foreground-muted">Loading image…</Text>
        </View>
      )}
    </>
  );
}

function ThreadMarkdownSvg(props: {
  readonly uri: string;
  readonly onLoad: (size: { width: number; height: number } | null) => void;
  readonly onError: () => void;
}) {
  const document = useAtomValue(svgDocumentAtom(props.uri));
  const onLoad = useEffectEvent(props.onLoad);
  const onError = useEffectEvent(props.onError);
  useEffect(() => {
    if (AsyncResult.isSuccess(document)) onLoad(document.value.size);
    else if (AsyncResult.isFailure(document)) onError();
  }, [document]);
  const ast = AsyncResult.isSuccess(document) ? document.value.ast : null;
  return <SvgAst ast={ast} override={{ width: "100%", height: "100%", accessible: false }} />;
}

export function ThreadMarkdownImage(props: {
  readonly environmentId: EnvironmentId;
  readonly resource: Extract<
    AssetResource,
    { readonly _tag: "attachment" | "media-file" | "draft-workspace-file" | "tool-output-image" }
  >;
  readonly alt: string | null;
  readonly srcFragment?: string;
  readonly actionsSource?: MediaActionsSource;
  readonly onPressPreview: (source: FilePreviewSource) => void;
}) {
  const withGallery = useFilePreviewGallery();
  const workspaceMutationId = useContext(WorkspaceMutationIdContext);
  const visible = useContext(ThreadMediaVisibleContext);
  const assetUrl = useAssetUrlState(
    props.environmentId,
    props.resource,
    props.resource._tag === "media-file" ? workspaceMutationId : undefined,
    { priority: visible ? "high" : "low", mediaKind: "image" },
  );
  const refreshAssetUrl = useRefreshAssetUrl(props.environmentId, props.resource);
  const resourceKey =
    props.resource._tag === "attachment"
      ? `attachment:${props.resource.attachmentId}`
      : props.resource._tag === "tool-output-image"
        ? `tool-output:${props.resource.itemId}:${props.resource.index}`
        : `workspace:${props.resource.path}`;
  const sourceKey =
    assetUrl._tag === "Success" && assetUrl.fileRevision !== undefined
      ? `${resourceKey}@${assetUrl.fileRevision}`
      : resourceKey;

  return (
    <ThreadMarkdownImageView
      uri={assetUrl._tag === "Success" ? assetUrl.url + (props.srcFragment ?? "") : null}
      cacheKey={
        assetUrl._tag === "Success"
          ? assetImageCacheKey(props.environmentId, props.resource, assetUrl.fileRevision)
          : undefined
      }
      sourceKey={sourceKey}
      sourceIdentifier={filePreviewSourceIdentifier({
        kind: "image",
        environmentId: props.environmentId,
        resource: props.resource,
      })}
      unavailable={assetUrl._tag === "Failure"}
      onRetry={
        assetUrl._tag === "Failure" && assetUrl.reason === "tool-image-unavailable"
          ? undefined
          : async () => {
              const url = await refreshAssetUrl();
              return url === null ? null : url + (props.srcFragment ?? "");
            }
      }
      unavailableDetail={
        assetUrl._tag === "Failure" && assetUrl.reason === "missing-file-access"
          ? MISSING_FILE_ACCESS_MESSAGE
          : assetUrl._tag === "Failure" && assetUrl.reason === "tool-image-unavailable"
            ? TOOL_IMAGE_UNAVAILABLE_MESSAGE
            : undefined
      }
      knownSize={assetUrl._tag === "Success" ? assetUrl.imageDimensions : undefined}
      format={
        (props.resource._tag === "media-file" || props.resource._tag === "draft-workspace-file") &&
        /\.svg$/i.test(props.resource.path)
          ? "svg"
          : undefined
      }
      alt={props.alt}
      actionsSource={props.actionsSource}
      onPressPreview={(source) => {
        const { uri: _uri, ...rest } = source as FilePreviewSource & { uri?: string };
        props.onPressPreview(
          withGallery({
            ...rest,
            gallery: undefined,
            environmentId: props.environmentId,
            resource: props.resource,
            ...(props.srcFragment === undefined ? {} : { srcFragment: props.srcFragment }),
          }),
        );
      }}
    />
  );
}

export function ThreadMarkdownImageUnavailable(props: { readonly alt: string | null }) {
  return (
    <ThreadMarkdownImageView
      uri={null}
      sourceKey="unavailable"
      unavailable
      alt={props.alt}
      onPressPreview={() => undefined}
    />
  );
}
/** A URL image. A loopback address means the environment's machine, so it loads from there or says why it can't. */
export function ThreadMarkdownDirectImage(props: {
  readonly environmentId: EnvironmentId;
  readonly uri: string;
  readonly alt: string | null;
  readonly actionsSource?: MediaActionsSource | undefined;
  readonly onPressPreview: (source: FilePreviewSource) => void;
}) {
  const routed = useEnvironmentMediaUri(props.environmentId, props.uri);
  const actionsSource = routedActionsSource(props.actionsSource, routed.uri);
  return (
    <ThreadMarkdownImageView
      uri={routed.uri}
      sourceKey={routed.uri ?? props.uri}
      sourceIdentifier={filePreviewSourceIdentifier({
        kind: "image",
        uri: routed.uri ?? props.uri,
      })}
      format={
        /\.svg(?:[?#]|$)/i.test(props.uri) || props.uri.startsWith("data:image/svg+xml")
          ? "svg"
          : undefined
      }
      unavailable={routed.uri === null && routed.loading !== true}
      unavailableDetail={routed.reason}
      alt={props.alt}
      actionsSource={actionsSource}
      onPressPreview={props.onPressPreview}
    />
  );
}
