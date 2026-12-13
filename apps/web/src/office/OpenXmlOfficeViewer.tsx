import "~/i18n/groups/office";
import "./officeViewer.css";
import { lazy, Suspense, useState, useSyncExternalStore } from "react";
import {
  FILE_SURFACE_SUBHEADER_CLASS,
  FileSurfaceLoading,
  FileSurfaceNotice,
} from "~/components/files/fileSurfaceChrome";
import { Button } from "~/components/ui/button";
import { useWebT } from "~/timeline/webI18n";
import { FilePasswordPrompt } from "./FilePasswordPrompt";
import type { OfficeFileSource, OpenXmlKind } from "./officePreviewProtocol";
import { createOpenXmlSession } from "./officeViewerSession";

const WordDocument = lazy(() => import("./WordDocument"));
const Spreadsheet = lazy(() => import("./Spreadsheet"));
const Presentation = lazy(() => import("./Presentation"));

export default function OpenXmlOfficeViewer(
  props: OfficeFileSource & { readonly kind: OpenXmlKind },
) {
  const t = useWebT();
  const [session] = useState(() =>
    createOpenXmlSession({
      src: props.src,
      kind: props.kind,
      sizeBytes: props.sizeBytes,
      allowLargeFile: props.allowLargeFile,
    }),
  );
  const snapshot = useSyncExternalStore(session.subscribe, session.snapshot);

  if (snapshot.status === "error" && snapshot.downloadTooLarge) {
    return (
      <div
        role="alert"
        className="flex min-h-0 flex-1 flex-col items-center justify-center gap-3 px-6 text-center text-xs leading-relaxed"
      >
        <p className="text-destructive">{snapshot.error}</p>
        {!props.allowLargeFile ? (
          <Button type="button" variant="outline" size="sm" onClick={props.onLoadAnyway}>
            {t("office.action.loadAnyway")}
          </Button>
        ) : null}
      </div>
    );
  }

  if (snapshot.status === "error") {
    return (
      <div
        role="alert"
        className="flex min-h-0 flex-1 flex-col items-center justify-center gap-1 px-6 text-center"
      >
        <p className="text-sm font-medium">{t("office.error.noPreviewTitle")}</p>
        <p className="max-w-sm text-xs leading-relaxed text-muted-foreground">
          {t("office.error.noPreviewDetail", { error: snapshot.error ?? "" })}
        </p>
      </div>
    );
  }

  if (snapshot.status === "password") {
    return (
      <FilePasswordPrompt
        incorrect={snapshot.incorrectPassword}
        onSubmit={session.submitPassword}
      />
    );
  }

  if (snapshot.status !== "ready" || !snapshot.prepared) {
    return <FileSurfaceLoading />;
  }

  const prepared = snapshot.prepared;

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      {snapshot.details ? (
        <div className={FILE_SURFACE_SUBHEADER_CLASS}>
          <span className="text-xs text-muted-foreground" aria-live="polite">
            {snapshot.details}
            {props.kind !== "xlsx" ? ` · ${t("office.view.fitToWidth")}` : ""}
          </span>
        </div>
      ) : null}
      {prepared.truncated ? (
        <FileSurfaceNotice>{t("office.notice.truncated")}</FileSurfaceNotice>
      ) : null}
      <Suspense fallback={<FileSurfaceLoading />}>
        {prepared.view ? (
          <Spreadsheet
            bytes={prepared.bytes}
            view={prepared.view}
            threadRef={props.threadRef}
            onDetails={session.setDetails}
            onError={session.failRender}
          />
        ) : props.kind === "docx" ? (
          <WordDocument
            bytes={prepared.bytes}
            threadRef={props.threadRef}
            onDetails={session.setDetails}
            onError={session.failRender}
          />
        ) : (
          <Presentation
            bytes={prepared.bytes}
            onDetails={session.setDetails}
            onError={session.failRender}
          />
        )}
      </Suspense>
    </div>
  );
}
