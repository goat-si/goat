import { useState } from "react";

import { CLEAR_SPOKEN_AFTER_MS } from "../lib/announce";

/** Direct DOM writes avoid re-rendering on announcements. Drop writes while the region is detached. */
export function createLiveRegion() {
  let region: HTMLElement | null = null;
  let clearTimer: ReturnType<typeof setTimeout> | null = null;

  const cancelClear = () => {
    if (clearTimer !== null) clearTimeout(clearTimer);
    clearTimer = null;
  };

  const clear = () => {
    cancelClear();
    if (region !== null) region.textContent = "";
  };

  const announce = (text: string) => {
    if (region === null) return;
    cancelClear();
    // Screen readers ignore a write that leaves the text unchanged, so a repeat
    // gets a trailing non-breaking space to count as new.
    region.textContent = region.textContent === text ? `${text}\u00A0` : text;
    clearTimer = setTimeout(clear, CLEAR_SPOKEN_AFTER_MS);
  };

  const attach = (node: HTMLElement | null) => {
    region = node;
  };

  return { attach, announce, clear };
}

export function useLiveRegion() {
  const [liveRegion] = useState(createLiveRegion);
  return { regionRef: liveRegion.attach, announce: liveRegion.announce, clear: liveRegion.clear };
}
