// Copy feedback for the bot chat's copy buttons: "Copied" (or "Copy failed") for a moment after the write settles.
import { useRef, useState } from "react";
import { useDeadlinePassed } from "../hooks/useDeadline.ts";
import { deadlineAfter } from "../lib/clock.ts";

export type CopyState = "idle" | "copied" | "failed";

const FEEDBACK_MS = 1500;

export function useCopyFeedback(): { readonly state: CopyState; readonly run: (write: () => Promise<void>) => void } {
  const [feedback, setFeedback] = useState<{ state: CopyState; until: number } | null>(null);
  // Only a mounted row subscribes to the deadline, even if a clipboard prompt outlives it.
  const expired = useDeadlinePassed(feedback?.until ?? null);
  const latest = useRef(0);
  const run = (write: () => Promise<void>) => {
    const request = ++latest.current;
    const settle = (state: CopyState) => {
      if (latest.current === request) setFeedback({ state, until: deadlineAfter(FEEDBACK_MS) });
    };
    try {
      write().then(() => settle("copied"), () => settle("failed"));
    } catch {
      settle("failed");
    }
  };
  return { state: feedback && !expired ? feedback.state : "idle", run };
}

/** Writes plain text to the system clipboard; rejects where the page has no clipboard access (insecure origins). */
export function writeClipboardText(text: string): Promise<void> {
  const clipboard = typeof navigator === "undefined" ? undefined : navigator.clipboard;
  if (typeof clipboard?.writeText !== "function") return Promise.reject(new Error("Clipboard is not available"));
  return clipboard.writeText(text);
}
