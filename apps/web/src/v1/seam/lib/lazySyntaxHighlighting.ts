// Seam (bundle split): on-demand replacement for lifted v1 lib/syntaxHighlighting.ts with ZERO static import
// of @pierre/diffs or @goat/client-runtime/assembly-highlighting. Dynamically loads @pierre/diffs and registers
// custom extensions, readable syntax themes, and renderTokenLines once on first code-highlight request, loading
// ONLY the requested language grammar on demand.
import type {
  DiffsHighlighter,
  HighlighterTypes,
  SupportedLanguages,
} from "@pierre/diffs";

import { DIFF_THEME_NAMES } from "./lazyDiffTheme.ts";
import { bindRenderTokenLines } from "./lazyIncrementalHighlighting.ts";
import { ensureReadableSyntaxThemes } from "./lazyReadableSyntaxTheme.ts";

/**
 * Highlights' hand-written WASM lexers tokenize large files 10-40x faster than
 * Shiki and never backtrack like Shiki's JS regex engine. Only one highlighter
 * type can be active per thread, so every creation site must pass this value.
 */
export const PREFERRED_HIGHLIGHTER: HighlighterTypes = "highlights";

type PierreDiffsModule = typeof import("@pierre/diffs");

let diffsModulePromise: Promise<PierreDiffsModule> | null = null;
let customExtensionsRegistered = false;

function loadDiffsModule(): Promise<PierreDiffsModule> {
  if (diffsModulePromise) return diffsModulePromise;
  const promise = Promise.all([
    import("@pierre/diffs"),
    import("@goat/client-runtime/assembly-highlighting"),
  ])
    .then(([diffsMod]) => {
      if (!customExtensionsRegistered) {
        customExtensionsRegistered = true;
        // Highlights has no lexer for these dialects, so they use their base language's.
        diffsMod.setCustomExtension("luau", "lua");
        diffsMod.setCustomExtension("xsl", "xml");
        diffsMod.setCustomExtension("xslt", "xml");
      }
      ensureReadableSyntaxThemes(diffsMod);
      bindRenderTokenLines(diffsMod.renderTokenLines);
      return diffsMod;
    })
    .catch((error) => {
      diffsModulePromise = null;
      throw error;
    });
  diffsModulePromise = promise;
  return promise;
}

const highlighterPromiseCache = new Map<string, Promise<DiffsHighlighter>>();

export function getSyntaxHighlighterPromise(language: string): Promise<DiffsHighlighter> {
  const cached = highlighterPromiseCache.get(language);
  if (cached) return cached;

  const promise = loadDiffsModule()
    .then((diffsMod) =>
      diffsMod.getSharedHighlighter({
        // Every palette, so toggling the New design never needs a new highlighter.
        themes: Object.values(DIFF_THEME_NAMES),
        langs: [language as SupportedLanguages],
        preferredHighlighter: PREFERRED_HIGHLIGHTER,
      }),
    )
    .catch((error) => {
      if (language === "text") {
        highlighterPromiseCache.delete(language);
        throw error;
      }
      return getSyntaxHighlighterPromise("text");
    });
  highlighterPromiseCache.set(language, promise);
  return promise;
}
