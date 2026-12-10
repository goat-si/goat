import { useEffect, useRef, useState } from "react";
import { AccessibilityInfo } from "react-native";

import { tryCopyTextWithHaptic } from "../../lib/copyTextWithHaptic";

/**
 * Copies text and says how it went: "Copied" for two seconds and a spoken line either way. Only the
 * newest press, while its owner is shown, may report, so a slow earlier copy never overwrites it.
 * Resolves false only when this press's copy failed and its owner may still report it.
 */
export function useGoatBotCopyFeedback(spoken: {
  readonly target: string;
  readonly copied: string;
  readonly failed: string;
}) {
  const [copied, setCopied] = useState(false);
  const reset = useRef<ReturnType<typeof setTimeout> | null>(null);
  const press = useRef(0);
  // oxlint-disable-next-line goat/react-effect-budget -- Stop the "Copied" timer and drop pending copy results when the owner leaves.
  useEffect(
    () => () => {
      press.current = -1;
      if (reset.current !== null) clearTimeout(reset.current);
    },
    [],
  );
  const copy = async (text: string): Promise<boolean> => {
    const current = ++press.current;
    if (reset.current !== null) clearTimeout(reset.current);
    setCopied(false);
    const done = await tryCopyTextWithHaptic(text, { target: spoken.target });
    if (press.current !== current) return true;
    AccessibilityInfo.announceForAccessibility(done ? spoken.copied : spoken.failed);
    if (!done) return false;
    setCopied(true);
    reset.current = setTimeout(() => setCopied(false), 2000);
    return true;
  };
  return { copied, copy };
}
