import "@goat2/client-runtime/assembly-highlighting";
import { useSyncExternalStore } from "react";
import {
  disposeHighlighter,
  getSharedHighlighter,
  setCustomExtension,
  type DiffsHighlighter,
  type HighlighterTypes,
  type SupportedLanguages,
} from "@pierre/diffs";

import { DIFF_THEME_NAMES } from "./diffRendering";
import { registerIdleReclaimer, type IdleReclaimPass } from "./idleMemoryReclaim";

// Highlights has no lexer for these dialects, so they use their base language's.
setCustomExtension("luau", "lua");
setCustomExtension("xsl", "xml");
setCustomExtension("xslt", "xml");

/**
 * Highlights' hand-written WASM lexers tokenize large files 10-40x faster than
 * Shiki and never backtrack like Shiki's JS regex engine. Only one highlighter
 * type can be active per thread, so every creation site must pass this value.
 */
export const PREFERRED_HIGHLIGHTER: HighlighterTypes = "highlights";

const highlighterPromiseCache = new Map<string, Promise<DiffsHighlighter>>();

// P14-6 idle reclaim: the shared highlighter (its WASM lexers, grammars and themes) is disposed in a reclaim pass when
// nothing can draw with it: no turn streams, no highlighting component is mounted (each holds a lease while mounted),
// no load is in flight (a suspended component waits on it), no @pierre/diffs view (<diffs-container>) is on the page,
// and nothing used it for HIGHLIGHTER_RECLAIM_MIN_IDLE_MS (a lease ending, a load settling, a render asking for it).
// So a thread switch and back keeps it, and a render React retries with a settled promise, or a component that
// rendered but has not taken its lease yet, still finds it. The next request creates it again.
const HIGHLIGHTER_RECLAIM_MIN_IDLE_MS = 30_000;
let highlighterLeases = 0;
let highlighterLoads = 0;
/** Date.now() when the highlighter was last used. */
let highlighterUsedAt = 0;
let reclaimRegistered = false;

function subscribeHighlighterLease(): () => void {
  highlighterLeases += 1;
  return () => {
    highlighterLeases -= 1;
    highlighterUsedAt = Date.now();
  };
}

const highlighterLeaseSnapshot = (): number => 0;

/** Keeps the shared highlighter while the calling component is mounted (it highlights again on a re-render). */
export function useSyntaxHighlighterLease(): void {
  useSyncExternalStore(subscribeHighlighterLease, highlighterLeaseSnapshot, highlighterLeaseSnapshot);
}

function releaseIdleHighlighter(pass: IdleReclaimPass): void {
  if (pass.busy || highlighterLeases > 0 || highlighterLoads > 0 || highlighterPromiseCache.size === 0) return;
  if (pass.now - highlighterUsedAt < HIGHLIGHTER_RECLAIM_MIN_IDLE_MS) return;
  if (typeof document !== "undefined" && document.querySelector("diffs-container") !== null) return;
  highlighterPromiseCache.clear();
  void disposeHighlighter();
}

export function getSyntaxHighlighterPromise(language: string): Promise<DiffsHighlighter> {
  highlighterUsedAt = Date.now();
  const cached = highlighterPromiseCache.get(language);
  if (cached) return cached;
  if (!reclaimRegistered) {
    reclaimRegistered = true;
    registerIdleReclaimer(releaseIdleHighlighter);
  }

  const promise = getSharedHighlighter({
    // Every palette, so toggling the New design never needs a new highlighter.
    themes: Object.values(DIFF_THEME_NAMES),
    langs: [language as SupportedLanguages],
    preferredHighlighter: PREFERRED_HIGHLIGHTER,
  }).catch((error) => {
    if (language === "text") {
      highlighterPromiseCache.delete(language);
      throw error;
    }
    return getSyntaxHighlighterPromise("text");
  });
  highlighterPromiseCache.set(language, promise);
  highlighterLoads += 1;
  const settled = () => {
    highlighterLoads -= 1;
    highlighterUsedAt = Date.now();
  };
  promise.then(settled, settled);
  return promise;
}
