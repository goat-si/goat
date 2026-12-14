import { filePreviewDelimiter } from "@goat2/shared/delimitedPreview";
import type { AssetResource, EnvironmentId, ScopedThreadRef } from "@goat2/contracts";
import { formatAttachmentSize } from "~/lib/attachmentUpload.ts";
import { readFilePreviewResponse } from "@goat2/client-runtime/file-preview";
import { settlePromise } from "~/lib/atomCommands.ts";
import * as AsyncResult from "effect/reactivity/AsyncResult";
import * as Cause from "effect/Cause";
import {
  filePreviewKind,
  officePreviewKind,
  FILE_TEXT_PREVIEW_MAX_BYTES,
} from "@goat2/shared/filePreview";
import {
  ChevronRightIcon,
  DownloadIcon,
  TrashIcon as Trash2Icon,
  TextWrapIcon as WrapTextIcon,
  XIcon,
  CheckIcon,
  CodeIcon,
  CopyIcon,
  EyeIcon,
  TableIcon,
} from "~/components/solar";
import { createPortal } from "react-dom";
import { lazy, Suspense, useEffect, useRef, useState } from "react";

import { useAssetUrlRefresh } from "~/assets/assetUrls";
import ChatMarkdown from "~/components/ChatMarkdown";
import { maskMarkdownFrontmatter } from "@goat2/shared/markdownFrontmatter";
import { MediaImagePreview } from "~/components/media/MediaImagePreview";
import { MediaVideoPlayer } from "~/components/media/MediaVideoPlayer";
import { ScrollArea } from "~/components/ui/scroll-area";
import { toastManager } from "~/components/ui/toast";
import { useCopyToClipboard } from "~/hooks/useCopyToClipboard";
import { useClientSettings } from "~/hooks/useSettings";
import { cn } from "~/lib/utils";
import { useWebT, webT } from "~/timeline/webI18n";

import { BinaryFilePreview } from "./BinaryFilePreview";
import { AudioPreview } from "./AudioPreview";
import { BrowserDocumentFrame } from "./BrowserDocumentFrame";
import { DelimitedTablePreview } from "./DelimitedTablePreview";
import {
  FILE_SURFACE_SUBHEADER_CLASS,
  FileSurfaceAction,
  FileSurfaceFailure,
  FileSurfaceLoading,
  FileSurfaceNotice,
} from "./fileSurfaceChrome";

const LargeTextViewer = lazy(() => import("./LargeTextViewer"));

const OfficeFilePreview = lazy(() =>
  import("./OfficeFilePreview").then((module) => ({ default: module.OfficeFilePreview })),
);

const FontFilePreview = lazy(() =>
  import("./FontFilePreview").then((module) => ({ default: module.FontFilePreview })),
);

const MermaidFilePreview = lazy(() =>
  import("./MermaidFilePreview").then((module) => ({ default: module.MermaidFilePreview })),
);

const SourcePreview = lazy(() => import("./ReadOnlySourcePreview"));

const STALE_URL_MS = 5 * 60_000;
const blobKeys = new WeakMap<Blob, string>();
let nextBlobKey = 0;

function blobKey(blob: Blob) {
  let key = blobKeys.get(blob);
  if (key === undefined) {
    key = `blob:${nextBlobKey++}`;
    blobKeys.set(blob, key);
  }
  return key;
}

export function ReadOnlySourcePreview(props: { name: string; text: string; wordWrap?: boolean }) {
  return (
    <Suspense fallback={<FileSurfaceLoading className="p-4" />}>
      <SourcePreview {...props} />
    </Suspense>
  );
}

function renderedToggleLabel(
  t: ReturnType<typeof useWebT>,
  mode: "markdown" | "mermaid" | "html" | "table",
  rendered: boolean,
): string {
  if (mode === "mermaid") return t(rendered ? "files.preview.mermaidSource" : "files.preview.mermaidRendered");
  if (mode === "markdown") return t(rendered ? "files.preview.markdownSource" : "files.preview.markdownRendered");
  if (mode === "table") return t(rendered ? "files.preview.tableSource" : "files.preview.table");
  return t(rendered ? "files.preview.htmlSource" : "files.preview.htmlRendered");
}

