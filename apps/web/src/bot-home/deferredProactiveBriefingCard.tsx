// The briefing card is its own chunk: it draws only what the host answers after the connection, so no first frame has it. The bot
// chat mounts it at once, which fetches the chunk, and the idle preload (surfaces.shell.ts) fetches it for the other screens.
import { deferredSurface } from "../deferredSurface.ts";
import { DeferredLoadFailedNotice } from "../DeferredLoadFailed.tsx";
import { useHostSelector } from "../host/HostProvider.tsx";
import type { ProactiveBriefingCardProps } from "./ProactiveBriefingCard.tsx";

/** Says so only while a briefing waits: a person without one did not ask for anything. */
function BriefingLoadFailed({ retry }: { readonly retry: () => void }) {
  const waiting = useHostSelector((s) => s.state.proactiveStatus?.latestBriefing?.status === "unread", Object.is);
  return waiting ? <DeferredLoadFailedNotice retry={retry} /> : null;
}

export const ProactiveBriefingCard = deferredSurface<ProactiveBriefingCardProps>(
  () => import("./ProactiveBriefingCard.tsx").then((m) => m.ProactiveBriefingCard),
  { failed: BriefingLoadFailed },
);
