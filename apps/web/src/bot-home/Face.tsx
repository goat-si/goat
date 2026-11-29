// One face for a bot (owner FACE FINAL, PRD goat2-design b794ff3): GOAT 1's face engine for every bot, lifted from v1
// (@v1/surfaces V1BotFace: v1's states with their hold, eye motion and one moving face per page). The GOAT bot (role main)
// draws GOAT 1's head; every other bot its own shape with the same eyes. The face reads the bot's session card, its
// worker threads and what waits on the person. place ranks the page's one moving face (header, then list, then rail).
import { faceFromId } from "@goat2/bot-face";
import { V1BotFace } from "@v1/surfaces";
import { cardNeedsYouCount } from "../requests/needsYouCount.ts";
import { useHostSelector } from "../host/HostProvider.tsx";
import type { BotRowData } from "../host/store.ts";
import type { ThreadCard } from "../host/wire.ts";

const NO_WORKERS: ReadonlyArray<ThreadCard> = [];

export function Face({ bot, size, live = false, place, reading = false }: {
  bot: Pick<BotRowData, "botId" | "face" | "state" | "name" | "role" | "card" | "threadId">;
  size: number;
  /** The open chat's or panel's face (header rank). */
  live?: boolean;
  place?: "rail" | "list" | "header";
  /** The person's message is the newest: the bot reads it (v1 activity reading). */
  reading?: boolean;
}) {
  const threadId = bot.threadId;
  const workers = useHostSelector((s) => {
    if (!threadId) return NO_WORKERS;
    const out = Object.values(s.state.cards).filter((c) => c.parent?.threadId === threadId && !c.archivedAt);
    return out.length > 0 ? out : NO_WORKERS;
  });
  const face = bot.face ?? faceFromId(bot.botId);
  const waitingCount = bot.card ? cardNeedsYouCount(bot.card) : bot.state === "needs-you" ? 1 : 0;
  return (
    <V1BotFace face={face} main={bot.role === "main"} size={size} place={place ?? (live ? "header" : "list")}
      card={bot.card} workers={workers} waitingCount={waitingCount} reading={reading} />
  );
}
