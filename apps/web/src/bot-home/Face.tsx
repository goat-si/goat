// One face for a bot (owner FACE FINAL, PRD goat2-design b794ff3): GOAT 1's face engine for every bot, lifted from v1
// (surfaces.ts V1BotFace: v1's states with their hold, eye motion and one moving face per page). The GOAT bot (role main)
// draws GOAT 1's head; every other bot its own shape with the same eyes. The face reads the bot's session card, its
// worker threads and what waits on the person. place ranks the page's one moving face (header, then list, then rail).
import { faceFromId } from "@goat2/bot-face";
import { V1BotFace } from "../surfaces.ts";
import { cardNeedsYouCount } from "../requests/needsYouCount.ts";
import { useHostSelector } from "../host/HostProvider.tsx";
import { workerThreads } from "../host/cardSelectors.ts";
import { threadKey } from "../host/threadIdentity.ts";
import { useLocalNodeId } from "../fleet/fleetSnapshot.ts";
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
  // The bot's workers from the shared per-cards-map index (cardSelectors.ts workerThreads), as its Tasks list and Active
  // Work pill read them: one index per cards map for every face on the page, never a scan of all cards per store notify.
  // Same localNodeId as those callers, so they share one index instead of rebuilding it in turn.
  const ownerKey = bot.card ? threadKey(bot.card.id, bot.card.machine) : bot.threadId;
  const localNodeId = useLocalNodeId(ownerKey !== null);
  const workers = useHostSelector((s) => (ownerKey === null ? NO_WORKERS : workerThreads(s.state, ownerKey, localNodeId)));
  const rawFace = bot.face ?? faceFromId(bot.botId);
  // A remote machine's bot stores custom avatars on its own host; do not query this host for them until proxied.
  const face = bot.card?.machine && rawFace.imageUrl ? { ...rawFace, imageUrl: null } : rawFace;
  const waitingCount = bot.card ? cardNeedsYouCount(bot.card) : bot.state === "needs-you" ? 1 : 0;
  return (
    <V1BotFace face={face} main={bot.role === "main"} size={size} place={place ?? (live ? "header" : "list")}
      card={bot.card} workers={workers} waitingCount={waitingCount} reading={reading} seed={bot.botId} />
  );
}
