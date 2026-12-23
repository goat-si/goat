// The rate-limit bar (RateLimitRecoveryBar.tsx) shows only in a thread that ran into a limit, so it is its own chunk
// (deferredSurface.ts), fetched with the idle preload after the first frame. Until it is there, or when it did not load,
// the thread still says which limit it hit and until when.
import { createElement, type ComponentProps } from "react";
import { DeferredLoadFailedNotice } from "../DeferredLoadFailed.tsx";
import { deferredSurface } from "../deferredSurface.ts";
import type { ThreadRateLimitRecovery as Bar } from "./RateLimitRecoveryBar.tsx";
import { MUTED, text } from "./ui.tsx";

type Props = ComponentProps<typeof Bar>;
const limit = ({ label, detail }: Props) =>
  createElement("div", { role: "status", "data-status-banner": "rate-limit", style: text(12, MUTED) }, label + " ", detail);

export const ThreadRateLimitRecovery = deferredSurface<Props>(
  () => import("./RateLimitRecoveryBar.tsx").then((m) => m.ThreadRateLimitRecovery),
  { pending: limit, failed: ({ retry, ...props }) => createElement("div", null, limit(props), createElement(DeferredLoadFailedNotice, { retry })) },
);
