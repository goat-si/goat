// The pasted-text viewer: a .txt chip's whole body in a dialog, for pastes of 5 MB and more. Its own chunk, loaded
// through deferredPastedTextViewer.ts (nothing of it is in the entry bundle). A worker indexes the body in 64-line
// chunks (pastedText.worker.ts); rows are fixed-height lines on a scaled track (pastedTextIndex.ts); Cmd/Ctrl+F searches
// in the worker and only the rows on screen draw their highlights. A line longer than a row continues on the next rows,
// so a 5 MB one-line body is readable to its end. A row edit (double-click, or Enter on the list) makes a new
// content-addressed revision of the chip in the composer; Cmd/Ctrl+Z and Shift+Cmd/Ctrl+Z walk the revisions made
// while the viewer is open.
import { useId, useRef, useState, useSyncExternalStore, type KeyboardEvent as ReactKeyboardEvent } from "react";
import { estimatePastedTextTokens } from "@goat2/client";
import {
  ChevronDownIcon,
  ChevronUpIcon,
  CopyIcon,
  FileTextIcon,
  RedoIcon,
  SearchIcon,
  UndoIcon,
  XIcon,
} from "../components/solar";
import { Dialog, DialogPopup, DialogTitle } from "../components/ui/dialog";
import { HintTooltip } from "../HintTooltip.tsx";
import { useWebLocale, useWebT } from "../i18n/index.ts";
import { isMacPlatform } from "../lib/utils";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { formatLargePasteLabel, revisePastedTextChip, type LargePasteChip } from "./largePaste.ts";
import {
  PASTED_TEXT_CHUNK_LINES,
  pastedTextRowHighlights,
  pastedTextSearchPattern,
  pastedTextViewport,
} from "./pastedTextIndex.ts";
import { PastedTextViewerModel } from "./pastedTextViewerModel.ts";

export interface PastedTextViewerProps {
  /** The chip to show; null keeps the viewer closed. */
  readonly chip: LargePasteChip | null;
  /** False: read-only (no line edits, no revisions). */
  readonly editable: boolean;
  readonly onClose: () => void;
  /** Swaps the chip for a revision in the composer; false when the composer refused it (a duplicate). */
  readonly onReplace: (id: string, next: LargePasteChip) => boolean;
}

/** Revisions kept for undo and redo while the viewer is open, by total characters (always at least one step). */
const HISTORY_MAX_CHARS = 32_000_000;
const ICON_BUTTON =
  "inline-flex size-6 shrink-0 items-center justify-center rounded-sm text-muted-foreground hover:bg-accent hover:text-foreground focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-ring disabled:pointer-events-none disabled:opacity-40";

interface RevisionHistory {
  readonly past: ReadonlyArray<LargePasteChip>;
  readonly future: ReadonlyArray<LargePasteChip>;
}

function boundHistory(chips: ReadonlyArray<LargePasteChip>): ReadonlyArray<LargePasteChip> {
  let total = 0;
  let from = chips.length;
  while (from > 0) {
    total += chips[from - 1]?.text.length ?? 0;
    if (total > HISTORY_MAX_CHARS && from < chips.length) break;
    from -= 1;
  }
  return from === 0 ? chips : chips.slice(from);
}

function keyIs(event: ReactKeyboardEvent, letter: string, code: string): boolean {
  const key = event.key.toLowerCase();
  return /^[a-z]$/u.test(key) ? key === letter : event.code === code;
}

export function PastedTextViewer(props: PastedTextViewerProps) {
  const { chip, onClose } = props;
  return (
    <Dialog
      open={chip !== null}
      onOpenChange={(open) => {
        if (!open) onClose();
      }}
    >
      <DialogPopup
        data-pasted-text-viewer=""
        showCloseButton={false}
        bottomStickOnMobile={false}
        className="h-[80vh] max-h-190 max-w-5xl overflow-hidden"
      >
        {chip ? (
          <PastedTextViewerBody chip={chip} editable={props.editable} onClose={onClose} onReplace={props.onReplace} />
        ) : null}
      </DialogPopup>
    </Dialog>
  );
}

