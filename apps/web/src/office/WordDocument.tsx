/* oxlint-disable react/no-array-index-key -- Text spans retain their order within an immutable page. */
/* oxlint-disable react/no-unstable-nested-components -- These callbacks return overlays, and are invoked as render functions. */
import type { OfficePackBlobs } from "../office-pack/officePackFiles";
import "~/i18n/groups/office";
import type { ScopedThreadRef } from "@goat2/contracts";
import { Fragment, useState, useSyncExternalStore } from "react";
import { openLinkFor } from "~/browser/useOpenLink";
import { FileSurfaceLoading } from "~/components/files/fileSurfaceChrome";
import { selectRenderedContentOnSelectAll } from "~/components/files/selectRenderedContent";
import { Tooltip, TooltipPopup, TooltipTrigger } from "~/components/ui/tooltip";
import { isImeComposingEvent } from "~/ui-state/ime";
import { OfficePages } from "./OfficePages";
import { layerFont, lineHeight, type WordLink, type WordOpened } from "./word-protocol";
import { createWordSession, type WordPageTextStore } from "./wordSession";

export default function WordDocument(props: {
  readonly bytes: ArrayBuffer;
  readonly pack: OfficePackBlobs;
  readonly password?: string | undefined;
  readonly createWorker?: (() => Worker) | undefined;
  readonly onOpened?: ((result: WordOpened) => void) | undefined;
  readonly onLimited?: (() => void) | undefined;
  readonly threadRef?: ScopedThreadRef | undefined;
  readonly onDetails: (text: string) => void;
  readonly onError: (cause: unknown) => void;
}) {
  const [session] = useState(() =>
    createWordSession({
      bytes: props.bytes,
      pack: props.pack,
      password: props.password,
      createWorker: props.createWorker,
      onOpened: props.onOpened,
      onLimited: props.onLimited,
      onDetails: props.onDetails,
      onError: props.onError,
    }),
  );
  const snapshot = useSyncExternalStore(session.subscribe, session.snapshot);

  if (!snapshot.pages) return <FileSurfaceLoading />;

  const follow = (
    link: WordLink,
    modifiers: { readonly metaKey: boolean; readonly ctrlKey: boolean; readonly button?: number },
  ) => {
    if (link.kind === "external") {
      void openLinkFor(props.threadRef, link.url, { event: modifiers }).catch((cause: unknown) =>
        console.error(cause),
      );
      return;
    }
    session.followBookmark(link.bookmark);
  };

  return (
    <div
      tabIndex={-1}
      className="flex min-h-0 flex-1 flex-col outline-none"
      onKeyDown={selectRenderedContentOnSelectAll}
      onScrollCapture={session.cancelBookmarkOnMove}
    >
      <OfficePages
        controller={session.pagesController}
        pages={snapshot.pages}
        kind="page"
        overlay={(index) => <WordTextLayer store={session.textStore(index)} follow={follow} />}
      />
    </div>
  );
}

function WordTextLayer(props: {
  readonly store: WordPageTextStore;
  readonly follow: (
    link: WordLink,
    modifiers: { readonly metaKey: boolean; readonly ctrlKey: boolean; readonly button?: number },
  ) => void;
}) {
  const { store, follow } = props;
  const spans = useSyncExternalStore(store.subscribe, store.snapshot);

  return (
    <div
      className="goat-office-text-layer absolute inset-0 overflow-hidden whitespace-pre"
      style={{
        containerType: "inline-size",
        fontFamily: layerFont,
        fontSize: 0,
        lineHeight,
        color: "transparent",
      }}
    >
      {spans.map((span, index) => {
        const text = (
          <span
            dir={span.dir}
            role={span.link ? "link" : undefined}
            tabIndex={span.link ? 0 : undefined}
            aria-label={span.title}
            className="goat-office-text-span absolute"
            style={{
              left: `${span.left * 100}%`,
              top: `${span.top * 100}%`,
              fontSize: `${span.size * 100}cqw`,
              transform: span.transform,
              cursor: span.link ? "pointer" : "text",
            }}
            onClick={(event) => {
              if (span.link && event.button === 0 && (getSelection()?.isCollapsed ?? true)) {
                follow(span.link, {
                  metaKey: event.metaKey,
                  ctrlKey: event.ctrlKey,
                  button: event.button,
                });
              }
            }}
            onKeyDown={(event) => {
              if (span.link && event.key === "Enter" && !isImeComposingEvent(event)) {
                event.preventDefault();
                follow(span.link, { metaKey: event.metaKey, ctrlKey: event.ctrlKey });
              }
            }}
          >
            {span.text}
          </span>
        );
        return (
          <Fragment key={index}>
            {span.title ? (
              <Tooltip>
                <TooltipTrigger render={text} />
                <TooltipPopup>{span.title}</TooltipPopup>
              </Tooltip>
            ) : (
              text
            )}
            {span.after === "br" ? <br /> : span.after === "tab" ? "\t" : null}
          </Fragment>
        );
      })}
    </div>
  );
}
