// Bare `@path` file mentions in a sent message become the same file link the composer sends for a picked file
// (owner bug 2026-12-04: the phone made them tappable, the desktop bubble left them as text). The composer serializes a
// picked file as `[App.tsx](apps/web/src/App.tsx)` (serializeComposerFileLink); a mention typed or relayed as
// `@apps/web/src/App.tsx` gets that link here, so ChatMarkdown draws it as a file chip (MarkdownFileLink) that opens
// the file. Whether the word is a file is parseMarkdownFileLink's decision, the one ChatMarkdown makes for any link:
// `@jun`, `@goat2/shared` and an email stay text. Code is never touched (it is not a text node), nor are existing links.
import type { Link, PhrasingContent, Root, RootContent, Text } from "mdast";
import type { Transformer } from "unified";
import { serializeComposerFileLink } from "@goat2/client/composer-trigger";
import { parseMarkdownFileLink } from "@goat2/client/markdown-links";

const MENTION = /(^|\s)@([^\s@"]+)/g;
const TRAILING_PUNCTUATION = /[.,;:!?)\]}'"]+$/;

function mentionLink(path: string): Link | null {
  const markdown = serializeComposerFileLink(path);
  const destination = markdown.slice(markdown.lastIndexOf("](") + 2, -1);
  // serializeComposerFileLink adds `./` exactly when the bare word does not read as a file path (`jun`, a scheme).
  if ((destination.startsWith("./") && !path.startsWith("./")) || parseMarkdownFileLink(destination) === null) return null;
  const separator = Math.max(path.lastIndexOf("/"), path.lastIndexOf("\\"));
  const label = separator >= 0 && separator < path.length - 1 ? path.slice(separator + 1) : path;
  return { type: "link", url: destination, children: [{ type: "text", value: label }] };
}

function splitMentions(node: Text): PhrasingContent[] | null {
  const parts: PhrasingContent[] = [];
  let offset = 0;
  for (const match of node.value.matchAll(MENTION)) {
    const raw = match[2] ?? "";
    const path = raw.replace(TRAILING_PUNCTUATION, "");
    if (!path) continue;
    const link = mentionLink(path);
    if (!link) continue;
    const start = (match.index ?? 0) + (match[1]?.length ?? 0);
    if (start > offset) parts.push({ type: "text", value: node.value.slice(offset, start) });
    parts.push(link);
    offset = start + 1 + path.length;
  }
  if (offset === 0) return null;
  if (offset < node.value.length) parts.push({ type: "text", value: node.value.slice(offset) });
  return parts;
}

export function remarkLinkFileMentions(): Transformer<Root> {
  return (tree) => {
    const visit = (node: Root | RootContent) => {
      if (!("children" in node) || node.type === "link" || node.type === "linkReference") return;
      node.children = node.children.flatMap((child): typeof node.children => {
        if (child.type !== "text") {
          visit(child);
          return [child];
        }
        return (splitMentions(child) ?? [child]) as typeof node.children;
      });
    };
    visit(tree);
  };
}
