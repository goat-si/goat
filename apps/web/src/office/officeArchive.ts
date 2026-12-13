import JSZip from "jszip";
import { OFFICE_PREVIEW_MAX_BYTES, type OpenXmlKind, type WorkbookView } from "./officePreviewProtocol";
import {
  WORD_DISABLED_PARTS,
  WORD_LIMITS,
  finalizeWordDocument,
  wordDocuments,
  wordExpansion,
  wordPartTypes,
  wordSections,
  wordXmlCost,
} from "./officeArchiveWord";
import { boundWorkbook } from "./officeArchiveWorkbook";
import { checkOfficeZipDirectory } from "./officeZipDirectory";
import {
  officeXml,
  officeXmlDecoder,
  removeXmlRanges,
  sanitizeGenericRelsXml,
  validateOfficeXml,
} from "./officeXml";
import { PreviewError } from "./previewFailure";

const MAX_ENTRIES = 2048;
const XLSX_MAX_TOTAL_BYTES = 128 * 1024 * 1024;
const XLSX_MAX_ENTRY_BYTES = 64 * 1024 * 1024;
const DEFAULT_MAX_XML_BYTES = 8 * 1024 * 1024;

function isEmbeddedFontEntry(path: string): boolean {
  const lower = path.toLowerCase();
  return (
    lower.startsWith("word/fonts/") ||
    lower.startsWith("ppt/fonts/") ||
    /\.(?:odttf|fntdata|eot|ttf|otf|woff2?)$/i.test(lower)
  );
}

