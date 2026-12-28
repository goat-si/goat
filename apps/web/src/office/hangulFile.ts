// Whether a file is a Hangul document, read from its bytes before any engine is downloaded. The name proves nothing: a .hwp file can
// hold HWPX and the other way round, and rhwp opens both.
import JSZip from "jszip";
import { SaxesParser } from "saxes";
import { isCompoundOfficeFile, readRootStreams } from "./officeEncryptedStreams";
import { OFFICE_PREVIEW_MAX_BYTES } from "./officePreviewProtocol";
import { checkOfficeZipDirectory } from "./officeZipDirectory";
import { PreviewError } from "./previewFailure";

const HWP3_SIGNATURE = "HWP Document File V3.";
const HWP5_SIGNATURE = "HWP Document File";
/** HWP 5 describes itself in this stream of the compound file. */
const HWP5_HEADER_BYTES = 256;

function textAt(bytes: Uint8Array, offset: number, text: string): boolean {
  for (let index = 0; index < text.length; index++) {
    if (bytes[offset + index] !== text.charCodeAt(index)) return false;
  }
  return true;
}

function isHwp5(bytes: ArrayBuffer): boolean {
  try {
    const [header] = readRootStreams(bytes, ["FileHeader"], ([size]) => {
      if (size === undefined || size < HWP5_HEADER_BYTES || size > 64 * 1024) throw new PreviewError({ code: "hangul-invalid" });
    });
    return header !== undefined && textAt(header, 0, HWP5_SIGNATURE);
  } catch {
    // The reader is shared with Office files and speaks of those.
    return false;
  }
}

type ReadText = (entry: JSZip.JSZipObject, write: (text: string) => void) => Promise<void>;

/** Reads entries piece by piece and counts what really comes out. The size an archive declares can be false. */
function boundedReader(): ReadText {
  let left = OFFICE_PREVIEW_MAX_BYTES;
  return (entry, write) =>
    new Promise((resolve, reject) => {
      const decoder = new TextDecoder();
      const stream = (
        entry as JSZip.JSZipObject & { internalStream(type: "uint8array"): JSZip.JSZipStreamHelper<Uint8Array> }
      ).internalStream("uint8array");
      stream
        .on("data", (chunk) => {
          if (left < 0) return;
          left -= chunk.length;
          if (left >= 0) return write(decoder.decode(chunk, { stream: true }));
          stream.pause();
          reject(new PreviewError({ code: "office-too-large-expanded" }));
        })
        .on("error", () => reject(new PreviewError({ code: "hangul-invalid" })))
        .on("end", () => {
          write(decoder.decode());
          resolve();
        })
        .resume();
    });
}

/** Far above any real document. The parser keeps every open element, which nothing else would limit. */
const MAX_XML_DEPTH = 256;
const MAX_XML_ATTRIBUTES = 1024;

const localName = (name: string): string => name.replace(/^.*:/, "");

/** Whether an entry is well-formed XML within the limits. `visit` sees each element's name without its prefix, and its depth. */
async function isWellFormed(
  read: ReadText,
  entry: JSZip.JSZipObject,
  visit?: (name: string, attributes: Readonly<Record<string, string>>, depth: number) => void,
): Promise<boolean> {
  let sound = true;
  const parser = new SaxesParser();
  parser.on("error", () => {
    sound = false;
  });
  let depth = 0;
  let attributes = 0;
  parser.on("attribute", () => {
    if (++attributes > MAX_XML_ATTRIBUTES) sound = false;
  });
  parser.on("opentag", (tag) => {
    attributes = 0;
    if (++depth > MAX_XML_DEPTH) sound = false;
    visit?.(localName(tag.name), tag.attributes, depth);
  });
  parser.on("closetag", () => {
    depth--;
  });
  // The text comes in parts of 16 KB, so not much is parsed after a limit was passed.
  await read(entry, (text) => {
    if (sound) parser.write(text);
  });
  if (sound) parser.close();
  return sound;
}

async function isHwpx(archive: JSZip, read: ReadText): Promise<boolean> {
  const typeEntry = archive.file("mimetype");
  if (typeEntry) {
    let type = "";
    await read(typeEntry, (text) => {
      // Longer than any type, so the rest does not matter.
      if (type.length < 256) type += text;
    });
    return type.trim() === "application/hwp+zip";
  }
  // Some tools leave the type out. The package file then has to use Hancom's format.
  const manifest = archive.file("Contents/content.hpf");
  if (!manifest) return false;
  let hancom = false;
  const sound = await isWellFormed(read, manifest, (_, attributes) => {
    hancom ||= Object.entries(attributes).some(
      ([name, value]) => name.startsWith("xmlns") && value.startsWith("http://www.hancom.co.kr/hwpml/"),
    );
  });
  return sound && hancom;
}

/** The entries the manifest lists as encrypted. They are not XML until the engine has the password. */
async function encryptedEntries(archive: JSZip, read: ReadText): Promise<ReadonlySet<string>> {
  const encrypted = new Set<string>();
  const manifest = archive.file("META-INF/manifest.xml");
  if (!manifest) return encrypted;
  let entry: { readonly path: string | undefined; readonly depth: number } | undefined;
  const sound = await isWellFormed(read, manifest, (name, attributes, depth) => {
    if (entry && depth <= entry.depth) entry = undefined;
    if (name === "file-entry") {
      entry = { path: Object.entries(attributes).find(([key]) => localName(key) === "full-path")?.[1], depth };
    } else if (name === "encryption-data" && entry?.path !== undefined && depth === entry.depth + 1) {
      encrypted.add(entry.path);
    }
  });
  return sound ? encrypted : new Set();
}

/** rhwp opens a damaged section as blank pages and says nothing, so damage is found here. */
async function hasSoundSections(archive: JSZip, read: ReadText): Promise<boolean> {
  const encrypted = await encryptedEntries(archive, read);
  for (const section of archive.file(/^Contents\/section\d+\.xml$/)) {
    if (!encrypted.has(section.name) && !(await isWellFormed(read, section))) return false;
  }
  return true;
}

export async function checkHangulFile(bytes: ArrayBuffer): Promise<void> {
  const data = new Uint8Array(bytes);
  if (textAt(data, 0, HWP3_SIGNATURE)) return;
  if (isCompoundOfficeFile(bytes)) {
    if (isHwp5(bytes)) return;
  } else if (data[0] === 0x50 && data[1] === 0x4b) {
    // The same limits on entries and expansion as a Word file.
    checkOfficeZipDirectory(bytes, "docx");
    const archive = await JSZip.loadAsync(bytes);
    const read = boundedReader();
    if ((await isHwpx(archive, read)) && (await hasSoundSections(archive, read))) return;
  }
  throw new PreviewError({ code: "hangul-invalid" });
}
