import * as Data from "effect/Data";
import * as Effect from "effect/Effect";
import { Atom } from "effect/reactivity";

import { resolveHighlightLanguage } from "../../lib/highlightLanguage";
import { highlightCode, type HighlightedLines, type HighlightScheme } from "../../lib/highlights";

const SOURCE_HIGHLIGHT_IDLE_TTL_MS = 5 * 60_000;

/**
 * Past this a file stays plain. Highlighting runs synchronously on the JS thread and expands every
 * line into token objects plus a tokens JSON for the native view: a 1 MiB file (the largest one
 * workspace read returns) is about 200,000 tokens and a 10 MB string, a long freeze on Hermes.
 */
export const MAX_SOURCE_HIGHLIGHT_CHARACTERS = 256 * 1024;

export interface SourceHighlightInput {
  readonly path: string;
  readonly contents: string;
  readonly theme: HighlightScheme;
}

class SourceHighlightCacheKey extends Data.Class<SourceHighlightInput> {}

class SourceHighlightError extends Data.TaggedError("SourceHighlightError")<{
  readonly cause: unknown;
}> {}

// Highlighting is synchronous, so a cold atom resolves on its first read. The
// family keeps results for files the user moves between.
const sourceHighlightFamily = Atom.family((request: SourceHighlightCacheKey) =>
  Atom.make(
    request.contents.length > MAX_SOURCE_HIGHLIGHT_CHARACTERS
      ? Effect.fail(new SourceHighlightError({ cause: "too-large" }))
      : Effect.try({
          try: (): HighlightedLines =>
            highlightCode(
              request.contents,
              resolveHighlightLanguage({ path: request.path }),
              request.theme,
            ),
          catch: (cause) => new SourceHighlightError({ cause }),
        }),
  ).pipe(
    Atom.setIdleTTL(SOURCE_HIGHLIGHT_IDLE_TTL_MS),
    Atom.withLabel(`mobile:source-highlight:${request.theme}:${request.path}`),
  ),
);

export const sourceHighlightAtom = (input: SourceHighlightInput) =>
  sourceHighlightFamily(new SourceHighlightCacheKey(input));
