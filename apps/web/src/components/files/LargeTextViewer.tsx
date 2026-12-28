import { useEffect, useImperativeHandle, useRef, useState, type RefObject } from "react";
import { parseDelimitedPreview } from "@goat2/client/delimited-preview";
import { formatAttachmentSize } from "~/lib/attachmentUpload.ts";
import { useClientSettings } from "~/hooks/useSettings";
import { FileSurfaceFailure, FileSurfaceLoading, FileSurfaceNotice } from "./fileSurfaceChrome";
import {
  LARGE_TEXT_MAX_COLUMNS,
  PREVIEW_PAGE_ROWS,
  type TextPreviewResult,
} from "./largeTextProtocol";
import VirtualTablePreview from "./VirtualTablePreview";
import { useWebLocale, type WebLocale } from "~/i18n/index.ts";
import { useWebT, webT } from "~/timeline/webI18n";
import { localizeLargeTextError } from "../../files/largeTextErrors.ts";

const FIRST_SCREEN_BYTES = 16 * 1024;

type CountNoun = "row" | "column" | "line";
const COUNT_KEYS = {
  row: ["files.preview.rowOne", "files.preview.rowOther"],
  column: ["files.preview.columnOne", "files.preview.columnOther"],
  line: ["files.preview.lineOne", "files.preview.lineOther"],
} as const;

function countLabel(t: ReturnType<typeof useWebT>, locale: WebLocale, count: number, noun: CountNoun) {
  return t(COUNT_KEYS[noun][count === 1 ? 0 : 1], { count: count.toLocaleString(locale) });
}

function firstScreen(text: string, delimiter: "," | "\t" | null, complete: boolean) {
  if (!text || text.includes("\0")) return [];
  const rows = delimiter
    ? parseDelimitedPreview(text, delimiter, {
        maxRows: PREVIEW_PAGE_ROWS * 2 + 1,
        maxColumns: LARGE_TEXT_MAX_COLUMNS + 1,
        maxCellLength: FIRST_SCREEN_BYTES,
      }).rows
    : text
        .replace(/\r?\n$|\r$/, "")
        .split(/\r\n|\n|\r/)
        .slice(0, PREVIEW_PAGE_ROWS * 2 + 1)
        .map((line) => [line]);
  // A byte range can end inside a quoted record or a UTF-8 character.
  if (!complete) rows.pop();
  return rows.slice(0, PREVIEW_PAGE_ROWS * 2);
}