export function AttachmentFilePreview(props: {
  name: string;
  mimeType: string;
  sizeBytes: number;
  file?: Blob | null;
  asset?:
    | { environmentId: EnvironmentId; attachmentId: string }
    | {
        environmentId: EnvironmentId;
        resource: Extract<AssetResource, { _tag: "media-file" | "draft-workspace-file" }>;
      };
  htmlRender?: boolean;
  threadRef?: ScopedThreadRef;
  origin?: string;
  actionsTarget?: HTMLElement | null;
  onRemove?: () => void;
  onClose?: () => void;
}) {
  const t = useWebT();
  const kind = filePreviewKind(props);
  const officeKind = officePreviewKind(props);
  const delimiter = filePreviewDelimiter(props);
  const renderedMode =
    kind === "mermaid"
      ? "mermaid"
      : kind === "markdown"
        ? "markdown"
        : kind === "html"
          ? "html"
          : delimiter
            ? "table"
            : null;
  const attachmentId =
    props.asset && "attachmentId" in props.asset ? props.asset.attachmentId : undefined;
  const { copyToClipboard, isCopied } = useCopyToClipboard({ target: props.name });
  // useAssetUrlRefresh keys its callback on these objects, so they must stay cached.
  const assetResource = props.asset && "resource" in props.asset ? props.asset.resource : null;
  const attachmentResource = attachmentId
    ? {
        _tag: "attachment" as const,
        attachmentId,
        fileName: props.name,
        mimeType: props.mimeType,
        disposition: "inline" as const,
      }
    : null;
  const resource = assetResource ?? attachmentResource;
  const downloadResource = resource
    ? resource._tag === "draft-workspace-file"
      ? resource
      : { ...resource, disposition: "attachment" as const }
    : null;
  const refresh = useAssetUrlRefresh(
    props.file ? null : (props.asset?.environmentId ?? null),
    props.file ? null : resource,
  );
  const prepareDownload = useAssetUrlRefresh(props.asset?.environmentId ?? null, downloadResource);
  const [saving, setSaving] = useState(false);
  const [localUrl, setLocalUrl] = useState<string | null>(null);
  const [remoteUrl, setRemoteUrl] = useState<string | null>(null);
  const [rendered, setRendered] = useState(true);
  const [revision, setRevision] = useState(0);
  const [content, setContent] = useState<{ text: string; truncated: boolean } | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [contentError, setContentError] = useState<string | null>(null);
  const copyContents = useRef<(() => Promise<string>) | null>(null);
  const authorizedAt = useRef(0);
  useEffect(() => {
    if (!props.file) return;
    const url = URL.createObjectURL(props.file);
    // oxlint-disable-next-line react/set-state-in-effect -- Publish an object URL only after its cleanup is registered for this Blob.
    setLocalUrl(url);
    return () => URL.revokeObjectURL(url);
  }, [props.file]);
  useEffect(() => {
    if (props.file) return;
    let cancelled = false;
    // oxlint-disable-next-line react/set-state-in-effect -- A new preview request clears its previous URL and error.
    setRemoteUrl(null);
    setError(null);
    void refresh()
      .then((url) => {
        if (cancelled) return;
        if (!url) throw new Error(webT("files.preview.reconnect"));
        authorizedAt.current = Date.now();
        setRemoteUrl(url);
      })
      .catch((cause: unknown) => {
        if (!cancelled)
          setError(cause instanceof Error ? cause.message : webT("files.preview.unavailable"));
      });
    return () => {
      cancelled = true;
    };
    // oxlint-disable-next-line react/exhaustive-effect-dependencies -- Retry must reauthorize the remote file.
  }, [props.file, refresh, revision]);
  const url = props.file ? localUrl : remoteUrl;
  const streamsText =
    kind === "text" &&
    (props.sizeBytes > FILE_TEXT_PREVIEW_MAX_BYTES ||
      (props.sizeBytes === 0 && (!resource || resource._tag === "attachment")));
  const needsText =
    kind === "text" || kind === "markdown" || kind === "mermaid" || (kind === "html" && !rendered);
  useEffect(() => {
    if (!needsText || streamsText || !url) return;
    const controller = new AbortController();
    // oxlint-disable-next-line react/set-state-in-effect -- A new external resource must clear the previous response before loading.
    setContent(null);
    setContentError(null);
    const file = props.file;
    void (async () => {
      if (!file && Date.now() - authorizedAt.current > STALE_URL_MS) {
        const target = await refresh();
        if (controller.signal.aborted) return;
        if (!target) throw new Error(webT("files.preview.reconnect"));
        authorizedAt.current = Date.now();
        if (target !== url) {
          setRemoteUrl(target);
          return;
        }
      }
      const response = file
        ? { ok: true, body: file.stream() }
        : await fetch(url, {
            signal: controller.signal,
            ...(props.sizeBytes > 0
              ? { headers: { Range: `bytes=0-${FILE_TEXT_PREVIEW_MAX_BYTES}` } }
              : {}),
            cache: revision === 0 ? "default" : "reload",
          });
      const result = await readFilePreviewResponse(response, controller.signal);
      if (!controller.signal.aborted) setContent(result);
    })().catch((cause: unknown) => {
      if (!controller.signal.aborted)
        setContentError(cause instanceof Error ? cause.message : webT("files.preview.loadFailed"));
    });
    return () => controller.abort();
  }, [url, needsText, streamsText, revision, props.sizeBytes, props.file, refresh]);
  const failure = error ?? (needsText ? contentError : null);
  const defaultWordWrap = useClientSettings((settings) => settings.wordWrap);
  const [wordWrapOverride, setWordWrapOverride] = useState<boolean | null>(null);
  const wordWrap = wordWrapOverride ?? defaultWordWrap;
  const showsRawText =
    failure === null &&
    needsText &&
    (content !== null || streamsText) &&
    !(delimiter && rendered) &&
    !((kind === "markdown" || kind === "mermaid") && rendered);

  const save = () => {
    setSaving(true);
    void settlePromise(async () => {
      let file = props.file;
      if (!file) {
        const target = await prepareDownload();
        if (!target) throw new Error(webT("files.preview.reconnect"));
        const response = await fetch(target);
        if (!response.ok) throw new Error(webT("files.preview.fileLoadFailed"));
        file = await response.blob();
      }
      // Blob downloads keep desktop's custom app scheme from navigating to an external browser.
      const downloadUrl = URL.createObjectURL(file);
      // Scheduled before the click so the URL is revoked even if the click throws.
      setTimeout(() => URL.revokeObjectURL(downloadUrl), 30_000);
      const anchor = document.createElement("a");
      anchor.href = downloadUrl;
      anchor.download = props.name;
      anchor.click();
    }).then((result) => {
      if (!AsyncResult.isSuccess(result)) {
        const cause = Cause.squash(result.cause);
        toastManager.add({
          type: "error",
          title: webT("files.preview.saveFailedTitle"),
          description: cause instanceof Error ? cause.message : webT("files.preview.tryAgain"),
        });
      }
      setSaving(false);
    });
  };

  const retryMedia = props.file
    ? undefined
    : async () => {
        const renewed = await refresh();
        if (!renewed) throw new Error(webT("files.preview.reconnect"));
        authorizedAt.current = Date.now();
        setRemoteUrl(renewed);
        return renewed;
      };

  const basename = props.name.split(/[\\/]/).at(-1) ?? "";
  const dotIndex = basename.lastIndexOf(".");
  const extension =
    dotIndex > 0 && dotIndex < basename.length - 1 ? basename.slice(dotIndex + 1) : null;

  const body = failure ? (
    <FileSurfaceFailure
      message={failure}
      onRetry={() => {
        setError(null);
        setRevision((value) => value + 1);
      }}
    />
  ) : streamsText && url ? (
    <Suspense fallback={<FileSurfaceLoading />}>
      <LargeTextViewer
        key={`${url}:${rendered}:${revision}`}
        name={props.name}
        src={url}
        sizeBytes={props.sizeBytes}
        onRetry={() => setRevision((value) => value + 1)}
        delimiter={rendered ? delimiter : null}
        copyContents={copyContents}
        wordWrap={wordWrap}
      />
    </Suspense>
  ) : !url || (needsText && !content) ? (
    <FileSurfaceLoading />
  ) : needsText && content ? (
    delimiter && rendered ? (
      <DelimitedTablePreview name={props.name} text={content.text} delimiter={delimiter} />
    ) : kind === "mermaid" && rendered ? (
      <Suspense fallback={<FileSurfaceLoading />}>
        <MermaidFilePreview text={content.text} />
      </Suspense>
    ) : kind === "markdown" && rendered ? (
      <ScrollArea className="min-h-0 flex-1">
        <ChatMarkdown
          text={maskMarkdownFrontmatter(content.text)}
          cwd={undefined}
          className="mx-auto max-w-4xl px-6 py-5"
        />
      </ScrollArea>
    ) : (
      <ReadOnlySourcePreview name={props.name} text={content.text} wordWrap={wordWrap} />
    )
  ) : kind === "archive" || kind === "sqlite" ? (
    <BinaryFilePreview
      key={revision}
      src={url}
      name={props.name}
      kind={kind}
      onRetry={() => setRevision((value) => value + 1)}
    />
  ) : kind === "font" ? (
    <Suspense fallback={<FileSurfaceLoading />}>
      <FontFilePreview src={url} name={props.name} />
    </Suspense>
  ) : officeKind ? (
    <Suspense fallback={<FileSurfaceLoading />}>
      <OfficeFilePreview
        key={`${url}:${officeKind}:${revision}`}
        src={url}
        name={props.name}
        kind={officeKind}
        sizeBytes={props.sizeBytes}
        threadRef={props.threadRef}
      />
    </Suspense>
  ) : kind === "pdf" || kind === "html" ? (
    <BrowserDocumentFrame
      src={url}
      title={props.name}
      pdf={kind === "pdf"}
      documentId={
        kind !== "pdf"
          ? undefined
          : props.file
            ? blobKey(props.file)
            : props.asset
              ? JSON.stringify(props.asset)
              : undefined
      }
      onRetry={props.file ? undefined : refresh}
      htmlRender={props.htmlRender === true}
      threadRef={props.threadRef}
    />
  ) : kind === "audio" ? (
    <AudioPreview src={url} name={props.name} onError={() => setError(webT("files.preview.audioFailed"))} />
  ) : kind === "video" ? (
    <div className="flex min-h-0 flex-1 items-center justify-center bg-black">
      <MediaVideoPlayer
        src={url}
        label={props.name}
        preload="metadata"
        className="max-h-full w-full"
        videoClassName="max-h-full max-w-full"
        onRetry={retryMedia}
      />
    </div>
  ) : kind === "image" ? (
    <MediaImagePreview src={url} name={props.name} mimeType={props.mimeType} onRetry={retryMedia} />
  ) : (
    <div className="flex min-h-0 flex-1 flex-col items-center justify-center gap-1 px-6 text-center">
      <p className="text-sm font-medium">{t("files.preview.noPreview")}</p>
      <p className="max-w-sm text-xs leading-relaxed text-muted-foreground">
        {extension
          ? t("files.preview.saveToOpenExt", { extension })
          : t("files.preview.saveToOpen")}
      </p>
    </div>
  );

  const actions = (
    <>
      {renderedMode ? (
        <FileSurfaceAction
          label={renderedToggleLabel(t, renderedMode, rendered)}
          pressed={rendered}
          onPress={() => setRendered((value) => !value)}
        >
          {rendered ? (
            <CodeIcon className="size-3.5" />
          ) : renderedMode === "table" ? (
            <TableIcon className="size-3.5" />
          ) : (
            <EyeIcon className="size-3.5" />
          )}
        </FileSurfaceAction>
      ) : null}
      {showsRawText ? (
        <FileSurfaceAction
          label={wordWrap ? t("files.preview.wrapOff") : t("files.preview.wrapOn")}
          pressed={wordWrap}
          onPress={() => setWordWrapOverride(!wordWrap)}
        >
          <WrapTextIcon className="size-3.5" />
        </FileSurfaceAction>
      ) : null}
      {content || streamsText ? (
        <FileSurfaceAction
          label={isCopied ? t("files.preview.copied") : content?.truncated ? t("files.preview.copyPreview") : t("files.preview.copyContents")}
          onPress={() => {
            if (content) {
              void copyToClipboard(content.text, undefined);
              return;
            }
            const copy = copyContents.current;
            if (!copy) {
              toastManager.add({
                type: "error",
                title: webT("files.preview.copyFailedTitle"),
                description: webT("files.preview.copyWait"),
              });
              return;
            }
            void copy()
              .then((text) => copyToClipboard(text, undefined))
              .catch((cause: unknown) =>
                toastManager.add({
                  type: "error",
                  title: webT("files.preview.copyFailedTitle"),
                  description: cause instanceof Error ? cause.message : webT("files.preview.tryAgainShort"),
                }),
              );
          }}
        >
          {isCopied ? <CheckIcon className="size-3.5" /> : <CopyIcon className="size-3.5" />}
        </FileSurfaceAction>
      ) : null}
      {url ? (
        <FileSurfaceAction
          label={saving ? t("files.preview.preparing") : t("files.preview.save")}
          disabled={saving}
          onPress={save}
        >
          <DownloadIcon className="size-3.5" />
        </FileSurfaceAction>
      ) : null}
      {props.onRemove ? (
        <FileSurfaceAction label={t("files.preview.removeDraft")} onPress={props.onRemove}>
          <Trash2Icon className="size-3.5" />
        </FileSurfaceAction>
      ) : null}
      {props.onClose ? (
        <FileSurfaceAction label={t("files.preview.close")} onPress={props.onClose}>
          <XIcon className="size-3.5" />
        </FileSurfaceAction>
      ) : null}
    </>
  );
  return (
    <div data-glass-layer className="flex min-h-0 flex-1 flex-col overflow-hidden bg-background">
      {props.actionsTarget === undefined ? (
        <div className={cn(FILE_SURFACE_SUBHEADER_CLASS)} data-surface-subheader>
          <div className="flex min-w-0 flex-1 items-center text-xs">
            <span className="shrink-0 px-0.5 text-muted-foreground">
              {props.origin ?? t("files.preview.origin")}
            </span>
            <ChevronRightIcon className="mx-1 size-3.5 shrink-0 text-muted-foreground/60" />
            <span aria-current="page" className="min-w-0 truncate px-0.5 font-medium text-foreground">
              {props.name}
            </span>
            {props.sizeBytes > 0 ? (
              <span className="ml-2 shrink-0 text-muted-foreground">
                {formatAttachmentSize(props.sizeBytes)}
              </span>
            ) : null}
          </div>
          {actions}
        </div>
      ) : props.actionsTarget ? createPortal(actions, props.actionsTarget) : null}
      {content?.truncated ? (
        <FileSurfaceNotice>
          {props.sizeBytes > 0
            ? t("files.preview.truncatedSized", { size: props.sizeBytes.toLocaleString() })
            : t("files.preview.truncated")}
        </FileSurfaceNotice>
      ) : null}
      {body}
    </div>
  );
}
