/**
 * Extracts the longest balanced top-level CSS prefix from an unclosed streaming `<style>` body
 * in O(n), tracking `{`/`}` depth, single/double-quoted strings (with `\` escapes), and comments.
 */
export function extractCompleteCssPrefix(cssText: string): string {
  if (!cssText) return "";
  let depth = 0;
  let quote = "";
  let inComment = false;
  let safeEnd = 0;
  for (let i = 0; i < cssText.length; i++) {
    const ch = cssText.charAt(i);
    if (inComment) {
      if (ch === "*" && cssText.charAt(i + 1) === "/") {
        inComment = false;
        i++;
      }
      continue;
    }
    if (quote) {
      if (ch === "\\") {
        i++;
        continue;
      }
      if (ch === quote) quote = "";
      continue;
    }
    if (ch === "/" && cssText.charAt(i + 1) === "*") {
      inComment = true;
      i++;
      continue;
    }
    if (ch === "'" || ch === '"') {
      quote = ch;
      continue;
    }
    if (ch === "{") {
      depth++;
    } else if (ch === "}") {
      if (depth > 0) {
        depth--;
        if (depth === 0) safeEnd = i + 1;
      }
    } else if (ch === ";" && depth === 0) {
      safeEnd = i + 1;
    }
  }
  return safeEnd > 0 ? cssText.slice(0, safeEnd) : "";
}

/**
 * Trims incomplete trailing HTML tag fragments and unclosed `<script>` blocks during streaming,
 * while progressively committing already-balanced top-level CSS rules from an unclosed `<style>` block.
 */
export function trimIncompleteHtmlTail(html: string, isFinal: boolean): string {
  if (isFinal || html.length === 0) return html;
  let out = html;
  let lower = out.toLowerCase();
  const scriptIdx = lower.lastIndexOf("<script");
  if (scriptIdx !== -1 && lower.indexOf("</script", scriptIdx) === -1) {
    out = out.slice(0, scriptIdx);
    lower = out.toLowerCase();
  }
  const styleIdx = lower.lastIndexOf("<style");
  if (styleIdx !== -1 && lower.indexOf("</style", styleIdx) === -1) {
    const gtStyle = out.indexOf(">", styleIdx);
    if (gtStyle === -1) {
      out = out.slice(0, styleIdx);
    } else {
      const completeCss = extractCompleteCssPrefix(out.slice(gtStyle + 1));
      out = completeCss
        ? `${out.slice(0, styleIdx)}<style>${completeCss}</style>`
        : out.slice(0, styleIdx);
    }
    lower = out.toLowerCase();
  }
  const commentIdx = out.lastIndexOf("<!--");
  if (commentIdx !== -1 && out.indexOf("-->", commentIdx + 4) === -1) {
    out = out.slice(0, commentIdx);
  }
  const lastLt = out.lastIndexOf("<");
  const lastGt = out.lastIndexOf(">");
  if (lastLt > lastGt) {
    out = out.slice(0, lastLt);
  }
  return out;
}
