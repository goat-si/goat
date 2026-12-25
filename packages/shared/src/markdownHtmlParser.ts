// The HTML parser markdown with raw HTML goes through (rehype-raw with parse5), loaded on demand (#7115): most messages
// have no HTML, and markdownPipeline.ts asks for it only when a tree needs it. Until it is there such a tree renders
// without its raw tags, never with unparsed ones, and is marked provisional; a reader subscribes here and renders again.
import type { Processor } from "unified";

type HtmlParser = (typeof import("rehype-raw"))["default"];
export type MarkdownHtmlParserState = "idle" | "loading" | "ready" | "failed";

const importRehypeRaw = (): Promise<HtmlParser> => import("rehype-raw").then((module) => module.default);
let importParser = importRehypeRaw;
let parser: HtmlParser | null = null;
let state: MarkdownHtmlParserState = "idle";
let pending: Promise<void> | null = null;
const listeners = new Set<() => void>();

function setState(next: MarkdownHtmlParserState): void {
  state = next;
  for (const listener of listeners) listener();
}

/** Loads the parser once; rejects when its chunk did not load, and the next call fetches it again. */
export function loadMarkdownHtmlParser(): Promise<void> {
  if (parser !== null) return Promise.resolve();
  if (pending !== null) return pending;
  const load: Promise<void> = importParser().then(
    (loaded) => {
      if (pending !== load) return;
      parser = loaded;
      pending = null;
      setState("ready");
    },
    (error: unknown) => {
      if (pending === load) {
        pending = null;
        setState("failed");
      }
      throw error;
    },
  );
  pending = load;
  // Told after this task: a render can be what asks, and it may not update other components.
  queueMicrotask(() => { if (pending === load) setState("loading"); });
  return load;
}

export const markdownHtmlParserState = (): MarkdownHtmlParserState => state;

export function subscribeMarkdownHtmlParser(listener: () => void): () => void {
  listeners.add(listener);
  return () => { listeners.delete(listener); };
}

/** Runs the parser over the tree, or returns null (and starts loading it, unless it failed) while it is missing. */
export function runMarkdownHtmlParser<Tree>(processor: Processor, tree: Tree, file: unknown): Tree | null {
  if (parser === null) {
    if (state !== "failed") loadMarkdownHtmlParser().catch(() => undefined);
    return null;
  }
  const transform = parser.call(processor) as unknown as (tree: Tree, file: unknown) => Tree;
  return transform(tree, file);
}

/** Tests: forget the parser, and optionally replace how it loads. */
export function resetMarkdownHtmlParserForTest(load: () => Promise<HtmlParser> = importRehypeRaw): void {
  parser = null;
  pending = null;
  importParser = load;
  setState("idle");
}
