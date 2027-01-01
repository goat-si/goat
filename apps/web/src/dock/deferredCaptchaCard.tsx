// Entry diet: few threads wait for a CAPTCHA, so its card is a chunk of its own, like the sign-in card of an MCP server.
import type { DockCaptchaCardProps } from "./DockCaptchaCard.tsx";
import { DeferredLoadFailedNotice } from "../DeferredLoadFailed.tsx";
import { deferredSurface } from "../deferredSurface.ts";

export const DockCaptchaCard = deferredSurface<DockCaptchaCardProps>(
  () => import("./DockCaptchaCard.tsx").then((m) => m.DockCaptchaCard),
  { failed: ({ retry }) => <DeferredLoadFailedNotice retry={retry} /> },
);
