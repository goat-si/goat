// A "#seq" reference (Cycle 06): hover or focus previews the event as plain text, a click jumps to it and highlights
// it. A seq the view does not hold is read exactly (afterSeq: seq - 1, limit: 1, the answer must carry that seq); a
// compacted, pre-join or tombstoned event shows as unavailable.
import { useId, useState } from "react";
import { useWebT } from "../i18n/index.ts";
import { type BoardStore, useBoardSelector } from "../features/board/index.ts";

const PREVIEW_CHARS = 160;

export function BoardSeqLink({ seq, store, onJump }: { readonly seq: number; readonly store: BoardStore; readonly onJump: (seq: number) => void }) {
  const t = useWebT();
  const id = useId();
  const [open, setOpen] = useState(false);
  const cached = useBoardSelector(store, (snapshot) => snapshot.view.events.find((event) => event.seq === seq));
  const lookup = useBoardSelector(store, (snapshot) => snapshot.lookups.get(seq));
  const event = cached ?? (lookup?.state === "found" ? lookup.event : undefined);
  const unavailable = !event && lookup?.state === "unavailable";
  const show = () => {
    setOpen(true);
    if (!cached) void store.lookupSeq(seq);
  };
  const jump = () => {
    if (cached) { onJump(seq); return; }
    setOpen(true);
    void store.revealSeq(seq).then(found => { if (found) onJump(seq); });
  };
  const preview = event ? (event.text.length > PREVIEW_CHARS ? event.text.slice(0, PREVIEW_CHARS) + "\u2026" : event.text) : unavailable ? t("board.unavailable") : "\u2026";
  return (
    <span className="board-seq">
      <button
        type="button"
        className="board-seq__link"
        data-board-seq-link={seq}
        data-unavailable={unavailable ? "true" : undefined}
        aria-label={t("board.jump", { seq })}
        aria-describedby={open ? id : undefined}
        onMouseEnter={show}
        onMouseLeave={() => setOpen(false)}
        onFocus={show}
        onBlur={() => setOpen(false)}
        onClick={jump}
      >
        #{seq}
      </button>
      {open ? (
        <span id={id} role="tooltip" className="board-seq__preview" data-board-seq-preview={seq}>{preview}</span>
      ) : null}
    </span>
  );
}