async function boundedArchive(bytes: ArrayBuffer, kind: OpenXmlKind) {
  const spreadsheet = kind === "xlsx";
  checkOfficeZipDirectory(bytes, kind);
  const source = await JSZip.loadAsync(bytes).catch(() => {
    throw new PreviewError({ code: "office-invalid" });
  });
  const allEntries = Object.values(source.files);
  if (allEntries.length > MAX_ENTRIES) throw new PreviewError({ code: "office-too-many-entries" });
  const seenNames = new Set<string>();
  for (const entry of allEntries) {
    const name = entry.name;
    if (
      name.includes("\\") ||
      name.startsWith("/") ||
      name.includes("\0") ||
      name.split("/").some((segment) => segment === "..")
    ) {
      throw new PreviewError({
        code: kind === "docx" ? "word-limited-archive-paths" : "zip-directory-damaged",
      });
    }
    const folded = name.replace(/\/+$/, "").toLowerCase();
    if (folded.length > 0 && !entry.dir) {
      if (seenNames.has(folded)) throw new PreviewError({ code: "zip-directory-damaged" });
      seenNames.add(folded);
    }
  }
  const entries = allEntries.filter((entry) => !entry.dir);
  const archive = new JSZip();
  const partTypes = wordPartTypes();

  // Metadata must be bounded and classified before any payload gets a media exemption.
  if (kind === "docx") {
    const isWordMeta = (name: string) => {
      const lower = name.toLowerCase();
      return lower === "[content_types].xml" || lower.endsWith(".rels");
    };
    entries.sort((a, b) => Number(isWordMeta(b.name)) - Number(isWordMeta(a.name)));
  }

  const costs = new Map<string, { bytes: number; markup: number }>();
  const mediaSizes = new Map<string, number>();
  let total = 0;
  let wordAuxiliaryMarkup = 0;
  let wordInputTruncated = false;
  let word: ReturnType<typeof wordDocuments> | null = null;

  for (const entry of entries) {
    const document = kind === "docx" && entry.name === "word/document.xml";
    const media = kind === "docx" && partTypes.binary(entry.name);
    const lowerName = entry.name.toLowerCase();
    const isRelsEntry = lowerName.endsWith(".rels");
    const isXmlEntry = lowerName.endsWith(".xml");
    const isSpreadsheetLargeXml =
      spreadsheet &&
      isXmlEntry &&
      (lowerName.startsWith("xl/worksheets/") || lowerName.endsWith("/sharedstrings.xml"));
    const chunks: Uint8Array[] = [];
    const sections = document ? wordSections() : null;
    let decoder: TextDecoder | undefined;
    let length = 0;

    await new Promise<void>((resolve, reject) => {
      const stream = (
        entry as JSZip.JSZipObject & {
          internalStream(type: "uint8array"): JSZip.JSZipStreamHelper<Uint8Array>;
        }
      ).internalStream("uint8array");
      let stopped = false;
      const stop = (cause: unknown) => {
        stopped = true;
        stream.pause();
        reject(cause);
      };
      stream
        .on("data", (chunk: Uint8Array) => {
          if (stopped) return;
          total += chunk.length;
          length += chunk.length;
          const totalLimit = spreadsheet ? XLSX_MAX_TOTAL_BYTES : OFFICE_PREVIEW_MAX_BYTES;
          if (total > totalLimit) {
            stop(new PreviewError({ code: "office-too-large-expanded" }));
            return;
          }
          try {
            if (sections) {
              decoder ??= officeXmlDecoder(chunk);
              sections.write(decoder.decode(chunk, { stream: true }));
            }
          } catch (cause) {
            stop(cause);
            return;
          }
          if (document && length > WORD_LIMITS.bodyBytes) {
            const kept = Math.max(0, chunk.length - (length - WORD_LIMITS.bodyBytes));
            if (kept) chunks.push(chunk.subarray(0, kept));
            wordInputTruncated = true;
            return;
          }
          if (kind === "docx" && !document && !media) {
            for (const byte of chunk) if (byte === 0x3c) wordAuxiliaryMarkup++;
            if (
              length > WORD_LIMITS.auxiliaryPartBytes ||
              wordAuxiliaryMarkup > WORD_LIMITS.auxiliaryMarkup
            ) {
              stop(new PreviewError({ code: "word-limited-auxiliary-markup" }));
              return;
            }
          }
          const entryLimit = isRelsEntry
            ? DEFAULT_MAX_XML_BYTES
            : isSpreadsheetLargeXml
              ? XLSX_MAX_ENTRY_BYTES
              : spreadsheet
                ? XLSX_MAX_ENTRY_BYTES
                : DEFAULT_MAX_XML_BYTES;
          if (
            total > totalLimit ||
            (spreadsheet && total > Math.max(bytes.byteLength * 200, 8 * 1024 * 1024)) ||
            (!document && (spreadsheet || media || isXmlEntry || isRelsEntry) && length > entryLimit)
          ) {
            stop(new PreviewError({ code: "office-too-large-expanded" }));
          } else {
            chunks.push(chunk);
          }
        })
        .on("error", reject)
        .on("end", resolve)
        .resume();
    });

    const content = new Uint8Array(document ? Math.min(length, WORD_LIMITS.bodyBytes) : length);
    let offset = 0;
    for (const chunk of chunks) {
      content.set(chunk, offset);
      offset += chunk.length;
    }

    if (document && sections) {
      sections.write(decoder?.decode() ?? "");
      word = wordDocuments(officeXml(content), wordInputTruncated, sections.finish());
      const firstDoc = word.documents[0];
      if (!firstDoc) throw new PreviewError({ code: "word-no-body" });
      archive.file(entry.name, firstDoc);
    } else if (kind === "docx" && !media) {
      let xml = officeXml(content);
      if (entry.name === "[Content_Types].xml" || isRelsEntry) {
        xml = partTypes.metadata(entry.name, xml);
      }
      const roles = partTypes.roles.get(entry.name);
      let cost = wordXmlCost(xml, roles);
      if (roles && [...roles].every((role) => WORD_DISABLED_PARTS.has(role))) continue;
      if (roles?.has("numbering") && cost.pictures.length > 0) {
        xml = removeXmlRanges(xml, cost.pictures);
        cost = wordXmlCost(xml, roles);
        wordInputTruncated = true;
      }
      if (
        (roles?.has("styles") &&
          (cost.bytes > WORD_LIMITS.styleBytes || cost.markup > WORD_LIMITS.styleUnits)) ||
        (roles?.has("numbering") &&
          (cost.bytes > WORD_LIMITS.numberingBytes || cost.markup > WORD_LIMITS.numberingMarkup))
      ) {
        wordInputTruncated = true;
        continue;
      }
      costs.set(entry.name, cost);
      if (roles?.size === 1 && roles.has("image") && partTypes.svg(entry.name)) {
        mediaSizes.set(entry.name, Math.ceil((content.length * 4) / 3));
      }
      archive.file(entry.name, xml);
    } else {
      if (
        (kind === "docx" && partTypes.roles.get(entry.name)?.has("font")) ||
        isEmbeddedFontEntry(entry.name)
      ) {
        continue;
      }
      if (media) mediaSizes.set(entry.name, Math.ceil((content.length * 4) / 3));
      if (isRelsEntry) {
        const sanitized = sanitizeGenericRelsXml(entry.name, officeXml(content));
        archive.file(entry.name, sanitized);
      } else if (isXmlEntry) {
        const xml = officeXml(content);
        validateOfficeXml(xml);
        archive.file(entry.name, xml);
      } else {
        archive.file(entry.name, content);
      }
    }
  }

  if (word) {
    const expansion = await wordExpansion(archive, partTypes, mediaSizes, costs, word.documents);
    wordInputTruncated ||= expansion.truncated;
    for (const path of expansion.omitted) {
      archive.remove(path);
      costs.delete(path);
    }
    let mediaBytes = 0;
    const usedImages = new Set<string>();
    const auxiliary = [...costs.values()].reduce(
      (sum, cost) => ({ bytes: sum.bytes + cost.bytes, markup: sum.markup + cost.markup }),
      { bytes: 0, markup: 0 },
    );
    let expandedBytes = auxiliary.bytes;
    let expandedMarkup = auxiliary.markup;
    const documents: string[] = [];
    for (const doc of word.documents) {
      const rawCost = wordXmlCost(doc, undefined);
      const extra = expansion.costs.get(doc);
      if (!extra) continue;
      const cost = { bytes: rawCost.bytes + extra.bytes, markup: rawCost.markup + extra.markup };
      if (
        expandedBytes + cost.bytes > WORD_LIMITS.expandedBytes ||
        expandedMarkup + cost.markup > WORD_LIMITS.expandedMarkup ||
        mediaBytes + extra.media > OFFICE_PREVIEW_MAX_BYTES
      ) {
        break;
      }
      expandedBytes += cost.bytes;
      expandedMarkup += cost.markup;
      mediaBytes += extra.media;
      for (const path of extra.images) usedImages.add(path);
      documents.push(doc);
    }
    if (documents.length === 0) throw new PreviewError({ code: "word-limited-expanded-markup" });
    word.truncated ||= wordInputTruncated || documents.length < word.documents.length;
    word.documents = documents;
    for (const path of mediaSizes.keys()) {
      if (!usedImages.has(path)) archive.remove(path);
    }
    const firstDoc = documents[0];
    if (firstDoc) archive.file("word/document.xml", firstDoc);
  }

  const workbook = kind === "xlsx" ? await boundWorkbook(archive) : undefined;
  return { archive, word, workbook };
}

export async function prepareOffice(
  bytes: ArrayBuffer,
  kind: OpenXmlKind,
): Promise<{
  readonly bytes: ArrayBuffer;
  readonly truncated: boolean;
  readonly view: WorkbookView | undefined;
}> {
  const result = await boundedArchive(bytes, kind);
  const root =
    kind === "docx"
      ? "word/document.xml"
      : kind === "xlsx"
        ? "xl/workbook.xml"
        : "ppt/presentation.xml";
  if (!result.archive.file(root)) throw new PreviewError({ code: "office-not-open-xml" });
  if (result.word) {
    await finalizeWordDocument(result.archive, result.word.documents);
  }
  return {
    bytes: await result.archive.generateAsync({ type: "arraybuffer", compression: "STORE" }),
    truncated: result.word?.truncated || result.workbook?.truncated || false,
    view: result.workbook?.view,
  };
}
