// Entry diet: few threads hold a secret request, so its card is a chunk of its own. It loads after the first frame with the
// other deferred surfaces (surfaces.shell.ts). A card that is needed before that shows up when the chunk arrives, and one
// whose chunk did not load shows the retry notice in its place.
import type { ComponentProps } from "react";
import type { SecretRequestCard as Card } from "../components/chat/SecretRequestCard.tsx";
import { DeferredLoadFailedNotice } from "../DeferredLoadFailed.tsx";
import { deferredSurface } from "../deferredSurface.ts";

export const SecretRequestCard = deferredSurface<ComponentProps<typeof Card>>(
  () => import("../components/chat/SecretRequestCard.tsx").then((m) => m.SecretRequestCard),
  { failed: ({ retry }) => <DeferredLoadFailedNotice retry={retry} /> },
);