function PastedTextViewerBody(props: {
  readonly chip: LargePasteChip;
  readonly editable: boolean;
  readonly onClose: () => void;
  readonly onReplace: (id: string, next: LargePasteChip) => boolean;
}) {
  const t = useWebT();
  const locale = useWebLocale();
  const { chip, editable, onClose, onReplace } = props;
  // One model per open viewer: it follows the chip through its revisions (the chip id changes, the viewer stays).
  // Its scroll element's ref callback is taken here once (stable, and the compiler never sees the model as a ref).
  const [{ model, attachList }] = useState(() => {
    const created = new PastedTextViewerModel(chip.text, chip.lineCount);
    return { model: created, attachList: created.attachScroller };
  });
  const state = useSyncExternalStore(model.subscribe, model.getSnapshot, model.getSnapshot);
  const [history, setHistory] = useState<RevisionHistory>({ past: [], future: [] });
  const searchRef = useRef<HTMLInputElement | null>(null);
  const hintId = useId();
  const macPlatform = typeof navigator !== "undefined" ? isMacPlatform(navigator.platform) : false;
  const view = pastedTextViewport(state.rowCount, state.viewportHeight, state.scrollTop);
  const pattern = pastedTextSearchPattern(state.query);
  const tokens = chip.estimatedTokens > 0 ? chip.estimatedTokens : estimatePastedTextTokens(chip.byteLength);

  const swapTo = (next: LargePasteChip, nextHistory: RevisionHistory): void => {
    if (!onReplace(chip.id, next)) return;
    model.load(next.text);
    setHistory(nextHistory);
  };
  const undo = () => {
    const previous = history.past.at(-1);
    if (!editable || !previous || state.busy) return;
    swapTo(previous, { past: history.past.slice(0, -1), future: [chip, ...history.future] });
  };
  const redo = () => {
    const next = history.future[0];
    if (!editable || !next || state.busy) return;
    swapTo(next, { past: boundHistory([...history.past, chip]), future: history.future.slice(1) });
  };
  const commitEdit = () => {
    if (!model.getSnapshot().editing) return;
    // The chip of this event: edits run one at a time (busy), so it is still the one on screen when the worker answers.
    // A viewer closed meanwhile (Close clicked from the editor) still gets the answer and swaps the revision in.
    const previous = chip;
    const pending = model.commitEdit();
    model.focusList();
    void pending.then((result) => {
      if (!result) return;
      const next = revisePastedTextChip(previous, result.text, result.meta);
      if (next.id !== previous.id && onReplace(previous.id, next)) {
        setHistory((current) => ({ past: boundHistory([...current.past, previous]), future: [] }));
      } else {
        // Refused (the same text is another chip already) or unchanged: the viewer shows the chip's body again.
        model.load(previous.text);
      }
    });
  };
  const beginEdit = (row: number) => {
    if (!editable || state.busy) return;
    model.beginEdit(row);
  };
  const copy = () => {
    const blob = model.copy();
    blob.catch(() => undefined);
    if (typeof ClipboardItem !== "undefined" && typeof navigator.clipboard?.write === "function") {
      // The promise goes into the ClipboardItem inside the click, so the write keeps the click's user activation.
      void navigator.clipboard.write([new ClipboardItem({ "text/plain": blob })]).then(() => model.markCopied(), () => undefined);
    } else if (typeof navigator.clipboard?.writeText === "function") {
      void blob.then((value) => value.text()).then((value) => navigator.clipboard.writeText(value)).then(() => model.markCopied(), () => undefined);
    }
  };

  const onKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>) => {
    if (isImeComposingEvent(event) || event.altKey) return;
    const mod = macPlatform ? event.metaKey && !event.ctrlKey : event.ctrlKey && !event.metaKey;
    if (!mod) return;
    if (keyIs(event, "f", "KeyF")) {
      // The viewer's own find: the thread's find bar stays closed (threadFindShortcut.ts skips prevented events).
      event.preventDefault();
      event.stopPropagation();
      searchRef.current?.focus();
      searchRef.current?.select();
      return;
    }
    // Text fields keep their own undo.
    if (event.target instanceof HTMLInputElement || event.target instanceof HTMLTextAreaElement) return;
    if (keyIs(event, "z", "KeyZ")) {
      event.preventDefault();
      if (event.shiftKey) redo();
      else undo();
    } else if (!macPlatform && !event.shiftKey && keyIs(event, "y", "KeyY")) {
      event.preventDefault();
      redo();
    }
  };

  const { search } = state;
  const matchLabel =
    state.query.length === 0
      ? null
      : search.count === 0
        ? search.done
          ? t("composer.pastedTextNoMatches")
          : t("composer.pastedTextSearching")
        : t("composer.pastedTextMatchCount", {
            current: (search.current + 1).toLocaleString(locale),
            total: search.count.toLocaleString(locale) + (search.capped ? "+" : ""),
          });

  const rows = [];
  for (let row = view.first; row < view.last; row += 1) {
    const chunk = state.chunks.get(Math.floor(row / PASTED_TEXT_CHUNK_LINES));
    const local = row % PASTED_TEXT_CHUNK_LINES;
    const line = chunk?.lines[local];
    const editing = state.editing?.row === row ? state.editing : null;
    rows.push(
      <PastedTextRow
        key={row}
        row={row}
        lineNumber={line === undefined || chunk?.continued.includes(local) === true ? null : line + 1}
        text={chunk?.texts[local] ?? null}
        pattern={pattern}
        active={search.active?.row === row ? search.active : null}
        onMatchMark={model.onMatchMark}
        editing={editing ? editing.text : null}
        editorWidth={Math.max(240, state.viewportWidth - 72)}
        editLabel={t("composer.pastedTextEditLine", { line: (line ?? row) + 1 })}
        onBeginEdit={editable ? beginEdit : null}
        onEditText={(text) => model.setEditText(text)}
        onCommit={commitEdit}
        onCancel={() => {
          model.cancelEdit();
          model.focusList();
        }}
      />,
    );
  }

  return (
    <div className="flex min-h-0 flex-1 flex-col" data-pasted-text-viewer-body="" onKeyDown={onKeyDown}>
      <div className="flex flex-wrap items-center gap-2 border-b border-border/60 px-3 py-2">
        <FileTextIcon className="size-4 shrink-0 text-muted-foreground" aria-hidden="true" />
        <DialogTitle className="min-w-0 truncate font-mono text-sm font-medium leading-5">{chip.fileName}</DialogTitle>
        <span className="shrink-0 text-xs text-muted-foreground tabular-nums">
          {formatLargePasteLabel(chip.byteLength, chip.lineCount, t)} · {t("composer.pastedTextTokens", { tokens })}
        </span>
        <div className="ms-auto flex min-w-0 items-center gap-1">
          <div className="flex h-7 min-w-0 items-center gap-1 rounded-md border border-border/80 px-2 focus-within:ring-1 focus-within:ring-ring">
            <SearchIcon className="size-3.5 shrink-0 text-muted-foreground" aria-hidden="true" />
            <input
              ref={searchRef}
              type="search"
              data-pasted-text-search=""
              value={state.query}
              placeholder={t("composer.pastedTextFind")}
              aria-label={t("composer.pastedTextFind")}
              className="w-40 min-w-0 bg-transparent text-xs outline-none placeholder:text-muted-foreground"
              onChange={(event) => model.setQuery(event.target.value)}
              onKeyDown={(event) => {
                if (isImeComposingEvent(event)) return;
                if (event.key === "Escape") {
                  // Escape ends the search, not the viewer (#5629): the query clears and focus goes back to the list,
                  // where the next Escape closes the viewer.
                  event.preventDefault();
                  event.stopPropagation();
                  if (state.query) model.setQuery("");
                  model.focusList();
                  return;
                }
                if (event.key !== "Enter") return;
                event.preventDefault();
                model.stepMatch(event.shiftKey ? -1 : 1);
              }}
            />
            {matchLabel !== null ? (
              <span role="status" data-pasted-text-match-count="" className="shrink-0 text-xs text-muted-foreground tabular-nums">
                {matchLabel}
              </span>
            ) : null}
            <button
              type="button"
              className={ICON_BUTTON}
              aria-label={t("composer.pastedTextPreviousMatch")}
              disabled={search.count === 0}
              onClick={() => model.stepMatch(-1)}
            >
              <ChevronUpIcon className="size-3.5" aria-hidden="true" />
            </button>
            <button
              type="button"
              className={ICON_BUTTON}
              aria-label={t("composer.pastedTextNextMatch")}
              disabled={search.count === 0}
              onClick={() => model.stepMatch(1)}
            >
              <ChevronDownIcon className="size-3.5" aria-hidden="true" />
            </button>
          </div>
          <button
            type="button"
            data-pasted-text-copy=""
            className="inline-flex h-7 items-center gap-1 rounded-sm px-2 text-xs text-muted-foreground hover:bg-accent hover:text-foreground focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-ring"
            onClick={copy}
          >
            <CopyIcon className="size-3.5" aria-hidden="true" />
            <span>{state.copied ? t("composer.pastedTextCopied") : t("composer.pastedTextCopy")}</span>
          </button>
          <button type="button" className={ICON_BUTTON} aria-label={t("composer.pastedTextCloseViewer")} onClick={onClose}>
            <XIcon className="size-3.5" aria-hidden="true" />
          </button>
        </div>
      </div>
      {state.failed ? (
        <div role="alert" className="border-b border-border/60 px-3 py-2 text-xs text-destructive">
          {t("composer.pastedTextViewerFailed")}
        </div>
      ) : null}
      <div
        ref={attachList}
        role="region"
        tabIndex={0}
        aria-label={chip.fileName}
        aria-describedby={editable ? hintId : undefined}
        data-pasted-text-list=""
        className="relative min-h-0 flex-1 overflow-auto font-mono text-xs focus-visible:outline-none"
        onScroll={(event) => model.setViewport(event.currentTarget.scrollTop, event.currentTarget.clientHeight, event.currentTarget.clientWidth)}
        onKeyDown={(event) => {
          if (event.target !== event.currentTarget || event.key !== "Enter" || isImeComposingEvent(event)) return;
          event.preventDefault();
          beginEdit(search.active?.row ?? view.first);
        }}
      >
        <div className="relative" style={{ height: view.trackHeight }}>
          <div className="absolute top-0 left-0 min-w-full" style={{ transform: "translateY(" + String(view.rowsTop) + "px)" }}>
            {rows}
          </div>
        </div>
      </div>
      {editable ? (
        <div className="flex items-center gap-2 border-t border-border/60 px-3 py-1.5 text-xs text-muted-foreground">
          <span id={hintId} className="min-w-0 truncate">{t("composer.pastedTextEditHint")}</span>
          {history.past.length > 0 ? (
            <span data-pasted-text-edited="" className="shrink-0 rounded-sm border border-border/80 px-1">
              {t("composer.pastedTextEdited")}
            </span>
          ) : null}
          <div className="ms-auto flex items-center gap-1">
            <HintTooltip label={t("composer.pastedTextUndoEdit")}>
              <button
                type="button"
                data-pasted-text-undo=""
                className={ICON_BUTTON}
                aria-label={t("composer.pastedTextUndoEdit")}
                disabled={history.past.length === 0 || state.busy}
                onClick={undo}
              >
                <UndoIcon className="size-3.5" aria-hidden="true" />
              </button>
            </HintTooltip>
            <HintTooltip label={t("composer.pastedTextRedoEdit")}>
              <button
                type="button"
                data-pasted-text-redo=""
                className={ICON_BUTTON}
                aria-label={t("composer.pastedTextRedoEdit")}
                disabled={history.future.length === 0 || state.busy}
                onClick={redo}
              >
                <RedoIcon className="size-3.5" aria-hidden="true" />
              </button>
            </HintTooltip>
          </div>
        </div>
      ) : null}
    </div>
  );
}

