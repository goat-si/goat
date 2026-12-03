import type { ThreadCard } from "../host/wire.ts";
import { useWebT } from "../i18n/index.ts";
import { ThreadColumn } from "../threads/ThreadMode.tsx";

export function SplitThreadPane({ threadId, cards, onClose, onOpen, onOpenComputerUseSettings }: {
  threadId: string; cards: Readonly<Record<string, ThreadCard>>; onClose: () => void;
  onOpen: (id: string) => void; onOpenComputerUseSettings: () => void;
}) {
  const t = useWebT();
  const card = cards[threadId];
  const sideChatOf = card?.sideChatOf ? cards[card.sideChatOf] : undefined;
  const unavailable = !card || card.archivedAt || (card.sideChatOf && !sideChatOf);
  return <section id="bot-home-split-thread-pane" role="complementary" data-split-thread-pane="" aria-label={t("split.open")} style={{ display: "flex", flexDirection: "column", flex: 1, minWidth: 0, minHeight: 0 }}>
    <header style={{ display: "flex", alignItems: "center", gap: 8, padding: 8 }}>
      <strong style={{ flex: 1, overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>{card?.title}</strong>
      {card && <button type="button" onClick={() => onOpen(threadId)}>{t("split.full")}</button>}
      <button type="button" onClick={onClose} aria-label={t("split.close")}>×</button>
    </header>
    {!unavailable && card ? <ThreadColumn key={threadId} card={card} cards={cards} onStarted={onOpen} onOpenComputerUseSettings={onOpenComputerUseSettings} {...(sideChatOf ? { sideChatOf } : {})} splitPane /> : <p role="status">{t("split.unavailable")}</p>}
  </section>;
}