export default function LargeTextViewer(props: {
  readonly name: string;
  readonly src?: string;
  readonly text?: string;
  readonly sizeBytes?: number;
  readonly onRetry?: () => void;
  readonly copyContents?: RefObject<(() => Promise<string>) | null>;
  readonly delimiter: "," | "\t" | null;
  readonly revealLine?: number | null;
  readonly revealRequestId?: number;
  /** A preview's own wrap toggle; omitted follows the word wrap setting. */
  readonly wordWrap?: boolean;
}) {
  const t = useWebT();
  const locale = useWebLocale();
  const [meta, setMeta] = useState<Extract<TextPreviewResult, { type: "meta" }> | null>(null);
  const [pages, setPages] = useState(new Map<number, string[][]>());
  const [error, setError] = useState<string | null>(null);
  const worker = useRef<Worker | null>(null);
  const copyPending = useRef<{
    resolve: (text: string) => void;
    reject: (cause: Error) => void;
  } | null>(null);
  const pending = useRef(new Set<number>());
  const defaultWordWrap = useClientSettings((settings) => settings.wordWrap);
  const wordWrap = props.wordWrap ?? defaultWordWrap;
  // oxlint-disable-next-line goat/react-effect-budget -- Own the prefix fetch and indexing worker, cancelling requests and pending copies when the source changes or unmounts.
  useEffect(() => {
    // oxlint-disable-next-line react/set-state-in-effect -- A replacement source must discard the previous worker's error and pages.
    setError(null);
    setMeta(null);
    setPages(new Map());
    const controller = new AbortController();
    let indexed = false;
    let prefetched = false;
    const paintFirstScreen = (text: string, complete: boolean) => {
      if (indexed || controller.signal.aborted) return;
      const rows = firstScreen(text, props.delimiter, complete);
      if (!rows.length) return;
      prefetched = true;
      setPages(
        new Map(
          [0, PREVIEW_PAGE_ROWS]
            .filter((start) => start < rows.length)
            .map((start) => [
              start / PREVIEW_PAGE_ROWS,
              rows.slice(start, start + PREVIEW_PAGE_ROWS),
            ]),
        ),
      );
      const widest = rows.reduce((max, row) => Math.max(max, row.length), 1);
      setMeta({
        type: "meta",
        count: rows.length,
        columns: Math.min(LARGE_TEXT_MAX_COLUMNS, widest),
        columnsTruncated: widest > LARGE_TEXT_MAX_COLUMNS,
        complete: false,
      });
    };
    const startWorker = () => {
      if (controller.signal.aborted) return;
      const engine = new Worker(new URL("./largeText.worker.ts", import.meta.url), {
        type: "module",
      });
      worker.current = engine;
      engine.addEventListener("message", (event: MessageEvent<TextPreviewResult>) => {
        const result = event.data;
        if (result.type === "copy") {
          copyPending.current?.resolve(result.text);
          copyPending.current = null;
        } else if (result.type === "error") {
          copyPending.current?.reject(new Error(localizeLargeTextError(result.message, webT)));
          copyPending.current = null;
          if (result.operation !== "copy") setError(result.message);
        } else if (result.type === "meta") {
          indexed = true;
          if (prefetched) {
            setPages(new Map());
            pending.current.clear();
            prefetched = false;
          }
          setMeta(result);
        } else if (result.type === "page") {
          pending.current.delete(result.index);
          setPages((old) => {
            const previous = old.get(result.index);
            if (
              previous?.length === result.rows.length &&
              previous.every(
                (row, index) =>
                  row.length === result.rows[index]!.length &&
                  row.every((cell, column) => cell === result.rows[index]![column]),
              )
            )
              return old;
            const next = new Map(old);
            next.delete(result.index);
            next.set(result.index, result.rows);
            if (next.size > 12) next.delete([...next.keys()].find((key) => key !== 0)!);
            return next;
          });
        }
      });
      engine.addEventListener("error", () => {
        copyPending.current?.reject(new Error(webT("files.preview.viewerStopped")));
        copyPending.current = null;
        setError(webT("files.preview.viewerFailed"));
      });
      engine.postMessage(
        {
          type: "open",
          src: props.src,
          text: props.text,
          sizeBytes: props.sizeBytes,
          delimiter: props.delimiter,
        },
        [],
      );
    };
    const scheduleWorker = () => {
      if (prefetched) requestAnimationFrame(() => requestAnimationFrame(startWorker));
      else startWorker();
    };
    // Only this bounded prefix is parsed on the main thread. Indexing the full
    // file and fetching later pages remain in the worker.
    if (props.sizeBytes === 0) {
      startWorker();
    } else if (props.text !== undefined) {
      paintFirstScreen(
        props.text.slice(0, FIRST_SCREEN_BYTES),
        props.text.length <= FIRST_SCREEN_BYTES,
      );
      scheduleWorker();
    } else if (props.src) {
      void fetch(props.src, {
        headers: { Range: `bytes=0-${FIRST_SCREEN_BYTES - 1}` },
        cache: "no-store",
        signal: controller.signal,
      })
        .then(async (response) => {
          if (
            !response.ok ||
            Number(response.headers.get("content-length")) > FIRST_SCREEN_BYTES ||
            response.status !== 206
          ) {
            await response.body?.cancel();
            return;
          }
          const total = Number(response.headers.get("content-range")?.split("/")[1]);
          paintFirstScreen(await response.text(), total <= FIRST_SCREEN_BYTES);
        })
        .catch(() => {
          // The worker reports authorization, network and format failures.
        })
        .finally(scheduleWorker);
    } else startWorker();
    return () => {
      controller.abort();
      copyPending.current?.reject(new Error(webT("files.preview.previewClosed")));
      copyPending.current = null;
      worker.current?.terminate();
      worker.current = null;
      pending.current.clear();
    };
  }, [props.src, props.text, props.delimiter, props.sizeBytes]);
  useImperativeHandle(
    props.copyContents,
    () => () =>
      new Promise<string>((resolve, reject) => {
        if (!worker.current) {
          reject(new Error(webT("files.preview.fileUnavailable")));
          return;
        }
        if (copyPending.current) {
          reject(new Error(webT("files.preview.copyBusy")));
          return;
        }
        copyPending.current = { resolve, reject };
        worker.current.postMessage({ type: "copy" }, []);
      }),
    [],
  );
  if (error)
    return (
      <FileSurfaceFailure message={localizeLargeTextError(error, t)} {...(props.onRetry ? { onRetry: props.onRetry } : {})} />
    );
  if (!meta || (meta.count > 0 && !pages.has(0))) return <FileSurfaceLoading />;
  const header = props.delimiter ? pages.get(0)?.[0] : undefined;
  return (
    <div className="relative flex min-h-0 flex-1 flex-col">
      <div
        className="flex min-h-10 shrink-0 flex-wrap items-center gap-x-1 border-b border-border/60 px-3 py-2 text-xs text-muted-foreground tabular-nums"
        role="status"
      >
        {props.delimiter
          ? `${countLabel(t, locale, Math.max(0, meta.count - 1), "row")} · ${countLabel(t, locale, meta.count ? meta.columns : 0, "column")}`
          : countLabel(t, locale, meta.count, "line")}
        {meta.complete && meta.sizeBytes !== undefined
          ? ` · ${meta.sizeBytes === 0 ? t("files.preview.zeroBytes") : formatAttachmentSize(meta.sizeBytes)}`
          : ` · ${t("files.preview.indexing")}`}
      </div>
      {!meta.complete ? (
        <div className="pointer-events-none absolute inset-x-0 bottom-0 z-20">
          <FileSurfaceNotice>{t("files.preview.loadingRest")}</FileSurfaceNotice>
        </div>
      ) : null}
      {meta.columnsTruncated ? (
        <FileSurfaceNotice>{t("files.preview.columnsTruncated")}</FileSurfaceNotice>
      ) : null}
      {meta.count > 0 ? (
        <VirtualTablePreview
          name={props.name}
          count={meta.count}
          columns={meta.columns}
          header={header}
          source={!props.delimiter}
          wrap={wordWrap}
          revealLine={meta.complete ? (props.revealLine ?? null) : null}
          revealRequestId={props.revealRequestId ?? 0}
          getRows={(page) => pages.get(page)}
          loadPage={(page) => {
            if (pending.current.has(page)) return;
            pending.current.add(page);
            worker.current?.postMessage({ type: "page", index: page });
          }}
        />
      ) : (
        <div className="flex flex-1 items-center justify-center p-6 text-xs text-muted-foreground">
          {t("files.preview.empty")}
        </div>
      )}
    </div>
  );
}
