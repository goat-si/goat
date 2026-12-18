import { AppText } from "../../components/ui/AppText";
import { useSafeGT } from "../../i18n/safeGT";
import { decodeHtmlEntities } from "../../lib/markdownDocument";
import { NativeScrollView as ScrollView } from "../../native/NativeScrollViewMarker";

// Extract readable text only. Never hand archive bytes to a browser or a Markdown
// parser: even an ordinary image or link could otherwise resolve outside the entry.
function archiveHtmlText(html: string): string {
  const parts: string[] = [];
  let hidden = "";
  let pre = false;
  let offset = 0;
  const append = (text: string) => {
    if (!hidden) parts.push(pre ? text : text.replace(/\s+/g, " "));
  };
  // Bound each token at the next bracket even in malformed or truncated input.
  for (const tag of html.matchAll(/<[^<>]*>/g)) {
    const name = /^<(!|\/?[a-z][\w:-]*)/i.exec(tag[0])?.[1]?.toLowerCase();
    if (!name) continue;
    append(html.slice(offset, tag.index));
    offset = tag.index + tag[0].length;
    // HTML permits omitting </head> before the body.
    if (hidden === "head" && name === "body") hidden = "";
    if (hidden) {
      if (name === "/" + hidden) hidden = "";
    } else if (["head", "script", "style", "template"].includes(name)) {
      hidden = name;
    } else if (/^\/?(?:h[1-6]|p|div|section|article|li|tr|br|hr|pre|blockquote)$/.test(name)) {
      parts.push("\n");
      if (name === "pre" || name === "/pre") pre = name === "pre";
    } else if (name === "/td" || name === "/th") {
      parts.push("\t");
    }
  }
  append(html.slice(offset));
  return decodeHtmlEntities(
    parts
      .join("")
      .replace(/\n[ \t]*\n+/g, "\n\n")
      .trim(),
  );
}

export function ArchiveHtmlPreview({
  html,
  topInsetHandled,
}: {
  readonly html: string;
  readonly topInsetHandled?: boolean;
}) {
  const gt = useSafeGT();
  return (
    <ScrollView
      className="flex-1 bg-sheet"
      contentInsetAdjustmentBehavior={topInsetHandled ? "never" : "automatic"}
      automaticallyAdjustsScrollIndicatorInsets={!topInsetHandled}
      contentContainerClassName="p-4"
    >
      <AppText selectable className="text-base leading-relaxed text-foreground">
        {archiveHtmlText(html) || gt("No preview for this file")}
      </AppText>
    </ScrollView>
  );
}
