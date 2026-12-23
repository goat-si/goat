import type { ThreadCard } from "../host/wire.ts";
import { useWebT } from "../i18n/index.ts";
import { ThreadColumn } from "../threads/thread-mode/ThreadColumn.tsx";

/** The split thread itself. Its header and landmark belong to SplitThreadLayout. */
export function SplitThreadPane({ threadId, cards, onOpen, onOpenComputerUseSettings }: {
  threadId: string; cards: Readonly<Record<string, ThreadCard>>;
  onOpen: (id: string) => void; onOpenComputerUseSettings: () => void;
}) {
  const t = useWebT();
  const card = cards[threadId];
  const sideChatOf = card?.sideChatOf ? cards[card.sideChatOf] : undefined;
  if (!card || card.archivedAt || (card.sideChatOf && !sideChatOf)) {
    return <p role="status" style={{ margin: 0, padding: "12px", color: "var(--fg-muted)", fontSize: 13 }}>{t("split.unavailable")}</p>;
  }
  return <ThreadColumn key={threadId} card={card} cards={cards} onStarted={onOpen} onOpenComputerUseSettings={onOpenComputerUseSettings} {...(sideChatOf ? { sideChatOf } : {})} splitPane />;
}
