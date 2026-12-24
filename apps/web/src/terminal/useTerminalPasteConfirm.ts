import type { PasteHazardReport } from "@goat2/client";
import { useRef, useState } from "react";
import type { PasteChoice } from "./ghostty/surface";

/** One terminal's open paste question. A newer paste cancels it, and so does its owner when the terminal goes away. */
export function useTerminalPasteConfirm() {
  const [report, setReport] = useState<PasteHazardReport | null>(null);
  const pending = useRef<((choice: PasteChoice) => void) | null>(null);
  const [actions] = useState(() => {
    const answer = (choice: PasteChoice) => {
      const resolve = pending.current;
      pending.current = null;
      setReport(null);
      resolve?.(choice);
    };
    const ask = (next: PasteHazardReport) =>
      new Promise<PasteChoice>((resolve) => {
        pending.current?.("cancel");
        pending.current = resolve;
        setReport(next);
      });
    return { answer, ask };
  });
  return { report, ...actions };
}
