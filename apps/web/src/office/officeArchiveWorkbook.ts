import type JSZip from "jszip";
import {
  OFFICE_PREVIEW_MAX_COLUMNS,
  OFFICE_PREVIEW_MAX_ROWS,
  type WorkbookView,
} from "./officePreviewProtocol";
import { xmlParser } from "./officeXml";
import { PreviewError } from "./previewFailure";
import { columnDigitWidth } from "./sheet-sizing";

const isSpreadsheetTag = (uri: string) =>
  !uri ||
  uri === "http://schemas.openxmlformats.org/spreadsheetml/2006/main" ||
  uri === "http://purl.oclc.org/ooxml/spreadsheetml/main";

function omitPhoneticRuns(xml: string, maxDepth = Infinity): string {
  if (!xml.includes("rPh")) return xml;
  const parser = xmlParser();
  const kept: string[] = [];
  let offset = 0;
  let depth = 0;
  let runDepth = 0;
  parser.on("opentag", (tag) => {
    if (++depth > maxDepth) throw new PreviewError({ code: "workbook-xml-nesting" });
    if (runDepth || tag.local !== "rPh" || !isSpreadsheetTag(tag.uri)) return;
    runDepth = depth;
    kept.push(xml.slice(offset, xml.lastIndexOf("<", parser.position - 1)));
  });
  parser.on("closetag", () => {
    if (depth-- !== runDepth) return;
    runDepth = 0;
    offset = parser.position;
  });
  parser.write(xml).close();
  kept.push(xml.slice(offset));
  return kept.join("");
}

const cellGraphemes = new Intl.Segmenter(undefined, { granularity: "grapheme" });

function columnLetters(col: number): string {
  const chars: string[] = [];
  for (let value = col; value > 0; value = Math.floor((value - 1) / 26)) {
    chars.push(String.fromCharCode(65 + ((value - 1) % 26)));
  }
  return chars.reverse().join("");
}

