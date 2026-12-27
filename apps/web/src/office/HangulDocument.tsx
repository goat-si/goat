import "~/i18n/groups/office";
import type { ScopedThreadRef } from "@goat2/contracts";
import { useState } from "react";
import { FileSurfaceNotice } from "~/components/files/fileSurfaceChrome";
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
  readonly onDetails: (text: string) => void;
  readonly onError: (cause: unknown) => void;
}) {
  const t = useWebT();
  const [attempt, setAttempt] = useState<{ readonly number: number; readonly password: string | undefined }>({ number: 0, password: undefined });
  const [locked, setLocked] = useState<{ readonly incorrect: boolean } | null>(null);
  const [notices, setNotices] = useState({ truncated: false, linkedPictures: false });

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

  return (
    <>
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
        onOpened={(result) => setNotices({ truncated: result.truncated ?? false, linkedPictures: result.linkedPictures ?? false })}
        onLimited={() => setNotices((last) => (last.truncated ? last : { ...last, truncated: true }))}
        onError={(cause) => {
          const code = isPreviewError(cause) ? cause.code : undefined;
          if (code === "password-required" || code === "password-incorrect") setLocked({ incorrect: code === "password-incorrect" });
          else props.onError(cause);
        }}
      />
    </>
  );
}
