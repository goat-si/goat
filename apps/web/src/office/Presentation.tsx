/* oxlint-disable react/no-unstable-nested-components -- These callbacks return overlays, and are invoked as render functions. */
import type { OfficePackBlobs } from "../office-pack/officePackFiles";
import "~/i18n/groups/office";
import { useState, useSyncExternalStore } from "react";
import {
  FILE_SURFACE_SUBHEADER_CLASS,
  FileSurfaceAction,
  FileSurfaceLoading,
} from "~/components/files/fileSurfaceChrome";
import { selectRenderedContentOnSelectAll } from "~/components/files/selectRenderedContent";
import { ChevronLeftIcon, ChevronRightIcon } from "~/components/solar";
import { useWebT } from "~/timeline/webI18n";
import { OfficePages } from "./OfficePages";
import { createPresentationSession } from "./presentationSession";

export default function Presentation(props: {
  readonly bytes: ArrayBuffer;
  readonly pack: OfficePackBlobs;
  readonly onDetails: (text: string) => void;
  readonly onError: (cause: unknown) => void;
}) {
  const t = useWebT();
  const [session] = useState(() =>
    createPresentationSession({
      bytes: props.bytes,
      pack: props.pack,
      onDetails: props.onDetails,
      onError: props.onError,
    }),
  );
  const snapshot = useSyncExternalStore(session.subscribe, session.snapshot);

  if (!snapshot.slides) return <FileSurfaceLoading />;
  const slides = snapshot.slides;
  const page = snapshot.page;

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className={FILE_SURFACE_SUBHEADER_CLASS}>
        <FileSurfaceAction
          label={t("office.slide.previous")}
          disabled={page === 0}
          onPress={() => session.selectSlide(page - 1)}
        >
          <ChevronLeftIcon className="size-3.5" />
        </FileSurfaceAction>
        <span className="flex-1 text-center text-xs tabular-nums" aria-live="polite">
          {t("office.slide.position", {
            page: String(page + 1),
            count: String(slides.length),
          })}
        </span>
        <FileSurfaceAction
          label={t("office.slide.next")}
          disabled={page + 1 === slides.length}
          onPress={() => session.selectSlide(page + 1)}
        >
          <ChevronRightIcon className="size-3.5" />
        </FileSurfaceAction>
      </div>
      <div
        tabIndex={-1}
        className="flex min-h-0 flex-1 flex-col outline-none"
        onKeyDown={selectRenderedContentOnSelectAll}
      >
        <OfficePages
          controller={session.pagesController}
          pages={slides}
          kind="slide"
          overlay={(index) => (
            <>
              {slides[index]?.hidden ? (
                <div className="goat-office-slide-hidden pointer-events-none absolute inset-0" />
              ) : null}
              {snapshot.failed[index] ? (
                <p
                  role="status"
                  className="goat-office-slide-failed absolute inset-0 flex items-center justify-center p-4 text-xs text-foreground"
                >
                  {t("office.slide.drawFailed")}
                </p>
              ) : null}
            </>
          )}
          footer={(index) => {
            const slide = slides[index];
            return slide?.notes || slide?.hidden ? (
              <div className="space-y-1 text-xs text-muted-foreground">
                {slide.hidden ? <p>{t("office.slide.hidden")}</p> : null}
                {slide.notes ? (
                  <p
                    role="note"
                    aria-label={t("office.slide.speakerNotes")}
                    className="select-text whitespace-pre-wrap break-words"
                  >
                    {slide.notes}
                  </p>
                ) : null}
              </div>
            ) : null;
          }}
        />
      </div>
    </div>
  );
}