function boundedWorksheet(
  sourceXml: string,
  strings: readonly string[],
  budget: { remaining: number; cells: number },
) {
  const xml = omitPhoneticRuns(sourceXml, 64);
  const parser = xmlParser();
  const rows = new Map<number, Map<number, string>>();
  const rowTags = new Map<number, string>();
  const metadataAttributes = new Map<
    string,
    {
      ref: string | undefined;
      min: string | undefined;
      max: string | undefined;
      hidden: string | undefined;
    }
  >();
  let dataStart = 0;
  let dataEnd = 0;
  let emptyData = false;
  let depth = 0;
  let row = 0;
  let explicitRow = false;
  let rowTag = "";
  let column = 0;
  let maxRow = 0;
  let maxColumn = 0;
  let cells = new Map<number, string>();
  let cell: {
    start: number;
    opening: string;
    name: string;
    prefix: string;
    selfClosing: boolean;
    textParts: string[];
    valueParts: string[];
    reading: string;
    shared: boolean;
  } | null = null;
  let truncated = false;

  const coordinate = (ref: string) => {
    const match = /^([A-Z]{1,3})([1-9]\d{0,6})$/.exec(ref);
    const colLetters = match?.[1];
    const lineRaw = match?.[2];
    if (!colLetters || !lineRaw) throw new PreviewError({ code: "workbook-cell-coordinates" });
    let col = 0;
    for (const letter of colLetters) col = col * 26 + letter.charCodeAt(0) - 64;
    const line = Number(lineRaw);
    if (col > 16384 || line > 1048576) throw new PreviewError({ code: "workbook-dimensions" });
    return { col, line };
  };

  parser.on("opentag", (tag) => {
    depth++;
    if (depth > 64) throw new PreviewError({ code: "workbook-xml-nesting" });
    if (!isSpreadsheetTag(tag.uri)) return;
    if (
      (tag.local === "row" && depth !== 3) ||
      (tag.local === "c" && depth !== 4) ||
      ((tag.local === "dimension" || tag.local === "sheetData") && depth !== 2)
    ) {
      throw new PreviewError({ code: "workbook-structure" });
    }
    const attribute = (name: string) => tag.attributes[name]?.value;
    if (["dimension", "mergeCell", "col"].includes(tag.local)) {
      metadataAttributes.set(
        xml.slice(xml.lastIndexOf("<", parser.position - 1), parser.position),
        {
          ref: attribute("ref"),
          min: attribute("min"),
          max: attribute("max"),
          hidden: attribute("hidden"),
        },
      );
    }
    if (depth === 2 && tag.local === "sheetData") {
      dataStart = parser.position;
      emptyData = tag.isSelfClosing;
    }
    if (depth === 2 && tag.local === "dimension") {
      for (const ref of (attribute("ref") ?? "").split(":")) coordinate(ref);
    } else if (depth === 3 && tag.local === "row") {
      explicitRow = attribute("r") !== undefined;
      row = attribute("r") === undefined ? row + 1 : Number(attribute("r"));
      if (!Number.isInteger(row) || row < 1 || row > 1048576) {
        throw new PreviewError({ code: "workbook-row-coordinates" });
      }
      rowTag = xml
        .slice(xml.lastIndexOf("<", parser.position - 1), parser.position)
        .replace(/\/>$/, ">");
      column = 0;
      cells = rows.get(row) ?? new Map<number, string>();
      if (row > OFFICE_PREVIEW_MAX_ROWS) throw new PreviewError({ code: "workbook-too-many-rows" });
    } else if (depth === 4 && tag.local === "c") {
      const ref = attribute("r");
      const position = ref ? coordinate(ref) : { col: column + 1, line: row };
      if (!explicitRow && column === 0) row = position.line;
      column = position.col;
      if (row < 1 || position.line !== row) {
        throw new PreviewError({ code: "workbook-inconsistent-rows" });
      }
      if (row > OFFICE_PREVIEW_MAX_ROWS || column > OFFICE_PREVIEW_MAX_COLUMNS) {
        truncated = true;
        return;
      }
      maxRow = Math.max(maxRow, row);
      maxColumn = Math.max(maxColumn, column);
      if (++budget.cells > 2_000_000 || maxRow * maxColumn > 8_000_000) {
        throw new PreviewError({ code: "workbook-too-many-cells" });
      }
      const letters = columnLetters(column);
      const style = attribute("s");
      const type = attribute("t");
      if ((style && !/^\d{1,6}$/.test(style)) || (type && !/^[a-zA-Z]+$/.test(type))) {
        throw new PreviewError({ code: "workbook-cell-metadata" });
      }
      cell = {
        start: parser.position,
        opening: xml
          .slice(xml.lastIndexOf("<", parser.position - 1), parser.position)
          .replace(/\/?>$/, `${ref ? "" : ` r="${letters}${row}"`}>`),
        name: tag.name,
        prefix: tag.prefix ? `${tag.prefix}:` : "",
        selfClosing: tag.isSelfClosing,
        textParts: [],
        valueParts: [],
        reading: "",
        shared: type === "s",
      };
    }
    if (cell && (tag.local === "t" || tag.local === "v")) cell.reading = tag.local;
  });

  const readCellText = (chunk: string) => {
    if (cell?.reading === "t") cell.textParts.push(chunk);
    if (cell?.reading === "v") cell.valueParts.push(chunk);
  };
  parser.on("text", readCellText);
  parser.on("cdata", readCellText);
  parser.on("closetag", (tag) => {
    if (!isSpreadsheetTag(tag.uri)) {
      depth--;
      return;
    }
    if (depth === 4 && tag.local === "c" && cell) {
      const end = cell.selfClosing ? cell.start : xml.lastIndexOf("<", parser.position - 1);
      const raw = cell.opening + xml.slice(cell.start, end) + `</${cell.name}>`;
      const cellText = cell.textParts.join("");
      const cellValue = cell.valueParts.join("");
      const shown = cell.shared ? (strings[Number(cellValue)] ?? "") : cellText || cellValue;
      let limit = Math.min(4096, budget.remaining);
      if (shown.length > limit) {
        const segment = cellGraphemes.segment(shown).containing(limit);
        limit = segment ? segment.index : limit;
      }
      const kept = shown.slice(0, limit);
      budget.remaining -= kept.length;
      if (kept.length < shown.length) {
        truncated = true;
        const escapeXml = (s: string) =>
          s.replaceAll("&", "&amp;").replaceAll("<", "&lt;").replaceAll(">", "&gt;");
        cells.set(
          column,
          cell.opening
            .replace(/\s+t\s*=\s*(?:"[^"]*"|'[^']*')/, "")
            .replace(/>$/, ' t="inlineStr">') +
            `<${cell.prefix}is><${cell.prefix}t>` +
            escapeXml(kept) +
            `</${cell.prefix}t></${cell.prefix}is></${cell.name}>`,
        );
      } else {
        cells.set(column, raw);
      }
      cell = null;
    } else if (depth === 3 && tag.local === "row" && row <= OFFICE_PREVIEW_MAX_ROWS) {
      rows.set(row, cells);
      rowTags.set(row, rowTag);
    }
    if (depth === 2 && tag.local === "sheetData") {
      dataEnd = emptyData ? parser.position : xml.lastIndexOf("<", parser.position - 1);
    }
    if (cell?.reading === tag.local) cell.reading = "";
    depth--;
  });
  parser.write(xml).close();
  if (!dataStart) throw new PreviewError({ code: "workbook-no-data" });

  const boundRange = (ref: string) => {
    const [a = "", b = a] = ref.split(":");
    const first = coordinate(a);
    const last = coordinate(b);
    if (first.col > OFFICE_PREVIEW_MAX_COLUMNS || first.line > OFFICE_PREVIEW_MAX_ROWS) return "";
    const letters = columnLetters(Math.min(OFFICE_PREVIEW_MAX_COLUMNS, last.col));
    return `${a}:${letters}${Math.min(OFFICE_PREVIEW_MAX_ROWS, last.line)}`;
  };

  const metadata = (part: string) =>
    part.replace(
      /(<((?:\w+:)?(?:dimension|mergeCell|col))\b(?:[^"'<>]|"[^"]*"|'[^']*')*>)(?:\s*<\/\2\s*>)?/g,
      (tag: string, opening: string) => {
        const attributes = metadataAttributes.get(opening);
        if (!attributes) return tag;
        let updated = tag;
        const replace = (name: string, value: string) => {
          const pattern = new RegExp(`\\s${name}\\s*=\\s*(?:"[^"]*"|'[^']*')`);
          updated = pattern.test(updated)
            ? updated.replace(pattern, ` ${name}="${value}"`)
            : updated.replace(/\/?>/, (end) => ` ${name}="${value}"${end}`);
        };
        if (attributes.ref !== undefined) {
          const bounded = boundRange(attributes.ref);
          if (!bounded) return "";
          replace("ref", bounded);
        }
        if (/<(?:\w+:)?col\b/.test(opening)) {
          const min = Math.max(1, Number(attributes.min ?? 1));
          const hidden = attributes.hidden === "1" || attributes.hidden === "true";
          const max = Math.min(
            hidden ? 16384 : OFFICE_PREVIEW_MAX_COLUMNS,
            Number(attributes.max ?? 16384),
          );
          if (!Number.isInteger(min) || !Number.isInteger(max) || min > max) return "";
          replace("min", String(min));
          replace("max", String(max));
        }
        return updated;
      },
    );

  return {
    xml: emptyData
      ? metadata(xml)
      : `${metadata(xml.slice(0, dataStart))}${[...rows]
          .sort(([a], [b]) => a - b)
          .map(([line, values]) => {
            const tag = rowTags.get(line) ?? `<row r="${line}">`;
            const closeName = /^<([^\s>]+)/.exec(tag)?.[1] ?? "row";
            const rowContent = [...values]
              .sort(([a], [b]) => a - b)
              .map(([, value]) => value)
              .join("");
            return `${tag}${rowContent}</${closeName}>`;
          })
          .join("")}${metadata(xml.slice(dataEnd))}`,
    truncated,
  };
}

function workbookColumnDigitWidth(xml: string): number {
  const blocks = new Set<string>();
  const fonts: { family?: string; points?: number }[] = [];
  let fontId: number | undefined;
  let section: string | undefined;
  const parser = xmlParser();
  let depth = 0;
  parser.on("opentag", (tag) => {
    if (++depth > 64) throw new PreviewError({ code: "workbook-xml-nesting" });
    if (depth === 2) {
      section = tag.local;
      if (["numFmts", "cellStyleXfs", "cellXfs"].includes(section)) {
        if (blocks.has(section)) throw new PreviewError({ code: "workbook-duplicate-styles" });
        blocks.add(section);
      }
    }
    if (section === "fonts") {
      if (depth === 3 && tag.local === "font") fonts.push({});
      const font = fonts.at(-1);
      if (depth === 4 && font) {
        const value = tag.attributes.val?.value;
        if (tag.local === "name" && value !== undefined) {
          font.family = value.replace(/_x([a-f0-9]{4})_/gi, (_, code: string) =>
            String.fromCharCode(Number.parseInt(code, 16)),
          );
        }
        if (tag.local === "sz") font.points = Number(value);
      }
    }
    if (depth === 3 && section === "cellXfs" && tag.local === "xf" && fontId === undefined) {
      const apply = tag.attributes.applyFont?.value;
      fontId =
        apply === undefined || ["1", "true", "on"].includes(apply)
          ? Number(tag.attributes.fontId?.value)
          : 0;
    }
  });
  parser.on("closetag", () => {
    depth--;
  });
  parser.write(xml).close();
  const font = fonts[fontId ?? 0] ?? fonts[0];
  return columnDigitWidth(font?.family, font?.points);
}

export async function boundWorkbook(
  archive: JSZip,
): Promise<{ readonly truncated: boolean; readonly view: WorkbookView }> {
  const paths = new Map<string, string>();
  const otherSheets = new Set<string>();
  let sharedPath = "xl/sharedStrings.xml";
  let stylesPath = "xl/styles.xml";
  let themePath = "xl/theme/theme1.xml";
  const relationships = xmlParser();
  relationships.on("opentag", (tag) => {
    if (tag.local !== "Relationship") return;
    const type = tag.attributes.Type?.value;
    const target = tag.attributes.Target?.value ?? "";
    const segments = target.startsWith("/") ? [] : ["xl"];
    for (const segment of target.split("/")) {
      if (segment === "..") segments.pop();
      else if (segment && segment !== ".") segments.push(segment);
    }
    const external = tag.attributes.TargetMode?.value.toLowerCase() === "external";
    const path = external && type?.endsWith("/worksheet") ? "" : segments.join("/");
    if (type?.endsWith("/worksheet")) paths.set(tag.attributes.Id?.value ?? "", path);
    else if (/\/(?:chartsheet|dialogsheet|xlMacrosheet|xlIntlMacrosheet)$/.test(type ?? "")) {
      otherSheets.add(tag.attributes.Id?.value ?? "");
    }
    if (type?.endsWith("/sharedStrings")) sharedPath = path;
    if (type?.endsWith("/styles")) stylesPath = path;
    if (type?.endsWith("/theme")) themePath = path;
  });
  relationships
    .write((await archive.file("xl/_rels/workbook.xml.rels")?.async("string")) ?? "")
    .close();
  const sheetPaths: string[] = [];
  const workbook = xmlParser();
  workbook.on("opentag", (tag) => {
    if (tag.local !== "sheet") return;
    const id = Object.values(tag.attributes).find((attribute) => attribute.local === "id")?.value;
    if (otherSheets.has(id ?? "")) return;
    const path = paths.get(id ?? "");
    if (!path || sheetPaths.length === 100) {
      throw new PreviewError({ code: "workbook-sheet-count" });
    }
    sheetPaths.push(path);
  });
  workbook.write((await archive.file("xl/workbook.xml")?.async("string")) ?? "").close();
  const theme = (await archive.file(themePath)?.async("string")) ?? "";
  const typeface = (font: string, fallback: string) =>
    new RegExp(
      `<(?:[\\w.-]+:)?${font}\\b[^>]*>\\s*<(?:[\\w.-]+:)?latin\\b[^>]*\\btypeface\\s*=\\s*["']([^"']+)["']`,
    ).exec(theme)?.[1] ?? fallback;
  const themeFonts = {
    major: typeface("majorFont", "Calibri Light"),
    minor: typeface("minorFont", "Calibri"),
  };
  const styles = await archive.file(stylesPath)?.async("string");
  const digitWidth = styles ? workbookColumnDigitWidth(styles) : columnDigitWidth();
  const strings: string[] = [];
  const shared = omitPhoneticRuns((await archive.file(sharedPath)?.async("string")) ?? "");
  if (shared) {
    archive.file(sharedPath, shared);
    const parser = xmlParser();
    let textParts: string[] = [];
    let reading = false;
    parser.on("opentag", (tag) => {
      if (tag.local === "si") textParts = [];
      if (tag.local === "t") reading = true;
    });
    const readSharedText = (chunk: string) => {
      if (reading) textParts.push(chunk);
    };
    parser.on("text", readSharedText);
    parser.on("cdata", readSharedText);
    parser.on("closetag", (tag) => {
      if (tag.local === "t") reading = false;
      if (tag.local === "si") strings.push(textParts.join(""));
    });
    parser.write(shared).close();
  }
  const budget = { remaining: 1024 * 1024, cells: 0 };
  let truncated = false;
  for (const path of new Set(sheetPaths)) {
    const file = archive.file(path);
    if (!file) throw new PreviewError({ code: "workbook-missing-sheet" });
    const sheet = boundedWorksheet(await file.async("string"), strings, budget);
    archive.file(path, sheet.xml);
    truncated ||= sheet.truncated;
  }
  return {
    truncated,
    view: { themeFonts, digitWidth },
  };
}
