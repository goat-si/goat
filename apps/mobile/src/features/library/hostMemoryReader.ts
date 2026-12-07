// Read view of a host memory page for the phone: same rules as the web reader
// (apps/web/src/settings/memory/memoryReaderModel.ts), line based because the phone shows plain text.
// The leading YAML frontmatter and HTML comments are hidden; host metadata comments
// (`<!-- fact:… observed:… src:… -->`) become badges on the bullet they sit above.

export interface HostMemoryFactMeta {
  readonly observed: string | null;
  readonly source: string | null;
  readonly superseded: string | null;
}

export interface HostMemoryReadLine {
  readonly key: string;
  readonly text: string;
  readonly kind: "heading" | "bullet" | "text" | "code";
  readonly meta: HostMemoryFactMeta | null;
}

export interface HostMemoryReadView {
  readonly title: string | null;
  readonly lines: ReadonlyArray<HostMemoryReadLine>;
}

const COMMENT = /<!--([\s\S]*?)-->/g;
const COMMENT_ONLY = /^\s*(?:<!--[\s\S]*?-->\s*)+$/;
const FENCE = /^\s{0,3}(`{3,}|~{3,})/;

export function parseHostMemoryFactMeta(text: string): HostMemoryFactMeta | null {
  let observed: string | null = null;
  let source: string | null = null;
  let superseded: string | null = null;
  for (const match of text.matchAll(COMMENT)) {
    for (const token of (match[1] ?? "").trim().split(/\s+/)) {
      const colon = token.indexOf(":");
      if (colon <= 0 || colon === token.length - 1) continue;
      const key = token.slice(0, colon).toLowerCase();
      const value = token.slice(colon + 1);
      if (key === "observed") observed ??= value;
      else if (key === "src" || key === "source") source ??= value;
      else if (key === "superseded") superseded ??= value;
    }
  }
  if (observed === null && source === null && superseded === null) return null;
  return { observed, source, superseded };
}

export function prepareHostMemoryReadView(content: string): HostMemoryReadView {
  const lines = content.replace(/^\uFEFF/, "").replace(/\r\n?/g, "\n").split("\n");
  let index = 0;
  let title: string | null = null;
  if ((lines[0] ?? "").trimEnd() === "---") {
    const close = lines.findIndex(
      (line, idx) => idx > 0 && (line.trimEnd() === "---" || line.trimEnd() === "..."),
    );
    if (close > 0) {
      for (const line of lines.slice(1, close)) {
        const match = /^(title|name):\s*(.+)$/.exec(line);
        const value = (match?.[2] ?? "").trim().replace(/^(["'])(.*)\1$/, "$2").trim();
        if (title === null && value.length > 0) title = value;
      }
      index = close + 1;
    }
  }

  const out: HostMemoryReadLine[] = [];
  let fence: string | null = null;
  let pending: HostMemoryFactMeta | null = null;
  let inComment = false;
  for (; index < lines.length; index++) {
    const raw = lines[index] ?? "";
    const key = `line-${index + 1}`;
    if (fence !== null) {
      const trimmed = raw.trim();
      if (trimmed.startsWith(fence) && trimmed.replace(/[`~]/g, "").length === 0) {
        fence = null;
      } else {
        out.push({ key, text: raw, kind: "code", meta: null });
      }
      continue;
    }
    if (inComment) {
      if (raw.includes("-->")) inComment = false;
      continue;
    }
    const fenceOpen = FENCE.exec(raw);
    if (fenceOpen) {
      fence = fenceOpen[1] ?? null;
      pending = null;
      continue;
    }
    if (COMMENT_ONLY.test(raw)) {
      pending = parseHostMemoryFactMeta(raw) ?? pending;
      continue;
    }
    if (/^\s*<!--/.test(raw) && !raw.includes("-->")) {
      inComment = true;
      continue;
    }
    const inlineMeta = parseHostMemoryFactMeta(raw);
    const text = raw.replace(COMMENT, " ").replace(/[ \t]{2,}/g, " ").trimEnd();
    if (text.trim().length === 0) {
      if (out.length > 0 && out.at(-1)?.text !== "") out.push({ key, text: "", kind: "text", meta: null });
      continue;
    }
    const heading = /^\s*#{1,6}\s+(.+?)\s*#*\s*$/.exec(text);
    const bullet = /^\s*(?:[-*+]|\d+\.)\s+(.+)$/.exec(text);
    if (heading) {
      const headingText = heading[1] ?? "";
      // The reader header already shows the title; skip the page's first heading when it repeats it.
      if (!(out.length === 0 && title !== null && headingText === title)) {
        out.push({ key, text: headingText, kind: "heading", meta: null });
      }
      pending = null;
    } else if (bullet) {
      out.push({ key, text: `• ${(bullet[1] ?? "").trim()}`, kind: "bullet", meta: inlineMeta ?? pending });
      pending = null;
    } else {
      out.push({ key, text: text.trim(), kind: "text", meta: inlineMeta });
      pending = null;
    }
  }
  while (out.length > 0 && out.at(-1)?.text === "") out.pop();
  return { title, lines: out };
}
