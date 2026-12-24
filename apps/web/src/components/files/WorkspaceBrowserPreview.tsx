import type { EnvironmentId, ScopedThreadRef } from "@goat2/contracts";
import { useState } from "react";

import { useAssetUrlRefresh, useAssetUrlState } from "~/assets/assetUrls";
import { Spinner } from "~/components/ui/spinner";
import { DownloadIcon } from "~/components/solar";
import { toastManager } from "~/components/ui/toast";

import { BrowserDocumentFrame, isPdfPreviewFile } from "./BrowserDocumentFrame";
import { refreshedRevision, workspaceAssetResource } from "./filePreviewMode";
import { usePdfViewState } from "./pdf/usePdfViewState";
import { FileSurfaceAction } from "./fileSurfaceChrome";
import "../../i18n/groups/fileView.ts";
import { useWebT, webT } from "../../i18n/index.ts";

/**
 * HTML runs in a sandboxed frame with an opaque origin, so a page cannot reach
 * the app's session or storage.
 */
export function WorkspaceBrowserPreview(props: {
  readonly environmentId: EnvironmentId;
  readonly threadRef: ScopedThreadRef;
  readonly draft: boolean;
  readonly absolutePath: string;
  readonly workspaceRoot: string;
  readonly title: string;
  readonly workspaceMutationId: string | null;
  readonly refreshRequestId: number;
}) {
  const t = useWebT();
  const pdf = isPdfPreviewFile(props.absolutePath);
  const [saving, setSaving] = useState(false);
  const resource = workspaceAssetResource({
    kind: pdf ? "media-file" : "workspace-file",
    threadRef: props.threadRef,
    draft: props.draft,
    workspaceRoot: props.workspaceRoot,
    absolutePath: props.absolutePath,
  });
  const workspaceRevision = refreshedRevision(props.workspaceMutationId, props.refreshRequestId);
  const documentId = `${props.environmentId}:${resource._tag}:${props.threadRef.threadId}:${props.absolutePath}`;
  const pdfViewState = usePdfViewState(documentId);
  const assetUrl = useAssetUrlState(
    props.environmentId,
    resource,
    pdf ? workspaceRevision : undefined,
  );
  const refreshAssetUrl = useAssetUrlRefresh(props.environmentId, resource);
  const fileRevision = pdf && assetUrl._tag === "Success" ? assetUrl.fileRevision : undefined;
  const revision = refreshedRevision(
    fileRevision ?? props.workspaceMutationId,
    props.refreshRequestId,
  );
  const revisionSuffix =
    revision === null
      ? ""
      : `${assetUrl._tag === "Success" && assetUrl.url.includes("?") ? "&" : "?"}${fileRevision !== undefined ? "file" : "workspace"}-revision=${encodeURIComponent(revision)}`;

  if (assetUrl._tag === "Failure") {
    return (
      <div className="flex min-h-0 flex-1 items-center justify-center px-6 text-center text-xs leading-relaxed text-destructive">
        {t("fileView.preview.loadFailed")}
      </div>
    );
  }
  if (
    assetUrl._tag !== "Success" ||
    (pdf && assetUrl.fileRevision === undefined && assetUrl.waiting)
  ) {
    return (
      <div className="flex min-h-0 flex-1 items-center justify-center text-muted-foreground">
        <Spinner size="lg" />
      </div>
    );
  }
  const saveAction = pdf ? (
    <FileSurfaceAction
      label={saving ? t("files.preview.preparing") : t("files.preview.save")}
      disabled={saving}
      onPress={() => {
        setSaving(true);
        void (async () => {
          const url = await refreshAssetUrl();
          if (!url) throw new Error(webT("files.preview.reconnect"));
          const response = await fetch(url);
          if (!response.ok) throw new Error(webT("files.preview.fileLoadFailed"));
          const downloadUrl = URL.createObjectURL(await response.blob());
          setTimeout(() => URL.revokeObjectURL(downloadUrl), 30_000);
          const anchor = document.createElement("a");
          anchor.href = downloadUrl;
          anchor.download = props.title.split(/[\\/]/).at(-1) || props.title;
          anchor.click();
        })()
          .catch((cause: unknown) =>
            toastManager.add({
              type: "error",
              title: webT("files.preview.saveFailedTitle"),
              description: cause instanceof Error ? cause.message : webT("files.preview.tryAgain"),
            }),
          )
          .finally(() => setSaving(false));
      }}
    >
      <DownloadIcon className="size-3.5" />
    </FileSurfaceAction>
  ) : null;
  return (
    <BrowserDocumentFrame
      trailingAction={saveAction}
      src={`${assetUrl.url}${revisionSuffix}`}
      documentKey={`${props.environmentId}:${resource._tag}:${props.threadRef.threadId}:${props.absolutePath}:${revision}`}
      documentId={documentId}
      pdfViewState={pdfViewState}
      title={props.title}
      pdf={pdf}
      onRetry={refreshAssetUrl}
      threadRef={props.threadRef}
    />
  );
}