function PastedTextRow(props: {
  readonly row: number;
  /** The line's number on its first row; null on the rows that continue a long line. */
  readonly lineNumber: number | null;
  /** null while its chunk is on its way from the worker. */
  readonly text: string | null;
  readonly pattern: RegExp | null;
  readonly active: { readonly column: number; readonly length: number } | null;
  /** Every match mark's ref: the viewer finishes a sideways reveal once the mark it waits for is drawn. */
  readonly onMatchMark: (node: HTMLElement | null) => void;
  /** The editor's text while this row is being edited. */
  readonly editing: string | null;
  readonly editorWidth: number;
  readonly editLabel: string;
  readonly onBeginEdit: ((row: number) => void) | null;
  readonly onEditText: (text: string) => void;
  readonly onCommit: () => void;
  readonly onCancel: () => void;
}) {
  const { row, text, editing, onBeginEdit, onMatchMark } = props;
  const content = text ?? "";
  const segments = [];
  let at = 0;
  for (const range of pastedTextRowHighlights(content, props.pattern, props.active)) {
    if (range.start > at) segments.push(content.slice(at, range.start));
    segments.push(
      <mark
        key={range.start}
        ref={onMatchMark}
        data-pasted-text-match=""
        data-pasted-text-match-start={range.start}
        data-pasted-text-match-active={range.active ? "" : undefined}
        className={
          range.active
            ? "rounded-xs bg-foreground text-background"
            : "rounded-xs bg-foreground/15 text-foreground"
        }
      >
        {content.slice(range.start, range.end)}
      </mark>,
    );
    at = range.end;
  }
  if (at < content.length) segments.push(content.slice(at));
  return (
    <div
      data-pasted-text-row={row}
      data-pasted-text-continuation={props.lineNumber === null && text !== null ? "" : undefined}
      className="relative flex h-5 w-max min-w-full leading-5"
      onDoubleClick={onBeginEdit && text !== null ? () => onBeginEdit(row) : undefined}
    >
      <span
        aria-hidden={props.lineNumber === null || undefined}
        className="sticky left-0 z-1 w-14 shrink-0 pr-3 text-right text-muted-foreground tabular-nums select-none [background:var(--v1-overlay-dialog-surface)]"
      >
        {props.lineNumber ?? (text !== null ? "↳" : "")}
      </span>
      <span className="whitespace-pre pr-6 pl-3 text-foreground">{segments}</span>
      {editing !== null ? (
        <textarea
          // Mounted by a double-click or Enter: the row is edited at once.
          autoFocus
          data-pasted-text-editor=""
          aria-label={props.editLabel}
          value={editing}
          spellCheck={false}
          className="absolute top-0 left-14 z-10 max-h-60 min-h-5 resize-none overflow-auto rounded-sm border border-ring bg-background px-3 font-mono text-xs leading-5 text-foreground outline-none field-sizing-content"
          style={{ width: props.editorWidth }}
          onChange={(event) => props.onEditText(event.target.value)}
          onBlur={props.onCommit}
          onKeyDown={(event) => {
            if (isImeComposingEvent(event)) return;
            if (event.key === "Escape") {
              event.preventDefault();
              event.stopPropagation();
              props.onCancel();
            } else if (event.key === "Enter" && !event.shiftKey) {
              event.preventDefault();
              props.onCommit();
            }
          }}
        />
      ) : null}
    </div>
  );
}
