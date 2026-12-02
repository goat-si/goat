// Seam (bundle split): on-demand replacement for lifted v1 lib/syntaxHighlighting.ts with ZERO static import
// of @pierre/diffs or @goat/client-runtime/assembly-highlighting. Dynamically loads @pierre/diffs,
// @goat/client-runtime/assembly-highlighting, and v1/lib/readableSyntaxTheme.ts once on first code-highlight
// request, loading ONLY the requested language grammar on demand.
import type {
  DiffsHighlighter,
  HighlighterTypes,
  SupportedLanguages,
} from "@pierre/diffs";

import { DIFF_THEME_NAMES } from "./lazyDiffTheme.ts";
import { bindRenderTokenLines } from "./lazyIncrementalHighlighting.ts";

/**
 * Highlights' hand-written WASM lexers tokenize large files 10-40x faster than
 * Shiki and never backtrack like Shiki's JS regex engine. Only one highlighter
 * type can be active per thread, so every creation site must pass this value.
 */
export const PREFERRED_HIGHLIGHTER: HighlighterTypes = "highlights";

type PierreDiffsModule = typeof import("@pierre/diffs");
type DiffsModuleLoader = () => Promise<PierreDiffsModule>;

const defaultDiffsModuleLoader: DiffsModuleLoader = () =>
  Promise.all([
    import("@pierre/diffs"),
    import("@goat/client-runtime/assembly-highlighting"),
    import("../../lib/readableSyntaxTheme.ts"),
  ]).then(([diffsMod]) => diffsMod);

let diffsModuleLoader: DiffsModuleLoader = defaultDiffsModuleLoader;
let diffsModulePromise: Promise<PierreDiffsModule> | null = null;
let customExtensionsRegistered = false;

/** Test-only override to deterministically simulate transient dynamic-import failures. */
export function __setDiffsModuleLoaderForTests(loader: DiffsModuleLoader | null): void {
  diffsModuleLoader = loader ?? defaultDiffsModuleLoader;
}

function loadDiffsModule(): Promise<PierreDiffsModule> {
  if (diffsModulePromise) return diffsModulePromise;
  const promise = diffsModuleLoader()
    .then((diffsMod) => {
      if (!customExtensionsRegistered) {
        // Highlights has no lexer for these dialects, so they use their base language's.
        diffsMod.setCustomExtension("luau", "lua");
        diffsMod.setCustomExtension("xsl", "xml");
        diffsMod.setCustomExtension("xslt", "xml");
        customExtensionsRegistered = true;
      }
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
      diffsMod
        .getSharedHighlighter({
          // Every palette, so toggling the New design never needs a new highlighter.
          themes: Object.values(DIFF_THEME_NAMES),
          langs: [language as SupportedLanguages],
          preferredHighlighter: PREFERRED_HIGHLIGHTER,
        })
        .catch((error) => {
          if (language === "text") {
            throw error;
          }
          return getSyntaxHighlighterPromise("text");
        }),
    )
    .catch((error) => {
      if (highlighterPromiseCache.get(language) === promise) {
        highlighterPromiseCache.delete(language);
      }
      throw error;
    });
  highlighterPromiseCache.set(language, promise);
  return promise;
}
