// Copy feedback for the bot chat's copy buttons: "Copied" (or "Copy failed") for a moment after the write settles.
import { useRef, useState } from "react";

export type CopyState = "idle" | "copied" | "failed";

const FEEDBACK_MS = 1500;

export function useCopyFeedback(): { readonly state: CopyState; readonly run: (write: () => Promise<void>) => void } {
  const [state, setState] = useState<CopyState>("idle");
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const settle = (next: CopyState) => {
    if (timer.current) clearTimeout(timer.current);
    setState(next);
    timer.current = setTimeout(() => setState("idle"), FEEDBACK_MS);
  };
  const run = (write: () => Promise<void>) => {
    let pending: Promise<void>;
    try {
      pending = write();
    } catch {
      settle("failed");
      return;
    }
    pending.then(() => settle("copied"), () => settle("failed"));
  };
  return { state, run };
}

/** Writes plain text to the system clipboard; rejects where the page has no clipboard access (insecure origins). */
export function writeClipboardText(text: string): Promise<void> {
  const clipboard = typeof navigator === "undefined" ? undefined : navigator.clipboard;
  if (typeof clipboard?.writeText !== "function") return Promise.reject(new Error("Clipboard is not available"));
  return clipboard.writeText(text);
}
