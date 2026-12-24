import { useGT } from "gt-react";
import type { ScopedThreadRef } from "@goat2/contracts";
import { useEffect, useEffectEvent, useLayoutEffect, useRef, useState, type Ref, type ReactNode } from "react";
import { urlNeedsEnvironmentRoute } from "~/browser/openEnvironmentUrl";
import { useOpenLink } from "~/browser/useOpenLink";
import { ChevronLeftIcon, ChevronRightIcon, XIcon } from "~/components/solar";
import { Input } from "~/components/ui/input";
import { observeResize } from "~/lib/observeResize";
import { isImeComposingEvent } from "~/ui-state/ime";
import { FileSurfaceFailure, FileSurfaceLoading } from "../fileSurfaceChrome";
import type { PDFDocumentProxy } from "./pdfEngine";
import {
  clampScale,
  layoutPages,
  pageAtOffset,
  visiblePages,
  type PdfSize,
  type PdfZoom,
} from "./pdfLayout";
import { findPdfMatches, indexPdfText } from "./pdfSearch";
import { usePdfDocument } from "./usePdfDocument";
import { PdfPage } from "./PdfPage";
import { PdfIconButton, PdfToolbar } from "./PdfToolbar";
import { isPdfFindShortcut } from "./pdfShortcuts";
import { usePdfViewState, type PdfViewState, type PdfReadingPosition } from "./usePdfViewState";
import "./pdfViewer.css";
import "../../../i18n/groups/fileView.ts";
import { useWebT, webT } from "../../../i18n/index.ts";

interface PdfFilePreviewProps {
  trailingAction?: ReactNode;
  src: string;
  title: string;
  onRetry?: (() => Promise<string | null>) | undefined;
  threadRef?: ScopedThreadRef | undefined;
  revision?: string | undefined;
  documentId?: string | undefined;
  viewState?: PdfReadingPosition | undefined;
}

export default function PdfFilePreview(props: PdfFilePreviewProps) {
  const saved = usePdfViewState(props.viewState ? undefined : props.documentId);
  const position = props.viewState ?? saved;
  return (
    <PdfResource
      key={props.revision ?? props.src}
      {...props}
      initialView={position.view}
      onViewChange={position.onViewChange}
    />
  );
}

interface PdfViewProps {
  initialView: PdfViewState;
  onViewChange: (view: PdfViewState) => void;
}

function PdfResource(props: PdfFilePreviewProps & PdfViewProps) {
  const [resource, setResource] = useState({ url: props.src, revision: 0 });
  const [retrying, setRetrying] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const retry = () => {
    setRetrying(true);
    setError(null);
    void (async () => {
      const url = props.onRetry ? await props.onRetry() : resource.url;
      if (!url) throw new Error(webT("files.preview.reconnect"));
      setResource((previous) => ({ url, revision: previous.revision + 1 }));
    })()
      .catch((cause: unknown) => {
        setError(cause instanceof Error ? cause.message : webT("fileView.pdf.reloadFailed"));
      })
      .finally(() => setRetrying(false));
  };
  if (retrying) return <FileSurfaceLoading action={props.trailingAction} />;
  if (error) return <FileSurfaceFailure action={props.trailingAction} message={error} onRetry={retry} />;
  return (
    <PdfSession
      trailingAction={props.trailingAction}
      key={resource.revision}
      url={resource.url}
      title={props.title}
      retry={retry}
      threadRef={props.threadRef}
      initialView={props.initialView}
      onViewChange={props.onViewChange}
    />
  );
}

function PdfSession(props: {
  url: string;
  title: string;
  retry: () => void;
  trailingAction?: ReactNode;
  threadRef: ScopedThreadRef | undefined;
  initialView: PdfViewState;
  onViewChange: (view: PdfViewState) => void;
}) {
  const t = useWebT();
  const pdf = usePdfDocument(props.url);
  if (pdf.status === "error")
    return (
      <FileSurfaceFailure action={props.trailingAction} message={pdf.error ?? t("fileView.pdf.openFailed")} onRetry={props.retry} />
    );
  if (!pdf.document) return <FileSurfaceLoading action={props.trailingAction} />;
  return (
    <PdfDocument
      trailingAction={props.trailingAction}
      document={pdf.document}
      title={props.title}
      retry={props.retry}
      threadRef={props.threadRef}
      initialView={props.initialView}
      onViewChange={props.onViewChange}
    />
  );
}

