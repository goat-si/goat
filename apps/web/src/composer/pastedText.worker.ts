// The pasted-text viewer's worker: holds the body, its line and row index and the running search, so a 5 MB paste
// never blocks the composer's thread. Answers 64-row chunks, slices each search into 8 ms steps (a newer query replaces
// the run between steps), applies row edits and builds the revision's chip metadata, and streams a copy as a Blob built
// in 1 MiB parts. It holds no timer once a search is done, and the viewer terminates it when it closes.
import { buildPastedTextChipMeta } from "@goat2/client/composer-paste";
import {
  indexPastedText,
  pastedTextChunk,
  PastedTextSearchRun,
  replacePastedTextRow,
  type PastedTextIndex,
} from "./pastedTextIndex.ts";
import type { PastedTextViewerRequest, PastedTextViewerResult } from "./pastedTextViewerProtocol.ts";

const SEARCH_SLICE_MS = 8;
const COPY_PART_CHARS = 1 << 20;

let doc = -1;
let index: PastedTextIndex = indexPastedText("");
let search: PastedTextSearchRun | null = null;
let searchTimer: ReturnType<typeof setTimeout> | null = null;

function reply(result: PastedTextViewerResult): void {
  self.postMessage(result);
}

function stopSearch(): void {
  if (searchTimer !== null) clearTimeout(searchTimer);
  searchTimer = null;
  search = null;
}

function runSearch(run: PastedTextSearchRun, fromRow: number, landed: boolean): void {
  searchTimer = null;
  if (search !== run) return;
  const done = run.step(performance.now() + SEARCH_SLICE_MS, () => performance.now());
  let landing = null;
  if (!landed && run.count > 0) {
    // The first match at or after the current view while the run has reached it; else the first one found.
    const at = run.done ? run.firstFromRow(fromRow) : 0;
    const match = run.match(at);
    if (match) landing = { at, ...match };
  }
  reply({ type: "search", doc, generation: run.generation, count: run.count, done, capped: run.capped, landing });
  if (!done) searchTimer = setTimeout(() => runSearch(run, fromRow, landed || landing !== null), 0);
}

function copyBlob(): Blob {
  const text = index.text;
  const parts: string[] = [];
  let at = 0;
  while (at < text.length) {
    let end = Math.min(text.length, at + COPY_PART_CHARS);
    // Never split a surrogate pair between two parts.
    const last = text.charCodeAt(end - 1);
    if (end < text.length && last >= 0xd800 && last <= 0xdbff) end -= 1;
    parts.push(text.slice(at, end));
    at = end;
  }
  return new Blob(parts, { type: "text/plain" });
}

function handle(request: PastedTextViewerRequest): void {
  if (request.type === "load") {
    stopSearch();
    doc = request.doc;
    index = indexPastedText(request.text);
    reply({ type: "meta", doc, rowCount: index.rowCount });
    return;
  }
  if (request.type === "copy") {
    reply({ type: "copy", requestId: request.requestId, blob: copyBlob() });
    return;
  }
  if (request.doc !== doc) return;
  switch (request.type) {
    case "chunk":
      reply({ type: "chunk", doc, chunk: request.chunk, ...pastedTextChunk(index, request.chunk) });
      return;
    case "search": {
      stopSearch();
      const run = new PastedTextSearchRun(index, request.query, request.generation);
      search = run;
      runSearch(run, request.fromRow, false);
      return;
    }
    case "match": {
      if (!search || search.generation !== request.generation) return;
      const match = search.match(request.at);
      if (match) reply({ type: "match", doc, generation: request.generation, at: request.at, ...match });
      return;
    }
    case "edit": {
      stopSearch();
      const text = replacePastedTextRow(index, request.row, request.text);
      doc = request.nextDoc;
      index = indexPastedText(text);
      reply({ type: "edited", doc, rowCount: index.rowCount, text, meta: buildPastedTextChipMeta(text) });
      return;
    }
  }
}

self.addEventListener("message", (event: MessageEvent<PastedTextViewerRequest>) => {
  try {
    handle(event.data);
  } catch (cause) {
    reply({
      type: "error",
      operation: event.data.type,
      message: cause instanceof Error ? cause.message : String(cause),
    });
  }
});
