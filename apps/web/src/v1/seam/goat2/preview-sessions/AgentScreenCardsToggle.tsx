// Adapted from GOAT 1 AgentScreenCardsToggle.tsx @916b5ccc1b2; GOAT 2 session adapter.
import { ListIcon, SquareIcon } from "../../../components/solar/index.tsx";
import { useWebT } from "../../../../i18n/index.ts";
import { useComputerUseSessions } from "./useComputerUseSessions.ts";
import { usePreviewSessionStack } from "./previewSessionStackStore.ts";

export function AgentScreenCardsToggle({ threadId }: { readonly threadId: string }) {
  const t = useWebT();
  const { cards, stopped, client } = useComputerUseSessions();
  const shown = usePreviewSessionStack((s) => s.shown[threadId] !== false);
  const narrow = usePreviewSessionStack((s) => s.narrow[threadId] === true);
  const revealed = usePreviewSessionStack((s) => s.revealed[threadId] === true);
  const hidden = usePreviewSessionStack((s) => s.hidden[threadId] ?? EMPTY);
  const setShown = usePreviewSessionStack((s) => s.setShown);
  const own = cards.filter((card) => card.threadId === threadId);
  const canStop = !stopped && cards.some((card) => card.status !== "stopped");
  const pressed = shown && (!narrow || revealed) && !own.some((card) => hidden.includes(card.id));
  if (!own.length && !canStop) return null;
  return <span className="flex shrink-0 items-center gap-1" data-agent-screen-controls="">
    {canStop && <button type="button" className="flex size-7 items-center justify-center rounded-lg text-destructive hover:bg-accent" aria-label={t("previewSessions.stopAll")} title={t("previewSessions.stopAllHint")} onClick={() => { void client?.stopComputerUse("Stopped by user"); }}><SquareIcon className="size-3.5 fill-current" /></button>}
    {own.length > 0 && <button type="button" data-agent-screen-toggle="" className="flex size-7 items-center justify-center rounded-lg hover:bg-accent" aria-label={t("previewSessions.title")} aria-pressed={pressed} title={t(pressed ? "previewSessions.hide" : "previewSessions.show")} onClick={() => setShown(threadId, !pressed)}><ListIcon className="size-4" /></button>}
  </span>;
}
const EMPTY: readonly string[] = [];
