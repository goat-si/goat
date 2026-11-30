// Read baselines for thread read state (readState.ts), kept by the always-mounted workspace so they hold whatever mode the
// person is in: a card flagged unread shows the host keeps read state (its card.unread then decides). Until then, the
// fallback's baseline per thread: threads present at this client's first full card sync keep the answer they had then
// (history is not news); a thread that first appears later starts from no answer, so the answer it arrives with is
// unread, even if it arrived while the person was in bot home or settings.
import { useEffect } from "react";
import { useHostSelector } from "../host/HostProvider.tsx";
import type { UiState, UiStore } from "../ui-state/uiState.ts";
import { excerptKey, prunedReadState } from "./readState.ts";
import { cardsSettled } from "../host/store.ts";

export function useReadBaselines(ui: UiState, setUi: UiStore["set"]): void {
  // Settled, not just caught up: while a machine's cards are sent again after its reset (R-D) they are briefly missing,
  // and their read state must not be pruned.
  const snap = useHostSelector((s) => ({ cards: s.state.cards, cardsCaughtUp: cardsSettled(s.state), fromCache: s.fromCache }));
  useEffect(() => {
    const cards = Object.values(snap.cards);
    if (!ui.hostReadState && cards.some((c) => c.unread === true)) { setUi({ hostReadState: true }); return; }
    if (ui.hostReadState) return;
    const firstSync = !ui.readBaselineDone;
    if (firstSync && !(snap.cardsCaughtUp && !snap.fromCache)) return;
    const seen = ui.firstSeenAnswers ?? {};
    const fresh = cards.filter((c) => c.kind !== "bot" && seen[c.id] === undefined && ui.readPositions?.[c.id] === undefined);
    if (fresh.length === 0 && !firstSync) return;
    setUi((st) => ({
      readBaselineDone: true,
      firstSeenAnswers: { ...st.firstSeenAnswers, ...Object.fromEntries(fresh.map((c) => [c.id, firstSync ? excerptKey(c.latestAnswerExcerpt) : ""])) },
    }));
  }, [snap.cards, snap.cardsCaughtUp, snap.fromCache, ui.hostReadState, ui.firstSeenAnswers, ui.readPositions, ui.readBaselineDone, setUi]);
  // After a full card sync, read state of threads the host no longer sends is dropped (and the old readMarks map, which
  // nothing reads), so ui-state does not grow with every thread ever seen.
  useEffect(() => {
    if (!snap.cardsCaughtUp || snap.fromCache) return;
    const known = (id: string) => snap.cards[id] !== undefined;
    if (prunedReadState(ui, known) === null) return;
    setUi((st) => prunedReadState(st, known) ?? {});
  }, [snap.cards, snap.cardsCaughtUp, snap.fromCache, ui.readPositions, ui.firstSeenAnswers, ui.readMarks, setUi]);
}
