import "~/i18n/groups/office";
import type { ScopedThreadRef } from "@goat2/contracts";
import { useState } from "react";
import { FileSurfaceNotice } from "~/components/files/fileSurfaceChrome";
import { Button } from "~/components/ui/button";
import type { OfficePackBlobs } from "~/office-pack/officePackFiles";
import { useWebT } from "~/timeline/webI18n";
import { FilePasswordPrompt } from "./FilePasswordPrompt";
import { isPreviewError } from "./previewFailure";
import WordDocument from "./WordDocument";

const createHangulWorker = () => new Worker(new URL("./hangul.worker.ts", import.meta.url), { type: "module" });

/** A Hangul document in the Word viewer's pages. Only the engine can tell whether a password is needed, so it is asked for here. */
export default function HangulDocument(props: {
  readonly bytes: ArrayBuffer;
  readonly pack: OfficePackBlobs;
  readonly threadRef?: ScopedThreadRef | undefined;
  readonly onSave?: (() => void) | undefined;
  readonly onDetails: (text: string) => void;
  readonly onError: (cause: unknown) => void;
}) {
  const t = useWebT();
  const [attempt, setAttempt] = useState<{ readonly number: number; readonly password: string | undefined }>({ number: 0, password: undefined });
  const [locked, setLocked] = useState<{ readonly incorrect: boolean } | null>(null);
  const [lost, setLost] = useState(false);
  const [notices, setNotices] = useState({ damaged: false, truncated: false, linkedPictures: false });

  if (locked) {
    return (
      <FilePasswordPrompt
        incorrect={locked.incorrect}
        onSubmit={(password) => {
          setLocked(null);
          setAttempt((last) => ({ number: last.number + 1, password }));
        }}
      />
    );
  }

  const saveButton = props.onSave ? (
    <Button type="button" size={lost ? "sm" : "xs"} variant="outline" onClick={props.onSave}>
      {t("files.preview.save")}
    </Button>
  ) : null;

  if (lost) {
    return (
      <div role="alert" className="flex min-h-0 flex-1 flex-col items-center justify-center gap-3 px-6 text-center">
        <div className="flex flex-col gap-1">
          <p className="text-sm font-medium">{t("office.error.noPreviewTitle")}</p>
          <p className="max-w-sm text-xs leading-relaxed text-muted-foreground">{t("office.notice.damaged")}</p>
        </div>
        {saveButton}
      </div>
    );
  }

  return (
    <>
      {notices.damaged ? (
        <FileSurfaceNotice>
          <span className="flex flex-wrap items-center gap-x-3 gap-y-1">
            {t("office.notice.damaged")}
            {saveButton}
          </span>
        </FileSurfaceNotice>
      ) : null}
      {notices.truncated ? <FileSurfaceNotice>{t("office.notice.truncated")}</FileSurfaceNotice> : null}
      {notices.linkedPictures ? <FileSurfaceNotice>{t("office.notice.linkedPictures")}</FileSurfaceNotice> : null}
      <WordDocument
        key={attempt.number}
        bytes={props.bytes}
        pack={props.pack}
        password={attempt.password}
        createWorker={createHangulWorker}
        threadRef={props.threadRef}
        onDetails={props.onDetails}
        onOpened={(result) =>
          setNotices({
            damaged: result.damaged ?? false,
            truncated: result.truncated ?? false,
            linkedPictures: result.linkedPictures ?? false,
          })
        }
        onLimited={() => setNotices((last) => (last.truncated ? last : { ...last, truncated: true }))}
        onError={(cause) => {
          const code = isPreviewError(cause) ? cause.code : undefined;
          if (code === "password-required" || code === "password-incorrect") setLocked({ incorrect: code === "password-incorrect" });
          else if (code === "hangul-damaged") setLost(true);
          else props.onError(cause);
        }}
      />
    </>
  );
}