function PdfDocument(props: {
  document: PDFDocumentProxy;
  title: string;
  retry: () => void;
  trailingAction?: ReactNode;
  threadRef: ScopedThreadRef | undefined;
  initialView: PdfViewState;
  onViewChange: (view: PdfViewState) => void;
}) {
  const t = useWebT();
  const scroll = useRef<HTMLDivElement>(null);
  const findInput = useRef<HTMLInputElement>(null);
  const root = useRef<HTMLDivElement>(null);
  const anchor = useRef(props.initialView.anchor);
  const left = useRef(props.initialView.left);
  const openLink = useOpenLink(props.threadRef);
  const [sizes, setSizes] = useState<PdfSize[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [container, setContainer] = useState({ width: 0, height: 0 });
  const [top, setTop] = useState(0);
  const [zoom, setZoom] = useState<PdfZoom>(props.initialView.zoom);
  const [findOpen, setFindOpen] = useState(false);
  const [query, setQuery] = useState("");
  const [texts, setTexts] = useState<string[] | null>(null);
  const [searchError, setSearchError] = useState<Error | null>(null);
  const [matchIndex, setMatchIndex] = useState(0);

  useEffect(() => {
    let cancelled = false;
    void (async () => {
      const dimensions: PdfSize[] = [];
      for (let number = 1; number <= props.document.numPages; number++) {
        if (cancelled) return;
        const page = await props.document.getPage(number);
        const viewport = page.getViewport({ scale: 1 });
        dimensions.push({ width: viewport.width, height: viewport.height });
      }
      if (!cancelled) setSizes(dimensions);
    })().catch((cause: unknown) => {
      if (!cancelled)
        setError(cause instanceof Error ? cause.message : webT("fileView.pdf.readPagesFailed"));
    });
    return () => {
      cancelled = true;
    };
  }, [props.document]);

  useLayoutEffect(() => {
    const element = scroll.current;
    if (!element) return;
    return observeResize(element, () =>
      setContainer({ width: element.clientWidth, height: element.clientHeight }),
    );
  }, []);

  const pages = layoutPages(sizes, container, zoom);
  const current = pages.length ? pageAtOffset(pages, top + 16) : 0;
  const scale = pages[current]?.scale ?? 1;
  const visible = container.width > 0 ? visiblePages(pages, top, container.height) : [];
  const height = pages.length
    ? pages[pages.length - 1]!.top + pages[pages.length - 1]!.height + 16
    : 0;
  const width = pages.reduce((max, page) => Math.max(max, page.width + 32), container.width);

  // Preserve the logical page and its vertical offset across zoom and resize.
  useLayoutEffect(() => {
    const page = pages[Math.min(anchor.current.page, pages.length - 1)];
    if (!scroll.current || !page) return;
    const nextTop = Math.max(0, page.top - 16 + anchor.current.fraction * page.height);
    scroll.current.scrollTop = nextTop;
    scroll.current.scrollLeft = left.current;
    setTop(nextTop);
  }, [pages]);

  const navigate = (number: number) => {
    const index = Math.max(0, Math.min(pages.length - 1, number - 1));
    const page = pages[index];
    if (!page || !scroll.current) return;
    anchor.current = { page: index, fraction: 0 };
    props.onViewChange({ anchor: anchor.current, zoom, left: left.current });
    const nextTop = Math.max(0, page.top - 16);
    scroll.current.scrollTop = nextTop;
    setTop(nextTop);
  };

  useEffect(() => {
    if (!findOpen || texts || searchError) return;
    const controller = new AbortController();
    void indexPdfText(props.document, controller.signal)
      .then((pages) => {
        if (!controller.signal.aborted) setTexts(pages);
      })
      .catch((cause: unknown) => {
        if (!controller.signal.aborted)
          setSearchError(cause instanceof Error ? cause : new Error());
      });
    return () => controller.abort();
  }, [findOpen, props.document, texts, searchError]);

  const matches = findOpen && texts ? findPdfMatches(texts, query) : [];
  const selected = matches[matchIndex];
  const revealMatch = useEffectEvent((number: number) => navigate(number));
  useLayoutEffect(() => {
    if (selected) revealMatch(selected.page + 1);
    // Navigate before PdfPage's passive effect reveals the selected occurrence.
    // Navigating is driven by the selected match, not subsequent manual scrolling.
  }, [selected]);
  useEffect(() => {
    if (findOpen) findInput.current?.focus();
  }, [findOpen]);

  const nextMatch = (direction: number) => {
    if (!matches.length) return;
    const next = (matchIndex + direction + matches.length) % matches.length;
    setMatchIndex(next);
  };
  const showFind = () => {
    setFindOpen(true);
    findInput.current?.focus();
    findInput.current?.select();
  };

  if (error) return <FileSurfaceFailure action={props.trailingAction} message={error} onRetry={props.retry} />;
  return (
    <div
      ref={root}
      data-pdf-viewer=""
      role="region"
      aria-label={t("fileView.pdf.viewer", { name: props.title })}
      tabIndex={0}
      className="flex min-h-0 min-w-0 flex-1 flex-col outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring"
      onKeyDownCapture={(event) => {
        if (isPdfFindShortcut(event)) {
          event.preventDefault();
          event.stopPropagation();
          showFind();
        } else if (event.key === "Escape" && findOpen) {
          event.preventDefault();
          event.stopPropagation();
          setFindOpen(false);
          root.current?.focus();
        } else if (!(event.target instanceof HTMLInputElement)) {
          const page =
            event.key === "PageDown"
              ? current + 2
              : event.key === "PageUp"
                ? current
                : event.key === "Home"
                  ? 1
                  : event.key === "End"
                    ? pages.length
                    : null;
          if (page !== null) {
            event.preventDefault();
            navigate(page);
          }
        }
      }}
    >
      <PdfToolbar
        trailingAction={props.trailingAction}
        page={current + 1}
        count={pages.length}
        scale={scale}
        navigate={navigate}
        zoom={(value) => {
          const next = typeof value === "number" ? clampScale(value) : value;
          props.onViewChange({ anchor: anchor.current, zoom: next, left: left.current });
          setZoom(next);
        }}
        find={showFind}
        reload={props.retry}
      />
      {findOpen ? (
        <PdfFindBar
          inputRef={findInput}
          query={query}
          error={searchError}
          isSearching={!texts}
          currentMatch={matches.length ? matchIndex + 1 : 0}
          total={matches.length}
          onQueryChange={(value) => {
            setQuery(value);
            setMatchIndex(0);
          }}
          onNavigate={nextMatch}
          onClose={() => {
            setFindOpen(false);
            root.current?.focus();
          }}
        />
      ) : null}
      <div
        ref={scroll}
        className="scrollbar-gutter-both relative min-h-0 flex-1 overflow-auto bg-muted"
        onScroll={(event) => {
          const nextTop = event.currentTarget.scrollTop;
          const index = pageAtOffset(pages, nextTop + 16);
          const page = pages[index];
          if (page)
            anchor.current = {
              page: index,
              fraction: Math.max(0, (nextTop - page.top + 16) / page.height),
            };
          left.current = event.currentTarget.scrollLeft;
          props.onViewChange({ anchor: anchor.current, zoom, left: left.current });
          setTop(nextTop);
        }}
      >
        {!pages.length ? (
          <p role="status" className="p-4 text-xs text-muted-foreground">
            {t("fileView.pdf.loadingPages")}
          </p>
        ) : null}
        <div className="relative" style={{ width, height }}>
          {visible.map((page) => (
            <div
              key={page.index}
              className="absolute"
              style={{ top: page.top, left: (width - page.width) / 2 }}
            >
              <PdfPage
                document={props.document}
                number={page.index + 1}
                scale={page.scale}
                width={page.width}
                height={page.height}
                matches={matches}
                selected={selected?.page === page.index ? selected : undefined}
                navigate={navigate}
                openLink={openLink}
                needsEnvironmentRoute={(url) =>
                  urlNeedsEnvironmentRoute(props.threadRef?.environmentId ?? null, url)
                }
              />
            </div>
          ))}
        </div>
      </div>
    </div>
  );
}

function PdfFindBar({
  inputRef,
  query,
  error,
  isSearching,
  currentMatch,
  total,
  onQueryChange,
  onNavigate,
  onClose,
}: {
  inputRef: Ref<HTMLInputElement>;
  query: string;
  error: Error | null;
  isSearching: boolean;
  currentMatch: number;
  total: number;
  onQueryChange: (value: string) => void;
  onNavigate: (direction: number) => void;
  onClose: () => void;
}) {
  const gt = useGT();
  const matchCount = { current: currentMatch, total: total };
  return (
    <div
      role="search"
      aria-label={gt("Find in PDF")}
      className="flex shrink-0 flex-wrap items-center gap-1 border-b border-border px-2 py-1 text-xs"
    >
      <div className="min-w-24 flex-1">
        <Input
          ref={inputRef}
          size="compact"
          aria-label={gt("Find in PDF")}
          value={query}
          onChange={(event) => onQueryChange(event.target.value)}
          onKeyDown={(event) => {
            if (event.key === "Enter" && !isImeComposingEvent(event)) {
              event.preventDefault();
              onNavigate(event.shiftKey ? -1 : 1);
            }
          }}
        />
      </div>
      <span role="status" className="min-w-0 text-muted-foreground">
        {error ? (
          error.message || gt("Could not search this PDF.")
        ) : isSearching ? (
          gt("Searching…")
        ) : (
          <span className="whitespace-nowrap tabular-nums">
            <span aria-hidden>{gt("{current, number} of {total, number}", matchCount)}</span>
            <span className="sr-only">
              {gt("{current, number} of {total, number} matches", matchCount)}
            </span>
          </span>
        )}
      </span>
      <PdfIconButton label={gt("Previous match")} disabled={!total} onClick={() => onNavigate(-1)}>
        <ChevronLeftIcon />
      </PdfIconButton>
      <PdfIconButton label={gt("Next match")} disabled={!total} onClick={() => onNavigate(1)}>
        <ChevronRightIcon />
      </PdfIconButton>
      <PdfIconButton label={gt("Close find")} onClick={onClose}>
        <XIcon />
      </PdfIconButton>
    </div>
  );
}
