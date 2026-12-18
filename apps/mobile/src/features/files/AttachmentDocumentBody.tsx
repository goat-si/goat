import type { EnvironmentId } from "@goat2/contracts";
import { Platform, View } from "react-native";

import { EmptyState } from "../../components/ui/EmptyState";
import { useSafeGT } from "../../i18n/safeGT";
import type { useAttachmentDocument } from "../../lib/attachmentDocument";
import { NativeHeaderTopInset } from "../../native/NativeHeaderTopInset";
import { NativeScrollView } from "../../native/NativeScrollViewMarker";
import { HtmlRenderWebView } from "../threads/HtmlRenderWebView";
import { AudioFilePreview } from "./AudioFilePreview";
import { DelimitedFilePreview } from "./DelimitedFilePreview";
import { SelectableMarkdownText } from "../../native/SelectableMarkdownText";
import { ArchiveHtmlPreview } from "./ArchiveHtmlPreview";
import { FileMarkdownPreview, useMarkdownPreviewStyles } from "./FileMarkdownPreview";
import { FilePreviewLoading, FilePreviewNotice } from "./FilePreviewFeedback";
import { SourceFileSurface } from "./SourceFileSurface";
import { WorkspaceFileWebPreview } from "./WorkspaceFileWebPreview";

export function nativeViewerKind(kind: ReturnType<typeof useAttachmentDocument>["kind"]) {
  if (kind === "image") return "image" as const;
  if (kind === "pdf") return "pdf" as const;
  if (kind === "video" || kind === "unsupported") return "document" as const;
  return null;
}

function LocalMarkdownPreview({
  markdown,
  topInsetHandled,
}: {
  readonly markdown: string;
  readonly topInsetHandled?: boolean;
}) {
  const { nativeTextStyle } = useMarkdownPreviewStyles();
  return (
    <NativeScrollView
      className="flex-1 bg-sheet"
      contentInsetAdjustmentBehavior={topInsetHandled ? "never" : "automatic"}
      automaticallyAdjustsScrollIndicatorInsets={!topInsetHandled}
      contentContainerClassName="p-4"
    >
      <SelectableMarkdownText markdown={markdown} textStyle={nativeTextStyle} />
    </NativeScrollView>
  );
}

export function AttachmentDocumentBody(props: {
  readonly document: Pick<
    ReturnType<typeof useAttachmentDocument>,
    | "kind"
    | "activeMode"
    | "uri"
    | "content"
    | "table"
    | "error"
    | "needsText"
    | "retry"
    | "revision"
  >;
  readonly name: string;
  readonly environmentId: EnvironmentId | null;
  readonly htmlRender: boolean;
  readonly archiveHtml?: boolean;
  readonly topInsetHandled?: boolean;
  readonly nativeViewer: "pending" | "open" | "unavailable" | null;
  readonly nativeError: string | null;
  readonly onOpenNative: () => void;
}) {
  const gt = useSafeGT();
  const { document } = props;
  const parentHandled = Boolean(props.topInsetHandled);
  if (document.error) {
    return (
      <NativeHeaderTopInset
        enabled={!parentHandled}
        className="flex-1 items-center justify-center bg-sheet px-6"
      >
        <EmptyState
          title={gt("File unavailable")}
          detail={document.error}
          actionLabel={gt("Try again")}
          onAction={document.retry}
        />
      </NativeHeaderTopInset>
    );
  }
  if (props.nativeViewer !== null && props.nativeViewer !== "unavailable") {
    return (
      <NativeHeaderTopInset enabled={!parentHandled} className="flex-1 bg-sheet">
        <FilePreviewLoading message={gt("Opening in file viewer…")} />
      </NativeHeaderTopInset>
    );
  }
  // ZIP text entries are read into memory and have no file URI.
  if (document.needsText ? !document.content : !document.uri) {
    return (
      <NativeHeaderTopInset enabled={!parentHandled} className="flex-1 bg-sheet">
        <FilePreviewLoading message={gt("Loading file…")} />
      </NativeHeaderTopInset>
    );
  }
  if (document.needsText && document.content) {
    const { content, table } = document;
    const wrapTruncated = Boolean(content.truncated && !parentHandled);
    const innerTopHandled =
      Platform.OS === "ios" && Boolean(parentHandled || content.truncated);
    return (
      <NativeHeaderTopInset enabled={wrapTruncated} className="flex-1 bg-sheet">
        {content.truncated ? (
          <FilePreviewNotice title={gt("Partial file")}>
            {gt("Preview limited to the first 1 MB. Save or share the file to read it in full.")}
          </FilePreviewNotice>
        ) : null}
        {table && document.activeMode === "table" ? (
          <DelimitedFilePreview table={table} topInsetHandled={innerTopHandled} />
        ) : document.activeMode === "markdown" && props.environmentId ? (
          <FileMarkdownPreview
            cwd=""
            relativePath=""
            environmentId={props.environmentId}
            threadId={null}
            markdown={content.text}
            captured
            topInsetHandled={innerTopHandled}
          />
        ) : document.activeMode === "markdown" ? (
          <LocalMarkdownPreview markdown={content.text} topInsetHandled={innerTopHandled} />
        ) : document.activeMode === "html" && props.archiveHtml ? (
          <ArchiveHtmlPreview html={content.text} topInsetHandled={innerTopHandled} />
        ) : (
          <SourceFileSurface
            contents={content.text}
            path={props.name}
            headerInsetTop={innerTopHandled ? 0 : undefined}
            selectable={!props.archiveHtml}
          />
        )}
      </NativeHeaderTopInset>
    );
  }
  if (!document.uri) return null;
  if (document.kind === "audio") {
    return (
      <NativeHeaderTopInset enabled={!parentHandled} className="flex-1 bg-sheet">
        <AudioFilePreview key={document.revision} uri={document.uri} onRetry={document.retry} />
      </NativeHeaderTopInset>
    );
  }
  if (document.kind === "html") {
    return props.htmlRender ? (
      <HtmlRenderWebView
        key={document.uri}
        uri={document.uri}
        title={props.name}
        nested={false}
        topInsetHandled={parentHandled}
      />
    ) : (
      <WorkspaceFileWebPreview uri={document.uri} topInsetHandled={parentHandled} />
    );
  }
  return (
    <NativeHeaderTopInset
      enabled={!parentHandled}
      className="flex-1 items-center justify-center bg-sheet px-6"
    >
      <EmptyState
        title={gt("No preview for this file")}
        detail={
          props.nativeError ??
          gt("No app on this device can show this format. Save or share it to open it elsewhere.")
        }
        actionLabel={gt("Try again")}
        onAction={props.onOpenNative}
      />
    </NativeHeaderTopInset>
  );
}
