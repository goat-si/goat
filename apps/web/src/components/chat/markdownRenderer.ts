import type { Element, Nodes, Root } from "hast";
import { toJsxRuntime, type Components } from "hast-util-to-jsx-runtime";
import { urlAttributes } from "html-url-attributes";
import type { ReactElement } from "react";
import { Fragment, jsx, jsxs } from "react/jsx-runtime";
import remarkParse from "remark-parse";
import remarkRehype from "remark-rehype";
import { type PluggableList, unified } from "unified";
import { VFile } from "vfile";
import { registerIdleReclaimer } from "../../lib/idleMemoryReclaim";
import { HTML_PARSER_MISSING } from "../../lib/markdown/markdownPipeline.ts";

import { remarkParseWithoutUnusedSyntax } from "./markdownSyntaxGates";

export type MarkdownUrlTransform = (url: string, key: string, node: Element) => string;

interface MarkdownRendererOptions {
  readonly remarkPlugins: PluggableList;
  readonly rehypePlugins: PluggableList;
  readonly components: Partial<Components>;
  readonly urlTransform: MarkdownUrlTransform;
}

// Elements are immutable, so a remount (a thread switch, a row scrolled back into view)
// reuses one instead of parsing again. Parsing is most of the cost of rendering markdown.
// React keeps the elements of text on screen anyway, so only text nobody shows counts against the limits.
const MAX_UNMOUNTED_ENTRIES = 64;
const MAX_UNMOUNTED_BYTES = 4 * 1024 * 1024;
// An element and the hast it keeps hold about 20 bytes per source character, and a short block still holds a whole tree.
const BYTES_PER_CHAR = 20;
const ENTRY_OVERHEAD_BYTES = 4_000;
const entryBytes = (key: string) => key.length * BYTES_PER_CHAR + ENTRY_OVERHEAD_BYTES;

const mounted = new Map<string, { readonly element: ReactElement; users: number }>();
/** The least recently used first. */
const unmounted = new Map<string, ReactElement>();
let unmountedBytes = 0;
let nextRendererId = 0;

registerIdleReclaimer(({ reason }) => {
  if (reason !== "memory-watchdog" && reason !== "window-hidden" && globalThis.document?.visibilityState !== "hidden") return;
  unmounted.clear();
  unmountedBytes = 0;
});

function forget(key: string) {
  if (unmounted.delete(key)) unmountedBytes -= entryBytes(key);
}

function keepUnmounted(key: string, element: ReactElement) {
  // One huge message would otherwise evict everything else.
  if (entryBytes(key) > MAX_UNMOUNTED_BYTES / 2) return;
  forget(key);
  unmounted.set(key, element);
  unmountedBytes += entryBytes(key);
  for (const oldest of unmounted.keys()) {
    if (unmounted.size <= MAX_UNMOUNTED_ENTRIES && unmountedBytes <= MAX_UNMOUNTED_BYTES) break;
    forget(oldest);
  }
}

/** What the cache holds for text nobody shows. */
export function unmountedMarkdownForTest(): { readonly entries: number; readonly bytes: number } {
  return { entries: unmounted.size, bytes: unmountedBytes };
}

// Elements drawn before the HTML parser arrived (lib/markdown/markdownHtmlParser.ts): never cached, drawn again after it.
const provisional = new WeakSet<ReactElement>();
export const isProvisionalMarkdown = (element: ReactElement): boolean => provisional.has(element);
/** Marks what stands in for a message until it can be drawn, so that retain never keeps it. */
export function provisionalMarkdown(element: ReactElement): ReactElement {
  provisional.add(element);
  return element;
}

/** Renders markdown as react-markdown does, with one processor per plugin set. */
export function createMarkdownRenderer({
  remarkPlugins,
  rehypePlugins,
  components,
  urlTransform,
}: MarkdownRendererOptions) {
  const processor = unified()
    .use(remarkParse)
    .use(remarkParseWithoutUnusedSyntax)
    .use(remarkPlugins)
    .use(remarkRehype, { allowDangerousHtml: true })
    .use(rehypePlugins)
    .freeze();
  const keyPrefix = `${nextRendererId++}\u0000`;

  // Literal raw HTML that survived the rehype plugins, and URL attributes, as react-markdown treats them.
  const prepare = (node: Nodes) => {
    if (!("children" in node)) return;
    const { children } = node;
    for (let index = 0; index < children.length; index++) {
      const child = children[index];
      if (!child) continue;
      if (child.type === "raw") {
        children[index] = { type: "text", value: child.value };
        continue;
      }
      if (child.type !== "element") continue;
      const { properties } = child;
      for (const key in properties) {
        if (!Object.hasOwn(urlAttributes, key)) continue;
        const tags = urlAttributes[key];
        if (tags === null || tags?.includes(child.tagName)) {
          properties[key] = urlTransform(String(properties[key] || ""), key, child);
        }
      }
      prepare(child);
    }
  };

  const render = (text: string): ReactElement => {
    const key = keyPrefix + text;
    const shown = mounted.get(key);
    if (shown) return shown.element;
    const cached = unmounted.get(key);
    if (cached !== undefined) {
      // Refresh its place in the eviction order.
      unmounted.delete(key);
      unmounted.set(key, cached);
      return cached;
    }
    const file = new VFile(text);
    const tree = processor.runSync(processor.parse(file), file) as Root;
    prepare(tree);
    const element = toJsxRuntime(tree, {
      Fragment,
      components,
      ignoreInvalidStyle: true,
      jsx,
      jsxs,
      passKeys: true,
      passNode: true,
    });
    if (file.data[HTML_PARSER_MISSING] === true) provisional.add(element);
    return element;
  };

  return Object.assign(render, {
    /** Keeps the element of text while a component shows it. The returned function ends that. */
    retain(text: string, element: ReactElement): () => void {
      if (provisional.has(element)) return () => undefined;
      const key = keyPrefix + text;
      let entry = mounted.get(key);
      if (!entry) {
        forget(key);
        mounted.set(key, (entry = { element, users: 0 }));
      }
      const shown = entry;
      shown.users += 1;
      let released = false;
      return () => {
        if (released) return;
        released = true;
        shown.users -= 1;
        if (shown.users > 0) return;
        mounted.delete(key);
        keepUnmounted(key, shown.element);
      };
    },
  });
}
