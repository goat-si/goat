import { SaxesParser } from "saxes";
import { externalUrl } from "./links";
import { PreviewError } from "./previewFailure";

const MAX_XML_NESTING = 64;

export function xmlParser(): SaxesParser<{ xmlns: true }> {
  const parser = new SaxesParser({ xmlns: true });
  parser.on("doctype", () => {
    throw new PreviewError({ code: "office-xml-declarations" });
  });
  return parser;
}

export function officeXmlDecoder(bytes: Uint8Array): TextDecoder {
  if ((bytes[0] === 0xff && bytes[1] === 0xfe) || (bytes[0] === 0x3c && bytes[1] === 0)) {
    return new TextDecoder("utf-16le");
  }
  if ((bytes[0] === 0xfe && bytes[1] === 0xff) || (bytes[0] === 0 && bytes[1] === 0x3c)) {
    return new TextDecoder("utf-16be");
  }
  const declaration = new TextDecoder().decode(bytes.subarray(0, 256));
  const declared = /^<\?xml\s[^?]*\bencoding\s*=\s*["']([^"']+)["']/i.exec(declaration)?.[1];
  try {
    return new TextDecoder(declared);
  } catch {
    return new TextDecoder();
  }
}

export function officeXml(bytes: Uint8Array): string {
  // Repacked XML is UTF-8, regardless of the source part's encoding.
  return officeXmlDecoder(bytes)
    .decode(bytes)
    .replace(/^(<\?xml\s[^?]*\bencoding\s*=\s*)["'][^"']+["']/i, '$1"UTF-8"');
}

export function isExternalTarget(targetMode: string, target: string): boolean {
  return (
    targetMode.toLowerCase() === "external" ||
    /^(?:[a-z][a-z\d+.-]*:|\/\/|\\\\)/i.test(target.trim())
  );
}

// Match OPC resolver: literal paths on `/` or `\`, plus `%2e`-encoded `..`; returns "" if escaping root.
export function resolvePackageTarget(folder: string, target: string): string {
  if (!target || target.includes("\0") || (target.charCodeAt(0) < 128 && target[1] === ":")) {
    return "";
  }
  const normalized = target.replaceAll("\\", "/");
  const segments = normalized.startsWith("/") ? [] : folder.split("/").filter(Boolean);
  for (const segment of normalized.split("/")) {
    if (/^(?:\.|%2e){2}$/i.test(segment)) {
      if (segments.length === 0) return "";
      segments.pop();
    } else if (segment && segment !== ".") {
      segments.push(segment);
    }
  }
  return segments.join("/");
}

export function removeXmlRanges(xml: string, ranges: readonly { readonly start: number; readonly end: number }[]): string {
  if (ranges.length === 0) return xml;
  const parts: string[] = [];
  let cursor = 0;
  for (const range of ranges) {
    if (range.start > cursor) parts.push(xml.slice(cursor, range.start));
    cursor = Math.max(cursor, range.end);
  }
  if (cursor < xml.length) parts.push(xml.slice(cursor));
  return parts.join("");
}

/**
 * Validates any `.xml` part (across docx/xlsx/pptx) for DOCTYPE rejection and bounded nesting depth.
 */
export function validateOfficeXml(xml: string): void {
  const parser = xmlParser();
  let depth = 0;
  parser.on("opentag", () => {
    if (++depth > MAX_XML_NESTING) throw new PreviewError({ code: "office-xml-nesting" });
  });
  parser.on("closetag", () => {
    depth = Math.max(0, depth - 1);
  });
  parser.on("error", () => {
    throw new PreviewError({ code: "office-invalid" });
  });
  parser.write(xml).close();
}

const STRIPPED_NON_WORD_ROLES = new Set([
  "font",
  "externalLink",
  "externalLinkPath",
  "attachedTemplate",
  "oleObject",
  "audio",
  "video",
]);

/**
 * Sanitizes any `.rels` part for `.xlsx` and `.pptx`: enforces DOCTYPE + nesting <= 64,
 * strips all external relationships except validated `http:`/`https:` hyperlinks, strips
 * font / externalLink / attachedTemplate / media-link relationships, and strips internal targets
 * that escape package root.
 */
export function sanitizeGenericRelsXml(path: string, xml: string): string {
  const parser = xmlParser();
  let depth = 0;
  let removeDepth = 0;
  const removed: { start: number; end: number }[] = [];
  let start = -1;
  const lowerPath = path.toLowerCase();
  const folder =
    lowerPath === "_rels/.rels" ? "" : path.replace(/_rels\/[^/]+\.rels$/i, "");

  parser.on("error", () => {
    throw new PreviewError({ code: "office-invalid" });
  });
  parser.on("opentag", (tag) => {
    if (++depth > MAX_XML_NESTING) throw new PreviewError({ code: "office-xml-nesting" });
    if (removeDepth > 0 || tag.local !== "Relationship") return;
    const type = tag.attributes.Type?.value ?? "";
    const role = type.slice(type.lastIndexOf("/") + 1);
    const rawTarget = tag.attributes.Target?.value ?? "";
    const targetMode = tag.attributes.TargetMode?.value ?? "";
    const external = isExternalTarget(targetMode, rawTarget);
    const invalidInternal = !external && rawTarget.length > 0 && resolvePackageTarget(folder, rawTarget) === "";
    const keepExternal = external && role === "hyperlink" && externalUrl(rawTarget) !== undefined;
    if ((external && !keepExternal) || invalidInternal || STRIPPED_NON_WORD_ROLES.has(role)) {
      start = xml.lastIndexOf("<", parser.position - 1);
      removeDepth = depth;
    }
  });
  parser.on("closetag", () => {
    if (removeDepth > 0 && depth === removeDepth) {
      if (start >= 0) removed.push({ start, end: parser.position });
      start = -1;
      removeDepth = 0;
    }
    depth = Math.max(0, depth - 1);
  });
  parser.write(xml).close();
  return removeXmlRanges(xml, removed);
}
