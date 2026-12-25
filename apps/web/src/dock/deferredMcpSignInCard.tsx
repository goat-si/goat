// Entry diet: few threads wait for the sign-in of an external MCP server, so its card is a chunk of its own, like the
// secret request card (secrets/deferredSecretRequestCard.tsx).
import type { McpSignInCardProps } from "./McpSignInCard.tsx";
import { DeferredLoadFailedNotice } from "../DeferredLoadFailed.tsx";
import { deferredSurface } from "../deferredSurface.ts";

export const McpSignInCard = deferredSurface<McpSignInCardProps>(
  () => import("./McpSignInCard.tsx").then((m) => m.McpSignInCard),
  { failed: ({ retry }) => <DeferredLoadFailedNotice retry={retry} /> },
);
