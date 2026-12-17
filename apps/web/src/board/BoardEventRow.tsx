// One board event in the timeline (Cycle 06). Text is always rendered as React text (never markup); "#12" references
// become BoardSeqLink buttons. External (untrusted_data) text carries a neutral badge and its source, also as plain
// text. The person's own posts show their delivery (posted, queued, accepted, read, resolved).
import type { BoardDeliveryState, BoardEvent } from "@goat2/contracts-rs";
import { useWebT, type WebTranslationKey } from "../i18n/index.ts";
import { splitSeqRefs, type BoardStore } from "../features/board/index.ts";
import { BoardSeqLink } from "./BoardSeqLink.tsx";

const KIND_KEYS: Readonly<Record<string, WebTranslationKey>> = {
  ask: "board.kind.ask", blocked: "board.kind.blocked", emergency: "board.kind.emergency", done: "board.kind.done",
  progress: "board.kind.progress", instruction: "board.kind.instruction", answer: "board.kind.answer",
  decision_ref: "board.kind.decision", system: "board.kind.system",
};

/** Kinds that ask for the person carry the live signal color; everything else stays neutral ink. */
const SIGNAL: Readonly<Record<string, "needs" | "danger">> = { ask: "needs", blocked: "danger", emergency: "danger" };

const DELIVERY_KEYS: Readonly<Record<BoardDeliveryState, WebTranslationKey>> = {
  posted: "board.receipt.posted", queued: "board.receipt.queued", accepted: "board.receipt.accepted", read: "board.receipt.read", resolved: "board.receipt.resolved",
};

function kindLabelKey(event: BoardEvent): WebTranslationKey | null {
  if (event.urgent && event.kind !== "emergency" && event.kind !== "blocked") return "board.kind.urgent";
  return KIND_KEYS[event.kind] ?? null;
}

export function BoardText({ text, store, onJump }: { readonly text: string; readonly store: BoardStore; readonly onJump: (seq: number) => void }) {
  return (
    <>
      {splitSeqRefs(text).map((part, index) => typeof part === "number"
        ? <BoardSeqLink key={index} seq={part} store={store} onJump={onJump} />
        : <span key={index}>{part}</span>)}
    </>
  );
}

export function BoardEventRow({ event, aliases, delivery, highlighted, store, onJump }: {
  readonly event: BoardEvent;
  readonly aliases?: ReadonlyMap<string, string | null>;
  readonly delivery: BoardDeliveryState | null;
  readonly highlighted: boolean;
  readonly store: BoardStore;
  readonly onJump: (seq: number) => void;
}) {
  const t = useWebT();
  const kindKey = kindLabelKey(event);
  const external = event.provenance.kind === "untrusted_data" ? event.provenance.source : null;
  const signal = SIGNAL[event.kind] ?? (event.urgent ? "needs" : undefined);
  return (
    <li className="board-event" data-board-seq={event.seq} data-board-kind={event.kind} data-highlighted={highlighted ? "true" : undefined}>
      <div className="board-event__meta">
        <span className="board-event__seq"><BoardSeqLink seq={event.seq} store={store} onJump={onJump} /></span>
        {event.channel && event.channel !== "main" ? <span className="board-chip">#{event.channel}</span> : null}
        {event.to.map(id => <span key={id} className="board-chip">→ {aliases?.get(id) ?? id}</span>)}
        {kindKey ? <span className="board-event__kind" data-signal={signal}>{t(kindKey)}</span> : null}
        {external !== null ? (
          <span className="board-badge" data-board-external="">{t("board.external")}<span className="board-badge__source">{external}</span></span>
        ) : null}
        {delivery !== null ? <span className="board-event__delivery" data-board-delivery={delivery}>{t(DELIVERY_KEYS[delivery])}</span> : null}
      </div>
      <p className="board-event__text"><BoardText text={event.text} store={store} onJump={onJump} /></p>
    </li>
  );
}

